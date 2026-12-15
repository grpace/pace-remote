//! How the app's tray icon carries the connected sign, so a computer shows
//! one icon instead of two.
//!
//! The sign (`pace-host sign`) stays the one that knows who is connected.
//! While an app of the same account answers on a private local channel,
//! the sign tells it the list and takes its own icon down. It keeps that
//! up only while the app confirms each list: if the app quits, hangs or
//! turns its icon off, the sign's own icon is back within seconds. So
//! nothing but this account's own app can quiet the sign, and a broken one
//! cannot leave a person unaware that they are being watched.

use crate::Line;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    sync::mpsc as channel,
    task::JoinHandle,
};

/// Longest line either side reads.
const MOST: u64 = 256 * 1024;
/// How long the app has to confirm a list before the sign takes it back.
const ANSWER_WITHIN: Duration = Duration::from_secs(3);
/// How long a write may stall.
const WRITE_WITHIN: Duration = Duration::from_secs(1);
/// How often the sign looks for an app.
const LOOK_AGAIN: Duration = Duration::from_secs(1);
/// How long a new sign waits to hear from an app before showing its own
/// icon, so a computer with the app running never flashes a second one.
const FIRST_LOOK: Duration = Duration::from_millis(600);

/// A stand-in machine's link is named by this variable, and it has none
/// without it, so a trial never reaches the person's own app.
pub const STAND_IN_VARIABLE: &str = "PACE_SIGN_LINK";

#[derive(Debug, Serialize, Deserialize)]
struct Shown {
    n: u64,
    people: Vec<Line>,
}

#[derive(Debug, Serialize, Deserialize)]
enum Reply {
    /// The app's icon now shows list `n`.
    Carried(u64),
    /// The person chose Disconnect in the app's menu.
    End(String),
}

// ---------------------------------------------------------------------
// Who is at the other end.

#[derive(Debug, Clone, PartialEq, Eq)]
enum Account {
    #[cfg(unix)]
    Uid(u32),
    #[cfg(windows)]
    Sid(String),
}

/// Only the very account this side runs as may carry the sign or be told
/// who is connected; a peer the system cannot name is nobody.
fn admitted(own: &Account, peer: Option<&Account>) -> bool {
    peer == Some(own)
}

fn own_account() -> io::Result<Account> {
    #[cfg(unix)]
    {
        // SAFETY: getuid has no arguments and cannot fail.
        Ok(Account::Uid(unsafe { libc::getuid() }))
    }
    #[cfg(windows)]
    {
        pace_network::current_user_sid().map(Account::Sid)
    }
}

/// A stand-in machine's tag, if it has a usable one.
fn stand_in_tag() -> Option<String> {
    let tag = std::env::var(STAND_IN_VARIABLE).ok()?;
    let usable = !tag.is_empty()
        && tag.len() <= 32
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    usable.then_some(tag)
}

