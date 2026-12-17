//! Sharing with the host (`pace_protocol::share`): what is copied there
//! arrives on the phone's pasteboard, the phone's clipboard goes there when
//! the user asks to paste, and picked files go to the host's Downloads.
//!
//! A phone never reads its pasteboard by itself, since iOS asks the user
//! each time an app does: only `paste`, from a button, sends it. A desktop
//! offers what is copied on it as it is copied (`Session::offer_clipboard`),
//! and the host fetches it when something there pastes. With the device's
//! clipboard switch off, neither happens, and the host is told so it
//! offers nothing.
//!
//! On a desktop, what the host copies is taken only while the app's window
//! has the keyboard focus (`Session::set_focused`), when the offer arrives
//! and again when its content is applied. An offer that arrives while the
//! person works in another program is dropped, not held for later: held,
//! it would land on this machine's clipboard the moment they came back,
//! over whatever they had just copied here to paste into the host, so a
//! host (or anything running on it) could swap what is pasted next on
//! this machine.
//!
//! A large copy from the host is not fetched when it is made: a desktop's
//! `pace_clipboard::Claimer` claims this device's clipboard for it, and it
//! crosses when something here pastes (`pace_clipboard`). A phone has no
//! claimer and fetches it at once.

use crate::{FailedFile, FilesOutcome, FilesProgress, SavedFile, SessionListener};
use pace_network::lock::Locked;
use pace_network::{quinn, share};
use pace_protocol::share::{Clip, Share};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncReadExt,
    sync::{mpsc, oneshot},
};

/// From the app to the sharing job.
pub enum ShareCmd {
    /// Put this on the host's clipboard; `set` hears whether it is there,
    /// from the host's `ClipboardSet`, so the paste shortcut can follow at
    /// once and only then.
    Paste {
        clip: Clip,
        set: oneshot::Sender<bool>,
    },
    /// This device's clipboard changed: offer it, for the host to fetch
    /// when it pastes. Empty with `withheld` set says a copy did not come.
    Offer(Clip),
    /// Send these files to the host's Downloads.
    SendFiles(Vec<PathBuf>),
    /// A button is held and the pointer left the picture: ask the host
    /// what is being dragged.
    DragAsk,
    /// Fetch one item of that drag into `folder`.
    DragFetch {
        serial: u64,
        index: u32,
        folder: PathBuf,
        done: oneshot::Sender<Result<PathBuf, String>>,
    },
    /// The drag was given up on: stop what is being fetched for it.
    DragStop,
}

/// The content last offered to the host, by serial, and who waits for the
/// host to say it is on its clipboard. A newer offer replaces this, and
/// the wait ends with no paste.
#[derive(Default)]
struct Offered {
    serial: u64,
    clip: Option<Arc<Clip>>,
    set: Option<oneshot::Sender<bool>>,
    /// The host said this offer is on its clipboard. It may have only
    /// claimed it, so a later "not in place" is a paste that failed.
    landed: bool,
}

