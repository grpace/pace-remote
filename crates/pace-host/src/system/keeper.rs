//! The keeper: the one part of the system service that runs as root, and
//! the smallest (`pace-host keeper`).
//!
//! It exists because two things on Linux are root's alone: reading the
//! framebuffer of a screen some other program is drawing on (a login
//! screen belongs to the display manager, not to any user), and opening
//! `/dev/uinput` to make a keyboard and a mouse the whole seat sees (and
//! `/dev/uhid`, for a viewer's DualShock 4). It
//! does those two things and nothing else:
//!
//! - It has no network, and its unit gives it none.
//! - It listens on one socket that only the service's account can
//!   connect to, and checks who connected (the kernel says) before it
//!   answers.
//! - A request is one of five names. Nothing a caller sends is a path, a
//!   number that selects anything, or a length: there is nothing to
//!   check because there is nothing to choose. On a kept device the
//!   service sends events, and the few ioctls that set a device up, each
//!   of the size its own number carries ([`super::relay::shape`]).
//! - What it hands back are files opened to read (framebuffers), the
//!   numbers of how the login screen's monitors are arranged, from the
//!   display manager's own file, which the service manager mounts for it
//!   at start, and a socket for each keyboard, pointer or controller the
//!   service makes. The device itself (`/dev/uinput`, `/dev/uhid`) stays
//!   here, and what the service writes is written on only while the
//!   screen is one it may type at ([`super::relay`]). It never writes to
//!   the display, opens no file a caller named, starts no process, and
//!   holds no key.
//! - It reads only the first seat's cards: the one seat the login manager
//!   is asked about.
//!
//! What it gives the service is what a person at the computer's own
//! keyboard and monitor has: see the screen, type. Whom the service lets
//! use that is the service's decision ([`super::policy`]); the keeper
//! has no opinion and no way to be asked for more.

use super::{
    Places,
    drm::{Card, Kind, Screen},
    fdpass,
    relay::{self, InputFd},
};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::{
    ffi::CString,
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
    path::Path,
    sync::{Arc, Mutex},
};

/// The whole of what can be asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    /// Every lit screen, with its framebuffers as files.
    Screens,
    /// The same without the files: enough to see that a screen changed.
    Poll,
    /// A device on `/dev/uinput`, not yet set up, kept by the keeper.
    Uinput,
    /// How the display manager arranged the login screen's monitors.
    Greeter,
    /// A device on `/dev/uhid`, not yet made, kept by the keeper.
    Uhid,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Reply {
    Screens(Vec<Screen>),
    /// The handle is the message's one file.
    Uinput,
    /// The login screen's arrangement, empty when it has none on file.
    Places(Vec<super::arrange::Place>),
    Failed(String),
    /// The handle is the message's one file.
    Uhid,
}

/// A request is a few bytes; an answer a few screens of numbers.
const MAX_REQUEST: usize = 64;
const MAX_REPLY: usize = 1 << 16;

fn seqpacket() -> io::Result<OwnedFd> {
    // SAFETY: socket() with constant arguments; the descriptor returned
    // is owned by the `OwnedFd`.
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new descriptor nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn address(path: &Path) -> io::Result<(libc::sockaddr_un, libc::socklen_t)> {
    let bytes = path.as_os_str().as_encoded_bytes();
    // SAFETY: an all-zero sockaddr_un is valid.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.len() >= addr.sun_path.len() {
        return Err(io::Error::other("the socket's path is too long"));
    }
    addr.sun_family = libc::AF_UNIX as _;
    for (to, from) in addr.sun_path.iter_mut().zip(bytes) {
        *to = *from as _;
    }
    Ok((addr, size_of::<libc::sockaddr_un>() as libc::socklen_t))
}

