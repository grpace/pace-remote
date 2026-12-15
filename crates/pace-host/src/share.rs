//! A session's sharing job: the clipboard both ways and files dropped on
//! the viewer, on streams of their own (`pace_protocol::share`), never on
//! the control stream or the video path.
//!
//! The viewer opens every stream but the host's clipboard fetches: the
//! sharing channel first, which the host answers with what it allows,
//! then a stream per file and per fetch. Changes to this machine's
//! clipboard are offered on the channel as they happen; content the
//! viewer offers is fetched at once and put on the clipboard here, and is
//! never offered back.
//!
//! The clipboard is shared while both ends want it: this host's
//! `clipboard` setting, followed during the session (turning it off
//! stops sharing within seconds, and the viewer is told), and the
//! viewer's own switch, which its `Hello` carries.

use crate::{
    clipboard,
    drag::{self, Look, Press},
    files,
    platform::Screen,
    settings::Resolved,
};
use pace_network::{quinn, share};
use pace_protocol::share::{Clip, ClipItem, DragGap, Share};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::{mpsc, watch};

/// What a host lets its viewers do besides watching and typing.
#[derive(Debug, Clone, Copy, Default, clap::Args)]
pub struct ShareArgs {
    /// Do not share the clipboard with viewers, either way.
    #[arg(long)]
    pub no_clipboard: bool,
    /// Do not accept files dropped on a viewer's window (they are saved in
    /// Downloads otherwise).
    #[arg(long)]
    pub no_file_drop: bool,
    /// Largest file a viewer may drop, in MiB (4096, which is 4 GiB,
    /// unless the settings say otherwise).
    #[arg(long, value_name = "MIB")]
    pub file_drop_limit: Option<u64>,
}

/// The running job. Dropping it stops it.
pub struct Sharing(tokio::task::JoinHandle<()>);

impl Drop for Sharing {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Starts the sharing job for a session that has said `Welcome`.
/// `settings` are the host's, as they change: the clipboard follows its
/// setting during the session.
pub fn start(
    conn: quinn::Connection,
    args: ShareArgs,
    screen: Screen,
    settings: watch::Receiver<Resolved>,
    press: Arc<Press>,
) -> Sharing {
    Sharing(tokio::spawn(run(conn, args, screen, settings, press)))
}

struct State {
    files: bool,
    /// The largest file taken, in bytes.
    file_limit: u64,
    screen: Screen,
    settings: watch::Receiver<Resolved>,
    /// This machine's clipboard, while shared.
    clipboard: Mutex<Option<clipboard::Attached>>,
    /// The content last offered to the viewer, by serial.
    offered: Mutex<Option<(u64, Arc<Clip>)>>,
    /// The digest of the content the viewer last gave, so it is not
    /// offered back when this machine's clipboard reports it.
    from_viewer: AtomicU64,
    /// The newest offer from the viewer: an older fetch that finishes
    /// later must not overwrite it.
    newest_offer: AtomicU64,
    /// The one fetch of the viewer's clipboard in progress, for the whole
    /// session however many sharing channels the viewer opens: a newer
    /// offer ends it, and it has a time limit (`share::Fetching`).
    fetching: Mutex<share::Fetching>,
    /// The viewer's copy this session has claimed the clipboard with.
    claims: Mutex<share::Claims>,
    /// The buttons this viewer holds, which a drag out must begin under.
    press: Arc<Press>,
    /// Watches this desktop for drags, once the first look is asked for
    /// or the session has started it.
    watch: Mutex<Option<Arc<drag::Watch>>>,
    /// The latest drag offered to this viewer: the only files it may fetch.
    dragged: Mutex<Option<(u64, Vec<PathBuf>)>>,
}

async fn run(
    conn: quinn::Connection,
    args: ShareArgs,
    screen: Screen,
    settings: watch::Receiver<Resolved>,
    press: Arc<Press>,
) {
    let state = Arc::new(State {
        files: !args.no_file_drop,
        file_limit: args
            .file_drop_limit
            .unwrap_or(files::DEFAULT_LIMIT_MIB)
            .saturating_mul(1 << 20),
        screen,
        settings,
        clipboard: Mutex::new(None),
        offered: Mutex::new(None),
        from_viewer: AtomicU64::new(0),
        newest_offer: AtomicU64::new(0),
        fetching: Mutex::default(),
        claims: Mutex::default(),
        press,
        watch: Mutex::new(None),
        dragged: Mutex::new(None),
    });
    // Started before the first press: a drag is known by what changed
    // during it. A host that takes no files offers none either.
    if state.files {
        let (watching, screen) = (state.clone(), state.screen.clone());
        tokio::task::spawn_blocking(move || {
            let watch = Arc::new(drag::Watch::start(&screen));
            *watching.watch.lock().unwrap_or_else(|e| e.into_inner()) = Some(watch);
        });
    }
    let mut jobs = tokio::task::JoinSet::new();
    while let Ok((send, recv)) = conn.accept_bi().await {
        jobs.spawn(stream(state.clone(), conn.clone(), send, recv));
        // Forget the jobs that are done.
        while jobs.try_join_next().is_some() {}
    }
}

impl State {
    /// Attaches to this machine's clipboard or lets go of it. Returns
    /// whether it is shared now, and its changes when newly attached.
    async fn share_clipboard(&self, on: bool) -> (bool, Option<mpsc::Receiver<Arc<Clip>>>) {
        if !on {
            *self.clipboard.lock().unwrap_or_else(|e| e.into_inner()) = None;
            // A fetch of what was offered before finds nothing.
            *self.offered.lock().unwrap_or_else(|e| e.into_inner()) = None;
            // And what the viewer offered is no longer wanted.
            self.fetching
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .stop();
            self.claims.lock().unwrap_or_else(|e| e.into_inner()).stop();
            return (false, None);
        }
        if self
            .clipboard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            return (true, None);
        }
        // Opening the display blocks, so it runs off the async threads.
        let screen = self.screen.clone();
        match tokio::task::spawn_blocking(move || clipboard::attach(&screen)).await {
            Ok(Ok((attached, changes))) => {
                *self.clipboard.lock().unwrap_or_else(|e| e.into_inner()) = Some(attached);
                (true, Some(changes))
            }
            Ok(Err(e)) => {
                tracing::warn!("the clipboard will not be shared: {e:#}");
                (false, None)
            }
            Err(_) => (false, None),
        }
    }
}