/// The sharing job of one connection, after `Welcome`. Ends only when the
/// app's command queue closes; failures here never end the session, they
/// only stop sharing.
pub async fn run(
    conn: &quinn::Connection,
    cmds: &mut mpsc::UnboundedReceiver<ShareCmd>,
    mut switch: tokio::sync::watch::Receiver<bool>,
    unfocused: &AtomicBool,
    claimer: &Mutex<Option<Arc<dyn pace_clipboard::Claimer>>>,
    listener: &Arc<dyn SessionListener>,
) {
    // Asked for before this connection: never sent.
    while cmds.try_recv().is_ok() {}
    // What this connection claimed cannot come once it is gone.
    let mut claimed = Claimed::default();
    let mut claims = share::Claims::default();
    let mut shares = *switch.borrow_and_update();
    let mut jobs = tokio::task::JoinSet::new();
    // The one fetch of the host's clipboard in progress: a newer offer
    // ends it, and it has a time limit (`share::Fetching`).
    let mut fetching = share::Fetching::default();
    let (incoming_tx, mut incoming) = mpsc::channel::<Share>(8);
    let hello = Share::Hello { clipboard: shares };
    let mut channel = match share::open(conn).await {
        Ok((mut send, mut recv)) => match share::send(&mut send, &hello).await {
            Ok(()) => {
                jobs.spawn(async move {
                    while let Ok(Some(msg)) = share::recv(&mut recv).await {
                        if incoming_tx.send(msg).await.is_err() {
                            break;
                        }
                    }
                });
                Some(send)
            }
            Err(_) => None,
        },
        Err(_) => None,
    };

    let (batch_tx, mut batches) = mpsc::unbounded_channel::<Vec<PathBuf>>();
    {
        let (conn, listener) = (conn.clone(), listener.clone());
        jobs.spawn(async move {
            while let Some(paths) = batches.recv().await {
                let outcome = send_batch(&conn, paths, &listener).await;
                listener.files_sent(outcome);
            }
        });
    }

    let offered: Arc<Mutex<Offered>> = Arc::default();
    {
        let (conn, offered) = (conn.clone(), offered.clone());
        jobs.spawn(async move {
            // The host opens a stream only to fetch what was offered.
            while let Ok((mut send, mut recv)) = conn.accept_bi().await {
                share::lower(&send);
                let offered = offered.clone();
                tokio::spawn(async move {
                    if let Ok(Some(Share::ClipboardFetch { serial, kinds })) =
                        share::recv(&mut recv).await
                    {
                        let held = {
                            let o = offered.locked();
                            (o.serial == serial).then(|| o.clip.clone()).flatten()
                        };
                        let _ = share::answer_fetch(&mut send, &kinds, held.as_deref()).await;
                    }
                });
            }
        });
    }

    let newest = Arc::new(AtomicU64::new(0));
    let mut allowed = (false, false);
    let mut serial = 0u64;
    let mut drag_serial = 0u64;
    let mut drag_fetches = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            cmd = cmds.recv() => match cmd {
                None => return,
                Some(ShareCmd::Paste { clip, set }) => {
                    let Some(send) = channel.as_mut().filter(|_| allowed.0 && shares) else {
                        continue; // `set` is dropped: no paste follows
                    };
                    serial += 1;
                    let items = clip.items();
                    *offered.locked() = Offered {
                        serial,
                        clip: Some(Arc::new(clip)),
                        set: Some(set),
                        landed: false,
                    };
                    if share::send(send, &Share::ClipboardOffer { serial, items }).await.is_err() {
                        channel = None;
                    }
                }
                Some(ShareCmd::Offer(clip)) => {
                    let Some(send) = channel.as_mut().filter(|_| allowed.0 && shares) else {
                        continue;
                    };
                    let (withheld, alone) = (clip.withheld, clip.is_empty());
                    let mut sent = Ok(());
                    if alone {
                        // A fetch of what was offered before finds nothing.
                        *offered.locked() = Offered::default();
                    } else {
                        serial += 1;
                        let items = clip.items();
                        *offered.locked() = Offered {
                            serial,
                            clip: Some(Arc::new(clip)),
                            set: None,
                            landed: false,
                        };
                        sent = share::send(send, &Share::ClipboardOffer { serial, items }).await;
                    }
                    // Said to the host too, which then lets go of what
                    // this device gave before when none of it came.
                    if let Some(not_carried) = withheld
                        && sent.is_ok()
                    {
                        sent = share::send(send, &Share::ClipboardNotCarried { not_carried, alone })
                            .await;
                    }
                    if sent.is_err() {
                        channel = None;
                    }
                }
                Some(ShareCmd::SendFiles(paths)) => {
                    if allowed.1 {
                        let _ = batch_tx.send(paths);
                    } else {
                        listener.files_sent(refused_outcome(&paths));
                    }
                }
                Some(ShareCmd::DragAsk) => {
                    drag_serial += 1;
                    let asked = Share::DragAsk { serial: drag_serial };
                    if let Some(send) = channel.as_mut()
                        && share::send(send, &asked).await.is_err()
                    {
                        channel = None;
                    }
                }
                Some(ShareCmd::DragFetch { serial, index, folder, done }) => {
                    let conn = conn.clone();
                    drag_fetches.spawn(async move {
                        let _ = done.send(fetch_dragged(&conn, serial, index, &folder).await);
                    });
                }
                Some(ShareCmd::DragStop) => drag_fetches.abort_all(),
            },
            Some(_) = drag_fetches.join_next(), if !drag_fetches.is_empty() => {}
            // The switch changed: the host hears, as a new `Hello`.
            Ok(()) = switch.changed() => {
                shares = *switch.borrow_and_update();
                // A fetch of what was offered before finds nothing.
                *offered.locked() = Offered::default();
                newest.store(u64::MAX, Ordering::Relaxed);
                fetching.stop();
                claims.stop();
                claimed.release();
                if let Some(send) = channel.as_mut()
                    && share::send(send, &Share::Hello { clipboard: shares }).await.is_err()
                {
                    channel = None;
                }
            }
            Some(msg) = incoming.recv() => match msg {
                Share::Allowed { clipboard, files } => {
                    allowed = (clipboard, files);
                    listener.sharing(clipboard, files);
                }
                // The host has what a paste offered: the key may follow. An
                // answer about an older offer finds nobody waiting.
                Share::ClipboardSet { serial, in_place } => {
                    let mut o = offered.locked();
                    let failed_paste = o.serial == serial && o.landed && !in_place;
                    if o.serial == serial {
                        o.landed |= in_place;
                    }
                    if o.serial == serial
                        && let Some(set) = o.set.take()
                    {
                        let _ = set.send(in_place);
                    } else if failed_paste {
                        // The host claimed this copy, and a paste there
                        // could not fetch it.
                        listener.paste_failed(
                            true,
                            "the computer couldn't fetch what was copied here".to_owned(),
                        );
                    }
                }
                // An offer while this side does not share: not taken.
                Share::ClipboardOffer { .. } if !shares => {}
                // Made while the person works in another program: dropped,
                // and a fetch of an earlier offer still under way is not
                // applied either (see the module's notes).
                Share::ClipboardOffer { serial, .. } if unfocused.load(Ordering::Relaxed) => {
                    newest.store(serial, Ordering::Relaxed);
                    fetching.stop();
                    tracing::debug!(
                        "dropped the host's clipboard: the window does not have the focus"
                    );
                }
                // What the host copied did not come: the app says so, and
                // an older fetch still under way is not applied after it.
                Share::ClipboardNotCarried { not_carried, alone } if allowed.0 && shares => {
                    if alone {
                        newest.store(u64::MAX, Ordering::Relaxed);
                        fetching.stop();
                        claims.stop();
                        claimed.release();
                    }
                    listener.host_clipboard_not_carried(not_carried.into(), alone);
                }
                Share::ClipboardOffer { serial, items } if allowed.0 => {
                    newest.store(serial, Ordering::Relaxed);
                    // A large copy waits for a paste, where something can
                    // hold the clipboard for it.
                    let holder = claimer
                        .locked()
                        .clone()
                        .filter(|_| share::worth_claiming(&items));
                    if let Some(holder) = holder {
                        fetching.stop();
                        let told = listener.clone();
                        let promised =
                            claims.make(conn, serial, items.clone(), move |why: &str| {
                                told.paste_failed(false, why.to_owned());
                            });
                        if holder.claim(promised.clone()) {
                            claimed.hold(holder, promised);
                            continue;
                        }
                    }
                    claims.stop();
                    let (newest, listener) = (newest.clone(), listener.clone());
                    fetching.take(conn, serial, items, move |clip| {
                        if newest.load(Ordering::Relaxed) == serial {
                            listener.host_clipboard(clip.text, clip.png);
                        }
                    });
                }
                Share::DragOffer { serial, items, gap } => {
                    let items = items
                        .into_iter()
                        .map(|item| crate::DraggedItem {
                            name: pace_ssh::files::shown_name(&item.name),
                            file_name: pace_protocol::share::safe_file_name(&item.name)
                                .unwrap_or_else(|_| DRAGGED.to_owned()),
                            size: item.size,
                            folder: item.folder,
                        })
                        .collect();
                    listener.dragged(serial, items, gap.map(drag_gap_words));
                }
                other => tracing::debug!(?other, "unexpected message on the sharing channel"),
            },
            Some(_) = jobs.join_next(), if !jobs.is_empty() => {}
        }
    }
}

