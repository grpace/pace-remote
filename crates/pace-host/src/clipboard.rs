//! The host's side of the shared clipboard: one thread, for the life of
//! the process, holds the system clipboard (`platform::SystemClipboard`).
//! A session attaches to it to hear what programs on this machine copy and
//! to put the viewer's content on it. The thread outlives sessions on
//! purpose: on X11 the owner of a selection serves its content, so
//! content a viewer sent stays pasteable after the viewer leaves.
//!
//! Several sessions may be attached at once, one for each device viewing
//! the computer: what is copied here goes to all of them, and what one of
//! them gives goes on this machine's clipboard and to the others, so a
//! copy on one of a person's devices can be pasted on every other.

use crate::platform::{Clipboard, Screen, SystemClipboard};
use anyhow::Context;
use pace_clipboard::{Board, Promised};
use pace_protocol::share::Clip;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc as std_mpsc,
    },
    time::Duration,
};
use tokio::sync::mpsc;

/// How long the thread waits for the clipboard before checking for
/// content to put on it.
const POLL: Duration = Duration::from_millis(50);

/// What a session asks of the clipboard thread.
enum Put {
    /// Put this on this machine's clipboard, and offer it to every other
    /// session attached: `from` is the session that gave it. `done` hears
    /// whether it is in place, once a program that pastes would get it.
    Set(Clip, usize, Done),
    /// Clear the clipboard if it still holds content of this digest.
    ClearIf(u64),
    /// Claim the clipboard for content fetched when something pastes, for
    /// the session numbered `usize`. `done` hears whether it is in place.
    Claim(Arc<Promised>, usize, Done),
    /// That session ended or took back its copy: what it claimed can no
    /// longer come, so the clipboard lets go of it if it still holds it.
    Release(usize),
}

/// Told whether content reached this machine's clipboard.
pub type Done = Box<dyn FnOnce(bool) + Send>;

/// Where changes go: every session attached, by a number of its own.
type SinkList = Mutex<Vec<(usize, mpsc::Sender<Arc<Clip>>)>>;
type Sinks = Arc<SinkList>;

/// A session's hold on the clipboard thread. Dropping it stops the thread
/// reading this machine's clipboard for that session.
pub struct Attached {
    set: std_mpsc::Sender<Put>,
    sinks: Sinks,
    /// This hold's number among the sinks.
    mine: usize,
}

impl Attached {
    /// Puts content on this machine's clipboard, and calls `done` with
    /// whether it is there. A clipboard thread that has stopped says no.
    pub fn set(&self, clip: Clip, done: impl FnOnce(bool) + Send + 'static) {
        if let Err(std_mpsc::SendError(Put::Set(_, _, done))) =
            self.set.send(Put::Set(clip, self.mine, Box::new(done)))
        {
            done(false);
        }
    }

    /// Clears this machine's clipboard if it still holds the content of
    /// `digest` (what the viewer gave last), and never anything copied
    /// here since: a paste then gives nothing rather than an older copy.
    pub fn clear_if(&self, digest: u64) {
        let _ = self.set.send(Put::ClearIf(digest));
    }

    /// Whether this session is the only one attached. Its copy can then
    /// wait for a paste: another viewer would have to be sent it now.
    pub fn alone(&self) -> bool {
        self.sinks.lock().unwrap_or_else(|e| e.into_inner()).len() <= 1
    }

    /// Claims this machine's clipboard for content fetched when something
    /// pastes, and calls `done` with whether the claim is in place.
    pub fn claim(&self, promised: Arc<Promised>, done: impl FnOnce(bool) + Send + 'static) {
        if let Err(std_mpsc::SendError(Put::Claim(_, _, done))) =
            self.set
                .send(Put::Claim(promised, self.mine, Box::new(done)))
        {
            done(false);
        }
    }

    /// Lets go of what this session claimed, if the clipboard still holds it.
    pub fn release(&self) {
        let _ = self.set.send(Put::Release(self.mine));
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = self.set.send(Put::Release(self.mine));
        self.sinks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(id, _)| *id != self.mine);
    }
}

