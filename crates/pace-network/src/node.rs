//! The Tailscale node built into Pace Remote, from the Rust side.
//!
//! The node is `pace-tailnet`, a small Go program around Tailscale's own
//! embeddable node (`go/tailnet`): a tailnet device that carries only Pace
//! Remote's traffic, for a machine with no Tailscale app. On a desktop one
//! runs per data folder, started by whichever program needs it first and
//! shared by all of them; on a phone the same code runs inside the app.
//!
//! A program holds the node by keeping a connection to its control port
//! open, and through it asks for what it needs:
//!
//! - **[`Node::udp`]**: a UDP port on the node's tailnet address, relayed
//!   to a loopback socket of the program's own. Each datagram comes with
//!   the tailnet address of the other end, so QUIC, and the host's `WhoIs`
//!   check after it, see the real caller.
//! - **[`Node::tcp`]**: a TCP port on the tailnet address, each connection
//!   handed to the program's own listener with one line naming the caller.
//! - **[`Node::dial`]**: a TCP connection out onto the tailnet.
//! - **[`Node::api`]**: the same local API the Tailscale app serves, for
//!   status and `WhoIs`.
//!
//! The node decides nothing about who may connect: the device keys at both
//! ends of every connection do, as on every other way in (`crate::reach`).

use crate::tailscale::LocalApi;
use serde::Deserialize;
use std::{
    collections::HashMap,
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex, OnceLock},
    task::{Context, Poll, ready},
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

/// The file a running node leaves in its folder: how to reach it.
const FILE: &str = "node.json";

/// The node's program, beside the program that needs it.
pub const PROGRAM: &str = if cfg!(windows) {
    "pace-tailnet.exe"
} else {
    "pace-tailnet"
};

/// Longest a request to the node may take. Starting it reads its state
/// from disk; nothing here waits for the network.
const ANSWER: Duration = Duration::from_secs(20);

/// Longest a node that was started is given to open its control port. A
/// phone's app starts it in its own process, where it takes a moment;
/// a desktop starts a program.
const STARTS: Duration = Duration::from_secs(10);

/// A relayed datagram's header: the relay's token, the other end's
/// address as IPv6 (IPv4 mapped), and its port.
const HEADER: usize = 8 + 16 + 2;

#[derive(Deserialize)]
struct Where {
    control: SocketAddr,
    token: String,
}

/// What the node answers.
#[derive(Debug, Clone, Default, Deserialize)]
struct Reply {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    error: String,
    #[serde(default)]
    up: bool,
    #[serde(default)]
    signed_in: bool,
    #[serde(default)]
    api: String,
    #[serde(default)]
    api_cred: String,
    #[serde(default)]
    socks_cred: String,
    /// Where the proxy is, when it is not at `api` (a door's).
    #[serde(default)]
    socks: String,
    #[serde(default)]
    id: u64,
    #[serde(default)]
    relay: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    addr: String,
}

/// The node's standing, without starting it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    /// It is running (which is not yet "connected": its status says that).
    pub up: bool,
    /// It has an identity on a tailnet from an earlier sign-in.
    pub signed_in: bool,
}

/// The way the account a system service was installed for reaches the node
/// that service holds (`go/tailnet/node/door.go`). What comes through it
/// can use the tailnet as this device, and cannot read the node's identity
/// or sign it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Door {
    /// A Unix socket whose other end the kernel names (Linux, macOS).
    Socket { path: PathBuf, uid: u32 },
    /// A file in a folder only that account, the system and administrators
    /// can read (Windows).
    File(PathBuf),
}

static SERVING: OnceLock<Door> = OnceLock::new();

/// Makes this process the system service that holds the computer's node,
/// and says what door it opens for the owner's programs. Called once,
/// before anything asks for the node.
pub fn serve_door(door: Door) {
    let _ = SERVING.set(door);
}

/// Whether this process is the system service that holds the node.
pub fn is_service() -> bool {
    SERVING.get().is_some()
}

/// How this program comes to the node of the tailnet folder it named.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Reach {
    /// A node of that folder: started here when none runs.
    Own,
    /// The node a system service holds, as its owner.
    Through(Door),
    /// The node a system service holds, from its own folder, as an
    /// administrator. It is the service's to start.
    Admin,
}

/// This account's own tailnet folder, by default.
fn default_home() -> Option<PathBuf> {
    crate::standin::data_root()
        .ok()
        .map(|root| root.join(crate::machine::TAILNET))
}

