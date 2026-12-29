//! The system service's side of the owner's helper: everything that is
//! the owner's is asked of a process running as the owner
//! ([`super::helper`]), over a socket in a folder only the owner can
//! listen in, after the kernel has said the owner is at the other end.
//!
//! The service runs nothing as anyone: no shell, no command, no file read
//! or written. What comes back from the helper is the owner's word (any
//! program running as the owner could be the one answering), so it is
//! used only for what is the owner's anyway, and every size in it is
//! checked before it is believed.
//!
//! Nothing here logs what it forwards.

use super::{
    fdpass,
    helper::{FromHelper, Hello, SshPlan, ToHelper},
    jobs::Desk,
    policy,
};
#[cfg(target_os = "macos")]
use crate::platform::InputInjector;
use crate::windows::wire::{area_of, piece_of};
#[cfg(target_os = "macos")]
use crate::windows::wire::{area_wire, piece_wire};
use crate::{
    focus::Focused,
    platform::{FocusWatcher, Screen, SoundCapture, SystemClipboard},
    windows::wire::{self, Reply, Request},
};
use crate::{
    platform::{DesktopArea, Grab, Piece, Rect, ScreenCapture},
    windows::wire::CaptureInfo,
};
use anyhow::Context;
use pace_network::{Identity, fleet::FleetDir};
#[cfg(target_os = "macos")]
use pace_protocol::input::InputEvent;
use pace_protocol::monitor::{Monitors, Shown};
use pace_protocol::share::Clip;
use pace_ssh::gate::Recorder;
use std::{
    collections::HashMap,
    io::BufReader,
    net::{IpAddr, SocketAddr},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// Whether this process is the service.
pub fn in_service() -> bool {
    super::in_service()
}

/// What the service knows of the owner's helper.
#[derive(Default)]
struct Shared {
    /// Whether the helper's control connection is up.
    connected: AtomicBool,
    /// The owner, as their helper named them, and their home folder.
    user: Mutex<Option<(String, PathBuf)>>,
    /// SSH as the host wants it now, and where its logins are recorded.
    ssh: Mutex<Option<SshWanted>>,
    /// Counts changes to `ssh`, so the control thread sees one.
    ssh_changed: std::sync::atomic::AtomicU64,
    /// SSH was turned off, and why: the helper is to end every open
    /// session and every kept shell, not only stop listening.
    ssh_off: Mutex<Option<String>>,
    /// Who the connected sign shows, for the helper to draw.
    sign: Mutex<Vec<crate::sign::Person>>,
    /// Counts changes to `sign`.
    sign_changed: std::sync::atomic::AtomicU64,
    /// SSH logins the person chose to end, for the helper to end.
    end_logins: Mutex<Vec<u64>>,
}

#[derive(Clone)]
struct SshWanted {
    addr: SocketAddr,
    /// Also on the local network, and on a port opened to the internet.
    lan: bool,
    open: bool,
    gate: Option<Arc<dyn Recorder>>,
    tailnet: Option<(
        pace_network::tailscale::LocalApi,
        pace_network::tailscale::TailnetNode,
    )>,
}

fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(Shared::default)
}

/// Whether the owner's helper answers.
pub fn helper_connected() -> bool {
    shared().connected.load(Ordering::SeqCst)
}

/// The connected sign shows these people now, through the owner's helper.
pub fn show_sign(people: Vec<crate::sign::Person>) {
    *shared().sign.lock().unwrap_or_else(|e| e.into_inner()) = people;
    shared().sign_changed.fetch_add(1, Ordering::SeqCst);
}

/// The person chose Disconnect for an SSH login the helper serves.
pub fn end_login(id: u64) {
    shared()
        .end_logins
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(id);
}

/// Whether work that runs as the owner can run now; the sentence the
/// caller is told if not.
pub fn user_work(what: &str) -> anyhow::Result<()> {
    policy::owner_work(helper_connected(), what).map_err(|why| anyhow::anyhow!(why))
}

/// Which helper a job is asked of: where it listens, and who must be
/// found listening there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub socket: PathBuf,
    pub peer: u32,
}

impl Target {
    /// The owner's helper.
    pub fn owner() -> std::io::Result<Self> {
        let service = super::service()
            .ok_or_else(|| std::io::Error::other("this process is not the system service"))?;
        Ok(Self {
            socket: service.places.helper(),
            peer: service.marker.owner_uid,
        })
    }
}

/// Every connection to a helper that is open, by a number of its own, so
/// that a service told to stop can end every wait on one at once.
static OPEN: Mutex<Option<HashMap<u64, UnixStream>>> = Mutex::new(None);
static STOPPING: AtomicBool = AtomicBool::new(false);

/// The service is stopping: every thread waiting on the owner's helper
/// (a sound job that has not answered, a clipboard with nothing new)
/// stops waiting now, and no new wait begins. Without this a stop took
/// as long as the longest of those waits, and the service manager killed
/// the service for it.
pub fn stopping() {
    STOPPING.store(true, Ordering::SeqCst);
    let open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    for conn in open.iter().flat_map(HashMap::values) {
        let _ = conn.shutdown(std::net::Shutdown::Both);
    }
}

/// A connection to a helper, for one job.
struct Conn {
    to: UnixStream,
    from: BufReader<UnixStream>,
    payload: Vec<u8>,
    _listed: Listed,
}

/// A connection's place on the list of open ones, given up with it.
struct Listed(u64);

impl Drop for Listed {
    fn drop(&mut self) {
        if let Some(open) = OPEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            open.remove(&self.0);
        }
    }
}

impl Conn {
    /// Connects to the owner's helper.
    fn open(job: &Hello) -> std::io::Result<Self> {
        Self::open_at(&Target::owner()?, job)
    }

    /// Connects, checks that the account the target names is at the other
    /// end, and says which job this connection is for.
    fn open_at(target: &Target, job: &Hello) -> std::io::Result<Self> {
        if STOPPING.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("the service is stopping"));
        }
        let to = fdpass::connect_to(&target.socket, target.peer)?;
        // A helper answers every request within about a second. One that
        // stops answering (any program running as its account can stop
        // it) must not hold a session's threads for good.
        if !matches!(job, Hello::Control) {
            to.set_read_timeout(Some(Duration::from_secs(15)))?;
            to.set_write_timeout(Some(Duration::from_secs(15)))?;
        }
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        OPEN.lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(HashMap::new)
            .insert(id, to.try_clone()?);
        // From here the connection is dropped as a whole, which takes it
        // off the list.
        let listed = Listed(id);
        let mut conn = Self {
            from: BufReader::with_capacity(1 << 16, to.try_clone()?),
            to,
            payload: Vec::new(),
            _listed: listed,
        };
        // A stop that came while this was being made missed it.
        if STOPPING.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("the service is stopping"));
        }
        wire::send(&mut conn.to, job, &[])?;
        Ok(conn)
    }

    fn send(&mut self, request: &Request, payload: &[u8]) -> std::io::Result<()> {
        wire::send(&mut self.to, request, payload)
    }

    fn recv(&mut self) -> std::io::Result<Reply> {
        wire::recv(&mut self.from, &mut self.payload)
    }

    fn call(&mut self, request: &Request, payload: &[u8]) -> std::io::Result<Reply> {
        self.send(request, payload)?;
        self.recv()
    }
}