struct Service {
    set: std_mpsc::Sender<Put>,
    sinks: Sinks,
    alive: Arc<AtomicBool>,
    /// The next session's number.
    next: usize,
}

static SERVICE: Mutex<Option<Service>> = Mutex::new(None);

/// Attaches a session to the clipboard thread, starting it on first use or
/// again after it stopped (its display went away). Returns the hold and
/// what reaches this machine's clipboard from anywhere but this session:
/// what programs here copy, and what another session's viewer gave.
pub fn attach(screen: &Screen) -> anyhow::Result<(Attached, mpsc::Receiver<Arc<Clip>>)> {
    let mut service = SERVICE.lock().unwrap_or_else(|e| e.into_inner());
    if service
        .as_ref()
        .is_none_or(|s| !s.alive.load(Ordering::Relaxed))
    {
        *service = Some(start(screen)?);
    }
    let service = service.as_mut().expect("started above");
    let (tx, rx) = mpsc::channel(4);
    service.next += 1;
    let mine = service.next;
    service
        .sinks
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((mine, tx));
    Ok((
        Attached {
            set: service.set.clone(),
            sinks: service.sinks.clone(),
            mine,
        },
        rx,
    ))
}

fn start(screen: &Screen) -> anyhow::Result<Service> {
    let (set, queue) = std_mpsc::channel::<Put>();
    let sinks: Sinks = Arc::default();
    let alive = Arc::new(AtomicBool::new(true));
    let (opened_tx, opened) = std_mpsc::channel();
    {
        let (screen, sink, alive) = (screen.clone(), sinks.clone(), alive.clone());
        std::thread::Builder::new()
            .name("clipboard".into())
            .spawn(move || {
                let clipboard = match Clipboard::for_screen(&screen) {
                    Ok(c) => {
                        let _ = opened_tx.send(Ok(()));
                        c
                    }
                    Err(e) => {
                        let _ = opened_tx.send(Err(e));
                        alive.store(false, Ordering::Relaxed);
                        return;
                    }
                };
                if let Err(e) = serve(clipboard, &queue, &sink) {
                    tracing::warn!("the clipboard is no longer shared: {e:#}");
                }
                alive.store(false, Ordering::Relaxed);
            })
            .context("cannot start the clipboard thread")?;
    }
    opened
        .recv()
        .context("the clipboard thread stopped")?
        .context("cannot open the clipboard")?;
    Ok(Service {
        set,
        sinks,
        alive,
        next: 0,
    })
}

/// Hands `clip` to every session attached but `from`. A full queue means
/// that session is far behind; the newest copy is the one that matters,
/// and the next one replaces it.
fn tell(sinks: &SinkList, clip: &Arc<Clip>, from: usize) {
    for (id, sink) in sinks.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if *id != from {
            let _ = sink.try_send(clip.clone());
        }
    }
}

fn serve(
    mut clipboard: Clipboard,
    queue: &std_mpsc::Receiver<Put>,
    sinks: &SinkList,
) -> anyhow::Result<()> {
    // The claim the clipboard holds, and the session that made it.
    let mut claim: Option<(usize, Arc<Promised>)> = None;
    loop {
        while let Ok(put) = queue.try_recv() {
            match put {
                Put::Claim(promised, from, done) => match clipboard.claim(promised.clone()) {
                    Ok(()) => {
                        claim = Some((from, promised));
                        done(true);
                    }
                    Err(e) => {
                        done(false);
                        tracing::warn!("cannot claim this machine's clipboard: {e:#}");
                    }
                },
                Put::Release(from) => {
                    if let Some((_, promised)) = claim.take_if(|(id, _)| *id == from)
                        && let Err(e) = clipboard.release(&promised)
                    {
                        tracing::debug!("could not let go of the clipboard: {e:#}");
                    }
                }
                Put::Set(clip, from, done) => {
                    // The other devices viewing get it too: what this
                    // program puts on the clipboard is not reported back
                    // as a change, so it is passed on here.
                    let others = Arc::new(clip.clone());
                    match clipboard.set(clip) {
                        Ok(()) => {
                            done(true);
                            tell(sinks, &others, from);
                        }
                        Err(e) => {
                            done(false);
                            tracing::warn!(
                                "cannot put the viewer's clipboard on this machine's: {e:#}"
                            );
                        }
                    }
                }
                Put::ClearIf(digest) => match clipboard.read() {
                    Ok(now) if !now.is_empty() && now.digest() == digest => {
                        match clipboard.set(Clip::default()) {
                            Ok(()) => tracing::info!(
                                "cleared the viewer's older copy from this machine's clipboard"
                            ),
                            Err(e) => tracing::warn!("cannot clear the clipboard: {e:#}"),
                        }
                    }
                    Ok(_) => {}
                    Err(e) => tracing::debug!("could not read the clipboard: {e:#}"),
                },
            }
        }
        if !clipboard.wait_for_change(POLL)? {
            continue;
        }
        // Read only while a session listens: nobody else needs it.
        if sinks.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
            continue;
        }
        match clipboard.read() {
            // A copy with nothing to carry is still sent, to say why.
            Ok(clip) if !clip.is_empty() || clip.withheld.is_some() => {
                tell(sinks, &Arc::new(clip), 0);
            }
            Ok(_) => {}
            Err(e) => tracing::debug!("could not read the clipboard: {e:#}"),
        }
    }
}