/// Where this account's app answers in this session. None where there is
/// no private place for it, and the sign then simply keeps its own icon.
fn place() -> Option<PathBuf> {
    let suffix = if pace_network::standin::only() {
        format!("-{}", stand_in_tag()?)
    } else {
        String::new()
    };
    #[cfg(target_os = "linux")]
    {
        Some(dirs::runtime_dir()?.join(format!("pace-remote-tray{suffix}.sock")))
    }
    #[cfg(target_os = "macos")]
    {
        Some(
            dirs::cache_dir()?
                .join("pace-remote-link")
                .join(format!("tray{suffix}.sock")),
        )
    }
    #[cfg(windows)]
    {
        use windows::Win32::System::{
            RemoteDesktop::ProcessIdToSessionId, Threading::GetCurrentProcessId,
        };
        let sid = pace_network::current_user_sid().ok()?;
        let mut session = 0u32;
        // SAFETY: this process's own id and an out-pointer to a local.
        unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.ok()?;
        // One per signed-in session: an app in another session is not
        // what the person at this screen is looking at.
        Some(PathBuf::from(format!(
            r"\\.\pipe\pace-remote-tray-{sid}-{session}{suffix}"
        )))
    }
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

// ---------------------------------------------------------------------
// Unix: a socket in a folder only this account can enter.

#[cfg(unix)]
mod os {
    use super::{Account, Io, admitted, own_account};
    use std::{
        io,
        os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
        path::{Path, PathBuf},
    };
    use tokio::net::{UnixListener, UnixStream};

    fn peer(stream: &UnixStream) -> Option<Account> {
        stream.peer_cred().ok().map(|c| Account::Uid(c.uid()))
    }

    fn private_folder(dir: &Path) -> io::Result<()> {
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let meta = std::fs::symlink_metadata(dir)?;
        // SAFETY: getuid has no arguments and cannot fail.
        let uid = unsafe { libc::getuid() };
        if meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0 {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is not private to this account", dir.display()),
            ))
        }
    }

    pub(super) struct Listener {
        listener: UnixListener,
        place: PathBuf,
        made: Option<(u64, u64)>,
    }

    impl Listener {
        pub(super) async fn bind(place: &Path) -> io::Result<Self> {
            if let Some(dir) = place.parent() {
                private_folder(dir)?;
            }
            if UnixStream::connect(place).await.is_ok() {
                return Err(io::ErrorKind::AddrInUse.into());
            }
            // Nobody answers there: what is left is a dead app's.
            let _ = std::fs::remove_file(place);
            let listener = UnixListener::bind(place)?;
            let made = std::fs::symlink_metadata(place)
                .ok()
                .map(|m| (m.dev(), m.ino()));
            std::fs::set_permissions(place, std::fs::Permissions::from_mode(0o600))?;
            Ok(Self {
                listener,
                place: place.to_owned(),
                made,
            })
        }

        pub(super) async fn accept(&mut self) -> io::Result<Box<dyn Io>> {
            let own = own_account()?;
            loop {
                let (stream, _) = self.listener.accept().await?;
                if admitted(&own, peer(&stream).as_ref()) {
                    return Ok(Box::new(stream));
                }
                tracing::warn!("refused another account on the sign's link");
            }
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let now = std::fs::symlink_metadata(&self.place)
                .ok()
                .map(|m| (m.dev(), m.ino()));
            if now.is_some() && now == self.made {
                let _ = std::fs::remove_file(&self.place);
            }
        }
    }

    pub(super) async fn connect(place: &Path) -> io::Result<Option<Box<dyn Io>>> {
        let stream = match UnixStream::connect(place).await {
            Ok(stream) => stream,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        if admitted(&own_account()?, peer(&stream).as_ref()) {
            Ok(Some(Box::new(stream)))
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "another account answers at the sign's link",
            ))
        }
    }
}

// ---------------------------------------------------------------------
// Windows: a named pipe whose access list holds one account.

#[cfg(windows)]
mod os {
    use super::{Account, Io, admitted, own_account};
    use std::{
        io,
        os::windows::io::AsRawHandle,
        path::{Path, PathBuf},
    };
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};
    use windows::{
        Win32::{
            Foundation::{HANDLE, HLOCAL, LocalFree},
            Security::{
                Authorization::{
                    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
                },
                PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
            },
            System::Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId},
        },
        core::PCWSTR,
    };

    /// `SECURITY_IDENTIFICATION`: the pipe's server may learn who this
    /// caller is and cannot act as the caller.
    const IDENTIFY_ONLY: u32 = 0x0001_0000;

    fn account_of(pid: u32) -> Option<Account> {
        pace_network::process_user_sid(pid).ok().map(Account::Sid)
    }

    fn instance(place: &Path, own: &str, first: bool) -> io::Result<NamedPipeServer> {
        let sddl: Vec<u16> = format!("O:{own}D:P(A;;GA;;;{own})")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: a NUL-terminated string and an out-pointer to a local;
        // the descriptor is freed below.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(io::Error::other)?;
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        // SAFETY: the attributes and the descriptor they point to live
        // until the pipe is made, which copies them.
        let made = unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(
                    place,
                    (&raw mut attributes).cast::<std::ffi::c_void>(),
                )
        };
        // SAFETY: allocated by the conversion above, freed once.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        }
        made
    }

    pub(super) struct Listener {
        next: NamedPipeServer,
        place: PathBuf,
        own: String,
    }

    impl Listener {
        pub(super) async fn bind(place: &Path) -> io::Result<Self> {
            let Account::Sid(own) = own_account()?;
            // The first of its name: a pipe someone else made is not joined.
            let next = instance(place, &own, true)?;
            Ok(Self {
                next,
                place: place.to_owned(),
                own,
            })
        }

        pub(super) async fn accept(&mut self) -> io::Result<Box<dyn Io>> {
            let own = Account::Sid(self.own.clone());
            loop {
                self.next.connect().await?;
                let fresh = instance(&self.place, &self.own, false)?;
                let pipe = std::mem::replace(&mut self.next, fresh);
                let mut pid = 0u32;
                // SAFETY: the pipe's own live handle and a local.
                let known =
                    unsafe { GetNamedPipeClientProcessId(HANDLE(pipe.as_raw_handle()), &mut pid) }
                        .is_ok();
                let peer = known.then(|| account_of(pid)).flatten();
                if admitted(&own, peer.as_ref()) {
                    return Ok(Box::new(pipe));
                }
                tracing::warn!("refused another account on the sign's link");
            }
        }
    }

    pub(super) async fn connect(place: &Path) -> io::Result<Option<Box<dyn Io>>> {
        let pipe = match ClientOptions::new()
            .security_qos_flags(IDENTIFY_ONLY)
            .open(place)
        {
            Ok(pipe) => pipe,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut pid = 0u32;
        // SAFETY: the pipe's own live handle and a local.
        let known =
            unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut pid) }.is_ok();
        let peer = known.then(|| account_of(pid)).flatten();
        if admitted(&own_account()?, peer.as_ref()) {
            Ok(Some(Box::new(pipe)))
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "another account answers at the sign's link",
            ))
        }
    }
}