/// One stream the viewer opened, told apart by its first message.
async fn stream(
    state: Arc<State>,
    conn: quinn::Connection,
    mut send: quinn::SendStream,
    mut recv: quinn::RecvStream,
) {
    share::lower(&send);
    let first = match share::recv(&mut recv).await {
        Ok(Some(msg)) => msg,
        Ok(None) => return,
        Err(e) => {
            tracing::debug!("a sharing stream failed: {e}");
            return;
        }
    };
    match first {
        Share::Hello { clipboard } => {
            if let Err(e) = channel(&state, &conn, send, recv, clipboard).await {
                tracing::debug!("the sharing channel closed: {e:#}");
            }
        }
        Share::ClipboardFetch { serial, kinds } => {
            let held = state
                .offered
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .filter(|(s, _)| *s == serial)
                .map(|(_, clip)| clip);
            let _ = share::answer_fetch(&mut send, &kinds, held.as_deref()).await;
        }
        Share::File { name, size, folder } => {
            let limit = state.files.then_some(state.file_limit);
            files::receive(send, recv, name, folder, size, limit).await
        }
        Share::Folder { folder } => files::make_folder(send, recv, folder, state.files).await,
        Share::DragFetch { serial, index } => {
            // Only what the latest offer listed, whoever asks.
            let path = state
                .dragged
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .filter(|(offered, _)| state.files && *offered == serial)
                .and_then(|(_, paths)| paths.get(index as usize).cloned());
            match path {
                Some(path) => drag::serve(send, path).await,
                None => {
                    let reason = "that drag is over".to_owned();
                    let _ = share::send(&mut send, &Share::FileRefused { reason }).await;
                    let _ = send.finish();
                }
            }
        }
        other => tracing::debug!(?other, "unexpected first message on a sharing stream"),
    }
}

