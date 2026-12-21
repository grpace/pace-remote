//! Transport: one QUIC connection per session, mutually authenticated by
//! pinned device keys. Runs on any UDP socket; the tailnet supplies one in
//! production and loopback does in tests.

pub mod audit;
mod conn;
pub mod door;
pub mod exchange;
pub mod fleet;
pub mod frame_path;
pub mod guest;
pub mod handover;
mod identity;
pub mod join;
pub mod keystore;
pub mod knocks;
pub mod lan;
pub mod lock;
pub mod log;
pub mod machine;
pub mod mark;
mod name;
pub mod node;
mod pace;
pub mod pairing;
mod pin;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod portmap;
pub mod reach;
pub mod reconnect;
pub mod recovery;
pub mod rekey;
pub mod share;
pub mod standin;
pub mod tailnet;
pub mod tailscale;
pub mod wake;
pub mod web;
#[cfg(windows)]
mod winacl;
pub mod witness;

pub use conn::Conn;
pub use identity::{
    DevicePublic, Fingerprint, Identity, IdentityError, der_signature, write_private,
};
pub use keystore::{Kept, KeyUse, Store};
pub use name::hostname;
pub use pace::{RateHandle, SILENT_REPORT_EVERY};
pub use pin::{ClientPolicy, ServerTrust};
pub use quinn;

/// A time in seconds since the Unix epoch, as `2026-11-18 14:03 UTC`.
pub fn date_time(secs: u64) -> String {
    let rem = secs % 86_400;
    let (y, m, d) = civil((secs / 86_400) as i64);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        rem / 3600,
        rem % 3600 / 60
    )
}

/// The year, month and day so many days after 1970 began: Howard Hinnant's
/// civil-from-days.
pub(crate) fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}
#[cfg(windows)]
pub use winacl::{
    account_name_of, current_user_sid, key_file_readers, object_owner_sid, pipe_client_sid,
    process_user_sid,
};

use pace_protocol::control::{Control, ControlError};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use std::{
    fmt, io,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

/// Largest QUIC packet. The tailnet's MTU is 1280 and QUIC's floor is 1200,
/// so the size is fixed rather than probed.
const PACKET_SIZE: u16 = 1200;

/// How long a peer may go unheard before the connection is given up on.
/// Long enough to ride out a handover between networks, a tunnel or a
/// lift (the tailnet keeps the addresses, so the session itself survives
/// them, and resuming it takes a round trip where a new one takes four or
/// five and a keyframe), short enough that a host whose viewer vanished
/// frees itself for another device within half a minute. A host that
/// restarted does not keep a viewer waiting this long: it resets the old
/// connection the moment the viewer's next packet arrives
/// (`stable_reset_key`). At 15 seconds, a 20-second outage costs a whole
/// reconnect.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

const SOCKET_BUFFER: usize = 8 << 20;

/// What QUIC holds of datagrams not yet sent, at most. The host keeps far
/// less than this waiting (`datagram_send_buffer_space` says how much is
/// free).
pub const DATAGRAM_SEND_BUFFER: usize = SOCKET_BUFFER;

/// What went wrong on a connection, or before one.
#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("can't open a UDP socket on {0}: {1}")]
    Bind(SocketAddr, io::Error),
    #[error("TLS setup failed: {0}")]
    Tls(String),
    #[error("no answer from {0}{over}. Is it running, and does this device reach it there?", over = reach::over(*.0))]
    Unreachable(SocketAddr),
    #[error(
        "the computer refused this device's key ({0}). Add this device to the computer's fleet: \
         Join a Fleet on it (`pace join`), and Add on an admin device (`pace add`). Then \
         connect again"
    )]
    KeyRefused(Fingerprint),
    #[error(
        "the computer at {addr} isn't showing the key it showed before ({expected}), so this \
         isn't the same computer"
    )]
    HostKeyChanged {
        addr: SocketAddr,
        expected: Fingerprint,
    },
    /// The peer closed the connection on purpose and said why: a host that
    /// already has a viewer, a host that would not admit this device.
    /// The peer's words, which it chose: shown without anything that could
    /// move a terminal's cursor or break a line.
    #[error("the computer refused the connection: {}", pace_protocol::text::shown(.0))]
    Refused(String),
    /// The other side of a join turned the code away, and why; the
    /// system's words for a key that wasn't kept. Each app words it for
    /// its own side: this is the command line's.
    #[error("{}", join_refused_words(*.0, .1))]
    JoinRefused(pace_protocol::control::JoinRefusal, String),
    // The cause is the error's source, so a caller that prints the whole
    // chain shows it once, not twice.
    #[error("{}", lost_words(.0))]
    Lost(#[from] quinn::ConnectionError),
    #[error("the control channel failed: {0}")]
    Control(String),
    /// A fleet decision: a roster refused, a host not in the roster.
    #[error("{0}")]
    Fleet(String),
    /// A host refused this device's key and proved why with the fleet's
    /// signed roster, which this device took.
    #[error(
        "this device was removed from fleet {fleet} (list version {version}, signed by the fleet \
         key): its keys no longer open or share anything in that fleet. To come back, join again \
         as a new device, which an admin device approves"
    )]
    Removed { fleet: String, version: u64 },
    /// The host's key is on this device's removed list. `told`: it was
    /// handed the roster that says so, which it can check.
    #[error(
        "the computer's key ({key}) was removed from this device's fleet{}",
        if *told { "; it was given the fleet's list that says so" } else { "" }
    )]
    HostRemoved { key: Fingerprint, told: bool },
    /// Pairing would have replaced keys of the member with this name,
    /// which may be another machine; nothing was added.
    #[error(
        "{name} is already in the fleet with {keys}: adding this computer under that \
         name would replace {name} and cut it out of the fleet. Nothing was added. Give the \
         new computer another name (`pace add --name`), or, if it is {name} reinstalled or \
         replaced, replace it on purpose (`pace add --replace`)",
        name = .0.name,
        keys = .0.different()
    )]
    NameTaken(crate::fleet::Clash),
    /// One side couldn't read what the other sent: another protocol
    /// version, or a message it doesn't know, which two builds of Pace
    /// Remote that differ send each other. `theirs`: the other side's
    /// software version, where it said (a host's close with
    /// `CLOSE_OTHER_BUILD`).
    #[error(
        "this device and the computer run versions of Pace Remote that can't talk to each other{}{}",
        theirs.as_ref().map(|v| format!(" (the computer has {v})")).unwrap_or_default(),
        if detail.is_empty() { String::new() } else { format!(": {detail}") }
    )]
    OtherBuild {
        theirs: Option<String>,
        detail: String,
    },
}

impl From<ControlError> for NetError {
    fn from(e: ControlError) -> Self {
        match e {
            // What a peer sent that this build can't read: most often the
            // peer is another build.
            ControlError::Malformed(_) => Self::OtherBuild {
                theirs: None,
                detail: e.to_string(),
            },
            e => Self::Control(e.to_string()),
        }
    }
}