/// The owner's helper's hold on the display of the owner's own desktop
/// (`crate::awake`): it lets go as this connection closes.
pub struct RemoteAwake {
    conn: Conn,
}

impl RemoteAwake {
    pub fn open() -> std::io::Result<Self> {
        Ok(Self {
            conn: Conn::open(&Hello::Desk(Desk::Awake))?,
        })
    }

    /// Wakes the display when `wake`, and holds it either way. `None` when
    /// the helper is gone.
    pub fn ask(&mut self, wake: bool) -> Option<crate::awake::Woken> {
        match self.conn.call(&Request::Awake { wake }, &[]) {
            Ok(Reply::Awake {
                was_asleep,
                idle_ms,
            }) => Some(crate::awake::told(was_asleep, idle_ms)),
            _ => None,
        }
    }
}

fn unexpected(what: &str, reply: &Reply) -> anyhow::Error {
    let name = format!("{reply:?}");
    let name = name.split([' ', '(', '{']).next().unwrap_or("");
    anyhow::anyhow!("the owner's helper answered a {what} request with {name}")
}

// ---------------------------------------------------------------------
// The control connection: settings, the roster, SSH.

/// Starts keeping the helper's control connection, for as long as the
/// service runs. `data_dir` is the service's own folder, where it keeps
/// the settings it last heard; `fleet` the roster it pinned.
pub fn start(identity: &Identity, fleet: FleetDir, data_dir: PathBuf) -> anyhow::Result<()> {
    let key = pace_ssh::key::DeviceKey::of(identity);
    let own = identity.clone();
    let runtime = tokio::runtime::Handle::current();
    std::thread::Builder::new()
        .name("owner-helper".into())
        .spawn(move || {
            let mut said = false;
            loop {
                match Conn::open(&Hello::Control) {
                    Ok(conn) => {
                        said = false;
                        control(conn, &key, &own, &fleet, &data_dir, &runtime);
                        shared().connected.store(false, Ordering::SeqCst);
                        tracing::warn!(
                            "the owner's helper went away: shells, files, the clipboard and \
                             sound wait until it is back"
                        );
                    }
                    Err(e) => {
                        if !std::mem::replace(&mut said, true) {
                            tracing::info!(
                                "the owner's helper is not there yet ({e}): the screen is \
                                 served; shells, files, the clipboard and sound wait for it"
                            );
                        }
                    }
                }
                // While there is no helper, SSH callers are told why.
                let notice = notice(&own, &runtime);
                let until = Instant::now() + Duration::from_secs(2);
                while Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(200));
                }
                if let Some(notice) = notice {
                    runtime.block_on(notice.stop());
                }
            }
        })
        .context("cannot start the thread that talks to the owner's helper")?;
    Ok(())
}