/// The door this account may use, when it is the service's owner.
fn my_door() -> Option<Door> {
    #[cfg(unix)]
    {
        let marker = crate::machine::system_service()?;
        // SAFETY: geteuid has no arguments and cannot fail.
        let me = unsafe { libc::geteuid() };
        (me == marker.owner_uid).then(|| Door::Socket {
            path: crate::machine::system_service_door(),
            uid: marker.owner_uid,
        })
    }
    #[cfg(windows)]
    {
        let machine = crate::machine::dir()?;
        let owner = crate::machine::owner_sid()?;
        (crate::winacl::current_user_sid().ok()? == owner).then(|| {
            Door::File(
                machine
                    .join(crate::machine::SERVICE)
                    .join(crate::machine::TAILNET_DOOR),
            )
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

fn reach(dir: &Path) -> Reach {
    if is_service() {
        return Reach::Own;
    }
    let Some(home) = crate::machine::service_tailnet() else {
        return Reach::Own;
    };
    if dir == home {
        return Reach::Admin;
    }
    // A folder that was named (a stand-in machine) is that folder's own.
    if default_home().as_deref() != Some(dir) {
        return Reach::Own;
    }
    my_door().map_or(Reach::Own, Reach::Through)
}

/// How the node is started when none is running for a folder. A desktop
/// starts the program beside its own; a phone's app, which holds the
/// node's code itself, puts its own here.
pub type Starter = Arc<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

static STARTER: OnceLock<Starter> = OnceLock::new();

/// Replaces how the node is started: for an app that carries the node
/// inside itself. The first call wins.
pub fn set_starter(starter: Starter) {
    let _ = STARTER.set(starter);
}

/// Whether this program can start a node at all: its program is beside
/// this one, or the app brought its own.
pub fn available() -> bool {
    STARTER.get().is_some() || program().is_some()
}

/// The node's program: beside this one, as every Pace Remote program is.
fn program() -> Option<PathBuf> {
    let beside = std::env::current_exe().ok()?.parent()?.join(PROGRAM);
    beside.is_file().then_some(beside)
}

fn start(dir: &Path) -> io::Result<()> {
    if let Some(starter) = STARTER.get() {
        return starter(dir);
    }
    let program = program().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "the built-in Tailscale ({PROGRAM}) is not installed beside this program. \
                 Install Pace Remote again, or use the Tailscale app"
            ),
        )
    })?;
    let mut command = std::process::Command::new(program);
    command.arg("--dir").arg(dir);
    match SERVING.get() {
        Some(Door::Socket { path, uid }) => {
            command
                .arg("--door-socket")
                .arg(path)
                .arg("--door-uid")
                .arg(uid.to_string());
        }
        Some(Door::File(path)) => {
            command.arg("--door-file").arg(path);
        }
        None => {}
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // A process of its own, which the program that started it does not
    // take with it: the other programs of this folder share the node.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    let mut child = command.spawn()?;
    // Waited for, so that a node that ends (an update replaced it) leaves
    // nothing behind in a program that runs for months.
    let _ = std::thread::Builder::new()
        .name("tailnet-node".into())
        .spawn(move || child.wait());
    Ok(())
}

/// Starts the node for `dir` and gives up after [`STARTS`]: a phone's
/// starter is a call into the app that holds the node, which must not
/// hold up whoever asked for ever.
async fn start_within(dir: &Path) -> io::Result<()> {
    let owned = dir.to_owned();
    let started = tokio::task::spawn_blocking(move || start(&owned));
    match tokio::time::timeout(STARTS, started).await {
        Ok(Ok(done)) => done,
        Ok(Err(e)) => Err(io::Error::other(e)),
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "the built-in Tailscale didn't start within {} seconds. Quit Pace Remote and \
                 open it again",
                STARTS.as_secs()
            ),
        )),
    }
}

/// The control connection: one request and its answer at a time.
struct Link {
    read: BufReader<tokio::net::tcp::OwnedReadHalf>,
    write: tokio::net::tcp::OwnedWriteHalf,
    /// Set once a request went unanswered or the connection failed: an
    /// answer still on its way would be read as the next request's.
    broken: bool,
}