/// The sharing channel: says what this host allows, then offers this
/// machine's clipboard changes and fetches the viewer's, while both ends
/// share it. `viewer_shares` is what the viewer's `Hello` said.
async fn channel(
    state: &Arc<State>,
    conn: &quinn::Connection,
    mut send: quinn::SendStream,
    mut recv: quinn::RecvStream,
    mut viewer_shares: bool,
) -> anyhow::Result<()> {
    let mut settings = state.settings.clone();
    let mut host_shares = settings.borrow_and_update().bool("clipboard");
    // Attached only while both ends share: a viewer that does not want
    // this machine's clipboard is never offered it.
    let (mut attached, mut changes) = state.share_clipboard(host_shares && viewer_shares).await;
    // What the viewer was told, so it is told again only on a change.
    // A host that could not attach says it does not share.
    let mut allowed = host_shares && (attached || !viewer_shares);
    share::send(
        &mut send,
        &Share::Allowed {
            clipboard: allowed,
            files: state.files,
        },
    )
    .await?;
    // Reading runs on its own, so a message is never cut in half when a
    // clipboard change is ready first.
    let (incoming_tx, mut incoming) = mpsc::channel::<Share>(8);
    let reader = tokio::spawn(async move {
        while let Ok(Some(msg)) = share::recv(&mut recv).await {
            if incoming_tx.send(msg).await.is_err() {
                break;
            }
        }
    });
    let _reader = AbortOnDrop(reader);
    // Said on this channel once a viewer's offer is on the clipboard here.
    let (set_tx, mut set) = mpsc::unbounded_channel::<Share>();
    let mut serial = 0u64;
    loop {
        let changed = tokio::select! {
            Some(said) = set.recv() => {
                share::send(&mut send, &said).await?;
                false
            }
            Some(clip) = async { changes.as_mut()?.recv().await } => {
                let (clip, digest) = share::digested(clip).await;
                if !clip.is_empty() && digest == state.from_viewer.load(Ordering::Relaxed) {
                    continue; // the viewer's own content, coming back
                }
                let withheld = clip.withheld;
                let alone = clip.is_empty();
                if alone {
                    // A fetch of what was offered before finds nothing.
                    *state.offered.lock().unwrap_or_else(|e| e.into_inner()) = None;
                } else {
                    serial += 1;
                    let items = clip.items();
                    *state.offered.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some((serial, clip));
                    share::send(&mut send, &Share::ClipboardOffer { serial, items }).await?;
                }
                // What was left out is said, so the viewer's user learns
                // it at once rather than pasting an older copy.
                if let Some(not_carried) = withheld {
                    tracing::info!(
                        "{} copied here was not sent to the viewer: {}",
                        not_carried.what(),
                        not_carried.reason()
                    );
                    share::send(&mut send, &Share::ClipboardNotCarried { not_carried, alone })
                        .await?;
                }
                false
            }
            Ok(()) = settings.changed() => {
                let now = settings.borrow_and_update().bool("clipboard");
                if now != host_shares {
                    tracing::info!(
                        "clipboard sharing turned {} here: applied to the open session",
                        if now { "on" } else { "off" }
                    );
                }
                std::mem::replace(&mut host_shares, now) != now
            }
            msg = incoming.recv() => match msg {
                None => return Ok(()),
                Some(Share::ClipboardOffer { serial, items }) if attached => {
                    state.newest_offer.store(serial, Ordering::Relaxed);
                    take_offer(state, conn, serial, items, set_tx.clone());
                    false
                }
                Some(Share::ClipboardOffer { .. }) => false,
                // The viewer's copy did not come: its user was told there.
                // Nothing of it came, so what it gave before is not left
                // here to be pasted in its place.
                Some(Share::ClipboardNotCarried { not_carried, alone }) if attached => {
                    tracing::info!(
                        "{} copied on the viewer was not sent here: {}",
                        not_carried.what(),
                        not_carried.reason()
                    );
                    if alone {
                        state.newest_offer.store(u64::MAX, Ordering::Relaxed);
                        state
                            .fetching
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .stop();
                        state.claims.lock().unwrap_or_else(|e| e.into_inner()).stop();
                        let given = state.from_viewer.load(Ordering::Relaxed);
                        if let Some(clipboard) = state
                            .clipboard
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .as_ref()
                        {
                            clipboard.release();
                            if given != 0 {
                                clipboard.clear_if(given);
                            }
                        }
                    }
                    false
                }
                Some(Share::DragAsk { serial }) => {
                    ask_drag(state, serial, set_tx.clone());
                    false
                }
                // The viewer's switch changed.
                Some(Share::Hello { clipboard }) => {
                    tracing::info!(
                        "the viewer turned clipboard sharing {}",
                        if clipboard { "on" } else { "off" }
                    );
                    std::mem::replace(&mut viewer_shares, clipboard) != clipboard
                }
                Some(other) => {
                    tracing::debug!(?other, "unexpected message on the sharing channel");
                    false
                }
            },
        };
        if !changed {
            continue;
        }
        let (now_attached, new_changes) = state.share_clipboard(host_shares && viewer_shares).await;
        attached = now_attached;
        if !attached {
            changes = None;
        } else if new_changes.is_some() {
            changes = new_changes;
        }
        let now_allowed = host_shares && (attached || !viewer_shares);
        if now_allowed != allowed {
            allowed = now_allowed;
            share::send(
                &mut send,
                &Share::Allowed {
                    clipboard: allowed,
                    files: state.files,
                },
            )
            .await?;
        }
    }
}