// ---------------------------------------------------------------------
// A system service's clipboard, which lives in a helper in the person's
// session and asks the service for what a claim promised.

/// How long the helper holds a paste waiting for the service. The service
/// keeps the real limit (`pace_network::share::fetch_time`) and answers
/// sooner.
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
const RELAY_LIMIT: Duration = Duration::from_secs(300);

/// The helper's end of a claim: asks the service for the bytes.
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
#[derive(Default)]
struct Relay {
    wants: Mutex<Option<std_mpsc::Sender<pace_protocol::share::ClipKind>>>,
    answer: Mutex<Option<std_mpsc::Sender<Option<Vec<u8>>>>>,
    /// One fetch at a time crosses the pipe.
    one: Mutex<()>,
}

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
impl Relay {
    fn answered(&self, bytes: Option<Vec<u8>>) {
        if let Some(answer) = self.answer.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = answer.send(bytes);
        }
    }
}

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
struct ThroughService(Arc<Relay>);

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
impl pace_clipboard::Source for ThroughService {
    fn fetch(&self, kind: pace_protocol::share::ClipKind) -> Result<Vec<u8>, String> {
        let _one = self.0.one.lock().unwrap_or_else(|e| e.into_inner());
        let (tx, answer) = std_mpsc::channel();
        *self.0.answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        let asked = self
            .0
            .wants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|w| w.send(kind).is_ok());
        if !asked {
            return Err("the service is gone".to_owned());
        }
        match answer.recv_timeout(RELAY_LIMIT) {
            Ok(Some(bytes)) => Ok(bytes),
            _ => Err("the viewer's copy did not come".to_owned()),
        }
    }
}