// ---------------------------------------------------------------------
// Lines both ways.

async fn write_line<W, T>(to: &mut W, value: &T) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    tokio::time::timeout(WRITE_WITHIN, async {
        to.write_all(&line).await?;
        to.flush().await
    })
    .await
    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

/// Reads lines on a task of its own, as reading one is not safe to cancel.
/// The receiver ends when the other side does or sends something unreadable.
fn read_lines<R, T>(from: R) -> (channel::UnboundedReceiver<T>, JoinHandle<()>)
where
    R: AsyncRead + Unpin + Send + 'static,
    T: DeserializeOwned + Send + 'static,
{
    let (to, lines) = channel::unbounded_channel();
    let task = tokio::spawn(async move {
        let mut from = BufReader::new(from);
        let mut line = Vec::new();
        loop {
            line.clear();
            match (&mut from).take(MOST).read_until(b'\n', &mut line).await {
                Ok(n) if n > 0 && line.last() == Some(&b'\n') => {}
                _ => return,
            }
            let Ok(value) = serde_json::from_slice::<T>(&line) else {
                return;
            };
            if to.send(value).is_err() {
                return;
            }
        }
    });
    (lines, task)
}

fn on_thread<F>(name: &str, work: F) -> bool
where
    F: Future<Output = ()> + Send + 'static,
{
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(work),
                Err(e) => tracing::warn!("the sign's link cannot run: {e}"),
            }
        })
        .is_ok()
}

// ---------------------------------------------------------------------
// The sign's side.

#[derive(Default)]
struct SignState {
    /// The app's icon shows the current list.
    carried: bool,
    /// The first look for an app has finished.
    looked: bool,
    /// An app answered and has yet to confirm its first list.
    answering: bool,
    ends: Vec<String>,
}

/// The sign's end of the link.
pub struct ToApp {
    lists: channel::UnboundedSender<Vec<Line>>,
    state: Arc<Mutex<SignState>>,
    started: Instant,
}