/// Answers the SSH port with the reason there is no shell, while SSH is
/// on and the helper is away.
fn notice(own: &Identity, runtime: &tokio::runtime::Handle) -> Option<pace_ssh::notice::Notice> {
    let wanted = shared().ssh.lock().unwrap().clone()?;
    let text = policy::owner_work(false, "shell or file access").err()?;
    runtime
        .block_on(pace_ssh::notice::serve(
            wanted.addr,
            own,
            &text,
            wanted.tailnet.clone(),
        ))
        .ok()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// How long a certificate for the helper's shell key stands, and how
/// often SSH is started again with a new one.
const CERTIFICATE_FOR: Duration = Duration::from_secs(14 * 24 * 3600);
const RENEW_EVERY: Duration = Duration::from_secs(7 * 24 * 3600);

fn control(
    conn: Conn,
    key: &pace_ssh::key::DeviceKey,
    own: &Identity,
    fleet: &FleetDir,
    data_dir: &Path,
    _runtime: &tokio::runtime::Handle,
) {
    let Conn { to, mut from, .. } = conn;
    let to = Arc::new(Mutex::new(to));
    let tell = |message: &ToHelper| -> bool {
        wire::send(
            &mut *to.lock().unwrap_or_else(|e| e.into_inner()),
            message,
            &[],
        )
        .is_ok()
    };
    // What the helper says is the owner's word, and any program running
    // as the owner could be saying it: every line of it is of bounded
    // size, and what is shown or logged of it is made plain text first.
    let plain = |text: &str| pace_protocol::text::shown_within(text, 256).into_owned();
    let shell_key = match super::helper::recv_control::<FromHelper>(&mut from) {
        Ok(FromHelper::Hello {
            user,
            home,
            shell_key,
        }) => {
            let user = plain(&user);
            tracing::info!("the owner's helper is here, as {user}");
            *shared().user.lock().unwrap() = Some((user, PathBuf::from(home)));
            shell_key
        }
        _ => return,
    };
    shared().connected.store(true, Ordering::SeqCst);
    // Everything the helper says, on a thread of its own: its settings,
    // how SSH is going, and the logins to record.
    let serving = Arc::new(Mutex::new(None::<String>));
    let ended = Arc::new(AtomicBool::new(false));
    let reader = {
        let (serving, ended) = (serving.clone(), ended.clone());
        let (data_dir, fleet) = (data_dir.to_path_buf(), fleet.clone());
        std::thread::Builder::new()
            .name("owner-helper-reader".into())
            .spawn(move || {
                loop {
                    match super::helper::recv_control::<FromHelper>(&mut from) {
                        Ok(FromHelper::Settings { text }) => take_settings(&data_dir, text),
                        Ok(FromHelper::Roster { signed }) => {
                            // Taken only when the root key this service
                            // pinned signed it and it is newer: the same
                            // check as for a roster from the network.
                            if let Ok(adopted) = fleet.adopt(&signed) {
                                tracing::info!(
                                    "took roster version {} from the owner's own fleet folder",
                                    adopted.roster.version
                                );
                            } else {
                                // Another fleet, if an administrator
                                // approved joining one.
                                let _ = crate::hostkey::take_first_roster(&fleet, &signed);
                            }
                        }
                        Ok(FromHelper::Serving { addr }) => {
                            // An address, or nothing.
                            match addr.parse::<SocketAddr>() {
                                Ok(addr) => {
                                    tracing::info!(
                                        "SSH on TCP {addr}, served by the owner's helper"
                                    );
                                    *serving.lock().unwrap() = Some(addr.to_string());
                                }
                                Err(_) => *serving.lock().unwrap() = None,
                            }
                        }
                        Ok(FromHelper::SshFailed { message }) => {
                            tracing::warn!(
                                "the owner's helper cannot serve SSH: {}",
                                pace_protocol::text::shown_within(&message, 256)
                            );
                            *serving.lock().unwrap() = None;
                        }
                        Ok(FromHelper::Ask(ask)) => {
                            let gate = shared()
                                .ssh
                                .lock()
                                .unwrap()
                                .as_ref()
                                .and_then(|w| w.gate.clone());
                            if let Some(gate) = gate {
                                ask.record(gate.as_ref());
                            }
                        }
                        Ok(FromHelper::Locked { locked }) => {
                            #[cfg(target_os = "macos")]
                            super::mac::note_locked(locked);
                            #[cfg(not(target_os = "macos"))]
                            let _ = locked;
                        }
                        Ok(FromHelper::Logins { open }) => crate::connected::set_logins(open),
                        Ok(FromHelper::EndPerson { id }) => {
                            // Matched against the list; a name it does
                            // not hold ends nothing.
                            if id.len() <= 256 {
                                crate::connected::end(&id);
                            }
                        }
                        Ok(FromHelper::Chips { chips }) => crate::connected::set_chips(chips),
                        Ok(FromHelper::Hello { .. }) => {}
                        Err(_) => break,
                    }
                }
                // Its logins are not known to be open now.
                crate::connected::set_logins(Vec::new());
                ended.store(true, Ordering::SeqCst);
            })
    };
    let Ok(reader) = reader else {
        return;
    };
    let (mut roster_sent, mut ssh_seen, mut ssh_sent) = (None::<String>, u64::MAX, None::<Instant>);
    let mut sign_seen = u64::MAX;
    while !ended.load(Ordering::SeqCst) {
        let sign_now = shared().sign_changed.load(Ordering::SeqCst);
        if sign_now != sign_seen {
            sign_seen = sign_now;
            let people = shared()
                .sign
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if !tell(&ToHelper::Sign { people }) {
                break;
            }
        }
        let ends = std::mem::take(
            &mut *shared()
                .end_logins
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        );
        if !ends.iter().all(|id| tell(&ToHelper::EndLogin { id: *id })) {
            break;
        }
        // The newest roster, so the owner's own programs (and the SSH
        // server, which reads the owner's copy) follow the fleet as the
        // service does. The helper checks it against the root key the
        // owner holds, as any device checks a roster it is handed.
        if let Ok(Some(current)) = fleet.load()
            && roster_sent.as_ref() != Some(&current.digest())
        {
            // Every roster held: one signed apart from the newest is part
            // of what the fleet says.
            if !current.documents().all(|signed| {
                tell(&ToHelper::Roster {
                    signed: signed.to_owned(),
                })
            }) {
                break;
            }
            roster_sent = Some(current.digest());
        }
        let changed = shared().ssh_changed.load(Ordering::SeqCst);
        let waiting = serving.lock().unwrap().is_none()
            && ssh_sent.is_none_or(|at| at.elapsed() > Duration::from_secs(10));
        let stale = ssh_sent.is_some_and(|at| at.elapsed() > RENEW_EVERY);
        let wanted = shared().ssh.lock().unwrap().clone();
        if changed != ssh_seen || (wanted.is_some() && (waiting || stale)) {
            ssh_seen = changed;
            ssh_sent = Some(Instant::now());
            let plan = wanted.and_then(|wanted| {
                let name = fleet.load().ok().flatten().and_then(|f| {
                    f.roster
                        .member_with(&own.fingerprint())
                        .map(|m| m.name.clone())
                })?;
                let alias = format!("{name}{}", pace_ssh::key::HOST_ALIAS_SUFFIX);
                let certificate = pace_ssh::key::sign_host_certificate(
                    key,
                    &shell_key,
                    &[&name, &alias],
                    now().saturating_sub(pace_ssh::key::CERTIFICATE_BACKDATE),
                    now() + CERTIFICATE_FOR.as_secs(),
                )
                .map_err(|e| tracing::warn!("cannot vouch for the helper's shell key: {e}"))
                .ok()?;
                Some(SshPlan {
                    port: wanted.addr.port(),
                    loopback: Some(wanted.addr.ip()).filter(IpAddr::is_loopback),
                    lan: wanted.lan,
                    open: wanted.open,
                    host: own.fingerprint().to_string(),
                    certificate,
                    tailnet: pace_network::tailnet::Following {
                        way: pace_network::tailnet::service_way(),
                        connected: wanted.tailnet.is_some(),
                    },
                })
            });
            if plan.is_none() {
                *serving.lock().unwrap() = None;
            }
            let off = match &plan {
                None => shared().ssh_off.lock().unwrap().take(),
                Some(_) => None,
            };
            if !tell(&ToHelper::Ssh { plan, off }) {
                break;
            }
        }
        // Short, for the sign: a Disconnect is someone waiting to see it
        // work.
        std::thread::sleep(Duration::from_millis(150));
    }
    // Closing the connection is what ends the reader.
    let _ = to
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .shutdown(std::net::Shutdown::Both);
    let _ = reader.join();
}

/// Keeps the owner's settings as the helper read them from the owner's
/// own file, in the service's folder, where the host reads its settings
/// from. They are the owner's to decide (which features are on, how the
/// stream is sent); none of them names who is admitted.
fn take_settings(data_dir: &Path, text: Option<String>) {
    let path = crate::settings::path(data_dir);
    let Some(text) = text else {
        let _ = std::fs::remove_file(&path);
        return;
    };
    // A settings file is a small object of settings: anything else is
    // not written.
    if text.len() > 64 * 1024
        || serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text).is_err()
    {
        tracing::warn!("the owner's settings are not a settings file: kept as they were");
        return;
    }
    if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
        return;
    }
    let temp = path.with_extension("json.new");
    let _ = std::fs::remove_file(&temp);
    if pace_network::write_private(&temp, text.as_bytes())
        .and_then(|()| std::fs::rename(&temp, &path))
        .is_err()
    {
        tracing::warn!("cannot keep the owner's settings in {}", path.display());
    }
}

/// SSH as the service has it: served by the owner's helper, with a key of
/// the helper's own and a certificate the device key signed for it.
pub struct SshServer {
    pub addr: SocketAddr,
}

impl SshServer {
    /// Tells the helper to stop listening. Open sessions and kept shells
    /// go on: SSH is moving, not turned off.
    pub async fn stop(self) {
        *shared().ssh.lock().unwrap() = None;
        shared().ssh_changed.fetch_add(1, Ordering::SeqCst);
        // The port is free once the helper has heard, a moment later.
        tokio::time::sleep(Duration::from_millis(700)).await;
    }

    /// SSH was turned off: the helper stops listening and ends every
    /// open session and every kept shell, telling each why.
    pub async fn turn_off(self, why: &str) {
        *shared().ssh_off.lock().unwrap() = Some(why.to_owned());
        self.stop().await;
    }
}