/// The clipboard job of a service's helper: requests from the service on
/// `input`, answers on `out`, the board on this thread (a Windows one
/// must stay on the thread that made it). `open` opens it, and again
/// after a failure: the person's desktop may not have been there yet.
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
pub fn helper_job<B: Board>(
    input: &mut (impl std::io::Read + Send),
    out: &mut (impl std::io::Write + Send),
    mut open: impl FnMut() -> anyhow::Result<B>,
) -> anyhow::Result<()> {
    use crate::windows::wire::{self, Reply, Request, failed};
    use pace_protocol::share::{ClipItem, ClipKind};
    let relay = Arc::new(Relay::default());
    let (wants_tx, wants) = std_mpsc::channel::<ClipKind>();
    *relay.wants.lock().unwrap_or_else(|e| e.into_inner()) = Some(wants_tx);
    let out = Mutex::new(out);
    let send = |reply: &Reply, payload: &[u8]| -> std::io::Result<()> {
        let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
        wire::send(&mut **out, reply, payload)?;
        out.flush()
    };
    std::thread::scope(|scope| {
        let (requests, queue) = std_mpsc::channel::<(Request, Vec<u8>)>();
        let from_service = relay.clone();
        scope.spawn(move || {
            let mut payload = Vec::new();
            // Ends when the service goes away: the job ends with it.
            while let Ok(request) = wire::recv::<Request>(input, &mut payload) {
                let body = std::mem::take(&mut payload);
                match request {
                    Request::ClipData { ok } => from_service.answered(ok.then_some(body)),
                    other => {
                        if requests.send((other, body)).is_err() {
                            break;
                        }
                    }
                }
            }
            from_service.answered(None);
            *from_service.wants.lock().unwrap_or_else(|e| e.into_inner()) = None;
        });
        let send_want = &send;
        scope.spawn(move || {
            for kind in wants {
                let png = kind == ClipKind::Png;
                if send_want(&Reply::ClipWanted { png }, &[]).is_err() {
                    break;
                }
            }
        });
        let mut board: Option<B> = None;
        let mut claim: Option<Arc<Promised>> = None;
        for (request, body) in queue {
            if board.is_none() {
                match open() {
                    Ok(opened) => board = Some(opened),
                    Err(e) => {
                        send(&failed(&e), &[])?;
                        continue;
                    }
                }
            }
            let held = board.as_mut().expect("opened above");
            match request {
                Request::ClipWait { ms } => {
                    let reply = match held.wait_for_change(Duration::from_millis(ms.into())) {
                        Ok(changed) => Reply::Changed(changed),
                        Err(e) => {
                            board = None;
                            failed(&e)
                        }
                    };
                    send(&reply, &[])?;
                }
                Request::ClipRead => match held.read() {
                    Ok(clip) => {
                        let png = clip.png.unwrap_or_default();
                        send(
                            &Reply::Clip {
                                text: clip.text,
                                png: !png.is_empty(),
                                withheld: clip.withheld,
                            },
                            &png,
                        )?;
                    }
                    Err(e) => send(&failed(&e), &[])?,
                },
                Request::ClipSet { text, png } => {
                    let clip = Clip {
                        text,
                        png: png.then_some(body),
                        withheld: None,
                    };
                    let reply = match held.set(clip) {
                        Ok(()) => Reply::Done { desktop: None },
                        Err(e) => failed(&e),
                    };
                    send(&reply, &[])?;
                }
                Request::ClipClaim { text, png } => {
                    let items = [(text, ClipKind::Text), (png, ClipKind::Png)]
                        .into_iter()
                        .filter(|(on, _)| *on)
                        .map(|(_, kind)| ClipItem { kind, size: 1 })
                        .collect();
                    let promised = Promised::new(items, ThroughService(relay.clone()));
                    let reply = match held.claim(promised.clone()) {
                        Ok(()) => {
                            claim = Some(promised);
                            Reply::Done { desktop: None }
                        }
                        Err(e) => failed(&e),
                    };
                    send(&reply, &[])?;
                }
                Request::ClipRelease => {
                    if let Some(promised) = claim.take() {
                        let _ = held.release(&promised);
                    }
                    send(&Reply::Done { desktop: None }, &[])?;
                }
                other => anyhow::bail!("the clipboard job was asked for {other:?}"),
            }
        }
        Ok(())
    })
}

/// A request to the helper, answering the `ClipWanted`s that may come
/// before its answer with what `claim` promised. Blocks on the network
/// for as long as a paste waits, on the clipboard's thread.
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
pub fn call_serving(
    claim: Option<&Arc<Promised>>,
    mut call: impl FnMut(
        &crate::windows::wire::Request,
        &[u8],
    ) -> std::io::Result<crate::windows::wire::Reply>,
    request: &crate::windows::wire::Request,
    payload: &[u8],
) -> std::io::Result<crate::windows::wire::Reply> {
    use crate::windows::wire::{Reply, Request};
    use pace_protocol::share::ClipKind;
    let mut reply = call(request, payload)?;
    while let Reply::ClipWanted { png } = reply {
        let kind = if png { ClipKind::Png } else { ClipKind::Text };
        reply = match claim.and_then(|p| p.get(kind).ok()) {
            Some(bytes) => call(&Request::ClipData { ok: true }, &bytes)?,
            None => call(&Request::ClipData { ok: false }, &[])?,
        };
    }
    Ok(reply)
}