fn tls_err(e: impl std::fmt::Display) -> NetError {
    NetError::Tls(e.to_string())
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The transport for one connection. `rate` lets a viewing session's rate
/// controller lead QUIC's congestion window (`pace`), and `path` marks its
/// packets as video (`mark`).
fn transport(rate: RateHandle, path: Arc<mark::Path>) -> quinn::TransportConfig {
    let mut t = quinn::TransportConfig::default();
    t.initial_mtu(PACKET_SIZE)
        .min_mtu(PACKET_SIZE)
        .mtu_discovery_config(None)
        .datagram_receive_buffer_size(Some(SOCKET_BUFFER))
        .datagram_send_buffer_size(SOCKET_BUFFER)
        // A peer that vanishes without a goodbye is given up on after
        // IDLE_TIMEOUT; keep-alives every second keep a quiet session open.
        .keep_alive_interval(Some(Duration::from_secs(1)))
        // Before any round trip is measured, QUIC assumes 333 ms and
        // retransmits a lost handshake packet after about a second, then
        // two, then four. A reconnect whose first packets fell into an
        // outage then waits seconds after the link returns. A lower guess
        // retries sooner; on a long path it costs one spare packet.
        .initial_rtt(Duration::from_millis(100))
        .max_idle_timeout(Some(IDLE_TIMEOUT.try_into().expect("a valid idle timeout")))
        .congestion_controller_factory(mark::watching(pace::Factory::for_rate(rate), path));
    t
}

/// [`transport`] for the guest port, where anybody may finish a handshake:
/// what a caller can have this computer hold for it before it proves
/// anything is bounded to about a megabyte. A guest needs two streams both
/// ways and one of its own, and a browser three more for HTTP/3; the most
/// it sends is its input.
fn guest_transport(rate: RateHandle, path: Arc<mark::Path>) -> quinn::TransportConfig {
    const STREAMS: u32 = 8;
    let mut t = transport(rate, path);
    t.max_concurrent_bidi_streams(STREAMS.into())
        .max_concurrent_uni_streams(STREAMS.into())
        .stream_receive_window((256u32 << 10).into())
        .receive_window((768u32 << 10).into())
        .datagram_receive_buffer_size(Some(256 << 10));
    t
}

/// Keeps Windows' system timer at 1 ms resolution for the guard's lifetime so
/// frame-pacing and network-pacing sleeps do not quantize to 15.6 ms. No-op
/// on other platforms.
pub struct HighResTimer {
    #[cfg(windows)]
    active: bool,
}

#[cfg(windows)]
#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(u_period: u32) -> u32;
    fn timeEndPeriod(u_period: u32) -> u32;
}

/// Raises the OS sleep-timer resolution to 1 ms where needed (Windows).
#[must_use]
pub fn high_res_timer() -> HighResTimer {
    #[cfg(windows)]
    {
        // SAFETY: winmm's timeBeginPeriod(1) is process-scoped and paired
        // with timeEndPeriod(1) in Drop when it returns TIMERR_NOERROR (0).
        let active = unsafe { timeBeginPeriod(1) == 0 };
        HighResTimer { active }
    }
    #[cfg(not(windows))]
    {
        HighResTimer {}
    }
}

#[cfg(windows)]
impl Drop for HighResTimer {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: pairs with the successful timeBeginPeriod(1) above.
            unsafe {
                timeEndPeriod(1);
            }
        }
    }
}

fn udp_socket(addr: SocketAddr, device: Option<&str>) -> Result<std::net::UdpSocket, NetError> {
    use socket2::{Domain, Protocol, Socket, Type};
    let bind = |addr: SocketAddr| -> io::Result<std::net::UdpSocket> {
        let socket = Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
        // Best effort: the kernel clamps these to its configured maximum.
        let _ = socket.set_recv_buffer_size(SOCKET_BUFFER);
        let _ = socket.set_send_buffer_size(SOCKET_BUFFER);
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        mark::service_type(&socket);
        socket.set_nonblocking(true)?;
        // IPv6 alone: the same port's IPv4 side is a listener of its own.
        if addr.is_ipv6() {
            socket.set_only_v6(true)?;
        }
        // Tie the socket to one interface when asked, so packets for this
        // address that arrive on any other interface never reach it.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if let Some(device) = device {
            socket.bind_device(Some(device.as_bytes()))?;
        }
        // macOS has no bind-to-device by name; IP_BOUND_IF takes the
        // interface's index instead.
        #[cfg(target_os = "macos")]
        if let Some(device) = device {
            let name = std::ffi::CString::new(device)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            // SAFETY: a NUL-terminated name, read during the call.
            let index = std::num::NonZeroU32::new(unsafe { libc::if_nametoindex(name.as_ptr()) })
                .ok_or_else(io::Error::last_os_error)?;
            match addr {
                SocketAddr::V4(_) => socket.bind_device_by_index_v4(Some(index))?,
                SocketAddr::V6(_) => socket.bind_device_by_index_v6(Some(index))?,
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
        let _ = device;
        socket.bind(&addr.into())?;
        Ok(socket.into())
    };
    bind(addr).map_err(|e| NetError::Bind(addr, e))
}

/// A host's endpoint, set up to reset a connection it no longer knows
/// even after a restart (RFC 9000, section 10.3). A host that restarted
/// (an update, a crash, a reboot) knows nothing of the connections it had,
/// yet it can still answer a packet of one with a stateless reset that the
/// viewer accepts: its reset tokens are made with a key derived from its
/// device key, the same in the new process, and its connection IDs are
/// random with no mark that a new process would fail to recognize (quinn's
/// default marks them with a key made at random per endpoint, and drops a
/// packet without the mark without a word). The viewer then learns at its
/// next packet that the session is gone and reconnects, instead of waiting
/// out the idle timeout. The reset key is secret as the device key is,
/// and each token is bound to a
/// connection ID chosen at random, so a token says nothing about another
/// connection; RFC 9000, section 10.3.2, describes this static-key
/// construction. A reset is never larger than the packet that caused it,
/// and quinn sends at most one every 20 ms.
fn host_endpoint_config(identity: &Identity) -> quinn::EndpointConfig {
    use ring::hmac;
    // A key held in hardware gives no bytes to derive from: such a
    // listener (a device waiting to join, or offering the root key, which is never a host) keeps
    // quinn's own resets, good for as long as it runs.
    let Some(key) = identity.pkcs8_der() else {
        return quinn::EndpointConfig::default();
    };
    let reset = hmac::sign(
        &hmac::Key::new(hmac::HMAC_SHA256, b"paceremote stateless reset key v1"),
        key,
    );
    let mut config =
        quinn::EndpointConfig::new(Arc::new(hmac::Key::new(hmac::HMAC_SHA256, reset.as_ref())));
    config.cid_generator(|| Box::new(RandomIds));
    config
}

/// Connection IDs of 8 random bytes, which any process of the host takes
/// for its own (`host_endpoint_config`).
struct RandomIds;

impl quinn::ConnectionIdGenerator for RandomIds {
    fn generate_cid(&mut self) -> quinn::ConnectionId {
        use ring::rand::SecureRandom;
        let mut bytes = [0u8; 8];
        ring::rand::SystemRandom::new()
            .fill(&mut bytes)
            .expect("the system's random source works");
        quinn::ConnectionId::new(&bytes)
    }

    fn cid_len(&self) -> usize {
        8
    }

    fn cid_lifetime(&self) -> Option<Duration> {
        None
    }
}

/// One of the few threads this program's QUIC endpoints and connections
/// run on, and where a streaming session's own task belongs
/// ([`QuicThread::spawn`]).
///
/// A stream is a few thousand small packets a second, and each one
/// passes three tasks in turn: the endpoint's, the connection's and the
/// session's. On a runtime with several threads those tasks land on
/// different ones, which then wake each other for every batch of packets
/// and wait for each other's hold on the connection. That hand-over
/// cost more than the packets' own work: about two points of a core's
/// time on a host and on a viewer each, of eleven, at 20 Mb/s
/// (docs/performance.md, "Findings"). So a
/// connection, and the session that goes with it, stay on one thread.
///
/// Which thread, on a host: the first with room, where room is
/// [`HOST_SHARE`] callers. A host's endpoints are on the first thread,
/// so its first viewers have everything on one thread, and each wakes
/// it for the others too: four viewers on one thread cost the host a
/// quarter less than four on a thread each. Past that the next thread
/// fills, up to [`host_threads`], and then the one with the least on it. A
/// device that opens a computer takes a thread for that session
/// ([`QuicThread::for_session`]) and every connection the session makes
/// is on it, a reconnect included; up to [`CLIENT_THREADS`] sessions
/// have one each. So what one tab of the app does while it connects (a
/// key kept in the device's hardware signs inside the handshake, for as
/// long as half a second) holds up no other tab, and the connections a
/// device makes on the side keep off the threads its sessions are on.
///
/// What runs here must not block: a task that waits on a file, a lock or
/// a process holds up every connection of its thread, not only its own.
/// Slow work goes to `tokio::task::spawn_blocking` or stays on the
/// program's own runtime.
#[derive(Clone)]
pub struct QuicThread {
    held: Arc<Held>,
}

/// A place on a thread, counted until dropped: `1` of its weight.
struct Held(usize, usize);

impl Drop for Held {
    fn drop(&mut self) {
        POOL[self.0].load.fetch_sub(self.1, Ordering::Relaxed);
    }
}

/// What one connection weighs on its thread, and a session a device
/// opened: enough that every connection made on the side goes to a
/// thread with no session on it while there is one.
const CONNECTION: usize = 1;
const SESSION: usize = 1 << 16;

struct Slot {
    runtime: std::sync::OnceLock<tokio::runtime::Runtime>,
    /// What is on this thread now, by weight.
    load: AtomicUsize,
}

/// The most threads a device that connects out spreads its connections
/// over: one each for this many open at once.
pub const CLIENT_THREADS: usize = 8;

static POOL: [Slot; CLIENT_THREADS] = [const {
    Slot {
        runtime: std::sync::OnceLock::new(),
        load: AtomicUsize::new(0),
    }
}; CLIENT_THREADS];

/// How many callers of a host share a thread before the next thread is
/// used. A viewer at 576p and 60 frames a second is about one point of a
/// fast core's time on its thread, and one at 1080p and 120 several
/// times that: four of those leave a slow core room, and eight on one
/// thread might not.
pub const HOST_SHARE: usize = 4;

/// How many threads a host puts its callers on, at most: half the
/// processors, four at most.
pub fn host_threads() -> usize {
    static THREADS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *THREADS.get_or_init(|| {
        let wanted = std::env::var("PACE_QUIC_THREADS")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get() / 2));
        wanted.clamp(1, 4)
    })
}

