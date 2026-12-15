//! Reconnecting, as both viewers do it: the desktop viewer (`pace-viewer`)
//! and the phone app's library (`pace-client`). What one attempt may
//! take, how long to wait between attempts, and what cuts a wait short.
//!
//! A wait between attempts exists to spare a host that is down, never to
//! make a person wait for a link that is back. So an attempt that hears
//! nothing gives up after a second and the next starts at once (a fresh
//! handshake, rather than one whose retransmissions have slowed down), and
//! a wait ends early when this computer wakes from sleep, when the
//! operating system says its network changed, or when the person presses a
//! key or moves the pointer.

use crate::{Identity, NetError, ServerTrust, Session};
use std::{
    net::SocketAddr,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

/// How long an attempt waits to hear anything from the host. A host that
/// is up answers a handshake within a round trip; one that has not by now
/// is most likely unreachable, and the next attempt's first packet goes out
/// sooner than this one's next retransmission would.
pub const ANSWER: Duration = Duration::from_secs(1);

/// How long a whole attempt may take, handshake and all, and how long every
/// third unanswered attempt in a row waits for an answer: enough for a slow,
/// distant path whose round trip is longer than `ANSWER`.
pub const ATTEMPT: Duration = Duration::from_secs(3);

/// A session that lasted this long before it dropped counts as having
/// worked: the next drop starts the backoff from the beginning.
pub const STABLE: Duration = Duration::from_secs(10);

/// Unanswered attempts follow one another for this long; after it, one
/// every `SLOW_PROBE`, and the events above still try at once. A laptop
/// left offline does not send a handshake every second for hours.
const KEEP_PROBING: Duration = Duration::from_secs(60);
const SLOW_PROBE: Duration = Duration::from_secs(5);

/// The pause before an attempt that follows an unanswered one.
const NEXT_PROBE: Duration = Duration::from_millis(250);

/// Least time between the starts of two attempts that a person's input or
/// a network change asked for, so a stream of either does not become a
/// stream of handshakes.
pub const NUDGE_GAP: Duration = Duration::from_secs(1);

/// A wall clock this far ahead of the monotonic one, between two looks a
/// second apart, means the computer slept.
const SLEEP_SIGN: Duration = Duration::from_secs(5);

/// How long to wait before attempt `n` of a run that keeps failing with an
/// answer (the host refused, or closed at once): the first at once, since
/// the attempt is itself the cheapest way to learn whether the link is
/// back, then longer, up to ten seconds, so a host that is failing is not
/// hammered. Until 2026-11-19 the first waited 250 ms.
fn backoff(n: u32) -> Duration {
    match n {
        0 | 1 => Duration::ZERO,
        n => Duration::from_secs((1u64 << (n - 2).min(4)).min(10)),
    }
}

/// The attempts since a session dropped.
#[derive(Debug, Default)]
pub struct Attempts {
    /// Every attempt since the drop, for the person to see.
    attempt: u32,
    /// Attempts that failed with an answer, for the backoff.
    answered: u32,
    /// Unanswered attempts in a row, and since when.
    unanswered: u32,
    unanswered_since: Option<Instant>,
}

impl Attempts {
    /// A session was welcomed and lasted `lasted`.
    pub fn worked(&mut self, lasted: Duration) {
        self.unanswered = 0;
        self.unanswered_since = None;
        if lasted >= STABLE {
            self.attempt = 0;
            self.answered = 0;
        }
    }

    /// Whether the next connection is a reconnect.
    pub fn reconnecting(&self) -> bool {
        self.attempt > 0
    }

    /// How long the next attempt waits to hear from the host.
    pub fn patience(&self) -> Duration {
        if self.unanswered % 3 == 2 {
            ATTEMPT
        } else {
            ANSWER
        }
    }

    /// An attempt (or the session) ended and another follows: its number,
    /// and the wait before it.
    pub fn failed(&mut self, how: Failure) -> (u32, Duration) {
        self.attempt += 1;
        let wait = if how == Failure::NoAnswer {
            self.unanswered += 1;
            let since = *self.unanswered_since.get_or_insert_with(Instant::now);
            if since.elapsed() < KEEP_PROBING {
                NEXT_PROBE
            } else {
                SLOW_PROBE
            }
        } else {
            self.unanswered = 0;
            self.unanswered_since = None;
            self.answered += 1;
            backoff(self.answered)
        };
        (self.attempt, wait)
    }
}

/// How a connection or an attempt ended, for the wait before the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Nothing was heard from the host (`attempt` gave up).
    NoAnswer,
    /// Anything else: a timeout, a close, a reset.
    Other,
}

/// Whether a connection was refused because the host is not taking new
/// ones right now: it is stopping (for a restart, most often), still
/// starting, or busy with as many handshakes as it reads at once. Worth
/// trying again as soon as an unanswered attempt is.
pub fn not_taking(error: &quinn::ConnectionError) -> bool {
    matches!(error, quinn::ConnectionError::ConnectionClosed(close)
        if close.error_code == quinn::TransportErrorCode::CONNECTION_REFUSED)
}