/// The claim this connection holds on the device's clipboard, let go of
/// when the connection ends: what it promised can no longer come.
#[derive(Default)]
struct Claimed(
    Option<(
        Arc<dyn pace_clipboard::Claimer>,
        Arc<pace_clipboard::Promised>,
    )>,
);

impl Claimed {
    fn hold(
        &mut self,
        holder: Arc<dyn pace_clipboard::Claimer>,
        promised: Arc<pace_clipboard::Promised>,
    ) {
        self.0 = Some((holder, promised));
    }

    fn release(&mut self) {
        if let Some((holder, promised)) = self.0.take() {
            holder.release(&promised);
        }
    }
}

impl Drop for Claimed {
    fn drop(&mut self) {
        self.release();
    }
}

/// Why a host cannot say what is being dragged, as the end of a sentence.
fn drag_gap_words(gap: pace_protocol::share::DragGap) -> String {
    use pace_protocol::share::DragGap;
    match gap {
        DragGap::Wayland => {
            "its desktop runs on Wayland, which shows a drag only to the window under the pointer"
        }
        DragGap::Off => "dropping files is turned off on it",
        DragGap::NoDesktop => "its desktop can't be reached right now",
    }
    .to_owned()
}

/// The file name of a dragged item whose own name can be none.
const DRAGGED: &str = "Dragged Item";