/// Starts SSH for the service. The same refusals as `pace_ssh::start`:
/// no fleet, or no tailnet to listen on.
pub async fn ssh_start(
    args: &pace_ssh::SshArgs,
    fleet: &FleetDir,
    wait_for_tailnet: bool,
    gate: Option<Arc<dyn Recorder>>,
) -> anyhow::Result<Option<SshServer>> {
    if !args.ssh {
        return Ok(None);
    }
    if fleet.load()?.is_none() {
        anyhow::bail!(
            "SSH is turned on, but this host is not in a fleet, so no roster says which devices \
             may log in. Join one with `pace join --share` first, or turn SSH off"
        );
    }
    let mut tailnet = None;
    let ip = if let Some(ip) = args.loopback.filter(IpAddr::is_loopback) {
        ip
    } else {
        let api = pace_network::tailscale::here();
        let status = match &api {
            Some(api) => api.status().await.ok(),
            None => None,
        };
        match status.filter(|s| s.running) {
            Some(status) => {
                let ip = status
                    .me
                    .addresses
                    .iter()
                    .find(|a| a.is_ipv4())
                    .or(status.me.addresses.first())
                    .copied()
                    .context("Tailscale reports no address for this machine")?;
                tailnet = api.map(|api| (api, status.me));
                ip
            }
            // The local network or the open port: the owner's helper
            // listens there (`pace_ssh::start_for` decides where).
            None if args.lan || args.open => IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
            None if wait_for_tailnet => {
                tracing::warn!(
                    "SSH listens only on this machine's tailnet address, and Tailscale is \
                     not connected: SSH starts when it is"
                );
                return Ok(None);
            }
            None => anyhow::bail!(
                "SSH listens only on this machine's tailnet address, and Tailscale is not \
                 running here. Start Tailscale, or sign in to the built-in one: `pace \
                 tailnet sign-in`"
            ),
        }
    };
    let addr = SocketAddr::new(ip, args.ssh_port.unwrap_or(pace_ssh::DEFAULT_PORT));
    *shared().ssh.lock().unwrap() = Some(SshWanted {
        addr,
        lan: args.lan,
        open: args.open,
        gate,
        tailnet,
    });
    shared().ssh_changed.fetch_add(1, Ordering::SeqCst);
    tracing::info!(
        "SSH on TCP {addr}: served by the owner's helper, as the owner; refused with the \
         reason while the helper is away"
    );
    Ok(Some(SshServer { addr }))
}

// ---------------------------------------------------------------------
// The owner's desktop for a person's viewer, read by their helper: on a
// Mac always, and on Linux where the service cannot read the console.

/// The owner's screen, read by the owner's helper through the desktop's
/// own way of sharing it.
pub struct RemoteCapture {
    conn: Conn,
    info: CaptureInfo,
    pixels: Vec<u8>,
    resized: bool,
    epoch: u32,
}

impl RemoteCapture {
    fn told(conn: &mut Conn, request: &Request) -> anyhow::Result<CaptureInfo> {
        Self::info_of(conn.call(request, &[])?)
    }

    /// The screen a helper named, checked.
    fn info_of(reply: Reply) -> anyhow::Result<CaptureInfo> {
        match reply {
            Reply::Capture { info, .. } => {
                anyhow::ensure!(
                    (2..=16384).contains(&info.width) && (2..=16384).contains(&info.height),
                    "the owner's helper named a screen of {}x{}",
                    info.width,
                    info.height
                );
                Ok(info)
            }
            Reply::Failed { message, .. } => Err(super::console_failure(message)),
            other => Err(unexpected("screen", &other)),
        }
    }

    /// Checks a grab the helper sent against the screen it named, and
    /// keeps its pixels.
    fn grab(&mut self, request: &Request) -> anyhow::Result<Option<Grab<'_>>> {
        match self.conn.call(request, &[])? {
            Reply::Grab { rect, stride } => {
                let (x, y, w, h) = rect;
                let fits = w > 0
                    && h > 0
                    && x.checked_add(w).is_some_and(|r| r <= self.info.width)
                    && y.checked_add(h).is_some_and(|b| b <= self.info.height)
                    && stride >= w as usize * 4
                    && stride <= 16384 * 4
                    && self.conn.payload.len() >= (h as usize - 1) * stride + w as usize * 4;
                anyhow::ensure!(
                    fits,
                    "the owner's helper sent a picture that does not fit its screen"
                );
                std::mem::swap(&mut self.pixels, &mut self.conn.payload);
                Ok(Some(Grab {
                    rect: Rect {
                        x,
                        y,
                        width: w,
                        height: h,
                    },
                    pixels: &self.pixels[..(h as usize - 1) * stride + w as usize * 4],
                    stride,
                }))
            }
            Reply::NoGrab => Ok(None),
            Reply::Failed { message, .. } => Err(super::console_failure(message)),
            other => Err(unexpected("screen", &other)),
        }
    }
}

/// The computer's own monitors as the helper at `target` names them for a
/// picture, without opening one.
#[cfg(target_os = "macos")]
pub fn list_monitors(target: &Target) -> anyhow::Result<Vec<pace_protocol::monitor::Monitor>> {
    let mut conn = Conn::open_at(target, &Hello::Desk(Desk::Capture))
        .map_err(|e| anyhow::anyhow!("the helper that reads the screen can't be reached ({e})"))?;
    match conn.call(&Request::Monitors, &[])? {
        Reply::Monitors(monitors) => {
            anyhow::ensure!(
                monitors.len() <= 16,
                "the helper named {} monitors",
                monitors.len()
            );
            Ok(monitors)
        }
        Reply::Failed { message, .. } => anyhow::bail!(message),
        other => Err(unexpected("monitors", &other)),
    }
}

impl RemoteCapture {
    /// Opens the screen through the helper at `target`.
    pub fn open(target: &Target) -> anyhow::Result<Self> {
        let mut conn = Conn::open_at(target, &Hello::Desk(Desk::Capture)).map_err(|e| {
            super::console_failure(format!(
                "the helper that reads the screen cannot be reached ({e}). `pace share` \
                 on that computer says how it is doing"
            ))
        })?;
        let info = Self::told(&mut conn, &Request::OpenCapture)?;
        let epoch = info.epoch;
        Ok(Self {
            conn,
            info,
            pixels: Vec::new(),
            resized: false,
            epoch,
        })
    }
}