fn pool_runtime(slot: usize) -> &'static tokio::runtime::Runtime {
    POOL[slot].runtime.get_or_init(|| {
        let worker = std::sync::Once::new();
        // One worker of the multi-threaded kind, not the current-thread
        // kind: it needs no thread of the caller's to drive it, and
        // `block_in_place` stays allowed.
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name(format!("pace-quic-{slot}"))
            // Its log lines are written by another thread (`log`).
            .on_thread_start(move || {
                log::queue_on_this_thread();
                // The runtime starts its worker first; those after it are
                // for slow work.
                let mut first = false;
                worker.call_once(|| first = true);
                if first {
                    frame_path::raise(frame_path::Work::Picture);
                } else {
                    frame_path::usual();
                }
            })
            .enable_all()
            .build()
            .expect("a QUIC thread starts")
    })
}

thread_local! {
    /// Where the next task quinn spawns from this thread goes, in place
    /// of its endpoint's own thread ([`QuicThread::steer`]).
    static STEERED: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

impl QuicThread {
    /// The thread with the fewest connections among the first `among`,
    /// the first of equals, with one more counted on it from now until
    /// every clone of this is dropped.
    fn pick(among: usize, weight: usize) -> Self {
        let among = among.clamp(1, POOL.len());
        // Two callers at once may choose the same thread: they share it.
        let slot = (0..among)
            .min_by_key(|slot| POOL[*slot].load.load(Ordering::Relaxed))
            .expect("at least one thread");
        Self::on(slot, weight)
    }

    fn on(slot: usize, weight: usize) -> Self {
        POOL[slot].load.fetch_add(weight, Ordering::Relaxed);
        Self {
            held: Arc::new(Held(slot, weight)),
        }
    }

    /// The first thread among the first `among` with fewer than `share`
    /// connections on it, or the one with the fewest when all are full.
    fn pick_filling(among: usize, share: usize) -> Self {
        let among = among.clamp(1, POOL.len());
        match (0..among).find(|slot| POOL[*slot].load.load(Ordering::Relaxed) < share) {
            Some(slot) => Self::on(slot, CONNECTION),
            None => Self::pick(among, CONNECTION),
        }
    }

    /// As [`QuicThread::pick_filling`], leaving out `away` where there is
    /// another thread to choose.
    fn pick_away(among: usize, share: usize, away: usize) -> Self {
        let among = among.clamp(1, POOL.len());
        let others = || (0..among).filter(|slot| *slot != away);
        if among == 1 {
            return Self::pick_filling(among, share);
        }
        let load = |slot: &usize| POOL[*slot].load.load(Ordering::Relaxed);
        let slot = others()
            .find(|slot| load(slot) < share)
            .or_else(|| others().min_by_key(load))
            .expect("another thread");
        Self::on(slot, CONNECTION)
    }

    /// A thread for a session this device opens, its own while there
    /// are threads to go round: run the session on it
    /// ([`QuicThread::spawn`]) and every connection it makes is there
    /// too ([`connect`]).
    pub fn for_session() -> Self {
        Self::pick(CLIENT_THREADS, SESSION)
    }

    /// The QUIC thread the caller is running on, if it is on one.
    fn current() -> Option<Self> {
        let now = tokio::runtime::Handle::try_current().ok()?.id();
        (0..POOL.len())
            .find(|slot| {
                POOL[*slot]
                    .runtime
                    .get()
                    .is_some_and(|runtime| runtime.handle().id() == now)
            })
            .map(|slot| Self::on(slot, CONNECTION))
    }

    fn slot(&self) -> usize {
        self.held.0
    }

    /// Runs `task` on this thread: a session, beside its connection.
    pub fn spawn<F>(&self, task: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        pool_runtime(self.slot()).spawn(task)
    }

    /// Has the connection `accept` makes run on this thread and not its
    /// endpoint's: quinn starts a connection's task from inside the call
    /// that makes the connection (`Incoming::accept`), on the endpoint's
    /// runtime, which is [`OnQuicThread`] and looks here. Returns where
    /// the connection is: this thread, or the endpoint's own if quinn
    /// started nothing during the call (a later version might not), so
    /// that a session is never put on a thread its connection is not on.
    fn steer<T>(self, home: usize, accept: impl FnOnce() -> T) -> (T, Self) {
        STEERED.set(Some(self.slot()));
        let made = accept();
        match STEERED.take() {
            None => (made, self),
            Some(_) => (made, Self::on(home, CONNECTION)),
        }
    }
}

/// A browser's connection, closed when this is dropped unless it was
/// handed on (set to `None`): a connection whose streams a task still
/// holds is never closed by quinn on its own.
struct Unhanded(Option<quinn::Connection>);

impl Drop for Unhanded {
    fn drop(&mut self) {
        if let Some(conn) = self.0.take() {
            conn.close(web::h3::code::NO_ERROR.into(), b"");
        }
    }
}

impl fmt::Debug for QuicThread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "pace-quic-{}", self.slot())
    }
}

/// Waits for `thread` to end where waiting holds nothing up: on a
/// blocking thread of the runtime the caller is in, or right here when
/// it is in none. For the `Drop` of anything that owns a thread and is
/// dropped by a session's task, which must not wait
/// ([`QuicThread`]).
pub fn join_elsewhere(thread: std::thread::JoinHandle<()>) {
    elsewhere(move || {
        let _ = thread.join();
    });
}

/// Runs `slow` where it holds nothing up, as [`join_elsewhere`] does.
pub fn elsewhere(slow: impl FnOnce() + Send + 'static) {
    match tokio::runtime::Handle::try_current() {
        Ok(runtime) => drop(runtime.spawn_blocking(slow)),
        Err(_) => slow(),
    }
}