/// The most files and folders one item of a drag brings, as a host lists
/// at most this many (`pace-host`, `drag.rs`).
const DRAG_MOST: usize = 100_000;

/// How long a dragged file may go without a byte arriving.
const DRAG_STALL: Duration = Duration::from_secs(30);

/// Room left on the disk after a fetch, so a drag can never fill it.
const DRAG_FLOOR: u64 = 1 << 30;

/// Fetches one item of a drag into `folder`, and returns what landed
/// directly inside it. Every name and folder is the host's word, and held
/// to the rules for an untrusted name, so nothing lands outside `folder`.
async fn fetch_dragged(
    conn: &quinn::Connection,
    serial: u64,
    index: u32,
    folder: &std::path::Path,
) -> Result<PathBuf, String> {
    use pace_protocol::share::{safe_file_name, safe_folder};
    let lost = |e: std::io::Error| format!("the connection failed: {e}");
    let (mut send, mut recv) = share::open(conn)
        .await
        .map_err(|e| format!("the connection failed: {e}"))?;
    share::send(&mut send, &Share::DragFetch { serial, index })
        .await
        .map_err(lost)?;
    let _ = send.finish();
    let mut top: Option<PathBuf> = None;
    let mut came = 0usize;
    loop {
        came += 1;
        if came > DRAG_MOST {
            return Err(format!("it holds more than {DRAG_MOST} files and folders"));
        }
        let said = tokio::time::timeout(DRAG_STALL, share::recv(&mut recv))
            .await
            .map_err(|_| "the computer stopped sending".to_owned())?
            .map_err(lost)?;
        let (parts, name, size) = match said {
            None => break,
            Some(Share::FileRefused { reason }) => {
                return Err(pace_protocol::text::shown(&reason).into_owned());
            }
            Some(Share::Folder { folder: parts }) => (parts, None, 0),
            Some(Share::File {
                name,
                size,
                folder: parts,
            }) => (parts, Some(name), size),
            Some(other) => return Err(format!("the computer answered with {other:?}")),
        };
        let parts = safe_folder(&parts).map_err(|e| e.to_string())?;
        let mut dir = folder.to_path_buf();
        for part in &parts {
            dir.push(part);
        }
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| format!("couldn't make a folder for it: {e}"))?;
        let landed = match parts.first() {
            Some(first) => folder.join(first),
            None => match &name {
                Some(name) => folder.join(safe_file_name(name).map_err(|e| e.to_string())?),
                None => return Err("the computer sent a folder with no name".to_owned()),
            },
        };
        top.get_or_insert(landed);
        let Some(name) = name else { continue };
        let name = safe_file_name(&name).map_err(|e| e.to_string())?;
        // Off the session's thread: a network drive may take its time
        // to say.
        let asked = folder.to_path_buf();
        let free = tokio::task::spawn_blocking(move || pace_ssh::files::local::free_space(&asked))
            .await
            .ok()
            .flatten();
        if let Some(free) = free
            && free.saturating_sub(size) < DRAG_FLOOR
        {
            return Err(format!(
                "{name} would leave less than 1 GB free on this device"
            ));
        }
        let path = dir.join(&name);
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
            .map_err(|e| format!("couldn't write {name}: {e}"))?;
        let mut left = size;
        while left > 0 {
            let chunk = tokio::time::timeout(
                DRAG_STALL,
                recv.read_chunk(left.min(1 << 20) as usize, true),
            )
            .await
            .map_err(|_| "the computer stopped sending".to_owned())?
            .map_err(|e| format!("the connection failed: {e}"))?
            .ok_or_else(|| format!("{name} stopped before its end"))?;
            left -= chunk.bytes.len() as u64;
            tokio::io::AsyncWriteExt::write_all(&mut file, &chunk.bytes)
                .await
                .map_err(|e| format!("couldn't write {name}: {e}"))?;
        }
        tokio::io::AsyncWriteExt::flush(&mut file)
            .await
            .map_err(|e| format!("couldn't write {name}: {e}"))?;
        drop(file);
        // A computer in the fleet is trusted to connect, not to vouch for
        // its files: the system warns before this one is opened, as it
        // would for a download.
        if let Err(e) = pace_ssh::mark::from_another_computer(&path) {
            tracing::debug!("could not mark a dragged file as from another computer: {e}");
        }
    }
    top.ok_or_else(|| "the computer sent nothing for it".to_owned())
}