/// The socket systemd listens on for this unit and passes as the first
/// descriptor after the standard three, when it did.
fn from_systemd() -> Option<OwnedFd> {
    let pid: u32 = std::env::var("LISTEN_PID").ok()?.parse().ok()?;
    let count: u32 = std::env::var("LISTEN_FDS").ok()?.parse().ok()?;
    if pid != std::process::id() || count != 1 {
        return None;
    }
    // SAFETY: systemd's protocol: descriptor 3 is this process's, and
    // nothing else here has taken it. Marked close-on-exec so that it
    // goes no further.
    unsafe {
        libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC);
        Some(OwnedFd::from_raw_fd(3))
    }
}

fn listen_at(path: &Path) -> io::Result<OwnedFd> {
    let socket = seqpacket()?;
    let _ = std::fs::remove_file(path);
    let (addr, len) = address(path)?;
    // SAFETY: `addr` is a valid sockaddr_un of `len` bytes.
    let bound = unsafe {
        libc::bind(
            socket.as_raw_fd(),
            &addr as *const libc::sockaddr_un as *const libc::sockaddr,
            len,
        )
    };
    // SAFETY: listen() on a socket this process owns.
    if bound != 0 || unsafe { libc::listen(socket.as_raw_fd(), 8) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(socket)
}

/// The user ID of the account named `name`, from the system's own list.
pub fn uid_of(name: &str) -> Option<u32> {
    ids_of(name).map(|(uid, _)| uid)
}

/// The ID of the group named `name`.
pub fn gid_of(name: &str) -> Option<u32> {
    let name = CString::new(name).ok()?;
    let mut buf = vec![0u8; 4096];
    // SAFETY: an all-zero group is valid as an out-parameter.
    let mut entry: libc::group = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::group = std::ptr::null_mut();
    // SAFETY: every pointer is valid for the call and `buf` is as long as
    // its length says; the result points into `entry` and `buf`, which
    // are read before either goes.
    let r = unsafe {
        libc::getgrnam_r(
            name.as_ptr(),
            &mut entry,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut found,
        )
    };
    (r == 0 && !found.is_null()).then_some(entry.gr_gid)
}

/// The user and group IDs of the account named `name`.
pub fn ids_of(name: &str) -> Option<(u32, u32)> {
    let name = CString::new(name).ok()?;
    let mut buf = vec![0u8; 4096];
    // SAFETY: an all-zero passwd is valid as an out-parameter.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer is valid for the call and `buf` is as long as
    // its length says; the result points into `entry` and `buf`, which
    // are read before either goes.
    let r = unsafe {
        libc::getpwnam_r(
            name.as_ptr(),
            &mut entry,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut found,
        )
    };
    (r == 0 && !found.is_null()).then_some((entry.pw_uid, entry.pw_gid))
}

/// Whether the screen is one this keeper hands out, at this instant: the
/// login screen, a screen that is nobody's, or a session of `owner`, the
/// account the service was installed for. Never another account's
/// ([`super::policy::seat_is_ours`], asked of the kernel and the login
/// manager each time: [`super::seat::held`]). The service has the same
/// rule and more ([`super::policy`]); this one stands if the service
/// itself is ever made to ask for what it should not.
pub(super) fn permitted(owner: Option<u32>) -> Result<(), String> {
    let owner = owner.ok_or("no system service is installed here")?;
    super::seat::ours(owner)
}

/// The most connections served at once: the service keeps three or four.
const MOST_CONNECTIONS: usize = 16;

/// Serves until the socket closes. `allowed` is the only user answered;
/// `socket` names where to listen when systemd did not hand one over (a
/// trial run), and `owner` whose screen is handed out when that is not
/// read from the install's record (a trial run again).
pub fn run(socket: Option<&Path>, allowed: u32, owner: Option<u32>) -> anyhow::Result<()> {
    let listener = match (from_systemd(), socket) {
        (Some(listener), _) => listener,
        (None, Some(path)) => {
            listen_at(path).with_context(|| format!("cannot listen at {}", path.display()))?
        }
        (None, None) => anyhow::bail!(
            "the keeper is started by its systemd socket, which passes it where to listen; \
             by hand it needs --socket"
        ),
    };
    // The cards are opened once and kept: an open at the wrong moment
    // (between one program letting go of the screen and the next taking
    // it) would make this process the one in charge of it.
    let cards = Arc::new(Mutex::new(Cards::default()));
    // Every change of console is seen as it happens, whether or not
    // anyone is asking for a picture just then.
    let watched = cards.clone();
    let _ = std::thread::Builder::new()
        .name("console".into())
        .spawn(move || watch_console(&watched));
    let serving = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    tracing::info!("the keeper is listening for user {allowed}");
    loop {
        // SAFETY: accept4() on a listening socket this process owns; no
        // address is asked for.
        let fd = unsafe {
            libc::accept4(
                listener.as_raw_fd(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                libc::SOCK_CLOEXEC,
            )
        };
        if fd < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e).context("the keeper's socket stopped accepting");
        }
        // SAFETY: a new descriptor nothing else owns.
        let conn = unsafe { OwnedFd::from_raw_fd(fd) };
        // Who connected is the kernel's word, taken when the connection
        // was made. Anyone but the service's account is not answered.
        match fdpass::peer_uid(&conn) {
            Ok(uid) if uid == allowed => {}
            Ok(uid) => {
                tracing::warn!("turned away user {uid}: only user {allowed} is answered");
                continue;
            }
            Err(e) => {
                tracing::warn!("cannot tell who connected, so not answering: {e}");
                continue;
            }
        }
        use std::sync::atomic::Ordering;
        if serving.fetch_add(1, Ordering::SeqCst) >= MOST_CONNECTIONS {
            serving.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        let (cards, done) = (cards.clone(), serving.clone());
        let spawned = std::thread::Builder::new()
            .name("keeper".into())
            .spawn(move || {
                serve(conn, &cards, owner);
                done.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            serving.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// How long a picture that was on a screen when the console changed
/// hands is withheld for want of a newer one. A desktop draws its first
/// frame well inside this; a text console, whose one framebuffer serves
/// every console, never has a newer one, and is shown when it is up.
const STALE_FOR: std::time::Duration = std::time::Duration::from_secs(1);

#[derive(Default)]
struct Cards {
    cards: Vec<Card>,
    opened: bool,
    /// The console the kernel was at when last looked (`None` before the
    /// first look), when it last changed, and the framebuffers that were
    /// on the screens at that moment, by card, screen and number.
    console: Option<Option<u32>>,
    changed: Option<std::time::Instant>,
    stale: Vec<(String, u32, u32)>,
}

impl Cards {
    fn open(&mut self) {
        if !self.opened {
            self.cards = Card::all();
            self.opened = true;
        }
    }

    /// Notes a change of console. When the kernel moves to another
    /// console the screen goes on showing the last picture of the
    /// session it left until the next one draws, which takes a few
    /// milliseconds or many: read in between, that picture would be
    /// handed out as the new session's. So the framebuffers that are on
    /// the screens at the change are remembered, and not handed out
    /// ([`Cards::screens`]).
    fn note_console(&mut self) {
        let now = super::seat::kernel_console();
        match self.console {
            Some(was) if was == now => return,
            // The first look: nothing is known to have changed hands.
            None => {
                self.console = Some(now);
                return;
            }
            Some(_) => {}
        }
        self.console = Some(now);
        self.open();
        let mut stale = Vec::new();
        for card in &mut self.cards {
            let mut seen = Vec::new();
            let _ = card.screens(false, &mut Vec::new(), &mut |crtc, fb, _| {
                seen.push((crtc, fb));
                true
            });
            stale.extend(
                seen.into_iter()
                    .map(|(crtc, fb)| (card.path.clone(), crtc, fb)),
            );
        }
        self.stale = stale;
        self.changed = Some(std::time::Instant::now());
    }

    fn screens(&mut self, files: bool, out: &mut Vec<OwnedFd>) -> Vec<Screen> {
        self.note_console();
        self.open();
        if self.changed.is_none_or(|at| at.elapsed() >= STALE_FOR) {
            self.stale.clear();
        }
        let stale = &self.stale;
        let mut screens = Vec::new();
        for card in &mut self.cards {
            // A card that went to another seat while open is another
            // person's screen.
            if !card.on_first_seat() {
                continue;
            }
            let path = card.path.clone();
            // A screen whose picture is still the one from before the
            // change is left out, as a dark one is.
            let mut withheld = Vec::new();
            let found = card.screens(files, out, &mut |crtc, fb, kind| {
                let old = stale
                    .iter()
                    .any(|(card, c, f)| *card == path && *c == crtc && *f == fb);
                if old && kind == Kind::Picture {
                    withheld.push(crtc);
                }
                old
            });
            match found {
                Ok(mut found) => {
                    found.retain(|screen| !withheld.contains(&screen.crtc));
                    screens.extend(found);
                }
                Err(e) => tracing::debug!("{} cannot be read: {e}", path),
            }
        }
        screens
    }
}

/// Watches the kernel's console and notes each change as it happens
/// ([`Cards::note_console`]). The kernel wakes whoever waits on this file
/// when the console changes, which is how the login manager hears of it
/// too.
fn watch_console(cards: &Mutex<Cards>) {
    use std::io::{Read, Seek};
    let Ok(mut file) = std::fs::File::open("/sys/class/tty/tty0/active") else {
        // A computer with no virtual consoles has none to change.
        return;
    };
    loop {
        // Read first: the wait below is for a change since this read.
        let mut text = [0u8; 32];
        if file.rewind().is_err() || file.read(&mut text).is_err() {
            return;
        }
        cards
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .note_console();
        let mut wait = libc::pollfd {
            fd: file.as_raw_fd(),
            events: libc::POLLPRI | libc::POLLERR,
            revents: 0,
        };
        // SAFETY: one pollfd, on the stack, for the length given.
        if unsafe { libc::poll(&mut wait, 1, -1) } < 0
            && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
        {
            return;
        }
    }
}

fn open_device(path: &std::ffi::CStr) -> io::Result<OwnedFd> {
    // SAFETY: open() of a valid C string; the descriptor returned is owned
    // by the `OwnedFd`.
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new descriptor nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// The display manager's own file of the login screen's monitors, where
/// the keeper's unit puts them. Their folder is private to the login
/// screen's account and the keeper has no capability that reads past that,
/// so the service manager mounts this one file for it as it starts
/// (`BindReadOnlyPaths=` in `pace-host-keeper.service`). Whatever the
/// account left at that path, the keeper reads it with only its own rights.
const GREETER_FILES: [&str; 3] = [
    "/run/pace-host-keeper-greeter/seat0.xml",
    "/run/pace-host-keeper-greeter/home.xml",
    "/etc/xdg/monitors.xml",
];

/// KDE's sign-in screens' own arrangement (SDDM's and Plasma Login
/// Manager's KWin), mounted the same way.
const GREETER_KWIN_FILES: [&str; 2] = [
    "/run/pace-host-keeper-greeter/sddm.json",
    "/run/pace-host-keeper-greeter/plasmalogin.json",
];

/// The most of such a file that is read.
const GREETER_FILE_MOST: u64 = 256 * 1024;

pub(super) fn read_bounded(path: &str) -> Option<String> {
    use std::{io::Read, os::unix::fs::OpenOptionsExt};
    // Not blocking: what is at the path is another account's to choose.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.take(GREETER_FILE_MOST)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// The login screen's arrangement for these connectors, or nothing.
fn greeter_places(lit: &[String]) -> Vec<super::arrange::Place> {
    GREETER_FILES
        .iter()
        .find_map(|path| super::arrange::from_monitors_xml(&read_bounded(path)?, lit))
        .or_else(|| {
            GREETER_KWIN_FILES
                .iter()
                .find_map(|path| super::arrange::from_kwin_config(&read_bounded(path)?, lit))
        })
        .unwrap_or_default()
}

fn serve(conn: OwnedFd, cards: &Mutex<Cards>, trial_owner: Option<u32>) {
    let mut buf = [0u8; MAX_REQUEST];
    loop {
        // Files a caller sends are closed unread as `_sent` drops.
        let (n, _sent) = match fdpass::recv(conn.as_raw_fd(), &mut buf) {
            Ok((0, _)) | Err(_) => return,
            Ok(got) => got,
        };
        let mut files = Vec::new();
        // Whose computer this is comes from the install's record, which
        // only root writes; nothing a caller says changes it.
        let owner = trial_owner.or_else(|| {
            super::Places::system()
                .read_marker()
                .map(|marker| marker.owner_uid)
        });
        let reply = match serde_json::from_slice::<Request>(&buf[..n]) {
            Ok(_) if permitted(owner).is_err() => {
                Reply::Failed(permitted(owner).err().unwrap_or_default())
            }
            Ok(request @ (Request::Screens | Request::Poll)) => {
                let screens = cards
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .screens(request == Request::Screens, &mut files);
                // Asked again now that the picture is read: a screen that
                // changed hands while it was being read is not handed
                // out, and its files are closed here.
                match permitted(owner) {
                    Ok(()) => Reply::Screens(screens),
                    Err(why) => {
                        files.clear();
                        Reply::Failed(why)
                    }
                }
            }
            // The device stays here; the service gets a socket to it.
            Ok(Request::Uinput) => match open_device(c"/dev/uinput")
                .and_then(|fd| relay::keep(relay::Kind::Uinput, fd, owner))
            {
                Ok(fd) => {
                    files.push(fd);
                    Reply::Uinput
                }
                Err(e) => Reply::Failed(format!("cannot open /dev/uinput: {e}")),
            },
            Ok(Request::Uhid) => match open_device(c"/dev/uhid")
                .and_then(|fd| relay::keep(relay::Kind::Uhid, fd, owner))
            {
                Ok(fd) => {
                    files.push(fd);
                    Reply::Uhid
                }
                Err(e) => Reply::Failed(format!("cannot open /dev/uhid: {e}")),
            },
            Ok(Request::Greeter) => {
                let lit: Vec<String> = cards
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .screens(false, &mut files)
                    .into_iter()
                    .map(|screen| screen.name)
                    .collect();
                files.clear();
                Reply::Places(greeter_places(&lit))
            }
            Err(_) => Reply::Failed("not a request the keeper knows".to_owned()),
        };
        let Ok(mut bytes) = serde_json::to_vec(&reply) else {
            return;
        };
        if bytes.len() > MAX_REPLY || files.len() > fdpass::MAX_FDS {
            files.clear();
            bytes = serde_json::to_vec(&Reply::Failed(
                "more screens than one answer holds".to_owned(),
            ))
            .unwrap_or_default();
        }
        let raw: Vec<RawFd> = files.iter().map(AsRawFd::as_raw_fd).collect();
        if fdpass::send(conn.as_raw_fd(), &bytes, &raw).is_err() {
            return;
        }
    }
}

/// The service's connection to the keeper.
pub struct Keeper {
    conn: OwnedFd,
    buf: Vec<u8>,
}

impl Keeper {
    /// Connects, and checks that root is at the other end: a socket some
    /// other account put at that path is not the keeper.
    pub fn connect(places: &Places) -> anyhow::Result<Self> {
        let path = places.keeper();
        let conn = seqpacket()?;
        let (addr, len) = address(&path)?;
        // SAFETY: `addr` is a valid sockaddr_un of `len` bytes.
        let r = unsafe {
            libc::connect(
                conn.as_raw_fd(),
                &addr as *const libc::sockaddr_un as *const libc::sockaddr,
                len,
            )
        };
        if r != 0 {
            return Err(io::Error::last_os_error()).with_context(|| {
                format!(
                    "cannot reach the keeper at {} (is pace-host-keeper.socket running?)",
                    path.display()
                )
            });
        }
        // The keeper answers in well under a millisecond. One that does
        // not answer at all must not hold a session's threads for good.
        let wait = libc::timeval {
            tv_sec: 5,
            tv_usec: 0,
        };
        for option in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
            // SAFETY: the option's value is a timeval, valid for the call.
            unsafe {
                libc::setsockopt(
                    conn.as_raw_fd(),
                    libc::SOL_SOCKET,
                    option,
                    &wait as *const libc::timeval as *const libc::c_void,
                    size_of::<libc::timeval>() as libc::socklen_t,
                );
            }
        }
        let peer = fdpass::peer_uid(&conn)?;
        let expected = if places.real() { 0 } else { super::my_uid() };
        anyhow::ensure!(
            peer == expected,
            "{} is held by user {peer}, not by the keeper",
            path.display()
        );
        Ok(Self {
            conn,
            buf: vec![0u8; MAX_REPLY],
        })
    }

    fn ask(&mut self, request: Request) -> anyhow::Result<(Reply, Vec<OwnedFd>)> {
        let bytes = serde_json::to_vec(&request)?;
        fdpass::send(self.conn.as_raw_fd(), &bytes, &[]).context("the keeper went away")?;
        let (n, files) =
            fdpass::recv(self.conn.as_raw_fd(), &mut self.buf).context("the keeper went away")?;
        anyhow::ensure!(n > 0, "the keeper went away");
        Ok((serde_json::from_slice(&self.buf[..n])?, files))
    }

    /// The lit screens, with their framebuffers' files when `files`.
    pub fn screens(&mut self, files: bool) -> anyhow::Result<(Vec<Screen>, Vec<OwnedFd>)> {
        let request = if files {
            Request::Screens
        } else {
            Request::Poll
        };
        match self.ask(request)? {
            (Reply::Screens(screens), fds) => Ok((screens, fds)),
            (Reply::Failed(why), _) => anyhow::bail!(why),
            _ => anyhow::bail!("the keeper answered another question"),
        }
    }

    /// How the login screen's monitors are arranged, if it says.
    pub fn greeter_layout(&mut self) -> anyhow::Result<Vec<super::arrange::Place>> {
        match self.ask(Request::Greeter)? {
            (Reply::Places(places), _) => Ok(places),
            (Reply::Failed(why), _) => anyhow::bail!(why),
            _ => anyhow::bail!("the keeper answered another question"),
        }
    }

    /// A device on `/dev/uhid`, kept by the keeper.
    pub fn uhid(&mut self) -> anyhow::Result<InputFd> {
        match self.ask(Request::Uhid)? {
            (Reply::Uhid, mut fds) if fds.len() == 1 => {
                Ok(InputFd::Kept(Box::new(relay::Kept::new(fds.remove(0)))))
            }
            (Reply::Failed(why), _) => anyhow::bail!(why),
            _ => anyhow::bail!("the keeper answered another question"),
        }
    }

    /// A device on `/dev/uinput`, kept by the keeper.
    pub fn uinput(&mut self) -> anyhow::Result<InputFd> {
        match self.ask(Request::Uinput)? {
            (Reply::Uinput, mut fds) if fds.len() == 1 => {
                Ok(InputFd::Kept(Box::new(relay::Kept::new(fds.remove(0)))))
            }
            (Reply::Failed(why), _) => anyhow::bail!(why),
            _ => anyhow::bail!("the keeper answered another question"),
        }
    }
}