/// An attempt that heard nothing from the host in its time.
#[derive(Debug)]
pub struct NoAnswer;

/// One reconnect attempt: like [`crate::connect`], but it gives up when
/// the host has not answered within `patience` (`Attempts::patience`), and
/// when the whole handshake has not finished within `ATTEMPT`.
pub async fn attempt(
    addr: SocketAddr,
    identity: &Identity,
    trust: ServerTrust,
    patience: Duration,
) -> Result<Result<Session, NetError>, NoAnswer> {
    match tokio::time::timeout(
        ATTEMPT,
        crate::connect_heard(addr, identity, trust, Some(patience)),
    )
    .await
    {
        Ok(Err(NetError::Unreachable(_))) | Err(_) => Err(NoAnswer),
        Ok(result) => Ok(result),
    }
}

/// Notices that this computer slept: its wall clock ran ahead of its
/// monotonic clock, which stops during sleep on Linux and macOS. Windows'
/// monotonic clock may run on through sleep; there, QUIC's own timers see
/// the time pass and give up on a dead connection at once instead.
#[derive(Debug)]
pub struct SleepWatch {
    wall: SystemTime,
    mono: Instant,
}

impl Default for SleepWatch {
    fn default() -> Self {
        Self {
            wall: SystemTime::now(),
            mono: Instant::now(),
        }
    }
}

impl SleepWatch {
    /// How long the computer slept since the last look, when it did. Look
    /// about once a second.
    pub fn slept(&mut self) -> Option<Duration> {
        let (wall, mono) = (SystemTime::now(), Instant::now());
        let wall_gap = wall.duration_since(self.wall).unwrap_or_default();
        let mono_gap = mono.duration_since(self.mono);
        (self.wall, self.mono) = (wall, mono);
        let ahead = wall_gap.saturating_sub(mono_gap);
        (ahead >= SLEEP_SIGN).then_some(ahead)
    }
}

/// Why a wait was cut short, or a session looked at again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nudge {
    /// This computer woke after sleeping this long.
    Woke(Duration),
    /// The operating system said the network changed.
    NetworkChanged,
}

/// The events that make an attempt worth trying now: waking from sleep and
/// network changes. One per waiting task.
pub struct Nudges {
    sleep: SleepWatch,
    tick: tokio::time::Interval,
    network: u64,
}

impl Default for Nudges {
    fn default() -> Self {
        Self::new()
    }
}

impl Nudges {
    /// No nudge yet.
    pub fn new() -> Self {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        Self {
            sleep: SleepWatch::default(),
            tick,
            network: watch_network(),
        }
    }

    /// Forgets what happened before now: a wait starts from here.
    pub fn reset(&mut self) {
        self.sleep = SleepWatch::default();
        self.network = NETWORK.load(Ordering::Relaxed);
    }

    /// Waits for the next nudge: a network change at once, a wake from
    /// sleep within a second. Cancel-safe.
    pub async fn next(&mut self) -> Nudge {
        loop {
            tokio::select! {
                _ = self.tick.tick() => {}
                () = NETWORK_NEWS.notified() => {}
            }
            if let Some(slept) = self.sleep.slept() {
                return Nudge::Woke(slept);
            }
            let now = NETWORK.load(Ordering::Relaxed);
            if now != self.network {
                self.network = now;
                return Nudge::NetworkChanged;
            }
        }
    }
}

/// Changes the operating system reported, counted, and news of the next.
static NETWORK: AtomicU64 = AtomicU64::new(0);
static NETWORK_NEWS: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Says this computer's network changed: called by the watcher below, and
/// by an app that hears it from its platform (on the iPhone and iPad,
/// `NWPathMonitor`, through `pace-client`).
pub fn network_changed() {
    NETWORK.fetch_add(1, Ordering::Relaxed);
    NETWORK_NEWS.notify_waiters();
}

/// Starts the operating system's watch on the network, once per process,
/// and returns the count of changes so far.
fn watch_network() -> u64 {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        if let Err(e) = os::watch() {
            tracing::debug!("network changes are not watched: {e}");
        }
    });
    NETWORK.load(Ordering::Relaxed)
}

#[cfg(target_os = "linux")]
mod os {
    use std::io;