impl Link {
    async fn ask(&mut self, request: &serde_json::Value) -> io::Result<Reply> {
        // Until the answer is read whole, a request that is given up on
        // leaves the connection out of step.
        self.broken = true;
        let mut line = serde_json::to_vec(request).map_err(io::Error::other)?;
        line.push(b'\n');
        self.write.write_all(&line).await?;
        let mut answer = String::new();
        if self.read.read_line(&mut answer).await? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the built-in Tailscale stopped",
            ));
        }
        let reply: Reply = serde_json::from_str(&answer).map_err(io::Error::other)?;
        self.broken = false;
        if reply.ok {
            Ok(reply)
        } else {
            Err(io::Error::other(reply.error))
        }
    }

    async fn open(dir: &Path) -> io::Result<Self> {
        let text = tokio::fs::read(dir.join(FILE)).await?;
        let place: Where = serde_json::from_slice(&text).map_err(io::Error::other)?;
        Self::to(place).await
    }

    /// Comes in by a system service's door.
    async fn through(door: &Door) -> io::Result<Self> {
        let text = match door {
            Door::File(path) => tokio::fs::read(path).await?,
            #[cfg(unix)]
            Door::Socket { path, .. } => knock(path).await?,
            #[cfg(not(unix))]
            Door::Socket { .. } => return Err(io::ErrorKind::Unsupported.into()),
        };
        let place: Where = serde_json::from_slice(&text).map_err(|_| {
            // What the door says to an account it does not answer.
            let said = serde_json::from_slice::<Reply>(&text)
                .map(|r| r.error)
                .unwrap_or_default();
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                if said.is_empty() {
                    "the system service's Tailscale gave an answer this cannot read".to_owned()
                } else {
                    said
                },
            )
        })?;
        Self::to(place).await
    }

    async fn to(place: Where) -> io::Result<Self> {
        if !place.control.ip().is_loopback() {
            return Err(io::Error::other(
                "the node's control port isn't on loopback",
            ));
        }
        let stream = tokio::time::timeout(
            Duration::from_secs(2),
            tokio::net::TcpStream::connect(place.control),
        )
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
        let (read, write) = stream.into_split();
        let mut link = Self {
            read: BufReader::new(read),
            write,
            broken: false,
        };
        tokio::time::timeout(
            Duration::from_secs(3),
            link.ask(&serde_json::json!({"op": "hello", "token": place.token})),
        )
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
        Ok(link)
    }
}

/// Asks at a system service's socket where its node is. It is believed
/// only from the account that owns the socket's folder, which the system
/// made for the service: nobody else can be listening there.
#[cfg(unix)]
async fn knock(path: &Path) -> io::Result<Vec<u8>> {
    use std::os::unix::fs::MetadataExt;
    let ask = async {
        let mut stream = tokio::net::UnixStream::connect(path).await?;
        let keeper = std::fs::metadata(path.parent().unwrap_or(Path::new("/")))?;
        if stream.peer_cred()?.uid() != keeper.uid() || keeper.mode() & 0o022 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "what answers at the system service's Tailscale socket isn't the service",
            ));
        }
        // One line. The door keeps its end open until this one closes, so
        // that the check above can be made (macOS names the other end of a
        // socket only while it is open).
        let mut text = Vec::with_capacity(256);
        BufReader::new((&mut stream).take(4096))
            .read_until(b'\n', &mut text)
            .await?;
        Ok(text)
    };
    tokio::time::timeout(Duration::from_secs(3), ask)
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

/// The built-in node of one data folder, held for as long as this lives.
pub struct Node {
    dir: PathBuf,
    /// `None` once it broke: every request then fails at once, and
    /// [`crate::tailnet::node`] opens the node again.
    link: tokio::sync::Mutex<Option<Link>>,
    /// The node's local API and SOCKS proxy, once it is up.
    up: Mutex<Option<Up>>,
}

#[derive(Clone)]
struct Up {
    port: u16,
    /// The proxy's port: the local API's, except through a door.
    socks_port: u16,
    api_cred: String,
    socks_cred: String,
}

impl std::fmt::Debug for Node {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Node").field("dir", &self.dir).finish()
    }
}

/// Whether the node kept in `dir` has ever finished signing in, read from
/// its folder: asking this starts nothing. A node that only got as far as a
/// sign-in page has a state file and no identity. Unparseable or
/// half-initialized state fails closed (not signed in) until a valid profile
/// with a NodeID is present.
pub fn signed_in(dir: &Path) -> bool {
    match std::fs::read(state_file(dir)) {
        Ok(text) => names_an_identity(&text),
        Err(_) => false,
    }
}

fn state_file(dir: &Path) -> PathBuf {
    dir.join("state").join("tailscaled.state")
}

/// Whether a node's state file names a profile on a tailnet.
fn names_an_identity(text: &[u8]) -> bool {
    use base64::Engine;
    #[derive(Deserialize)]
    struct Profile {
        #[serde(default, rename = "NodeID")]
        node: String,
    }
    let Ok(state) = serde_json::from_slice::<HashMap<String, String>>(text) else {
        return false;
    };
    let Some(encoded) = state.get("_profiles") else {
        return false;
    };
    let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return false;
    };
    serde_json::from_slice::<HashMap<String, Profile>>(&raw)
        .is_ok_and(|profiles| profiles.values().any(|p| !p.node.is_empty()))
}

/// Whether there is a node worth asking for `dir` when nobody asked to sign
/// in: one that has been started before (it may be waiting for its person
/// on a sign-in page), or one a system service keeps. A folder that never
/// had a node is left without one, so that choosing the built-in Tailscale
/// starts nothing and contacts no control server.
pub(crate) fn worth_asking(dir: &Path) -> bool {
    is_service() || held_by_service(dir) || state_file(dir).is_file()
}