impl ScreenCapture for RemoteCapture {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        user_work("screen to look at").map_err(|e| super::console_failure(e.to_string()))?;
        Self::open(&Target::owner()?)
    }

    fn describe(&self) -> String {
        format!(
            "{}, through the helper that has the screen",
            self.info.describe
        )
    }

    fn width(&self) -> u32 {
        self.info.width
    }

    fn height(&self) -> u32 {
        self.info.height
    }

    fn area(&self) -> DesktopArea {
        area_of(self.info.area)
    }

    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        let ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(1000) as u32;
        match self.conn.call(&Request::Wait { ms }, &[])? {
            Reply::Waited {
                changed,
                resized,
                epoch,
                pointer,
                ..
            } => {
                self.resized |= resized;
                self.epoch = epoch;
                #[cfg(target_os = "linux")]
                if let Some(pointer) = pointer {
                    super::console::helper_pointer(pointer, &self.conn.payload);
                }
                #[cfg(not(target_os = "linux"))]
                let _ = pointer;
                Ok(changed || resized)
            }
            Reply::Failed { message, .. } => Err(super::console_failure(message)),
            other => Err(unexpected("screen", &other)),
        }
    }

    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        self.grab(&Request::GrabAll)?
            .context("the owner's helper has no picture of the screen")
    }

    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        self.grab(&Request::GrabChanged)
    }

    fn fit_within(&mut self, limit: (u32, u32)) -> anyhow::Result<bool> {
        let request = Request::Fit {
            width: limit.0,
            height: limit.1,
        };
        let scaled = match self.conn.call(&request, &[])? {
            Reply::Changed(scaled) => scaled,
            Reply::Failed { message, .. } => return Err(super::console_failure(message)),
            other => return Err(unexpected("screen", &other)),
        };
        // The screen as it is sent from now: smaller where the helper's
        // capture scales it (a Mac's, on the GPU).
        self.info = Self::info_of(self.conn.recv()?)?;
        self.epoch = self.info.epoch;
        Ok(scaled)
    }

    fn resized(&self) -> bool {
        self.resized
    }

    fn resize(&mut self) -> anyhow::Result<()> {
        self.info = Self::told(&mut self.conn, &Request::Resize)?;
        self.resized = false;
        Ok(())
    }

    fn monitors(&self) -> Monitors {
        self.info.monitors.clone()
    }

    fn pieces(&self) -> Vec<Piece> {
        self.info.pieces.iter().map(piece_of).collect()
    }

    fn monitors_epoch(&self) -> u32 {
        self.epoch
    }

    fn show(&mut self, wanted: &Shown) -> anyhow::Result<bool> {
        match self.conn.call(
            &Request::Show {
                shown: wanted.clone(),
            },
            &[],
        )? {
            Reply::Changed(changes) => {
                self.resized |= changes;
                Ok(changes)
            }
            Reply::Failed { message, .. } => Err(super::console_failure(message)),
            other => Err(unexpected("screen", &other)),
        }
    }

    fn set_viewer(&mut self, viewer: crate::platform::ViewerScreen) -> anyhow::Result<bool> {
        let request = Request::Viewer {
            width: viewer.width,
            height: viewer.height,
            scale: viewer.scale,
        };
        match self.conn.call(&request, &[])? {
            Reply::Changed(changes) => {
                self.resized |= changes;
                Ok(changes)
            }
            Reply::Failed { message, .. } => Err(super::console_failure(message)),
            other => Err(unexpected("screen", &other)),
        }
    }

    fn draw_pointer(&mut self, on: bool) -> bool {
        match self.conn.call(&Request::DrawPointer { on }, &[]) {
            Ok(Reply::PointerDrawn(drawn)) => drawn,
            _ => false,
        }
    }

    fn someone_here(&mut self) -> bool {
        let (injected_ms, before_ms) = crate::display::join::for_helper();
        match self.conn.call(
            &Request::SomeoneHere {
                injected_ms,
                before_ms,
            },
            &[],
        ) {
            Ok(Reply::SomeoneHere(someone)) => someone,
            _ => true,
        }
    }

    fn set_join(&mut self, how: Option<pace_protocol::monitor::Join>, soft: bool, private: bool) {
        let (injected_ms, before_ms) = crate::display::join::for_helper();
        let request = Request::Join {
            how,
            soft,
            private,
            injected_ms,
            before_ms,
        };
        match Self::told(&mut self.conn, &request) {
            Ok(info) => {
                self.epoch = info.epoch;
                self.info = info;
            }
            Err(e) => tracing::warn!("the made screen stays as it was: {e:#}"),
        }
    }

    fn set_one_screen(&mut self, want: Option<crate::display::one::Want>) {
        let request = Request::OneScreen {
            on: want.is_some(),
            sized: want.as_ref().and_then(|w| w.sized),
            keep: want.and_then(|w| w.keep),
        };
        match Self::told(&mut self.conn, &request) {
            Ok(info) => {
                self.epoch = info.epoch;
                self.info = info;
            }
            Err(e) => tracing::warn!("One Screen stays as it was: {e:#}"),
        }
    }

    fn set_privacy(&mut self, on: bool) {
        // What came of it is in the monitors the helper sends back.
        match Self::told(&mut self.conn, &Request::Privacy { on }) {
            Ok(info) => {
                self.epoch = info.epoch;
                self.info = info;
            }
            Err(e) => tracing::warn!("the privacy screen stays as it was: {e:#}"),
        }
    }
}

/// A viewer's mouse and keyboard, injected by the owner's helper.
#[cfg(target_os = "macos")]
pub struct RemoteInput {
    conn: Conn,
    pending: Vec<u8>,
}

#[cfg(target_os = "macos")]
impl RemoteInput {
    /// Opens input through the helper at `target`.
    pub fn open(target: &Target, area: DesktopArea) -> anyhow::Result<Self> {
        let mut conn = Conn::open_at(target, &Hello::Desk(Desk::Input)).map_err(|e| {
            super::console_failure(format!("the helper that types cannot be reached: {e}"))
        })?;
        match conn.call(
            &Request::OpenInput {
                area: area_wire(area),
                pieces: Vec::new(),
            },
            &[],
        )? {
            Reply::Done { .. } => Ok(Self {
                conn,
                pending: Vec::new(),
            }),
            Reply::Failed { message, .. } => Err(super::console_failure(message)),
            other => Err(unexpected("input", &other)),
        }
    }
}

#[cfg(target_os = "macos")]
impl InputInjector for RemoteInput {
    fn for_screen(_: &Screen, area: DesktopArea) -> anyhow::Result<Self> {
        Self::open(&Target::owner()?, area)
    }

    fn apply(&mut self, event: &InputEvent) -> anyhow::Result<()> {
        event.encode(&mut self.pending);
        Ok(())
    }

    fn flush(&mut self) -> anyhow::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let events = std::mem::take(&mut self.pending);
        match self.conn.call(&Request::Inject { guest: false }, &events)? {
            Reply::Done { .. } => Ok(()),
            Reply::Failed { message, .. } => Err(super::console_failure(message)),
            other => Err(unexpected("input", &other)),
        }
    }

    fn set_area(&mut self, area: DesktopArea, pieces: Vec<Piece>) {
        let _ = self.conn.call(
            &Request::OpenInput {
                area: area_wire(area),
                pieces: pieces.iter().map(piece_wire).collect(),
            },
            &[],
        );
    }

    fn release_all(&mut self) {
        self.pending.clear();
        let _ = self.conn.call(&Request::Release, &[]);
    }
}