fn refused_outcome(paths: &[PathBuf]) -> FilesOutcome {
    let failed = paths
        .iter()
        .map(|p| FailedFile {
            name: display_name(p),
            reason: "the computer doesn't take files: dropping files is turned off on it"
                .to_owned(),
        })
        .collect();
    outcome(Vec::new(), failed)
}

/// How often progress is reported.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// The most files and folders one drop carries.
const DROP_MAX: usize = 100_000;

/// One file of a drop on its way.
struct Sending {
    path: PathBuf,
    /// Its name as sent, which still names it when it is not UTF-8.
    wire: String,
    /// Its name as said to the person.
    name: String,
    size: u64,
    /// The folders it is in, the outermost first.
    folder: Vec<String>,
}

/// What a drop holds: files, folders with no file to carry them there,
/// and what cannot go. A link inside a folder is left out, never followed.
fn gather(paths: Vec<PathBuf>) -> (Vec<Sending>, Vec<Vec<String>>, Vec<FailedFile>) {
    use pace_ssh::names::from_os;
    let (mut files, mut empty, mut failed) = (Vec::new(), Vec::new(), Vec::new());
    for path in paths {
        let name = display_name(&path);
        let meta = match std::fs::metadata(&path) {
            Ok(meta) => meta,
            Err(e) => {
                failed.push(FailedFile {
                    name,
                    reason: format!("couldn't read it: {e}"),
                });
                continue;
            }
        };
        if meta.is_file() {
            let wire = path.file_name().map_or_else(|| name.clone(), from_os);
            files.push(Sending {
                path,
                wire,
                name,
                size: meta.len(),
                folder: Vec::new(),
            });
            continue;
        }
        let Some(top) = path.file_name().map(from_os).filter(|_| meta.is_dir()) else {
            failed.push(FailedFile {
                name,
                reason: "it is neither a file nor a folder".to_owned(),
            });
            continue;
        };
        let mut stack = vec![(path, vec![top])];
        while let Some((dir, folder)) = stack.pop() {
            if folder.len() > pace_protocol::share::MAX_DEPTH {
                failed.push(FailedFile {
                    name: pace_ssh::files::shown_name(&folder.join("/")),
                    reason: format!(
                        "it is more than {} folders deep",
                        pace_protocol::share::MAX_DEPTH
                    ),
                });
                continue;
            }
            let entries = match std::fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(e) => {
                    failed.push(FailedFile {
                        name: display_name(&dir),
                        reason: format!("couldn't read it: {e}"),
                    });
                    continue;
                }
            };
            let mut holds = false;
            for entry in entries.flatten() {
                if files.len() + empty.len() + stack.len() >= DROP_MAX {
                    failed.push(FailedFile {
                        name: display_name(&dir),
                        reason: format!("a drop carries at most {DROP_MAX} files and folders"),
                    });
                    return (files, empty, failed);
                }
                let child = entry.path();
                let name = display_name(&child);
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_symlink() {
                    failed.push(FailedFile {
                        name,
                        reason: "it is a link, and links inside a folder are left out".to_owned(),
                    });
                } else if kind.is_dir() {
                    holds = true;
                    let mut inner = folder.clone();
                    inner.push(from_os(&entry.file_name()));
                    stack.push((child, inner));
                } else if kind.is_file() {
                    let Ok(meta) = entry.metadata() else { continue };
                    holds = true;
                    files.push(Sending {
                        path: child,
                        wire: from_os(&entry.file_name()),
                        name,
                        size: meta.len(),
                        folder: folder.clone(),
                    });
                }
            }
            if !holds {
                empty.push(folder);
            }
        }
    }
    (files, empty, failed)
}