/// Runs `write` on a thread kept for it, after every one given before
/// it: for something remembered in a small file, changed in memory by
/// a caller that cannot wait for the disk (a session's task, or one
/// that holds a lock a session's task takes) and written behind it.
pub fn write_behind(write: impl FnOnce() + Send + 'static) {
    type Write = Box<dyn FnOnce() + Send>;
    static WRITES: std::sync::OnceLock<Option<std::sync::mpsc::Sender<Write>>> =
        std::sync::OnceLock::new();
    let writes = WRITES.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Write>();
        std::thread::Builder::new()
            .name("pace-write-behind".into())
            .spawn(move || {
                for write in rx {
                    write();
                }
            })
            .ok()
            .map(|_| tx)
    });
    let write: Write = Box::new(write);
    match writes {
        Some(writes) => {
            if let Err(unsent) = writes.send(write) {
                (unsent.0)();
            }
        }
        // No thread to be had: written here after all.
        None => write(),
    }
}

/// Quinn's tasks, timers and sockets on one of the QUIC threads
/// ([`QuicThread`]), whichever runtime the endpoint was made on or a
/// connection was accepted on: the endpoint's on `home`, and a
/// connection's wherever it was steered.
#[derive(Debug)]
struct OnQuicThread {
    home: usize,
}

impl quinn::Runtime for OnQuicThread {
    fn new_timer(&self, t: std::time::Instant) -> std::pin::Pin<Box<dyn quinn::AsyncTimer>> {
        // A connection's timers are made by its own task: on its thread.
        if tokio::runtime::Handle::try_current().is_ok() {
            return quinn::TokioRuntime.new_timer(t);
        }
        let _on = pool_runtime(self.home).enter();
        quinn::TokioRuntime.new_timer(t)
    }

    fn spawn(&self, future: std::pin::Pin<Box<dyn Future<Output = ()> + Send>>) {
        let slot = STEERED.take().unwrap_or(self.home);
        pool_runtime(slot).spawn(future);
    }

    fn wrap_udp_socket(
        &self,
        sock: std::net::UdpSocket,
    ) -> io::Result<Arc<dyn quinn::AsyncUdpSocket>> {
        let _on = pool_runtime(self.home).enter();
        #[cfg(unix)]
        {
            Ok(Arc::new(mark::Socket::new(sock)?))
        }
        #[cfg(not(unix))]
        {
            #[cfg(windows)]
            let number = mark::flows::number(&sock);
            let socket = quinn::TokioRuntime.wrap_udp_socket(sock)?;
            #[cfg(windows)]
            mark::flows::wrapped(&socket, number);
            Ok(socket)
        }
    }

    fn now(&self) -> std::time::Instant {
        quinn::TokioRuntime.now()
    }
}

/// The thread a host's endpoints are on.
const HOST_HOME: usize = 0;

fn endpoint(
    addr: SocketAddr,
    device: Option<&str>,
    server: Option<(quinn::ServerConfig, &Identity)>,
    home: usize,
) -> Result<quinn::Endpoint, NetError> {
    let (config, server) = match server {
        Some((server, identity)) => (host_endpoint_config(identity), Some(server)),
        None => (quinn::EndpointConfig::default(), None),
    };
    quinn::Endpoint::new(
        config,
        server,
        udp_socket(addr, device)?,
        Arc::new(OnQuicThread { home }),
    )
    .map_err(|e| NetError::Bind(addr, e))
}

/// [`endpoint`], on a port of the built-in node's tailnet address in
/// place of a socket of the system's (`node::RelaySocket`).
fn relay_endpoint(
    socket: node::RelaySocket,
    server: Option<(quinn::ServerConfig, &Identity)>,
    home: usize,
) -> Result<quinn::Endpoint, NetError> {
    let addr = socket.tailnet_addr();
    let (config, server) = match server {
        Some((server, identity)) => (host_endpoint_config(identity), Some(server)),
        None => (quinn::EndpointConfig::default(), None),
    };
    quinn::Endpoint::new_with_abstract_socket(
        config,
        server,
        Arc::new(socket),
        Arc::new(OnQuicThread { home }),
    )
    .map_err(|e| NetError::Bind(addr, e))
}

/// The public key a peer proved in the handshake, for checking a
/// signature it makes inside the connection. `None` when the peer showed
/// no certificate or a key that is not a device key.
pub fn peer_public(conn: &quinn::Connection) -> Option<DevicePublic> {
    let certs = conn
        .peer_identity()?
        .downcast::<Vec<rustls_pki_types::CertificateDer<'static>>>()
        .ok()?;
    DevicePublic::of_certificate(certs.first()?)
}

/// An authenticated connection and the key the peer proved it holds.
pub struct Session {
    pub conn: quinn::Connection,
    pub peer: Fingerprint,
    /// Sets the rate QUIC's congestion window follows; untouched, QUIC
    /// keeps its own controller.
    pub rate: RateHandle,
    /// The thread the connection runs on, where a session over it
    /// belongs.
    pub thread: QuicThread,
}

impl Session {
    fn new(
        conn: quinn::Connection,
        rate: RateHandle,
        thread: QuicThread,
    ) -> Result<Self, NetError> {
        let certs = conn
            .peer_identity()
            .and_then(|id| {
                id.downcast::<Vec<rustls_pki_types::CertificateDer<'static>>>()
                    .ok()
            })
            .ok_or_else(|| tls_err("the peer showed no certificate"))?;
        let cert = certs
            .first()
            .ok_or_else(|| tls_err("the peer showed no certificate"))?;
        Ok(Self {
            peer: Fingerprint::of_certificate(cert).map_err(tls_err)?,
            conn,
            rate,
            thread,
        })
    }
}

/// The TLS and transport for one handshake: the host's certificate and
/// the policy, with `refused` the slot this handshake's own refusal is
/// recorded in.
fn handshake_config(
    provider: &Arc<rustls::crypto::CryptoProvider>,
    certificate: &Arc<OneCertificate>,
    policy: ClientPolicy,
    refused: Arc<Mutex<Option<Fingerprint>>>,
    rate: RateHandle,
    path: Arc<mark::Path>,
    guests: &Guests,
) -> Result<quinn::ServerConfig, NetError> {
    let verifier = pin::PinnedClients {
        policy,
        algorithms: provider.signature_verification_algorithms,
        last_refused: refused,
    };
    let mut tls = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(tls_err)?
        .with_client_cert_verifier(Arc::new(verifier))
        .with_cert_resolver(certificate.clone());
    tls.alpn_protocols = vec![pace_protocol::ALPN.to_vec()];
    let app = Arc::new(QuicServerConfig::try_from(tls).map_err(tls_err)?);
    let (crypto, transport): (Arc<dyn quinn::crypto::ServerConfig>, _) = match guests {
        Guests::None => (app, transport(rate, path)),
        Guests::Apps => (app, guest_transport(rate, path)),
        Guests::AndBrowsers(shown) => {
            // Nothing is asked of a browser in TLS and nothing of this
            // computer is told it there but the one certificate made for
            // browsers. No tickets: every connection checks it again.
            let mut tls = rustls::ServerConfig::builder_with_provider(provider.clone())
                .with_protocol_versions(&[&rustls::version::TLS13])
                .map_err(tls_err)?
                .with_no_client_auth()
                .with_cert_resolver(Arc::new(OneCertificate(shown.clone())));
            tls.alpn_protocols = vec![b"h3".to_vec()];
            tls.send_tls13_tickets = 0;
            let web = Arc::new(QuicServerConfig::try_from(tls).map_err(tls_err)?);
            (
                Arc::new(web::tls::Choice { app, web }),
                guest_transport(rate, path),
            )
        }
    };
    let mut config = quinn::ServerConfig::with_crypto(crypto);
    // This connection's window follows its own session's rate.
    config.transport_config(Arc::new(transport));
    Ok(config)
}