/// Whether a node this program can use for `dir` was ever signed in: the
/// folder's own, or the one a system service holds for this account, which
/// is asked. Starts nothing.
pub async fn signed_in_here(dir: &Path) -> bool {
    match reach(dir) {
        Reach::Own => signed_in(dir),
        Reach::Admin => signed_in(dir),
        Reach::Through(door) => {
            if door_signed_in(&door).await {
                return true;
            }
            // A node of this account's own from before the service, until
            // turning the service on again hands it over.
            signed_in(dir)
        }
    }
}

async fn door_signed_in(door: &Door) -> bool {
    let Ok(mut link) = Link::through(door).await else {
        return false;
    };
    tokio::time::timeout(ANSWER, link.ask(&serde_json::json!({"op": "state"})))
        .await
        .is_ok_and(|reply| reply.is_ok_and(|r| r.signed_in))
}

/// Whether a system service holds this computer's node for `dir`: the
/// program then reaches it through its door, or as an administrator.
pub fn held_by_service(dir: &Path) -> bool {
    !matches!(reach(dir), Reach::Own)
}

/// Whether this program has a node to reach for `dir`: its program is
/// beside this one, or a system service holds one.
pub fn reachable(dir: &Path) -> bool {
    available() || held_by_service(dir)
}

/// Ends the node serving `dir`, if one runs, and waits until it has: for
/// moving its identity, which two running copies must never share. Only
/// the node's own token can ask this.
pub async fn quit(dir: &Path) -> io::Result<()> {
    let Ok(mut link) = Link::open(dir).await else {
        return Ok(());
    };
    let _ = tokio::time::timeout(ANSWER, link.ask(&serde_json::json!({"op": "quit"}))).await;
    drop(link);
    for _ in 0..50 {
        if Link::open(dir).await.is_err() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "the built-in Tailscale didn't stop",
    ))
}

/// [`quit`], for a program with no runtime of its own (an install).
pub fn quit_blocking(dir: &Path) -> io::Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(quit(dir))
}

impl Node {
    /// Connects to an already-running node for `dir` without starting a new
    /// one or retrying. Returns `None` if no live node answers immediately.
    pub async fn connect_existing(dir: &Path) -> Option<Arc<Self>> {
        let link = match reach(dir) {
            Reach::Through(door)
                if !crate::tailnet::follows_service()
                    && signed_in(dir)
                    && !door_signed_in(&door).await =>
            {
                Link::open(dir).await.ok()?
            }
            Reach::Through(door) => Link::through(&door).await.ok()?,
            Reach::Admin | Reach::Own => Link::open(dir).await.ok()?,
        };
        Some(Arc::new(Self {
            dir: dir.to_owned(),
            link: tokio::sync::Mutex::new(Some(link)),
            up: Mutex::default(),
        }))
    }