async fn send_batch(
    conn: &quinn::Connection,
    paths: Vec<PathBuf>,
    listener: &Arc<dyn SessionListener>,
) -> FilesOutcome {
    let Ok((files, empty, mut failed)) = tokio::task::spawn_blocking(move || gather(paths)).await
    else {
        return outcome(Vec::new(), Vec::new());
    };
    let mut saved = Vec::new();
    for folder in empty {
        let name = pace_ssh::files::shown_name(&folder.join("/"));
        if let Err(reason) = make_folder(conn, folder).await {
            failed.push(FailedFile { name, reason });
        }
    }
    let total: u64 = files.iter().map(|f| f.size).sum();
    let count = files.len() as u32;
    let mut sent = 0u64;
    let started = Instant::now();
    for (i, file) in files.into_iter().enumerate() {
        let mut report = FilesProgress {
            name: file.name.clone(),
            index: i as u32 + 1,
            count,
            sent,
            total,
            rate: 0,
        };
        listener.files_progress(report.clone());
        let name = file.name.clone();
        match send_one(conn, &file, &mut report, started, listener).await {
            Ok(saved_as) => saved.push(SavedFile { name, saved_as }),
            Err(reason) => failed.push(FailedFile { name, reason }),
        }
        sent = report.sent;
    }
    outcome(saved, failed)
}