impl ToApp {
    /// Starts looking for an app. None where this session has no private
    /// place to meet one: the sign keeps its own icon.
    pub fn start() -> Option<Self> {
        let place = place()?;
        let (lists, from) = channel::unbounded_channel();
        let state = Arc::new(Mutex::new(SignState::default()));
        let theirs = state.clone();
        on_thread(
            "sign-link",
            async move { bridge(&place, from, &theirs).await },
        )
        .then_some(Self {
            lists,
            state,
            started: Instant::now(),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, SignState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Who is connected now.
    pub fn show(&self, people: Vec<Line>) {
        let _ = self.lists.send(people);
    }

    /// Whether the app's icon is carrying the sign.
    pub fn carried(&self) -> bool {
        self.state().carried
    }

    /// Whether a just-started sign should wait a moment before showing its
    /// own icon, because an app may be about to take it.
    pub fn deciding(&self) -> bool {
        let state = self.state();
        !state.carried && (!state.looked || state.answering) && self.started.elapsed() < FIRST_LOOK
    }

    /// What the person chose in the app's menu.
    pub fn take_ends(&self) -> Vec<String> {
        std::mem::take(&mut self.state().ends)
    }
}

async fn bridge(
    place: &Path,
    mut lists: channel::UnboundedReceiver<Vec<Line>>,
    state: &Mutex<SignState>,
) {
    let lock = || state.lock().unwrap_or_else(|e| e.into_inner());
    let (mut people, mut n) = (Vec::new(), 0u64);
    loop {
        match os::connect(place).await {
            Ok(Some(stream)) => {
                lock().answering = true;
                lock().looked = true;
                let open = talk(stream, &mut lists, &mut people, &mut n, state).await;
                {
                    let mut state = lock();
                    state.carried = false;
                    state.answering = false;
                }
                if !open {
                    return;
                }
            }
            Ok(None) => lock().looked = true,
            Err(e) => {
                lock().looked = true;
                tracing::debug!("the sign's link: {e}");
            }
        }
        let wait = tokio::time::sleep(LOOK_AGAIN);
        tokio::pin!(wait);
        loop {
            tokio::select! {
                () = &mut wait => break,
                list = lists.recv() => match list {
                    Some(list) => people = list,
                    None => return,
                },
            }
        }
    }
}

/// One conversation with an app. False when the sign itself is ending.
async fn talk(
    stream: Box<dyn Io>,
    lists: &mut channel::UnboundedReceiver<Vec<Line>>,
    people: &mut Vec<Line>,
    n: &mut u64,
    state: &Mutex<SignState>,
) -> bool {
    let lock = || state.lock().unwrap_or_else(|e| e.into_inner());
    let (from, mut to) = tokio::io::split(stream);
    let (mut replies, reader) = read_lines::<_, Reply>(from);
    let _reader = Abort(reader);
    *n += 1;
    let first = Shown {
        n: *n,
        people: people.clone(),
    };
    if write_line(&mut to, &first).await.is_err() {
        return true;
    }
    let mut due = Some(tokio::time::Instant::now() + ANSWER_WITHIN);
    loop {
        let deadline = due.unwrap_or_else(tokio::time::Instant::now);
        tokio::select! {
            reply = replies.recv() => match reply {
                Some(Reply::Carried(which)) if which == *n => {
                    let mut state = lock();
                    state.carried = true;
                    state.answering = false;
                    due = None;
                }
                Some(Reply::Carried(_)) => {}
                Some(Reply::End(id)) => lock().ends.push(id),
                None => return true,
            },
            list = lists.recv() => {
                let Some(list) = list else { return false };
                *people = list;
                *n += 1;
                let next = Shown { n: *n, people: people.clone() };
                if write_line(&mut to, &next).await.is_err() {
                    return true;
                }
                due = Some(tokio::time::Instant::now() + ANSWER_WITHIN);
            }
            // It did not confirm in time: the sign shows itself again.
            () = tokio::time::sleep_until(deadline), if due.is_some() => return true,
        }
    }
}

struct Abort(JoinHandle<()>);

impl Drop for Abort {
    fn drop(&mut self) {
        self.0.abort();
    }
}

// ---------------------------------------------------------------------
// The app's side.

enum Heard {
    Shown {
        sign: u64,
        n: u64,
        people: Vec<Line>,
    },
    Gone {
        sign: u64,
    },
}

enum Asked {
    Carried { sign: u64, n: u64 },
    End { sign: u64, id: String },
}

/// The app's end of the link, for as long as its icon is showing. Dropping
/// it closes the channel, and the sign shows its own icon again.
pub struct Carrier {
    heard: mpsc::Receiver<Heard>,
    asks: channel::UnboundedSender<Asked>,
    /// The sign being carried, and the list its icon was last given.
    current: Option<(u64, u64)>,
}

impl Carrier {
    /// Starts answering. `wake` is called whenever there is something for
    /// [`Carrier::poll`].
    pub fn start(wake: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        let place = place()?;
        let (tell, heard) = mpsc::channel();
        let (asks, from) = channel::unbounded_channel();
        on_thread("sign-carrier", async move {
            match os::Listener::bind(&place).await {
                Ok(listener) => serve(listener, &tell, from, &wake).await,
                Err(e) => tracing::debug!("the app is not carrying the sign: {e}"),
            }
        })
        .then_some(Self {
            heard,
            asks,
            current: None,
        })
    }

    /// The newest list, if it changed: empty once no sign is there. Call
    /// [`Carrier::carried`] once the icon shows it.
    pub fn poll(&mut self) -> Option<Vec<Line>> {
        let mut newest = None;
        while let Ok(heard) = self.heard.try_recv() {
            match heard {
                Heard::Shown { sign, n, people } => {
                    self.current = Some((sign, n));
                    newest = Some(people);
                }
                Heard::Gone { sign } => {
                    if self.current.is_some_and(|(s, _)| s == sign) {
                        self.current = None;
                        newest = Some(Vec::new());
                    }
                }
            }
        }
        newest
    }

    /// The icon now shows the list [`Carrier::poll`] returned.
    pub fn carried(&self) {
        if let Some((sign, n)) = self.current {
            let _ = self.asks.send(Asked::Carried { sign, n });
        }
    }

    /// The person chose Disconnect for `id`.
    pub fn end(&self, id: String) {
        if let Some((sign, _)) = self.current {
            let _ = self.asks.send(Asked::End { sign, id });
        }
    }
}

struct Connection {
    sign: u64,
    to: tokio::io::WriteHalf<Box<dyn Io>>,
    lines: channel::UnboundedReceiver<Shown>,
    _reader: Abort,
    /// It last showed someone.
    has_people: bool,
}

async fn next_line(connection: &mut Option<Connection>) -> Option<Shown> {
    match connection {
        Some(connection) => connection.lines.recv().await,
        None => std::future::pending().await,
    }
}

async fn serve(
    mut listener: os::Listener,
    tell: &mpsc::Sender<Heard>,
    mut asks: channel::UnboundedReceiver<Asked>,
    wake: &(impl Fn() + Send + Sync),
) {
    let mut connection: Option<Connection> = None;
    let mut signs = 0u64;
    let gone = |sign| {
        let _ = tell.send(Heard::Gone { sign });
        wake();
    };
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok(stream) = accepted else {
                    tokio::time::sleep(LOOK_AGAIN).await;
                    continue;
                };
                // One sign at a time: a second keeps its own icon, unless
                // the one here has nobody left on it.
                if connection.as_ref().is_some_and(|c| c.has_people) {
                    continue;
                }
                if let Some(old) = connection.take() {
                    gone(old.sign);
                }
                signs += 1;
                let (from, to) = tokio::io::split(stream);
                let (lines, reader) = read_lines::<_, Shown>(from);
                connection = Some(Connection {
                    sign: signs,
                    to,
                    lines,
                    _reader: Abort(reader),
                    has_people: false,
                });
            }
            line = next_line(&mut connection) => {
                let Some(here) = connection.as_mut() else { continue };
                match line {
                    Some(Shown { n, people }) => {
                        here.has_people = !people.is_empty();
                        let _ = tell.send(Heard::Shown { sign: here.sign, n, people });
                        wake();
                    }
                    None => {
                        gone(here.sign);
                        connection = None;
                    }
                }
            }
            asked = asks.recv() => {
                let Some(asked) = asked else { return };
                let (sign, reply) = match asked {
                    Asked::Carried { sign, n } => (sign, Reply::Carried(n)),
                    Asked::End { sign, id } => (sign, Reply::End(id)),
                };
                if let Some(here) = connection.as_mut().filter(|c| c.sign == sign)
                    && write_line(&mut here.to, &reply).await.is_err()
                {
                    gone(sign);
                    connection = None;
                }
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn only_this_account_carries_the_sign() {
        let own = Account::Uid(1001);
        assert!(admitted(&own, Some(&Account::Uid(1001))));
        assert!(!admitted(&own, Some(&Account::Uid(0))));
        assert!(!admitted(&own, Some(&Account::Uid(1002))));
        assert!(!admitted(&own, None));
    }
}