    /// Takes hold of the node kept in `dir`, starting it when none runs.
    /// A node that was started stays down until [`Node::up`]: opening it
    /// reaches no network.
    pub async fn open(dir: &Path) -> io::Result<Arc<Self>> {
        let opened = match reach(dir) {
            // A node of this account's own from before the service goes
            // on being used until turning the service on hands it over.
            // Never for a helper that serves for the service: it uses the
            // service's node or none.
            Reach::Through(door)
                if !crate::tailnet::follows_service()
                    && signed_in(dir)
                    && !door_signed_in(&door).await =>
            {
                Link::open(dir).await
            }
            Reach::Through(door) => Ok(Link::through(&door).await.map_err(service_silent)?),
            Reach::Admin => {
                return Ok(Arc::new(Self {
                    dir: dir.to_owned(),
                    link: tokio::sync::Mutex::new(Some(
                        Link::open(dir).await.map_err(service_silent)?,
                    )),
                    up: Mutex::default(),
                }));
            }
            Reach::Own => Link::open(dir).await,
        };
        let link = match opened {
            Ok(link) => link,
            Err(_) => {
                std::fs::create_dir_all(dir)?;
                start_within(dir).await?;
                // One deadline for every try: a try can itself take
                // seconds (a port that takes the connection and never
                // answers), so counting tries is no bound.
                let until = tokio::time::Instant::now() + STARTS;
                loop {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let tried = tokio::time::timeout_at(until, Link::open(dir)).await;
                    match tried {
                        Ok(Ok(link)) => break link,
                        Ok(Err(_)) if tokio::time::Instant::now() < until => {}
                        Ok(Err(e)) => {
                            return Err(io::Error::new(
                                e.kind(),
                                format!("the built-in Tailscale didn't start: {e}"),
                            ));
                        }
                        Err(_) => {
                            return Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                format!(
                                    "the built-in Tailscale didn't start within {} seconds. \
                                     Quit Pace Remote and open it again",
                                    STARTS.as_secs()
                                ),
                            ));
                        }
                    }
                }
            }
        };
        Ok(Arc::new(Self {
            dir: dir.to_owned(),
            link: tokio::sync::Mutex::new(Some(link)),
            up: Mutex::default(),
        }))
    }

    async fn ask(&self, request: serde_json::Value) -> io::Result<Reply> {
        let silent = || {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "the built-in Tailscale didn't answer",
            )
        };
        // One deadline for waiting on another request and for this one's
        // answer: a queue behind a node that stopped answering is no
        // longer than one wait.
        let until = tokio::time::Instant::now() + ANSWER;
        let mut held = tokio::time::timeout_at(until, self.link.lock())
            .await
            .map_err(|_| silent())?;
        // A request whose caller gave up mid-way left it out of step too.
        if held.as_ref().is_some_and(|link| link.broken) {
            *held = None;
        }
        let Some(link) = held.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the built-in Tailscale stopped answering",
            ));
        };
        let reply = tokio::time::timeout_at(until, link.ask(&request)).await;
        if reply.is_err() || link.broken {
            *held = None;
        }
        reply.map_err(|_| silent())?
    }

    /// A request the node answers with its state, which is kept: where
    /// its local API and proxy are while it is up.
    async fn ask_state(&self, request: serde_json::Value) -> io::Result<Reply> {
        let reply = self.ask(request).await?;
        let up = reply
            .api
            .parse::<SocketAddr>()
            .ok()
            .filter(|_| reply.up)
            .map(|api| Up {
                port: api.port(),
                api_cred: reply.api_cred.clone(),
                socks_port: reply
                    .socks
                    .parse::<SocketAddr>()
                    .map_or(api.port(), |at| at.port()),
                socks_cred: reply.socks_cred.clone(),
            });
        *self.up.lock().unwrap_or_else(|e| e.into_inner()) = up;
        Ok(reply)
    }

    /// Whether the node is running and whether it has an identity.
    pub async fn standing(&self) -> io::Result<Standing> {
        let reply = self.ask_state(serde_json::json!({"op": "state"})).await?;
        Ok(Standing {
            up: reply.up,
            signed_in: reply.signed_in,
        })
    }

    /// Brings the node onto its tailnet: with the identity it has, or,
    /// having none, as far as waiting to be signed in. `control` names a
    /// control server other than Tailscale's own (a headscale). `auth_key`
    /// signs a node in without a browser, and is used only by a node that
    /// still waits to be signed in.
    pub async fn up(
        &self,
        hostname: &str,
        control: Option<&str>,
        auth_key: Option<&str>,
    ) -> io::Result<()> {
        if crate::standin::only() && control.is_none_or(|c| c.trim().is_empty()) {
            return Err(io::Error::other(format!(
                "{} is set, so the built-in Tailscale won't sign in to Tailscale's own service. \
                 Name a control server of your own first: `pace tailnet control URL`",
                crate::standin::VARIABLE
            )));
        }
        self.ask_state(serde_json::json!({
            "op": "up",
            "hostname": hostname,
            "control": control.unwrap_or(""),
            "authkey": auth_key.unwrap_or(""),
        }))
        .await
        .map(drop)
    }

    /// Asks the control server for a sign-in page; the node's status then
    /// carries its address. Nothing here opens it.
    pub async fn sign_in(&self) -> io::Result<()> {
        self.ask_state(serde_json::json!({"op": "sign-in"}))
            .await
            .map(drop)
    }

    /// Signs the node out. Its identity is kept, so signing in again is
    /// the same device.
    pub async fn sign_out(&self) -> io::Result<()> {
        self.ask_state(serde_json::json!({"op": "sign-out"}))
            .await
            .map(drop)
    }

    /// Stops the node and deletes its identity: the next sign-in is a new
    /// device on the tailnet.
    pub async fn forget(&self) -> io::Result<()> {
        self.ask_state(serde_json::json!({"op": "forget"}))
            .await
            .map(drop)
    }

    /// Stops the node, keeping its identity.
    pub async fn down(&self) -> io::Result<()> {
        self.ask_state(serde_json::json!({"op": "down"}))
            .await
            .map(drop)
    }

    fn running(&self) -> io::Result<Up> {
        self.up
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| io::Error::other("the built-in Tailscale isn't running"))
    }

    /// The node's local API, once it is up: status and `WhoIs`, as from
    /// the Tailscale app.
    pub fn api(&self) -> Option<LocalApi> {
        let up = self.running().ok()?;
        Some(LocalApi::built_in(up.port, up.api_cred))
    }

    /// Opens UDP port `port` on the node's tailnet address (0 for any),
    /// as a socket QUIC runs on.
    pub async fn udp(self: &Arc<Self>, port: u16) -> io::Result<RelaySocket> {
        let socket = {
            use socket2::{Domain, Protocol, Socket, Type};
            let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
            let _ = socket.set_recv_buffer_size(crate::SOCKET_BUFFER);
            let _ = socket.set_send_buffer_size(crate::SOCKET_BUFFER);
            socket.set_nonblocking(true)?;
            socket.bind(&SocketAddr::from((Ipv4Addr::LOCALHOST, 0)).into())?;
            tokio::net::UdpSocket::from_std(socket.into())?
        };
        let reply = self
            .ask(serde_json::json!({
                "op": "udp",
                "port": port,
                "peer": socket.local_addr()?.to_string(),
            }))
            .await?;
        let bad = |what: &str| io::Error::other(format!("the built-in Tailscale gave {what}"));
        let relay: SocketAddr = reply.relay.parse().map_err(|_| bad("no relay"))?;
        let local: SocketAddr = reply.addr.parse().map_err(|_| bad("no address"))?;
        let mut token = [0u8; 8];
        hex::decode_to_slice(&reply.token, &mut token).map_err(|_| bad("no token"))?;
        if !relay.ip().is_loopback() {
            return Err(bad("a relay that isn't on loopback"));
        }
        // Each end is connected to the other, so the kernel drops what
        // any other program sends to either.
        socket.connect(relay).await?;
        Ok(RelaySocket {
            io: socket,
            token,
            local,
            _opened: Some(Opened {
                node: self.clone(),
                id: reply.id,
            }),
        })
    }

    /// Listens on TCP port `port` of the node's tailnet address, handing
    /// each connection to `to`, a listener of this program's on loopback.
    /// The connection begins with one line, which [`relayed_caller`]
    /// reads: the caller's tailnet address, vouched for by `token`.
    /// Returns the tailnet address it listens at.
    pub async fn tcp(
        self: &Arc<Self>,
        port: u16,
        to: SocketAddr,
        token: &str,
    ) -> io::Result<(SocketAddr, Opened)> {
        let reply = self
            .ask(serde_json::json!({
                "op": "tcp",
                "port": port,
                "to": to.to_string(),
                "token": token,
            }))
            .await?;
        let addr = reply
            .addr
            .parse()
            .map_err(|_| io::Error::other("the built-in Tailscale gave no address"))?;
        Ok((
            addr,
            Opened {
                node: self.clone(),
                id: reply.id,
            },
        ))
    }

    /// Connects to a TCP port of a tailnet device, through the node.
    pub async fn dial(&self, addr: SocketAddr) -> io::Result<tokio::net::TcpStream> {
        let up = self.running()?;
        let mut stream =
            tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, up.socks_port)).await?;
        let refused = |what: &str| io::Error::other(format!("the built-in Tailscale {what}"));
        // SOCKS5 (RFC 1928), with a name and password (RFC 1929).
        stream.write_all(&[5, 1, 2]).await?;
        let mut two = [0u8; 2];
        stream.read_exact(&mut two).await?;
        if two != [5, 2] {
            return Err(refused("didn't offer its proxy"));
        }
        let cred = up.socks_cred.as_bytes();
        let mut auth = vec![1, 5];
        auth.extend_from_slice(b"tsnet");
        auth.push(cred.len() as u8);
        auth.extend_from_slice(cred);
        stream.write_all(&auth).await?;
        stream.read_exact(&mut two).await?;
        if two[1] != 0 {
            return Err(refused("refused this program"));
        }
        let mut request = vec![5, 1, 0];
        match addr.ip() {
            IpAddr::V4(v4) => {
                request.push(1);
                request.extend_from_slice(&v4.octets());
            }
            IpAddr::V6(v6) => {
                request.push(4);
                request.extend_from_slice(&v6.octets());
            }
        }
        request.extend_from_slice(&addr.port().to_be_bytes());
        stream.write_all(&request).await?;
        let mut head = [0u8; 4];
        stream.read_exact(&mut head).await?;
        let rest = match head[3] {
            1 => 4 + 2,
            4 => 16 + 2,
            3 => {
                let mut len = [0u8; 1];
                stream.read_exact(&mut len).await?;
                len[0] as usize + 2
            }
            _ => return Err(refused("answered with an address this cannot read")),
        };
        let mut bound = vec![0u8; rest];
        stream.read_exact(&mut bound).await?;
        match head[1] {
            0 => Ok(stream),
            5 => Err(io::ErrorKind::ConnectionRefused.into()),
            3 | 4 => Err(io::Error::new(
                io::ErrorKind::HostUnreachable,
                format!("{addr} wasn't reached over the tailnet"),
            )),
            code => Err(refused(&format!(
                "couldn't connect to {addr} (code {code})"
            ))),
        }
    }
}