/// The pointer's shape, watched by a helper. Ends when the helper does
/// (its session ended), or when `stop` is set.
#[cfg(target_os = "macos")]
pub fn watch_pointer(
    target: &Target,
    stop: &AtomicBool,
    keep: impl Fn() -> bool,
    send: &mut impl FnMut(pace_protocol::control::Control) -> bool,
) -> anyhow::Result<bool> {
    let mut conn = Conn::open_at(target, &Hello::Desk(Desk::Pointer))?;
    conn.send(&Request::Watch, &[])?;
    let Conn { to, mut from, .. } = conn;
    let (tx, rx) = std::sync::mpsc::channel();
    // A reader of its own, so this thread can look at `stop` while the
    // helper has nothing to say.
    let reader = std::thread::Builder::new()
        .name("pointer-helper".into())
        .spawn(move || {
            let mut payload = Vec::new();
            loop {
                match wire::recv(&mut from, &mut payload) {
                    Ok(Reply::Cursor(cursor)) => {
                        if tx.send(*cursor).is_err() {
                            break;
                        }
                    }
                    Ok(Reply::PointerAt(at)) => crate::platform::told::say(Some(at)),
                    _ => break,
                }
            }
            crate::platform::told::say(None);
        })?;
    let mut going = true;
    while going && !stop.load(Ordering::Relaxed) && keep() {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(cursor) => going = send(cursor),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    // Closing the connection is what ends the reader.
    let _ = to.shutdown(std::net::Shutdown::Both);
    let _ = reader.join();
    Ok(going)
}

// ---------------------------------------------------------------------
// How the owner's desktop arranges its monitors.

/// The helper's answer, or `None` while it is away or cannot say. The
/// connection is kept between askings while the answers are answers: a
/// job that cannot say is let go, and the next asking starts another.
#[cfg(target_os = "linux")]
pub fn desktop_layout() -> Option<Vec<super::arrange::Place>> {
    static CONN: Mutex<Option<Conn>> = Mutex::new(None);
    let mut slot = CONN.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        *slot = Conn::open(&Hello::Desk(Desk::Layout)).ok();
    }
    let reply = slot.as_mut()?.call(&Request::Layout, &[]);
    match reply {
        Ok(Reply::Layout(Some(places))) => Some(
            places
                .into_iter()
                .map(
                    |(name, x, y, width, height, turn, primary)| super::arrange::Place {
                        name,
                        x,
                        y,
                        width,
                        height,
                        turn,
                        primary,
                    },
                )
                .collect(),
        ),
        _ => {
            *slot = None;
            None
        }
    }
}

// ---------------------------------------------------------------------
// Where the owner's keyboard focus is.

/// The owner's focus, read by their helper while they have a desktop.
pub struct RemoteFocus;