/// Whom a handshake may be with besides a key the policy admits: nobody's
/// business but the guest port's.
enum Guests {
    /// Not a guest port.
    None,
    /// A guest port that answers no browser now.
    Apps,
    /// One that does, showing this.
    AndBrowsers(Arc<rustls::sign::CertifiedKey>),
}

/// Asked about a caller's address before anything of its handshake is
/// read: `Err` with the reason turns it away unanswered.
pub type Gate = Arc<
    dyn Fn(
            SocketAddr,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send>>
        + Send
        + Sync,
>;

/// Longest a caller has to finish its handshake. One round trip does it
/// on a tailnet, and QUIC retries a lost packet several times inside
/// this; a caller that has not finished by then is dropped, so that one
/// that never answers cannot hold a place.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Handshakes a host reads at once from one address, and in all. A
/// handshake is work the host does for a caller that has shown no key
/// yet, so it is counted before anything else: past these, a further
/// caller is turned away with one packet (QUIC's refusal) and costs the
/// host nothing more. Per address as well as in all, so one caller
/// cannot fill the host's share and keep the owner's devices out. An
/// address is counted as `knocks` counts it: an IPv4 address, or an IPv6
/// address's /64, which one machine usually holds whole.
pub const HANDSHAKES_PER_ADDR: usize = 4;
/// Handshakes a host lets run at once, from everyone together.
pub const HANDSHAKES_TOTAL: usize = 64;
/// Handshakes in flight past which a caller first proves it receives
/// packets at its address (QUIC's Retry, one small packet that keeps
/// nothing here) before it takes a place. A caller that put someone
/// else's address on its packets never sees the Retry, so it cannot hold
/// places from addresses that are not its own; below this the Retry's
/// round trip is not spent, and a device connects as fast as it can.
pub const HANDSHAKES_BEFORE_RETRY: usize = HANDSHAKES_TOTAL / 4;

/// Handshakes in flight, counted per address and in all.
#[derive(Default)]
struct Shaking {
    per_addr: Mutex<(std::collections::HashMap<knocks::Source, usize>, usize)>,
}

/// One handshake in flight, counted until dropped.
struct Shake {
    shaking: Arc<Shaking>,
    addr: knocks::Source,
}

impl Drop for Shake {
    fn drop(&mut self) {
        let mut s = self
            .shaking
            .per_addr
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (per_addr, total) = &mut *s;
        *total -= 1;
        if let Some(n) = per_addr.get_mut(&self.addr) {
            *n -= 1;
            if *n == 0 {
                per_addr.remove(&self.addr);
            }
        }
    }
}

impl Shaking {
    fn hold(self: &Arc<Self>, addr: std::net::IpAddr) -> Option<Shake> {
        let addr = knocks::Source::of(addr);
        let mut s = self.per_addr.lock().unwrap_or_else(|e| e.into_inner());
        let (per_addr, total) = &mut *s;
        if *total >= HANDSHAKES_TOTAL
            || per_addr.get(&addr).copied().unwrap_or(0) >= HANDSHAKES_PER_ADDR
        {
            return None;
        }
        *total += 1;
        *per_addr.entry(addr).or_default() += 1;
        Some(Shake {
            shaking: self.clone(),
            addr,
        })
    }

    /// Whether enough handshakes are in flight that a new caller proves
    /// its address first ([`HANDSHAKES_BEFORE_RETRY`]).
    fn busy(&self) -> bool {
        self.per_addr.lock().unwrap_or_else(|e| e.into_inner()).1 >= HANDSHAKES_BEFORE_RETRY
    }
}

/// The certificate and key every handshake shows, built once: a
/// handshake gets a TLS configuration of its own (it needs a refusal slot
/// of its own), and this is the part of it worth keeping.
#[derive(Debug)]
struct OneCertificate(Arc<rustls::sign::CertifiedKey>);

impl rustls::client::ResolvesClientCert for OneCertificate {
    fn resolve(
        &self,
        _root_hint_subjects: &[&[u8]],
        _sigschemes: &[rustls::SignatureScheme],
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        Some(self.0.clone())
    }

    fn has_certs(&self) -> bool {
        true
    }
}

impl rustls::server::ResolvesServerCert for OneCertificate {
    fn resolve(
        &self,
        _hello: rustls::server::ClientHello<'_>,
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        Some(self.0.clone())
    }
}

/// The host side: accepts sessions from keys its policy allows.
///
/// A caller's handshake is read in a task of its own, so that a caller
/// which sends one packet and never answers cannot hold up another
/// caller — or the host's own work, since `pace-host` and `pace join`
/// wait for the next session in the same `select!` as their settings,
/// their stop request and everything else they serve. Handshakes are
/// bounded in number, per address and in time ([`HANDSHAKE_TIMEOUT`]),
/// and each has its own slot for the key its policy refused, so the key
/// reported for a failed handshake is that handshake's own.
pub struct Listener {
    endpoint: quinn::Endpoint,
    provider: Arc<rustls::crypto::CryptoProvider>,
    certificate: Arc<OneCertificate>,
    policy: ClientPolicy,
    shaking: Arc<Shaking>,
    /// Handshakes that finished, waiting to be taken by [`Listener::accept`].
    /// A result waits here rather than in the caller's future, so that
    /// dropping that future (another arm of its `select!` won) loses
    /// nothing. At most [`HANDSHAKES_TOTAL`] wait: past that a handshake's
    /// task waits to hand its result over, still holding its place among
    /// the handshakes, so a server that is slow to take sessions is owed
    /// a bounded number of them and new callers are refused meanwhile.
    done: tokio::sync::Mutex<tokio::sync::mpsc::Receiver<Result<Session, NetError>>>,
    finished: tokio::sync::mpsc::Sender<Result<Session, NetError>>,
    /// Browsers that opened a session, waiting for
    /// [`Listener::accept_browser`] in the same way. Apart from the
    /// sessions above, so that a caller with no key of its own can't be
    /// taken for one that proved one.
    browsers: tokio::sync::Mutex<tokio::sync::mpsc::Receiver<web::Browser>>,
    browser: tokio::sync::mpsc::Sender<web::Browser>,
    /// The guest port's way in for browsers; `None` on every other
    /// listener, which then has no HTTP/3 at all.
    web: Option<Arc<web::Door>>,
    gate: Option<Gate>,
    /// Who has kept failing to prove anything (`knocks`); `None` counts
    /// nobody, for a listener that is not a host's.
    knocks: Option<Arc<knocks::Knocks>>,
}

impl Listener {
    /// Listens at `addr` with this device's key, admitting callers as
    /// `policy` decides.
    pub fn bind(
        addr: SocketAddr,
        identity: &Identity,
        policy: ClientPolicy,
    ) -> Result<Self, NetError> {
        Self::bind_on(addr, None, identity, policy)
    }

    /// Like [`Listener::bind`], and also ties the socket to the network
    /// interface `device` (the tailnet's), where the platform allows it.
    pub fn bind_on(
        addr: SocketAddr,
        device: Option<&str>,
        identity: &Identity,
        policy: ClientPolicy,
    ) -> Result<Self, NetError> {
        Self::on(identity, policy, |server| {
            endpoint(addr, device, Some(server), HOST_HOME)
        })
    }

    /// Like [`Listener::bind`], on a port of the built-in node's tailnet
    /// address (`node::Node::udp`). The same handshake and the same
    /// policy: only the socket under them is the node's.
    pub fn bind_relay(
        socket: node::RelaySocket,
        identity: &Identity,
        policy: ClientPolicy,
    ) -> Result<Self, NetError> {
        Self::on(identity, policy, |server| {
            relay_endpoint(socket, Some(server), HOST_HOME)
        })
    }

    /// A listener on the endpoint `open` makes. There is no listener
    /// without `policy`: every way a host is reached judges the caller's
    /// key with it, in the handshake.
    fn on(
        identity: &Identity,
        policy: ClientPolicy,
        open: impl FnOnce((quinn::ServerConfig, &Identity)) -> Result<quinn::Endpoint, NetError>,
    ) -> Result<Self, NetError> {
        let provider = provider();
        let certificate = Arc::new(OneCertificate(identity.certified()));
        let (finished, done) = tokio::sync::mpsc::channel(HANDSHAKES_TOTAL);
        let (browser, browsers) = tokio::sync::mpsc::channel(HANDSHAKES_TOTAL);
        let listener = Self {
            endpoint: open((
                handshake_config(
                    &provider,
                    &certificate,
                    policy.clone(),
                    Arc::default(),
                    RateHandle::default(),
                    Arc::default(),
                    &Guests::None,
                )?,
                identity,
            ))?,
            provider,
            certificate,
            policy,
            shaking: Arc::default(),
            done: tokio::sync::Mutex::new(done),
            finished,
            browsers: tokio::sync::Mutex::new(browsers),
            browser,
            web: None,
            gate: None,
            knocks: None,
        };
        Ok(listener)
    }

    /// Makes this a guest port: what a caller can have it hold is bounded
    /// as for a stranger, and browsers are answered too while `web` says
    /// so ([`web::Door`]).
    pub fn with_guests(mut self, web: Arc<web::Door>) -> Self {
        self.web = Some(web);
        self
    }

    /// Asks `gate` about every caller's address before its handshake is
    /// read, and turns away unanswered (`Incoming::ignore`) one it refuses:
    /// for a host that runs as the system account, so that a caller
    /// Tailscale does not vouch for has nothing of its TLS parsed there.
    pub fn with_gate(mut self, gate: Gate) -> Self {
        self.gate = Some(gate);
        self
    }

    /// Holds callers to `knocks`: a key this listener's policy refuses is
    /// a strike against its address, and a barred address is heard only
    /// now and then.
    pub fn with_knocks(mut self, knocks: Arc<knocks::Knocks>) -> Self {
        self.knocks = Some(knocks);
        self
    }

    /// Where it listens.
    pub fn local_addr(&self) -> SocketAddr {
        self.endpoint
            .local_addr()
            .expect("a bound endpoint has an address")
    }

    /// Waits for the next viewer. `None` once the listener is closed; an
    /// `Err` is one failed handshake and the listener keeps going.
    ///
    /// Nothing here waits for a caller: a new caller's handshake is
    /// started in a task of its own and this returns the handshakes that
    /// have finished, so one caller cannot delay another, nor the work
    /// its caller does in the same `select!`. Dropping this future loses
    /// nothing: a handshake that finishes meanwhile waits to be taken.
    pub async fn accept(&self) -> Option<Result<Session, NetError>> {
        let mut done = self.done.lock().await;
        loop {
            tokio::select! {
                // A finished handshake first, so a busy port cannot
                // starve the sessions that are ready.
                biased;
                finished = done.recv() => return finished,
                incoming = self.endpoint.accept() => self.start_handshake(incoming?),
            }
        }
    }

    /// The next browser that opened a session at this guest port. Never
    /// ends on a listener that is none.
    pub async fn accept_browser(&self) -> web::Browser {
        match self.browsers.lock().await.recv().await {
            Some(browser) => browser,
            // `self` holds a sender.
            None => std::future::pending().await,
        }
    }

    /// Reads one caller's handshake, in a task of its own: the gate (where
    /// there is one) before anything of its TLS is parsed, then the
    /// handshake, bounded in time, with a refusal slot of its own. The
    /// result goes to [`Listener::accept`].
    fn start_handshake(&self, incoming: quinn::Incoming) {
        let from = incoming.remote_address();
        if let Some(knocks) = &self.knocks
            && knocks.barred(from.ip())
        {
            // First that the address is really the caller's: a Retry is
            // one small packet and keeps nothing here, and someone using
            // another's address on its packets never answers it, so it
            // cannot spend that address's try.
            if !incoming.remote_address_validated() {
                if let Err(e) = incoming.retry() {
                    e.into_incoming().ignore();
                }
                return;
            }
            if !knocks.wicket(from.ip()) {
                tracing::debug!(%from, "refused a handshake: this address is barred for now");
                incoming.refuse();
                return;
            }
        }
        // Under pressure a caller proves its address before it takes a
        // place, so places are held only by callers that receive at the
        // address they send from.
        if !incoming.remote_address_validated() && self.shaking.busy() {
            if let Err(e) = incoming.retry() {
                e.into_incoming().ignore();
            }
            return;
        }
        let Some(shake) = self.shaking.hold(from.ip()) else {
            // Past the host's share for this address: QUIC's own refusal,
            // one packet, and nothing of the caller's TLS is read.
            tracing::debug!(%from, "refused a handshake: too many from this address at once");
            incoming.refuse();
            return;
        };
        // Its own refusal slot, so the key reported for this handshake is
        // this handshake's own and not another's that overlapped it.
        let refused: Arc<Mutex<Option<Fingerprint>>> = Arc::default();
        let rate = RateHandle::default();
        let path = Arc::<mark::Path>::default();
        let (gate, finished) = (self.gate.clone(), self.finished.clone());
        let browser = self.browser.clone();
        let knocks = self.knocks.clone();
        let web = self.web.clone();
        let (provider, certificate, policy) = (
            self.provider.clone(),
            self.certificate.clone(),
            self.policy.clone(),
        );
        tokio::spawn(async move {
            let _shake = shake;
            // Before anything of the caller's is read or anything is made
            // for it.
            if let Some(gate) = gate
                && let Err(why) = gate(from).await
            {
                incoming.ignore();
                let _ = finished
                    .send(Err(NetError::Refused(format!(
                        "turned {from} away before its handshake: {why}"
                    ))))
                    .await;
                return;
            }
            // Read once for this handshake: what a browser is shown, and
            // whether one is answered at all.
            let shown = web
                .as_ref()
                .map(|door| (door.clone(), door.shown(exchange::now_secs())));
            let config = match handshake_config(
                &provider,
                &certificate,
                policy,
                refused.clone(),
                rate.clone(),
                path.clone(),
                &match &shown {
                    None => Guests::None,
                    Some((_, None)) => Guests::Apps,
                    Some((_, Some((certificate, _)))) => Guests::AndBrowsers(certificate.clone()),
                },
            ) {
                Ok(config) => config,
                Err(e) => {
                    incoming.ignore();
                    // Said if there is room to say it; never waited for.
                    let _ = finished.try_send(Err(e));
                    return;
                }
            };
            // On the first thread with room, from the handshake on. A
            // guest port's callers have proved nothing yet: kept off the
            // thread the owner's own streams start on, where there are
            // others.
            let thread = if web.is_some() {
                QuicThread::pick_away(host_threads(), HOST_SHARE, HOST_HOME)
            } else {
                QuicThread::pick_filling(host_threads(), HOST_SHARE)
            };
            let (connecting, thread) =
                thread.steer(HOST_HOME, || incoming.accept_with(Arc::new(config)));
            let connecting = match connecting {
                Ok(connecting) => connecting,
                Err(e) => {
                    let _ = finished.send(Err(NetError::Lost(e))).await;
                    return;
                }
            };
            let strike = |ip| {
                if let Some(knocks) = &knocks {
                    knocks.strike(ip);
                }
            };
            match tokio::time::timeout(HANDSHAKE_TIMEOUT, connecting).await {
                Ok(Ok(conn)) if web::tls::is_web(&conn) => {
                    // Closed on every way out but one: handed on.
                    let mut unhanded = Unhanded(Some(conn.clone()));
                    // Its certificate's setup was offered, so it is here.
                    let Some((door, Some((_, certificate)))) = shown else {
                        return;
                    };
                    // What a browser fails at here needs no invite to do,
                    // so it is counted at the guest port alone, never
                    // against the fleet's (`knocks::guest_port`).
                    let guest_port = knocks::guest_port();
                    if guest_port.barred(from.ip()) && !guest_port.wicket(from.ip()) {
                        tracing::debug!(%from, "refused a browser: this address is barred here for now");
                        return;
                    }
                    // None when as many are here as are held: the browser
                    // is told so (`session::open`).
                    let place = door.place(from.ip());
                    let opened = tokio::time::timeout(
                        HANDSHAKE_TIMEOUT,
                        web::session::open(&conn, door, certificate, place),
                    )
                    .await;
                    match opened {
                        Ok(Ok(web)) => {
                            path.authenticated(conn.remote_address());
                            let conn = Conn::web(conn, web);
                            if browser
                                .send(web::Browser { conn, rate, thread })
                                .await
                                .is_ok()
                            {
                                unhanded.0 = None;
                            }
                        }
                        Ok(Err(web::session::Unopened { e, strike: struck })) => {
                            if struck {
                                guest_port.strike(from.ip());
                            }
                            tracing::debug!(%from, "{e}");
                        }
                        Err(_) => {
                            guest_port.strike(from.ip());
                            tracing::debug!(%from, "a browser opened no session in time");
                        }
                    }
                }
                Ok(Ok(conn)) => {
                    path.authenticated(conn.remote_address());
                    let _ = finished.send(Session::new(conn, rate, thread)).await;
                }
                Ok(Err(e)) => {
                    let refused = refused.lock().unwrap_or_else(|e| e.into_inner()).take();
                    // Refused for its key, after it had answered this
                    // host's packets: the address is its own.
                    if refused.is_some() {
                        strike(from.ip());
                    }
                    let _ = finished
                        .send(Err(match refused {
                            Some(fp) => NetError::KeyRefused(fp),
                            None => NetError::Lost(e),
                        }))
                        .await;
                }
                // A caller that sends a packet and never answers is
                // dropped without a word to whoever is serving: it has
                // shown no key, and saying so for every such packet
                // would be a line of log per packet.
                Err(_) => {
                    tracing::debug!(
                        %from,
                        "a caller did not finish its handshake within {}s",
                        HANDSHAKE_TIMEOUT.as_secs()
                    );
                }
            }
        });
    }

    /// Stops listening; connections already open go on.
    pub fn close(&self) {
        self.close_with(b"host stopping");
    }

    /// Closes every connection with code 0 and `reason`.
    pub fn close_with(&self, reason: &[u8]) {
        self.endpoint.close(0u32.into(), reason);
    }

    /// Closes every connection with code 0 and `reason`, then waits, half a
    /// second at most, for the closes to leave. A process that exits right
    /// after `close` may never send them, and its viewers then learn of the
    /// end only at their idle timeout.
    pub async fn close_and_wait(&self, reason: &[u8]) {
        self.endpoint.close(0u32.into(), reason);
        let _ = tokio::time::timeout(Duration::from_millis(500), self.endpoint.wait_idle()).await;
    }
}

/// The viewer side: connects to a host and checks its key against `trust`.
pub async fn connect(
    addr: SocketAddr,
    identity: &Identity,
    trust: ServerTrust,
) -> Result<Session, NetError> {
    connect_heard(addr, identity, trust, None).await
}

/// Like [`connect`], and gives up with `Unreachable` when nothing has come
/// back from the host within `heard`: a computer that is off, asleep or
/// out of reach is said to be so then, not when the connection's idle
/// timeout ends it.
pub async fn connect_within(
    addr: SocketAddr,
    identity: &Identity,
    trust: ServerTrust,
    heard: Duration,
) -> Result<Session, NetError> {
    connect_heard(addr, identity, trust, Some(heard)).await
}

/// Like [`connect`], and gives up with `Unreachable` when nothing has come
/// back from the host within `heard` (`reconnect::attempt`).
async fn connect_heard(
    addr: SocketAddr,
    identity: &Identity,
    trust: ServerTrust,
    heard: Option<Duration>,
) -> Result<Session, NetError> {
    // A tailnet address is reached through the built-in node where that
    // is this machine's Tailscale: the system has no route to it.
    let relay = match tailnet::built_in() {
        Some(node) if reach::is_tailnet(addr.ip()) => {
            Some(node.udp(0).await.map_err(|e| NetError::Bind(addr, e))?)
        }
        _ => None,
    };
    connect_on(relay, addr, identity, trust, heard).await
}

/// [`connect`] over a relay socket in place of one of the system's: what
/// a connection through the built-in node is. The same handshake, and the
/// same check of the host's key against `trust`.
#[doc(hidden)]
pub async fn connect_through(
    relay: node::RelaySocket,
    addr: SocketAddr,
    identity: &Identity,
    trust: ServerTrust,
) -> Result<Session, NetError> {
    connect_on(Some(relay), addr, identity, trust, None).await
}

async fn connect_on(
    relay: Option<node::RelaySocket>,
    addr: SocketAddr,
    identity: &Identity,
    trust: ServerTrust,
    heard: Option<Duration>,
) -> Result<Session, NetError> {
    let provider = provider();
    let verifier = pin::PinnedServer {
        trust: trust.clone(),
        algorithms: provider.signature_verification_algorithms,
    };
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(tls_err)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_client_cert_resolver(Arc::new(OneCertificate(identity.certified())));
    tls.alpn_protocols = vec![pace_protocol::ALPN.to_vec()];
    let mut config =
        quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls).map_err(tls_err)?));
    let rate = RateHandle::default();
    let path = Arc::<mark::Path>::default();
    config.transport_config(Arc::new(transport(rate.clone(), path.clone())));

    let local: SocketAddr = if addr.is_ipv6() {
        "[::]:0".parse().unwrap()
    } else {
        "0.0.0.0:0".parse().unwrap()
    };
    // On the thread of the session that is connecting, when one is; a
    // connection made on the side goes where the least is.
    let thread =
        QuicThread::current().unwrap_or_else(|| QuicThread::pick(CLIENT_THREADS, CONNECTION));
    let endpoint = match relay {
        Some(socket) => relay_endpoint(socket, None, thread.slot())?,
        None => endpoint(local, None, None, thread.slot())?,
    };
    let mut connecting = endpoint
        .connect_with(config, addr, "paceremote")
        .map_err(tls_err)?;
    // The handshake data is there once the host's first answer is.
    if let Some(heard) = heard
        && tokio::time::timeout(heard, connecting.handshake_data())
            .await
            .is_err()
    {
        return Err(NetError::Unreachable(addr));
    }
    match connecting.await {
        Ok(conn) => {
            path.authenticated(conn.remote_address());
            Session::new(conn, rate, thread)
        }
        Err(quinn::ConnectionError::TimedOut) => Err(NetError::Unreachable(addr)),
        Err(e) => Err(match trust {
            ServerTrust::Pinned(expected) if is_tls_alert(&e) => {
                NetError::HostKeyChanged { addr, expected }
            }
            _ => NetError::Lost(e),
        }),
    }
}