    /// A route netlink socket on the groups that say a link went up or
    /// down, or an address or route came or went, read on a thread of its
    /// own. Every message counts as a change; the readers rate-limit.
    pub fn watch() -> io::Result<()> {
        // SAFETY: plain socket calls on a descriptor this function owns;
        // the address is a zeroed `sockaddr_nl` of the size passed.
        let fd = unsafe {
            let fd = libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                libc::NETLINK_ROUTE,
            );
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut addr: libc::sockaddr_nl = std::mem::zeroed();
            addr.nl_family = libc::AF_NETLINK as u16;
            addr.nl_groups = (libc::RTMGRP_LINK
                | libc::RTMGRP_IPV4_IFADDR
                | libc::RTMGRP_IPV6_IFADDR
                | libc::RTMGRP_IPV4_ROUTE
                | libc::RTMGRP_IPV6_ROUTE) as u32;
            let bound = libc::bind(
                fd,
                (&raw const addr).cast(),
                std::mem::size_of::<libc::sockaddr_nl>() as u32,
            );
            if bound < 0 {
                let e = io::Error::last_os_error();
                libc::close(fd);
                return Err(e);
            }
            fd
        };
        std::thread::Builder::new()
            .name("network-watch".into())
            .spawn(move || {
                let mut buf = vec![0u8; 16 << 10];
                loop {
                    // SAFETY: reads into a buffer of the length given.
                    let n = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
                    if n > 0 {
                        super::network_changed();
                    } else if n < 0 {
                        let e = io::Error::last_os_error();
                        // ENOBUFS: messages were lost, which is a change too.
                        if e.raw_os_error() == Some(libc::ENOBUFS) {
                            super::network_changed();
                        } else if e.kind() != io::ErrorKind::Interrupted {
                            tracing::debug!("the network watch stopped: {e}");
                            return;
                        }
                    }
                }
            })?;
        Ok(())
    }
}

#[cfg(windows)]
mod os {
    use std::io;
    use windows::Win32::{
        Foundation::{HANDLE, NO_ERROR},
        NetworkManagement::IpHelper::{
            MIB_IPINTERFACE_ROW, MIB_NOTIFICATION_TYPE, NotifyIpInterfaceChange,
        },
        Networking::WinSock::AF_UNSPEC,
    };

    unsafe extern "system" fn changed(
        _context: *const core::ffi::c_void,
        _row: *const MIB_IPINTERFACE_ROW,
        _kind: MIB_NOTIFICATION_TYPE,
    ) {
        super::network_changed();
    }

    /// Windows calls `changed` on a thread of its own whenever an IP
    /// interface is added, removed or changes. The registration lasts for
    /// the life of the process.
    pub fn watch() -> io::Result<()> {
        let mut handle = HANDLE::default();
        // SAFETY: the callback is a plain function that touches only an
        // atomic, and the handle outlives the call (it is never canceled).
        let result =
            unsafe { NotifyIpInterfaceChange(AF_UNSPEC, Some(changed), None, false, &mut handle) };
        if result == NO_ERROR {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(result.0 as i32))
        }
    }
}

#[cfg(target_os = "macos")]
mod os {
    use std::io;

    /// A routing socket, read on a thread of its own: the kernel writes a
    /// message on it for every route, address and interface change. The
    /// entries it makes for each neighbor it talks to (ARP and neighbor
    /// discovery, cloned from a network's route) come and go all the time
    /// and are not the network changing, so they are skipped; everything
    /// else counts. The readers rate-limit.
    pub fn watch() -> io::Result<()> {
        // SAFETY: a plain socket call; the descriptor is this function's.
        let fd = unsafe { libc::socket(libc::PF_ROUTE, libc::SOCK_RAW, libc::AF_UNSPEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        std::thread::Builder::new()
            .name("network-watch".into())
            .spawn(move || {
                let mut buf = vec![0u8; 16 << 10];
                loop {
                    // SAFETY: reads into a buffer of the length given.
                    let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
                    if n < 0 {
                        let e = io::Error::last_os_error();
                        if e.kind() != io::ErrorKind::Interrupted {
                            tracing::debug!("the network watch stopped: {e}");
                            return;
                        }
                        continue;
                    }
                    if changes(&buf[..n as usize]) {
                        super::network_changed();
                    }
                }
            })?;
        Ok(())
    }

    /// Whether one read of the routing socket says the network changed.
    /// Each read holds one message, which starts with its length, version
    /// and type in the same places for every kind.
    fn changes(message: &[u8]) -> bool {
        // rtm_msglen (2 bytes), rtm_version, rtm_type.
        let Some(&kind) = message.get(3) else {
            return false;
        };
        let kind = kind as libc::c_int;
        match kind {
            libc::RTM_NEWADDR | libc::RTM_DELADDR | libc::RTM_IFINFO => true,
            libc::RTM_ADD | libc::RTM_DELETE | libc::RTM_CHANGE => {
                if message.len() < std::mem::size_of::<libc::rt_msghdr>() {
                    return true;
                }
                // SAFETY: the buffer holds at least a whole header; read
                // unaligned, as a byte buffer has no alignment.
                let header =
                    unsafe { std::ptr::read_unaligned(message.as_ptr().cast::<libc::rt_msghdr>()) };
                header.rtm_flags & (libc::RTF_WASCLONED | libc::RTF_LLINFO) == 0
            }
            _ => false,
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod os {
    /// The iPhone and iPad hear of changes from the app (`NWPathMonitor`,
    /// through `pace-client`), which calls `network_changed`.
    pub fn watch() -> std::io::Result<()> {
        Ok(())
    }
}