impl FocusWatcher for RemoteFocus {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        Ok(Self)
    }

    fn watch(self, stop: &AtomicBool, mut send: impl FnMut(Focused) -> bool) -> anyhow::Result<()> {
        let owner = super::service().map(|service| service.marker.owner_uid);
        let waiting = || {
            owner.is_some_and(|owner| {
                matches!(
                    super::showing(owner),
                    policy::Console::SignIn | policy::Console::Locked
                )
            })
        };
        let mut hint = crate::focus::SignInHint::default();
        // A helper whose job ends at once (macOS has not given its copy
        // Accessibility, which reading the focus needs) is asked again
        // less and less often, up to half a minute, rather than starting
        // a process that fails twice a second for the whole session.
        let mut again = Duration::from_millis(500);
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            if !hint.see(waiting(), &mut send) {
                return Ok(());
            }
            let opened = std::time::Instant::now();
            // The owner may not be signed in yet.
            let Ok(mut conn) = Conn::open(&Hello::Desk(Desk::Focus)) else {
                std::thread::sleep(Duration::from_millis(500));
                continue;
            };
            if conn.send(&Request::Watch, &[]).is_err() {
                continue;
            }
            let Conn { to, mut from, .. } = conn;
            let (tx, rx) = std::sync::mpsc::channel();
            let reader = std::thread::Builder::new()
                .name("focus-helper".into())
                .spawn(move || {
                    let mut payload = Vec::new();
                    while let Ok(Reply::Focus(focused)) = wire::recv(&mut from, &mut payload) {
                        if tx.send(focused).is_err() {
                            break;
                        }
                    }
                })?;
            let mut going = true;
            while going && !stop.load(std::sync::atomic::Ordering::Relaxed) {
                going = hint.see(waiting(), &mut send);
                match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(focused) if !hint.standing() => going = going && send(focused),
                    Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            // Closing the connection is what ends the reader.
            let _ = to.shutdown(std::net::Shutdown::Both);
            let _ = reader.join();
            if !going {
                return Ok(());
            }
            again = if opened.elapsed() < Duration::from_secs(3) {
                (again * 2).min(Duration::from_secs(30))
            } else {
                Duration::from_millis(500)
            };
            let until = std::time::Instant::now() + again;
            while std::time::Instant::now() < until
                && !stop.load(std::sync::atomic::Ordering::Relaxed)
            {
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------
// The clipboard and sound, which are the owner's session's.

const CLIP_JOB: &str = "clipboard";

/// The owner's clipboard, while the screen is the owner's desktop.
pub struct RemoteClipboard {
    /// What the clipboard claims, for the helper to ask for on a paste.
    claim: Option<std::sync::Arc<pace_clipboard::Promised>>,
    conn: Option<Conn>,
    /// The last time the helper was asked, if it has been.
    tried: Option<Instant>,
}

impl RemoteClipboard {
    /// The helper's clipboard job, when the clipboard is shared right
    /// now.
    fn conn(&mut self) -> Option<&mut Conn> {
        let owner = super::service()?.marker.owner_uid;
        if !policy::clipboard_shared(super::showing(owner)) {
            return None;
        }
        if self.conn.is_none()
            && self
                .tried
                .is_none_or(|t| t.elapsed() > Duration::from_secs(1))
        {
            self.tried = Some(Instant::now());
            self.conn = Conn::open(&Hello::Desk(Desk::Clipboard)).ok();
        }
        self.conn.as_mut()
    }
}

impl SystemClipboard for RemoteClipboard {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        Ok(Self {
            claim: None,
            conn: None,
            tried: None,
        })
    }
}

impl pace_clipboard::Board for RemoteClipboard {
    fn wait_for_change(&mut self, timeout: Duration) -> anyhow::Result<bool> {
        let ms = timeout.as_millis().min(1000) as u32;
        let claim = self.claim.clone();
        let Some(conn) = self.conn() else {
            std::thread::sleep(timeout);
            return Ok(false);
        };
        match crate::clipboard::call_serving(
            claim.as_ref(),
            |request, payload| conn.call(request, payload),
            &Request::ClipWait { ms },
            &[],
        ) {
            Ok(Reply::Changed(changed)) => Ok(changed),
            Ok(Reply::Failed { .. }) => {
                std::thread::sleep(timeout);
                Ok(false)
            }
            Ok(_) => Ok(false),
            Err(_) => {
                self.conn = None;
                Ok(false)
            }
        }
    }

    fn read(&mut self) -> anyhow::Result<Clip> {
        let claim = self.claim.clone();
        let Some(conn) = self.conn() else {
            return Ok(Clip::default());
        };
        match crate::clipboard::call_serving(
            claim.as_ref(),
            |request, payload| conn.call(request, payload),
            &Request::ClipRead,
            &[],
        ) {
            Ok(Reply::Clip {
                text,
                png,
                withheld,
            }) => Ok(Clip {
                text,
                png: png.then(|| std::mem::take(&mut conn.payload)),
                withheld,
            }),
            Ok(Reply::Failed { message, .. }) => anyhow::bail!(message),
            Ok(other) => Err(unexpected("clipboard", &other)),
            Err(e) => {
                self.conn = None;
                Err(e.into())
            }
        }
    }

    fn set(&mut self, clip: Clip) -> anyhow::Result<()> {
        let showing = super::service().map(|s| super::showing(s.marker.owner_uid));
        let Some(conn) = self.conn() else {
            anyhow::bail!(
                "the clipboard is shared only while this computer shows its owner's desktop \
                 and their helper runs, and it is showing {}",
                showing.map_or("nothing it can name", |c| c.words())
            );
        };
        let png = clip.png.unwrap_or_default();
        match conn.call(
            &Request::ClipSet {
                text: clip.text,
                png: !png.is_empty(),
            },
            &png,
        ) {
            Ok(Reply::Done { .. }) => Ok(()),
            Ok(Reply::Failed { message, .. }) => anyhow::bail!(message),
            Ok(other) => Err(unexpected("clipboard", &other)),
            Err(e) => {
                self.conn = None;
                Err(e.into())
            }
        }
    }
    fn claim(&mut self, promised: std::sync::Arc<pace_clipboard::Promised>) -> anyhow::Result<()> {
        use pace_protocol::share::ClipKind;
        let request = Request::ClipClaim {
            text: promised.has(ClipKind::Text),
            png: promised.has(ClipKind::Png),
        };
        let held = self.claim.clone();
        let Some(conn) = self.conn() else {
            anyhow::bail!(
                "the clipboard is shared only while this computer shows its owner's desktop"
            );
        };
        match crate::clipboard::call_serving(
            held.as_ref(),
            |request, payload| conn.call(request, payload),
            &request,
            &[],
        ) {
            Ok(Reply::Done { .. }) => {
                self.claim = Some(promised);
                Ok(())
            }
            Ok(Reply::Failed { message, .. }) => anyhow::bail!(message),
            Ok(other) => Err(unexpected(CLIP_JOB, &other)),
            Err(e) => {
                self.conn = None;
                Err(e.into())
            }
        }
    }

    fn holds(&self, promised: &std::sync::Arc<pace_clipboard::Promised>) -> bool {
        self.claim
            .as_ref()
            .is_some_and(|c| std::sync::Arc::ptr_eq(c, promised))
    }

    fn release(
        &mut self,
        promised: &std::sync::Arc<pace_clipboard::Promised>,
    ) -> anyhow::Result<()> {
        if !self.holds(promised) {
            return Ok(());
        }
        let held = self.claim.take();
        if let Some(conn) = self.conn() {
            let _ = crate::clipboard::call_serving(
                held.as_ref(),
                |request, payload| conn.call(request, payload),
                &Request::ClipRelease,
                &[],
            );
        }
        Ok(())
    }
}

/// What is being dragged on the owner's desktop, through their helper
/// (`crate::drag`).
pub struct DragHelper {
    conn: Option<Conn>,
    tried: Instant,
}

impl DragHelper {
    pub fn new() -> Self {
        Self {
            // Open from the start: a drag is known by what changed during
            // the press, so the helper must be watching before it.
            conn: Conn::open(&Hello::Desk(Desk::Drag)).ok(),
            tried: Instant::now(),
        }
    }

    pub fn look(&mut self, held: Duration) -> crate::drag::Look {
        use crate::drag::{Look, path_from};
        use pace_protocol::share::DragGap;
        let shown = super::service()
            .is_some_and(|s| policy::clipboard_shared(super::showing(s.marker.owner_uid)));
        if !shown {
            return Look::Gap(DragGap::NoDesktop);
        }
        if self.conn.is_none() && self.tried.elapsed() > Duration::from_secs(1) {
            self.tried = Instant::now();
            self.conn = Conn::open(&Hello::Desk(Desk::Drag)).ok();
        }
        let Some(conn) = self.conn.as_mut() else {
            return Look::Gap(DragGap::NoDesktop);
        };
        let held_ms = held.as_millis() as u64;
        match conn.call(&Request::DragLook { held_ms }, &[]) {
            Ok(Reply::Dragged { gap: Some(gap), .. }) => Look::Gap(gap),
            Ok(Reply::Dragged { paths, .. }) if !paths.is_empty() => {
                Look::Files(paths.iter().map(|p| path_from(p)).collect())
            }
            Ok(_) => Look::Nothing,
            Err(_) => {
                self.conn = None;
                Look::Gap(DragGap::NoDesktop)
            }
        }
    }
}

/// Reads what a viewer dragged out, as the owner.
pub struct DragFiles(Conn);

impl DragFiles {
    pub fn open() -> anyhow::Result<Self> {
        Ok(Self(files_conn("reading what was dragged")?))
    }

    pub fn entries(&mut self, path: &std::path::Path) -> anyhow::Result<Vec<crate::drag::Entry>> {
        let path = crate::drag::path_bytes(path);
        match self.0.call(&Request::DragList { path }, &[])? {
            Reply::DragListed(entries) => Ok(entries),
            Reply::Failed { message, .. } => anyhow::bail!(message),
            other => Err(unexpected("files", &other)),
        }
    }

    pub fn read(
        &mut self,
        path: &std::path::Path,
        offset: u64,
        len: usize,
    ) -> anyhow::Result<Vec<u8>> {
        let path = crate::drag::path_bytes(path);
        let len = len as u32;
        match self.0.call(&Request::DragRead { path, offset, len }, &[])? {
            Reply::DragBytes => Ok(std::mem::take(&mut self.0.payload)),
            Reply::Failed { message, .. } => anyhow::bail!(message),
            other => Err(unexpected("files", &other)),
        }
    }
}

/// What the owner's speakers play, recorded in their session by their
/// helper. Silent while the helper is away or nobody is signed in.
pub struct RemoteSound {
    source: Option<String>,
    frame_samples: usize,
    conn: Option<Conn>,
    /// The last time the helper was asked, if it has been.
    tried: Option<Instant>,
}

impl SoundCapture for RemoteSound {
    fn open(source: Option<&str>, frame_samples: usize) -> anyhow::Result<Self> {
        Ok(Self {
            source: source.map(str::to_owned),
            frame_samples,
            conn: None,
            tried: None,
        })
    }

    fn describe(&self) -> String {
        "the owner's sound, through their helper".to_owned()
    }

    fn read(&mut self, out: &mut [f32]) -> anyhow::Result<Option<Duration>> {
        if self.conn.is_none() {
            if self
                .tried
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
            {
                std::thread::sleep(Duration::from_millis(100));
                return Ok(None);
            }
            self.tried = Some(Instant::now());
            let Ok(mut conn) = Conn::open(&Hello::Desk(Desk::Sound)) else {
                return Ok(None);
            };
            let opened = conn.call(
                &Request::OpenSound {
                    source: self.source.clone(),
                    frame_samples: self.frame_samples,
                },
                &[],
            );
            match opened {
                Ok(Reply::Sound { describe }) => {
                    tracing::info!("capturing {describe}, in the owner's session");
                    self.conn = Some(conn);
                }
                Ok(Reply::Failed { message, .. }) => {
                    tracing::debug!("sound is not available yet: {message}");
                    return Ok(None);
                }
                _ => return Ok(None),
            }
        }
        let conn = self.conn.as_mut().expect("opened above");
        match conn.call(&Request::ReadSound, &[]) {
            Ok(Reply::Frame { age_us: Some(age) }) if conn.payload.len() == out.len() * 4 => {
                for (sample, bytes) in out.iter_mut().zip(conn.payload.as_chunks::<4>().0) {
                    *sample = f32::from_le_bytes(*bytes);
                }
                Ok(Some(Duration::from_micros(age)))
            }
            Ok(Reply::Frame { .. }) => Ok(None),
            Ok(_) | Err(_) => {
                self.conn = None;
                Ok(None)
            }
        }
    }
}

/// A viewer's microphone, made in the owner's session by their helper
/// (`crate::microphone::helper_job`): the service has no PipeWire of its
/// own. The session's thread leaves each datagram here without waiting;
/// a thread of this one's own writes it to the helper, and a datagram
/// that finds that thread behind is let go, as a lost one would be.
#[cfg(target_os = "linux")]
pub struct RemoteMicrophone {
    to_helper: Option<std::sync::mpsc::SyncSender<bytes::Bytes>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(target_os = "linux")]
impl RemoteMicrophone {
    /// `Err` is the whole reason, in words for the person at the viewer.
    pub fn open() -> anyhow::Result<Self> {
        user_work("microphone")?;
        let mut conn = Conn::open(&Hello::Desk(Desk::Microphone)).context(
            "this computer's owner's helper cannot be reached, so there is no microphone",
        )?;
        match conn.call(&Request::OpenMicrophone, &[]).context(
            "this computer's owner's helper stopped answering, so there is no microphone",
        )? {
            Reply::Done { .. } => {}
            Reply::Failed { message, .. } => anyhow::bail!(message),
            other => return Err(unexpected("microphone", &other)),
        }
        // About a third of a second of the viewer's sound (10 ms each).
        let (to_helper, datagrams) = std::sync::mpsc::sync_channel::<bytes::Bytes>(32);
        let thread = std::thread::Builder::new()
            .name("microphone".into())
            .spawn(move || {
                for datagram in datagrams {
                    if let Err(e) = conn.send(&Request::MicrophoneSound, &datagram) {
                        tracing::warn!("the microphone stopped: its helper went ({e})");
                        break;
                    }
                }
            })
            .context("cannot start the microphone's thread")?;
        Ok(Self {
            to_helper: Some(to_helper),
            thread: Some(thread),
        })
    }

    pub fn feed(&self, packet: &pace_protocol::audio::AudioPacket) {
        if let Some(to_helper) = &self.to_helper {
            let mut buf = bytes::BytesMut::new();
            let _ = to_helper.try_send(packet.encode(&mut buf));
        }
    }

    /// Lets the thread end, which closes the connection and so takes the
    /// microphone away, and returns it for whoever waits.
    pub fn stop(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.to_helper = None;
        self.thread.take()
    }
}

// ---------------------------------------------------------------------
// The owner's files and commands.

fn files_conn(what: &str) -> anyhow::Result<Conn> {
    user_work(what)?;
    Conn::open(&Hello::Files).context("the owner's helper cannot be reached")
}

/// A file being saved in the owner's Downloads, by their helper. Dropping
/// it unfinished removes what was written.
pub struct RemoteFile {
    conn: Conn,
    done: bool,
}

/// Where a dropped file would go and how much room is there: the owner's
/// Downloads. An error, in words for the viewer, when the helper is away.
pub fn file_room() -> anyhow::Result<(FileRoom, Option<u64>)> {
    let mut conn = files_conn("Downloads folder to put a file in")?;
    match conn.call(&Request::FileRoom, &[])? {
        Reply::Room { free, .. } => Ok((FileRoom(conn), free)),
        Reply::Failed { message, .. } => anyhow::bail!(message),
        other => Err(unexpected("file", &other)),
    }
}

/// A files job, between asking for room and creating the file.
pub struct FileRoom(Conn);

impl FileRoom {
    /// Makes `folder` inside Downloads, with what leads to it.
    pub fn make_folder(mut self, folder: &[String]) -> anyhow::Result<PathBuf> {
        match self.0.call(
            &Request::FolderMake {
                folder: folder.to_vec(),
            },
            &[],
        )? {
            Reply::Created { path } => Ok(PathBuf::from(path)),
            Reply::Failed { message, .. } => anyhow::bail!(message),
            other => Err(unexpected("file", &other)),
        }
    }

    /// Creates `name` (or a numbered name that is free) in `folder` inside
    /// Downloads, and returns the file and where it is.
    pub fn create(
        mut self,
        name: &str,
        folder: &[String],
    ) -> anyhow::Result<(RemoteFile, PathBuf)> {
        match self.0.call(
            &Request::FileCreate {
                name: name.to_owned(),
                folder: folder.to_vec(),
            },
            &[],
        )? {
            Reply::Created { path } => Ok((
                RemoteFile {
                    conn: self.0,
                    done: false,
                },
                PathBuf::from(path),
            )),
            Reply::Failed { message, .. } => anyhow::bail!(message),
            other => Err(unexpected("file", &other)),
        }
    }
}

impl RemoteFile {
    pub fn write(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        match self.conn.call(&Request::FileWrite, bytes)? {
            Reply::Done { .. } => Ok(()),
            Reply::Failed { message, .. } => anyhow::bail!(message),
            other => Err(unexpected("file", &other)),
        }
    }

    pub fn finish(mut self) -> anyhow::Result<()> {
        match self.conn.call(&Request::FileDone, &[])? {
            Reply::Done { .. } => {
                self.done = true;
                Ok(())
            }
            Reply::Failed { message, .. } => anyhow::bail!(message),
            other => Err(unexpected("file", &other)),
        }
    }
}

impl Drop for RemoteFile {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.conn.call(&Request::FileAbort, &[]);
        }
    }
}