/// Turns a connection error seen after the handshake into the honest
/// message when the cause was the host refusing this device's key. In
/// TLS 1.3 a client finishes its handshake before the server has judged the
/// client's certificate, so the refusal arrives as a later close.
pub fn explain(error: quinn::ConnectionError, own: Fingerprint) -> NetError {
    if is_tls_alert(&error) {
        return NetError::KeyRefused(own);
    }
    match error {
        // The host couldn't read this device: it says its own version.
        quinn::ConnectionError::ApplicationClosed(close)
            if close.error_code == pace_protocol::control::CLOSE_OTHER_BUILD.into() =>
        {
            NetError::OtherBuild {
                theirs: Some(
                    pace_protocol::text::shown_within(&String::from_utf8_lossy(&close.reason), 64)
                        .into_owned(),
                )
                .filter(|v| !v.is_empty()),
                detail: String::new(),
            }
        }
        // A close with a reason is the peer's decision, not a lost link.
        quinn::ConnectionError::ApplicationClosed(close) if !close.reason.is_empty() => {
            NetError::Refused(String::from_utf8_lossy(&close.reason).into_owned())
        }
        other => NetError::Lost(other),
    }
}

fn is_tls_alert(error: &quinn::ConnectionError) -> bool {
    // QUIC carries TLS alerts as transport error codes 0x0100 to 0x01ff.
    let code = match error {
        quinn::ConnectionError::TransportError(e) => u64::from(e.code),
        quinn::ConnectionError::ConnectionClosed(close) => u64::from(close.error_code),
        _ => return false,
    };
    (0x100..0x200).contains(&code)
}