/// Fetches what the viewer offered and puts it on this machine's
/// clipboard, unless a newer offer came in meanwhile: the fetch of an
/// older offer still in progress is ended, and this one is given up when
/// it takes too long. `set` hears `ClipboardSet` for the viewer once the
/// content is in place, or could not be put there.
fn take_offer(
    state: &Arc<State>,
    conn: &quinn::Connection,
    serial: u64,
    items: Vec<ClipItem>,
    set: mpsc::UnboundedSender<Share>,
) {
    // A large copy waits for something here to paste it, unless another
    // viewer is attached, which must be sent it now.
    if share::worth_claiming(&items) {
        let clipboard = state.clipboard.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(clipboard) = clipboard.as_ref().filter(|c| c.alone()) {
            state
                .fetching
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .stop();
            state.from_viewer.store(0, Ordering::Relaxed);
            let failed = set.clone();
            let promised = state.claims.lock().unwrap_or_else(|e| e.into_inner()).make(
                conn,
                serial,
                items,
                // The viewer hears, so its person is told why nothing came.
                move |_why| {
                    let _ = failed.send(Share::ClipboardSet {
                        serial,
                        in_place: false,
                    });
                },
            );
            clipboard.claim(promised, move |in_place| {
                let _ = set.send(Share::ClipboardSet { serial, in_place });
            });
            return;
        }
    }
    state
        .claims
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .stop();
    let (taking, offered) = (state.clone(), items.clone());
    let put = move |clip: Clip| {
        let say = move |in_place: bool| {
            let _ = set.send(Share::ClipboardSet { serial, in_place });
        };
        if taking.newest_offer.load(Ordering::Relaxed) != serial {
            return; // a newer offer speaks for the clipboard now
        }
        taking.from_viewer.store(clip.digest(), Ordering::Relaxed);
        // Turned off while it was fetched: not put on the clipboard.
        let clipboard = taking.clipboard.lock().unwrap_or_else(|e| e.into_inner());
        let Some(clipboard) = clipboard.as_ref() else {
            say(false);
            return;
        };
        tracing::debug!(
            "the viewer copied {}",
            offered
                .iter()
                .map(|i| format!("{:?} of {} bytes", i.kind, i.size))
                .collect::<Vec<_>>()
                .join(", ")
        );
        clipboard.set(clip, say);
    };
    state
        .fetching
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take(conn, serial, items, put);
}

/// Answers a viewer whose pointer left the picture with a button held:
/// looks for what is being dragged, off the async threads, and offers it.
fn ask_drag(state: &Arc<State>, serial: u64, say: mpsc::UnboundedSender<Share>) {
    let offer = |items, gap| Share::DragOffer { serial, items, gap };
    let forget = |state: &State| {
        *state.dragged.lock().unwrap_or_else(|e| e.into_inner()) = None;
    };
    if !state.files {
        forget(state);
        let _ = say.send(offer(Vec::new(), Some(DragGap::Off)));
        return;
    }
    // Not holding anything: nothing of this viewer's is being dragged.
    let (Some(held), Some(watch)) = (
        state.press.held(),
        state
            .watch
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone(),
    ) else {
        forget(state);
        let _ = say.send(offer(Vec::new(), None));
        return;
    };
    let state = state.clone();
    tokio::spawn(async move {
        let looked = tokio::task::spawn_blocking(move || match watch.look(held) {
            Look::Files(paths) => (drag::items(paths), None),
            Look::Nothing => ((Vec::new(), Vec::new()), None),
            Look::Gap(gap) => ((Vec::new(), Vec::new()), Some(gap)),
        })
        .await;
        let ((items, paths), gap) = looked.unwrap_or_default();
        tracing::debug!("drag {serial}: {} items, gap {gap:?}", items.len());
        *state.dragged.lock().unwrap_or_else(|e| e.into_inner()) =
            (!paths.is_empty()).then_some((serial, paths));
        let _ = say.send(Share::DragOffer { serial, items, gap });
    });
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