/// A system service's node that did not answer, in words for its owner.
fn service_silent(e: io::Error) -> io::Error {
    if e.kind() == io::ErrorKind::PermissionDenied {
        return e;
    }
    io::Error::new(
        e.kind(),
        format!(
            "this computer's system service keeps its Tailscale, and it isn't answering ({e}). \
             `pace share` says how the service is doing"
        ),
    )
}

/// Something the node opened for this program, closed when dropped.
pub struct Opened {
    node: Arc<Node>,
    id: u64,
}

impl std::fmt::Debug for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Opened({})", self.id)
    }
}

impl Opened {
    /// Closes it and waits for the node to say so, so that the port is
    /// free for whoever takes it next.
    pub async fn close(self) {
        let _ = self
            .node
            .ask(serde_json::json!({"op": "close", "id": self.id}))
            .await;
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        // Told when there is a runtime to tell it on; a program that is
        // ending lets go of everything by closing its control connection.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let (node, id) = (self.node.clone(), self.id);
            runtime.spawn(async move {
                let _ = node.ask(serde_json::json!({"op": "close", "id": id})).await;
            });
        }
    }
}

/// A UDP port on the node's tailnet address, as a socket for QUIC. What it
/// sends and receives crosses a loopback socket to the node, each datagram
/// with the tailnet address of the other end in front.
#[derive(Debug)]
pub struct RelaySocket {
    io: tokio::net::UdpSocket,
    token: [u8; 8],
    /// The tailnet address this stands for.
    local: SocketAddr,
    /// What the node opened for it, closed with it.
    _opened: Option<Opened>,
}