/// A join's refusal as the command line says it: what the other side
/// said, and what to do. The apps word it for their own side
/// (`pace_client`'s join words).
fn join_refused_words(why: pace_protocol::control::JoinRefusal, detail: &str) -> String {
    use pace_protocol::control::JoinRefusal::*;
    match why {
        WrongCode => "that code didn't match the one the other device shows: check it, and type \
                      the code it shows now (each code works once)"
            .into(),
        CodeSpent => "three wrong codes were tried, so that code no longer works: start again \
                      for a new one"
            .into(),
        NotWaiting => "the device at that code isn't waiting for one: check the code against \
                       the one the other device shows now"
            .into(),
        Declined => "the admin device didn't approve it: its person chose Cancel".into(),
        KeyLocked => "the admin device couldn't unlock its fleet key, so nothing was added: try \
                      again and confirm it's you there"
            .into(),
        KeyNotKept if detail.is_empty() => {
            format!("{}. The same code still works", join::KEY_NOT_KEPT)
        }
        KeyNotKept => format!(
            "{}: {}. The same code still works",
            join::KEY_NOT_KEPT,
            pace_protocol::text::shown(detail)
        ),
    }
}

/// What a connection that ended with `error` is called. A host that is
/// not taking connections says so with QUIC's refusal: it is busy with as
/// many handshakes as it reads at once, stopping or starting, and that is
/// not a lost connection.
fn lost_words(error: &quinn::ConnectionError) -> &'static str {
    if reconnect::not_taking(error) {
        "the computer isn't taking new connections right now: it is busy with other callers, \
         or stopping or starting. Try again in a few seconds"
    } else {
        "the connection was lost"
    }
}

