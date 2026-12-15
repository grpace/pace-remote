//! The clipboard on a GNOME desktop on Wayland, through the session the
//! capture holds: Mutter's own on the direct route, the portal's Clipboard
//! interface otherwise. GNOME has no `wlr-data-control`, and what its own
//! programs copy reaches X11 only while an X11 program has the focus, so
//! the host's X11 clipboard does not hear it.
//!
//! It belongs to the remote-desktop session (`sharing`): it is asked for as
//! that session starts, and works while it is open. So this follows
//! whichever session is open, and holds only a
//! weak reference: the clipboard must not keep the desktop's "screen is
//! shared" indicator on after the last viewer leaves. What a viewer copied
//! stays pasteable here for as long as that session lasts, not after it.

use super::{
    mutter,
    sharing::{self, Route, Sharing},
};
use crate::platform::{Screen, SystemClipboard};
use anyhow::{Context, bail};
use futures_core::Stream;
use pace_clipboard::{
    Board, Promised,
    wlr::{PNG, TEXT},
};
use pace_protocol::share::{Clip, ClipKind, MAX_CLIPBOARD, NotCarried};
use std::{
    collections::HashMap,
    io::{Read, Write},
    os::fd::{AsRawFd, OwnedFd},
    pin::Pin,
    sync::{Arc, Weak},
    task::{Context as TaskContext, Poll, Wake, Waker},
    time::{Duration, Instant},
};
use zbus::{
    blocking::{Connection, Proxy},
    message::Message,
    proxy::SignalStream,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const CLIPBOARD: &str = "org.freedesktop.portal.Clipboard";

/// How long a program that copied may take to hand over its content.
const READ_TIMEOUT: Duration = Duration::from_secs(3);

/// Whether a session about to start should ask for the clipboard: on GNOME,
/// whose portal has the interface.
pub fn offered(conn: &Connection) -> bool {
    super::desktop() == super::Desktop::Gnome
        && Proxy::new(conn, PORTAL, PORTAL_PATH, CLIPBOARD)
            .and_then(|p| p.get_property::<u32>("version"))
            .is_ok()
}

/// Asks for the clipboard on a session that has not started yet. Without
/// it the session still shares the screen.
pub fn request(conn: &Connection, session: &OwnedObjectPath) -> bool {
    let options: HashMap<&str, Value> = HashMap::new();
    let asked = Proxy::new(conn, PORTAL, PORTAL_PATH, CLIPBOARD)
        .and_then(|p| p.call::<_, _, ()>("RequestClipboard", &(session, options)));
    if let Err(e) = &asked {
        tracing::warn!("the desktop's portal would not share its clipboard: {e}");
    }
    asked.is_ok()
}

/// Whether the clipboard is reached this way now: a session is open and
/// was given it.
pub fn wanted() -> bool {
    sharing::current().is_some_and(|s| s.clipboard)
}

/// The open session's clipboard, and its two signals.
struct Link {
    session: Weak<Sharing>,
    /// The portal names the session in every call and signal, as Mutter's
    /// own interface, which belongs to the session, does not.
    handle: Option<OwnedObjectPath>,
    proxy: Proxy<'static>,
    owner_changed: SignalStream<'static>,
    transfer: SignalStream<'static>,
}

impl Link {
    fn to(session: &Arc<Sharing>) -> anyhow::Result<Self> {
        let builder = zbus::blocking::proxy::Builder::new(session.connection());
        let (handle, builder) = match session.route() {
            Route::Portal(link) => (
                Some(OwnedObjectPath::from(link.handle().to_owned())),
                builder
                    .destination(PORTAL)?
                    .path(PORTAL_PATH)?
                    .interface(CLIPBOARD)?,
            ),
            Route::Mutter(link) => (
                None,
                builder
                    .destination("org.gnome.Mutter.RemoteDesktop")?
                    .path(link.path().clone())?
                    .interface(mutter::REMOTE_DESKTOP_SESSION)?,
            ),
            Route::Kwin(_) => bail!("KDE's clipboard does not come through its session"),
        };
        let proxy: Proxy<'static> = builder
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()?;
        let inner = proxy.inner();
        let owner_changed = zbus::block_on(inner.receive_signal("SelectionOwnerChanged"))?;
        let transfer = zbus::block_on(inner.receive_signal("SelectionTransfer"))?;
        Ok(Self {
            session: Arc::downgrade(session),
            handle,
            proxy,
            owner_changed,
            transfer,
        })
    }

    fn write_done(&self, serial: u32, success: bool) {
        write_done(&self.proxy, self.handle.as_ref(), serial, success);
    }
}

fn write_done(proxy: &Proxy<'_>, handle: Option<&OwnedObjectPath>, serial: u32, success: bool) {
    let _ = match handle {
        Some(h) => proxy.call::<_, _, ()>("SelectionWriteDone", &(h, serial, success)),
        None => proxy.call::<_, _, ()>("SelectionWriteDone", &(serial, success)),
    };
}

#[derive(Default)]
pub struct PortalClipboard {
    link: Option<Link>,
    /// The types of what another program holds on the clipboard now.
    held: Option<Vec<String>>,
    /// What this program put there, while it is still there.
    own: Option<Own>,
}

/// What this program holds on the clipboard.
#[derive(Clone)]
enum Own {
    Full(Arc<Clip>),
    Claim(Arc<Promised>),
}

/// Wakes the clipboard's thread from its wait when a signal arrives.
struct Unpark(std::thread::Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

impl PortalClipboard {
    /// Follows the portal session open now, if there is one.
    fn relink(&mut self) {
        if self
            .link
            .as_ref()
            .is_some_and(|l| sharing::is_current(&l.session))
        {
            return;
        }
        let now = sharing::current().filter(|s| s.clipboard);
        if self.link.is_none() && now.is_none() {
            return;
        }
        // What was held belonged to the session that ended.
        (self.held, self.own) = (None, None);
        self.link = now.and_then(|session| {
            Link::to(&session)
                .map_err(|e| tracing::warn!("cannot follow the desktop's clipboard: {e:#}"))
                .ok()
        });
    }

    /// A program pastes what this program put on the clipboard: its bytes
    /// go on a thread of their own, as a slow reader must not hold this up.
    fn serve(&self, link: &Link, mime: String, serial: u32) {
        let Some(own) = self.own.clone() else {
            link.write_done(serial, false);
            return;
        };
        let (proxy, handle) = (link.proxy.clone(), link.handle.clone());
        let _ = std::thread::Builder::new()
            .name("clipboard-send".into())
            .spawn(move || {
                let kind = if mime == PNG {
                    ClipKind::Png
                } else {
                    ClipKind::Text
                };
                // A claim's content comes now, on this thread.
                let bytes = match own {
                    Own::Full(clip) => Ok(Arc::new(clip.bytes(kind).unwrap_or_default().to_vec())),
                    Own::Claim(promised) => promised.get(kind),
                };
                let Ok(bytes) = bytes else {
                    write_done(&proxy, handle.as_ref(), serial, false);
                    return;
                };
                let fd =
                    match &handle {
                        Some(h) => proxy
                            .call::<_, _, zbus::zvariant::OwnedFd>("SelectionWrite", &(h, serial)),
                        None => proxy
                            .call::<_, _, zbus::zvariant::OwnedFd>("SelectionWrite", &(serial,)),
                    };
                let written = fd.map_err(anyhow::Error::from).and_then(|fd| {
                    let fd: OwnedFd = fd.into();
                    std::fs::File::from(fd).write_all(&bytes)?;
                    Ok(())
                });
                if let Err(e) = &written {
                    tracing::debug!("could not hand over the clipboard: {e:#}");
                }
                write_done(&proxy, handle.as_ref(), serial, written.is_ok());
            });
    }

    /// Reads one type of what is on the clipboard. `Err` carries the size
    /// when it is over the limit.
    fn fetch(&self, link: &Link, mime: &str) -> anyhow::Result<Result<Vec<u8>, u64>> {
        let fd: zbus::zvariant::OwnedFd = match &link.handle {
            Some(h) => link.proxy.call("SelectionRead", &(h, mime)),
            None => link.proxy.call("SelectionRead", &(mime,)),
        }
        .context("the desktop would not hand over its clipboard")?;
        let fd: OwnedFd = fd.into();
        let raw = fd.as_raw_fd();
        // SAFETY: `raw` is the descriptor `fd` owns, alive for the call.
        let flags = unsafe { libc::fcntl(raw, libc::F_GETFL) };
        // SAFETY: as above; only the status flags change.
        if flags < 0 || unsafe { libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            bail!("cannot read the desktop's clipboard");
        }
        let mut file = std::fs::File::from(fd);
        let deadline = Instant::now() + READ_TIMEOUT;
        let (mut data, mut chunk) = (Vec::new(), vec![0u8; 64 * 1024]);
        loop {
            match file.read(&mut chunk) {
                Ok(0) => return Ok(Ok(data)),
                Ok(n) => {
                    data.extend_from_slice(&chunk[..n]);
                    if data.len() as u64 > MAX_CLIPBOARD {
                        return Ok(Err(data.len() as u64));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        bail!("the program that copied did not hand over its content");
                    }
                    let mut poll = libc::pollfd {
                        fd: raw,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    // SAFETY: one valid pollfd for the pipe `file` holds open.
                    unsafe { libc::poll(&mut poll, 1, left.as_millis().min(250) as i32) };
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e).context("cannot read the desktop's clipboard"),
            }
        }
    }
}

/// What `SelectionOwnerChanged` said: the types now held, and whether this
/// session is who holds them. `None` for another session's. The portal
/// spells its option names with underscores, Mutter with dashes.
fn owner_changed(
    message: &Message,
    handle: Option<&OwnedObjectPath>,
) -> Option<(Vec<String>, bool)> {
    let options: HashMap<String, OwnedValue> = match handle {
        Some(handle) => {
            let (session, options): (OwnedObjectPath, HashMap<String, OwnedValue>) =
                message.body().deserialize().ok()?;
            if &session != handle {
                return None;
            }
            options
        }
        None => message.body().deserialize().ok()?,
    };
    // Mutter wraps the list in a struct of one, `(as)`, as its interface's
    // description does not say.
    let types = options
        .get("mime_types")
        .or_else(|| options.get("mime-types"))
        .and_then(|v| {
            <Vec<String>>::try_from(v.try_clone().ok()?)
                .ok()
                .or_else(|| {
                    <(Vec<String>,)>::try_from(v.try_clone().ok()?)
                        .ok()
                        .map(|(list,)| list)
                })
        })
        .unwrap_or_default();
    let ours = options
        .get("session_is_owner")
        .or_else(|| options.get("session-is-owner"))
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false);
    Some((types, ours))
}

impl SystemClipboard for PortalClipboard {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        let mut clipboard = Self::default();
        clipboard.relink();
        Ok(clipboard)
    }
}

impl PortalClipboard {
    /// Tells the desktop this program holds `types` now.
    fn take(&mut self, types: Vec<&str>) -> anyhow::Result<()> {
        self.relink();
        let Some(link) = self.link.as_ref() else {
            bail!("the desktop's clipboard is shared only while its screen is");
        };
        let mut options: HashMap<&str, Value> = HashMap::new();
        let key = if link.handle.is_some() {
            "mime_types"
        } else {
            "mime-types"
        };
        if !types.is_empty() {
            options.insert(key, Value::from(types));
        }
        match &link.handle {
            Some(h) => link.proxy.call::<_, _, ()>("SetSelection", &(h, options)),
            None => link.proxy.call::<_, _, ()>("SetSelection", &(options,)),
        }
        .context("the desktop would not take the clipboard")?;
        self.held = None;
        Ok(())
    }
}

impl Board for PortalClipboard {
    fn wait_for_change(&mut self, timeout: Duration) -> anyhow::Result<bool> {
        self.relink();
        if self.link.is_none() {
            std::thread::sleep(timeout);
            return Ok(false);
        }
        let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
        let mut cx = TaskContext::from_waker(&waker);
        let deadline = Instant::now() + timeout;
        let mut changed = false;
        loop {
            let Some(link) = self.link.as_mut() else {
                return Ok(changed);
            };
            let mut idle = true;
            match Pin::new(&mut link.owner_changed).poll_next(&mut cx) {
                Poll::Ready(Some(message)) => {
                    idle = false;
                    if let Some((types, ours)) = owner_changed(&message, link.handle.as_ref())
                        && !ours
                    {
                        self.own = None;
                        self.held = (!types.is_empty()).then_some(types);
                        changed = true;
                    }
                }
                Poll::Ready(None) => {
                    self.link = None;
                    return Ok(changed);
                }
                Poll::Pending => {}
            }
            let Some(link) = self.link.as_mut() else {
                return Ok(changed);
            };
            match Pin::new(&mut link.transfer).poll_next(&mut cx) {
                Poll::Ready(Some(message)) => {
                    idle = false;
                    let said: Option<(String, u32)> = match &link.handle {
                        Some(handle) => message
                            .body()
                            .deserialize::<(OwnedObjectPath, String, u32)>()
                            .ok()
                            .filter(|(session, ..)| session == handle)
                            .map(|(_, mime, serial)| (mime, serial)),
                        None => message.body().deserialize().ok(),
                    };
                    if let Some((mime, serial)) = said
                        && let Some(link) = self.link.as_ref()
                    {
                        self.serve(link, mime, serial);
                    }
                }
                Poll::Ready(None) => {
                    self.link = None;
                    return Ok(changed);
                }
                Poll::Pending => {}
            }
            if idle {
                if changed {
                    return Ok(true);
                }
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Ok(false);
                }
                std::thread::park_timeout(left);
            }
        }
    }

    fn read(&mut self) -> anyhow::Result<Clip> {
        match &self.own {
            Some(Own::Full(own)) => return Ok((**own).clone()),
            // A claim's content is not read to be offered back.
            Some(Own::Claim(_)) => return Ok(Clip::default()),
            None => {}
        }
        let (Some(link), Some(types)) = (self.link.as_ref(), self.held.as_ref()) else {
            return Ok(Clip::default());
        };
        let mut clip = Clip::default();
        if let Some(mime) = TEXT.iter().find(|m| types.iter().any(|t| t == *m)) {
            match self.fetch(link, mime)? {
                Ok(bytes) => clip.text = String::from_utf8(bytes).ok(),
                Err(size) => {
                    clip.withheld = Some(NotCarried::TooLarge {
                        kind: ClipKind::Text,
                        size,
                    });
                }
            }
        }
        if types.iter().any(|t| t == PNG) {
            match self.fetch(link, PNG)? {
                Ok(bytes) => clip.png = Some(bytes),
                Err(size) => {
                    clip.withheld = Some(NotCarried::TooLarge {
                        kind: ClipKind::Png,
                        size,
                    });
                }
            }
        }
        Ok(clip.within_limits())
    }

    fn set(&mut self, clip: Clip) -> anyhow::Result<()> {
        let mut types: Vec<&str> = Vec::new();
        if clip.text.is_some() {
            types.extend(TEXT);
        }
        if clip.png.is_some() {
            types.push(PNG);
        }
        self.take(types)?;
        self.own = (!clip.is_empty()).then(|| Own::Full(Arc::new(clip)));
        Ok(())
    }

    fn claim(&mut self, promised: Arc<Promised>) -> anyhow::Result<()> {
        let mut types: Vec<&str> = Vec::new();
        if promised.has(ClipKind::Text) {
            types.extend(TEXT);
        }
        if promised.has(ClipKind::Png) {
            types.push(PNG);
        }
        self.take(types)?;
        self.own = Some(Own::Claim(promised));
        Ok(())
    }

    fn holds(&self, promised: &Arc<Promised>) -> bool {
        matches!(&self.own, Some(Own::Claim(p)) if Arc::ptr_eq(p, promised))
    }

    fn release(&mut self, promised: &Arc<Promised>) -> anyhow::Result<()> {
        if self.holds(promised) {
            self.take(Vec::new())?;
            self.own = None;
        }
        Ok(())
    }
}