impl RelaySocket {
    /// The tailnet address and port this socket is.
    pub fn tailnet_addr(&self) -> SocketAddr {
        self.local
    }

    /// A relay socket on a loopback socket that something other than a
    /// node relays: a test's stand-in for the node and the tailnet
    /// (`tests/ways.rs`). `io` is connected to that stand-in already.
    #[doc(hidden)]
    pub fn standing_in(io: tokio::net::UdpSocket, token: [u8; 8], local: SocketAddr) -> Self {
        Self {
            io,
            token,
            local,
            _opened: None,
        }
    }
}

impl quinn::AsyncUdpSocket for RelaySocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn quinn::UdpPoller>> {
        Box::pin(Writable { socket: self })
    }

    fn try_send(&self, transmit: &quinn::udp::Transmit) -> io::Result<()> {
        let mut head = [0u8; HEADER];
        head[..8].copy_from_slice(&self.token);
        let ip = match transmit.destination.ip() {
            IpAddr::V4(v4) => v4.to_ipv6_mapped(),
            IpAddr::V6(v6) => v6,
        };
        head[8..24].copy_from_slice(&ip.octets());
        head[24..].copy_from_slice(&transmit.destination.port().to_be_bytes());
        let sent = self.io.try_io(tokio::io::Interest::WRITABLE, || {
            socket2::SockRef::from(&self.io)
                .send_vectored(&[io::IoSlice::new(&head), io::IoSlice::new(transmit.contents)])
        });
        match sent {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Err(e),
            // A node that is gone drops the datagram, as a network would:
            // the connection then ends by its own idle timeout, and the
            // next one finds the node again.
            Err(_) => Ok(()),
        }
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [io::IoSliceMut<'_>],
        meta: &mut [quinn::udp::RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let limit = bufs.len().min(meta.len());
        if limit == 0 {
            return Poll::Ready(Ok(0));
        }
        let mut count = 0usize;
        loop {
            if count == 0 {
                ready!(self.io.poll_recv_ready(cx))?;
            }
            let mut head = [std::mem::MaybeUninit::new(0u8); HEADER];
            let got = self.io.try_io(tokio::io::Interest::READABLE, || {
                // SAFETY: `bufs[count]` is an initialized mutable byte slice;
                // viewing it as `MaybeUninit<u8>` for `recv_vectored` only
                // writes initialized bytes into it.
                let payload = unsafe {
                    std::slice::from_raw_parts_mut(
                        bufs[count].as_mut_ptr().cast::<std::mem::MaybeUninit<u8>>(),
                        bufs[count].len(),
                    )
                };
                let mut iov = [
                    socket2::MaybeUninitSlice::new(&mut head),
                    socket2::MaybeUninitSlice::new(payload),
                ];
                socket2::SockRef::from(&self.io)
                    .recv_vectored(&mut iov)
                    .map(|(size, _)| size)
            });
            let size = match got {
                Ok(size) => size,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && count > 0 => {
                    return Poll::Ready(Ok(count));
                }
                // Not ready after all, or the node's end refused once
                // (it is restarting): wait for the next datagram.
                Err(_) if count > 0 => return Poll::Ready(Ok(count)),
                Err(_) => continue,
            };
            if size < HEADER {
                continue;
            }
            // SAFETY: `recv_vectored` wrote at least `HEADER` bytes into `head`.
            let head: [u8; HEADER] = unsafe { std::mem::transmute(head) };
            if head[..8] != self.token {
                continue;
            }
            let mut ip = [0u8; 16];
            ip.copy_from_slice(&head[8..24]);
            let ip = std::net::Ipv6Addr::from(ip);
            let ip = ip.to_ipv4_mapped().map_or(IpAddr::V6(ip), IpAddr::V4);
            let port = u16::from_be_bytes([head[24], head[25]]);
            let len = size - HEADER;
            meta[count] = quinn::udp::RecvMeta {
                addr: SocketAddr::new(ip, port),
                len,
                stride: len,
                ecn: None,
                dst_ip: Some(self.local.ip()),
            };
            count += 1;
            if count == limit {
                return Poll::Ready(Ok(count));
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local)
    }

    fn may_fragment(&self) -> bool {
        false
    }
}

/// Waits for the relay's socket to take another datagram.
struct Writable {
    socket: Arc<RelaySocket>,
}

impl std::fmt::Debug for Writable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Writable")
    }
}