/// Writes one control message.
pub async fn send_control(stream: &mut quinn::SendStream, msg: &Control) -> Result<(), NetError> {
    stream
        .write_all(&msg.encode())
        .await
        .map_err(|e| NetError::Control(e.to_string()))
}

/// Reads one control message. `Ok(None)` when the peer closed the stream
/// cleanly between messages.
pub async fn recv_control(stream: &mut quinn::RecvStream) -> Result<Option<Control>, NetError> {
    recv_control_within(stream, pace_protocol::control::MAX_MESSAGE).await
}

/// [`recv_control`] for a peer that has proved nothing yet: a message over
/// `most` bytes is refused by its length, before any room is made for it.
pub async fn recv_control_within(
    stream: &mut quinn::RecvStream,
    most: usize,
) -> Result<Option<Control>, NetError> {
    let mut prefix = [0u8; 4];
    match stream.read_exact(&mut prefix).await {
        Ok(()) => {}
        Err(quinn::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(quinn::ReadExactError::ReadError(quinn::ReadError::ConnectionLost(e))) => {
            return Err(NetError::Lost(e));
        }
        Err(e) => return Err(NetError::Control(e.to_string())),
    }
    let length = Control::body_len(prefix)?;
    if length > most {
        return Err(ControlError::TooLarge(length).into());
    }
    let mut body = vec![0u8; length];
    stream
        .read_exact(&mut body)
        .await
        .map_err(|e| NetError::Control(e.to_string()))?;
    Ok(Some(Control::decode_body(&body)?))
}

/// Whether `$PACE_NO_AUDIO` asks for no sound: the host then sends none
/// and the viewer plays none, as with `--no-audio`. For test runs on a
/// machine someone is using, where the host would record what it plays
/// and the viewer would play it back through the same speakers.
pub fn audio_off_by_environment() -> bool {
    std::env::var_os("PACE_NO_AUDIO").is_some_and(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two builds that can't read each other end in words that say which
    /// to update, never a refusal or a lost link: what a computer could not
    /// read closes with `CLOSE_OTHER_BUILD` and its version, and what this
    /// device could not read is the same failure.
    #[test]
    fn another_build_is_told_apart() {
        let own: Fingerprint = format!("sha256:{}", "ab".repeat(32)).parse().unwrap();
        let close = |code: u32, reason: &'static [u8]| {
            quinn::ConnectionError::ApplicationClosed(quinn::ApplicationClose {
                error_code: code.into(),
                reason: reason.into(),
            })
        };
        let said = explain(
            close(
                pace_protocol::control::CLOSE_OTHER_BUILD,
                b"0.1.0-nightly.20261124.1",
            ),
            own,
        );
        assert!(
            matches!(&said, NetError::OtherBuild { theirs: Some(v), .. } if v == "0.1.0-nightly.20261124.1"),
            "{said:?}"
        );
        // Any other code with a reason stays the computer's decision.
        assert!(matches!(
            explain(close(4, b"why"), own),
            NetError::Refused(_)
        ));
        // A message this device can't read.
        let unread = Control::decode_body(br#"{"type":"a_message_from_a_later_build"}"#)
            .expect_err("unknown");
        assert!(matches!(
            NetError::from(unread),
            NetError::OtherBuild { theirs: None, .. }
        ));
    }

    /// How many handshakes a host reads at once, per address and in all.
    /// A handshake is work done for a caller that has shown no key, and
    /// one that sends a packet and never answers holds its place until
    /// the timeout, so the count is the only thing between a host and a
    /// caller that keeps sending packets.
    #[test]
    fn handshakes_are_bounded_per_address_and_in_all() {
        let shaking: Arc<Shaking> = Arc::default();
        let one: std::net::IpAddr = "100.64.0.2".parse().unwrap();
        let owner: std::net::IpAddr = "100.64.0.9".parse().unwrap();

        let held: Vec<Shake> = (0..HANDSHAKES_PER_ADDR)
            .map(|_| shaking.hold(one).expect("room for this address"))
            .collect();
        assert!(shaking.hold(one).is_none(), "past its share");
        // The owner's own device, at its own address, still gets in.
        assert!(shaking.hold(owner).is_some());
        drop(held);
        assert!(shaking.hold(one).is_some(), "room again once they end");

        // One machine's IPv6 /64 is one caller, however many of its
        // addresses it sends from.
        let shaking: Arc<Shaking> = Arc::default();
        let held: Vec<Shake> = (0..HANDSHAKES_PER_ADDR)
            .map(|n| {
                let each: std::net::IpAddr = format!("2001:db8:1:2::{}", n + 1).parse().unwrap();
                shaking.hold(each).expect("room for this /64")
            })
            .collect();
        assert!(
            shaking
                .hold("2001:db8:1:2::ffff".parse().unwrap())
                .is_none()
        );
        assert!(shaking.hold("2001:db8:1:3::1".parse().unwrap()).is_some());
        drop(held);

        // And every address together is bounded.
        let shaking: Arc<Shaking> = Arc::default();
        let mut many = Vec::new();
        for n in 0..HANDSHAKES_TOTAL {
            let each: std::net::IpAddr = format!("100.64.{}.{}", n / 256, n % 256).parse().unwrap();
            many.push(shaking.hold(each).expect("room in all"));
        }
        let another: std::net::IpAddr = "100.65.0.1".parse().unwrap();
        assert!(shaking.hold(another).is_none());
        many.pop();
        assert!(shaking.hold(another).is_some());
    }
}