/// Asks the host to make a folder of a drop that holds no file.
async fn make_folder(conn: &quinn::Connection, folder: Vec<String>) -> Result<(), String> {
    let (mut send, mut recv) = share::open(conn)
        .await
        .map_err(|e| format!("the connection failed: {e}"))?;
    share::send(&mut send, &Share::Folder { folder })
        .await
        .map_err(|e| format!("sending stopped: {e}"))?;
    let _ = send.finish();
    match tokio::time::timeout(Duration::from_secs(30), share::recv(&mut recv)).await {
        Ok(Ok(Some(Share::FileSaved { .. }))) => Ok(()),
        Ok(Ok(Some(Share::FileRefused { reason }))) => {
            Err(pace_protocol::text::shown(&reason).into_owned())
        }
        _ => Err("the computer didn't confirm it".to_owned()),
    }
}

/// Sends one file. Returns the name the host saved it under, or why not,
/// in words for the user.
async fn send_one(
    conn: &quinn::Connection,
    sending: &Sending,
    report: &mut FilesProgress,
    started: Instant,
    listener: &Arc<dyn SessionListener>,
) -> Result<String, String> {
    let size = sending.size;
    let mut file = tokio::fs::File::open(&sending.path)
        .await
        .map_err(|e| format!("couldn't read it: {e}"))?;
    let (mut send, mut recv) = share::open(conn)
        .await
        .map_err(|e| format!("the connection failed: {e}"))?;
    let base = report.sent;
    let written = async {
        share::send(
            &mut send,
            &Share::File {
                name: sending.wire.clone(),
                size,
                folder: sending.folder.clone(),
            },
        )
        .await?;
        let mut buf = vec![0u8; 256 << 10];
        let mut left = size;
        let mut last = Instant::now();
        // Gives way to input and to the video's acknowledgements on a
        // slow uplink.
        let mut brake = share::UploadBrake::default();
        while left > 0 {
            let want = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            let n = file.read(&mut buf[..want]).await?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "the file got shorter while it was being sent",
                ));
            }
            let mut rest = &buf[..n];
            while !rest.is_empty() {
                let (slice, more) = rest.split_at(brake.slice().min(rest.len()));
                brake.admit(conn, slice.len()).await;
                send.write_all(slice).await?;
                rest = more;
            }
            left -= n as u64;
            report.sent = base + (size - left);
            if last.elapsed() >= PROGRESS_EVERY {
                last = Instant::now();
                let secs = started.elapsed().as_secs_f64();
                report.rate = if secs > 0.5 {
                    (report.sent as f64 / secs) as u64
                } else {
                    0
                };
                listener.files_progress(report.clone());
            }
        }
        let _ = send.finish();
        std::io::Result::Ok(())
    }
    .await;
    match tokio::time::timeout(Duration::from_secs(30), share::recv(&mut recv)).await {
        // The host names the file it saved and gives its own reason for
        // one it refused: both are drawn as plain text, as its name is.
        Ok(Ok(Some(Share::FileSaved { name }))) if written.is_ok() => {
            Ok(pace_ssh::files::shown_name(&name))
        }
        Ok(Ok(Some(Share::FileRefused { reason }))) => {
            Err(pace_protocol::text::shown(&reason).into_owned())
        }
        _ => Err(match written {
            Err(e) => format!("sending stopped: {e}"),
            Ok(()) => "the computer didn't confirm it".to_owned(),
        }),
    }
}

/// A file's name as said to the person, a byte that is not UTF-8 as its
/// escape.
fn display_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| pace_ssh::files::shown_name(&pace_ssh::names::from_os(n)))
        .unwrap_or_else(|| path.display().to_string())
}

fn outcome(saved: Vec<SavedFile>, failed: Vec<FailedFile>) -> FilesOutcome {
    FilesOutcome { saved, failed }
}