impl quinn::UdpPoller for Writable {
    fn poll_writable(self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
        self.socket.io.poll_send_ready(cx)
    }
}

/// Longest the line that names a relayed caller may be.
const CALLER_LINE: usize = 128;

/// Reads the line the node puts in front of a TCP connection it hands
/// over ([`Node::tcp`]): the caller's tailnet address, taken only when the
/// line carries `token`. `None` for anything else, which the listener
/// closes: nothing but the node should be connecting to it.
pub async fn relayed_caller(stream: &mut tokio::net::TcpStream, token: &str) -> Option<SocketAddr> {
    // Byte by byte, so nothing after the line is taken from the stream.
    let mut line = Vec::with_capacity(64);
    let read = async {
        loop {
            let byte = stream.read_u8().await.ok()?;
            if byte == b'\n' {
                return Some(());
            }
            if line.len() >= CALLER_LINE {
                return None;
            }
            line.push(byte);
        }
    };
    tokio::time::timeout(Duration::from_secs(3), read)
        .await
        .ok()??;
    let line = String::from_utf8(line).ok()?;
    let mut words = line.split(' ');
    let (mark, said, caller) = (words.next()?, words.next()?, words.next()?);
    let same = said.len() == token.len()
        && said
            .bytes()
            .zip(token.bytes())
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0;
    if mark != "PACE-RELAY" || !same || words.next().is_some() {
        return None;
    }
    caller.parse().ok()
}

/// A token for [`Node::tcp`]: 16 random bytes, as hex.
pub fn relay_token() -> String {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .expect("the system's random source works");
    hex::encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The line in front of a relayed connection names its caller, and a
    /// listener believes it only from the node: with the token it gave
    /// the node, and nothing else on the line.
    #[tokio::test]
    async fn a_relayed_caller_is_believed_only_with_the_token() {
        async fn said(line: &'static [u8], token: &str) -> Option<SocketAddr> {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let mut out = tokio::net::TcpStream::connect(at).await.unwrap();
                let _ = out.write_all(line).await;
                let _ = out.write_all(b"SSH-2.0-rest").await;
            });
            let (mut stream, _) = listener.accept().await.unwrap();
            let caller = relayed_caller(&mut stream, token).await;
            if caller.is_some() {
                // Nothing past the line was taken.
                let mut rest = [0u8; 12];
                stream.read_exact(&mut rest).await.unwrap();
                assert_eq!(&rest, b"SSH-2.0-rest");
            }
            caller
        }
        let token = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            said(
                b"PACE-RELAY 0123456789abcdef0123456789abcdef 100.64.0.2:5000\n",
                token
            )
            .await,
            Some("100.64.0.2:5000".parse().unwrap())
        );
        for forged in [
            &b"PACE-RELAY 0123456789abcdef0123456789abcdee 100.64.0.2:5000\n"[..],
            b"PACE-RELAY  100.64.0.2:5000\n",
            b"PACE-RELAY 0123456789abcdef 100.64.0.2:5000\n",
            b"SSH-2.0-OpenSSH_9.9\n",
            b"PACE-RELAY 0123456789abcdef0123456789abcdef 100.64.0.2:5000 extra\n",
            b"PACE-RELAY 0123456789abcdef0123456789abcdef not-an-address\n",
        ] {
            assert_eq!(said(forged, token).await, None, "{forged:?}");
        }
    }
}
