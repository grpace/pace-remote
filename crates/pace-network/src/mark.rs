//! How this program's packets ask to be treated by the networks they
//! cross: as interactive video, ahead of bulk traffic.
//!
//! **The mark.** One value everywhere, "real-time interactive" (CS4 in RFC
//! 4594, which a game's or a shared screen's stream is by its own
//! description there). Wi-Fi puts it in the video access category (RFC
//! 8325), at this machine's radio and at an access point that forwards the
//! packet to a phone. AF41, the usual mark for video calls, is in the same
//! category, but Linux reads its bits as "bulk" when it picks a queue
//! (`rt_tos2priority`), so it would go last where CS4 goes with the rest.
//!
//! **Everything on a connection carries it.** Video, sound and input share
//! one QUIC connection, and often one packet. Marks that differed between
//! packets of one connection would put them in different queues, where they
//! overtake each other, and both QUIC and the stream's own recovery take
//! three packets overtaken for a loss. So sound and input travel with the
//! video, never behind it, and a file dropped on a session does too: it is
//! ordered behind them inside the connection and shares its one rate. The
//! terminal and its file transfers are SSH, on sockets of their own, and
//! are not marked.
//!
//! **How, on each system.**
//! - Linux, Android: in each packet's control message, beside ECN. Set on
//!   the socket it would have no effect: quinn sends ECN as a control
//!   message holding the whole traffic class byte, which the kernel uses in
//!   place of the socket's.
//! - macOS, iOS: the same, for the network's sake, and the socket's
//!   service type, from which Apple's systems choose the Wi-Fi category.
//! - Windows: a flow of its quality-of-service API per peer, which is the
//!   only way a program may set the mark there. Windows chooses the value
//!   (CS5 for video, the same category).
//!
//! **A network that drops marked packets costs a wait, not the
//! connection.** Every handshake goes unmarked. Then the mark is on trial:
//! when nothing has been acknowledged for [`SILENT`] the packets go
//! unmarked, and if the mark was never seen to get through, they stay
//! so for that address ([`Path`]). Each end finds out in turn: two or
//! three seconds, once. A network that only clears or
//! rewrites the mark is as if it had not been set. ECN has quinn's own
//! check for a network that mangles it.
//!
//! Through the Tailscale app the mark goes no further than the tunnel:
//! what crosses the network is Tailscale's own packet, which it does not
//! mark. The built-in node marks its own (`go/tailnet/node/mark.go`).

use crate::lock::Locked;
use quinn::congestion::{Controller, ControllerFactory};
use std::{
    any::Any,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};

/// CS4, in the upper six bits of the traffic class byte. ECN has the
/// lower two.
#[cfg(any(unix, test))]
const CLASS: u8 = 32 << 2;

/// How long data may go unacknowledged before the packets go unmarked, and
/// how long after marking began an acknowledgment proves that marked
/// packets arrive (one sooner may be for what went before).
const SILENT: Duration = Duration::from_secs(1);
/// Packets sent into that silence, at least: one lost on an idle
/// connection says nothing.
const SILENT_PACKETS: u32 = 4;
/// How long an address is remembered as one marked packets do not reach.
const REFUSED_FOR: Duration = Duration::from_secs(600);
/// How many such addresses are remembered.
const REFUSED_MOST: usize = 32;
/// Smaller packets may be acknowledgments, which nothing answers, and do
/// not start the wait for one. They count once it has begun: QUIC's probes
/// into a silence are as small.
const ANSWERED: u64 = 50;

/// The peers whose packets are marked now, one entry for each connection.
static MARKED: RwLock<Vec<SocketAddr>> = RwLock::new(Vec::new());
static REFUSED: Mutex<Vec<(IpAddr, Instant)>> = Mutex::new(Vec::new());

#[cfg(unix)]
fn marked(peer: &SocketAddr) -> bool {
    MARKED
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .contains(peer)
}

fn mark(peer: SocketAddr) {
    MARKED.write().unwrap_or_else(|e| e.into_inner()).push(peer);
    #[cfg(windows)]
    flows::add(peer);
}

fn unmark(peer: SocketAddr) {
    let mut marked = MARKED.write().unwrap_or_else(|e| e.into_inner());
    if let Some(at) = marked.iter().position(|p| *p == peer) {
        marked.swap_remove(at);
    }
    #[cfg(windows)]
    if !marked.contains(&peer) {
        flows::remove(peer);
    }
}

/// What a connection's marks do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    On,
    Off,
}

/// Whether one connection's packets are marked, decided from what is sent
/// and what is acknowledged.
#[derive(Debug, Default)]
struct Trial {
    /// The connection is authenticated: marking may begin.
    open: bool,
    /// Since when they are marked.
    marked: Option<Instant>,
    /// Marked packets were seen to arrive, since marking last began.
    proven: bool,
    /// The network does not carry marked packets.
    refused: bool,
    /// When the oldest packet still waiting for an acknowledgment went.
    waiting: Option<Instant>,
    sent: u32,
}

impl Trial {
    fn sent(&mut self, now: Instant, bytes: u64) -> Option<Turn> {
        if self.waiting.is_none() && bytes >= ANSWERED {
            self.waiting = Some(now);
        }
        let since = self.waiting?;
        self.sent = self.sent.saturating_add(1);
        if self.marked.is_none()
            || self.sent < SILENT_PACKETS
            || now.saturating_duration_since(since) < SILENT
        {
            return None;
        }
        self.marked = None;
        self.refused = !self.proven;
        Some(Turn::Off)
    }

    fn acked(&mut self, now: Instant) -> Option<Turn> {
        (self.waiting, self.sent) = (None, 0);
        match self.marked {
            Some(since) => {
                self.proven |= now.saturating_duration_since(since) >= SILENT;
                None
            }
            None if self.open && !self.refused => {
                (self.marked, self.proven) = (Some(now), false);
                Some(Turn::On)
            }
            None => None,
        }
    }
}

/// One connection's marks. Its packets go unmarked until
/// [`Path::authenticated`], and again once the connection is gone.
#[derive(Debug, Default)]
pub(crate) struct Path {
    on: Mutex<(Trial, Option<SocketAddr>)>,
}

impl Path {
    /// The handshake is done: marking begins with the peer's next
    /// acknowledgment.
    pub(crate) fn authenticated(&self, peer: SocketAddr) {
        let refused = {
            let mut refused = REFUSED.locked();
            refused.retain(|(_, at)| at.elapsed() < REFUSED_FOR);
            refused.iter().any(|(ip, _)| *ip == peer.ip())
        };
        let mut on = self.on.locked();
        on.0.open = true;
        on.0.refused = refused;
        on.1 = Some(peer);
    }

    fn look(&self, turn: impl FnOnce(&mut Trial) -> Option<Turn>) {
        let mut on = self.on.locked();
        let turned = turn(&mut on.0);
        let (Some(turned), Some(peer)) = (turned, on.1) else {
            return;
        };
        match turned {
            Turn::On => mark(peer),
            Turn::Off => {
                unmark(peer);
                if on.0.refused {
                    tracing::info!(
                        "nothing marked as video got through to {peer}: sending unmarked"
                    );
                    let mut refused = REFUSED.locked();
                    if refused.len() >= REFUSED_MOST {
                        refused.remove(0);
                    }
                    refused.push((peer.ip(), Instant::now()));
                }
            }
        }
    }
}

impl Drop for Path {
    fn drop(&mut self) {
        let on = self.on.locked();
        if let (Some(_), Some(peer)) = (on.0.marked, on.1) {
            unmark(peer);
        }
    }
}

/// `inner`'s controllers, with what they hear also told to `path`: a
/// connection's controller knows what is sent and acknowledged, and goes
/// when the connection does.
pub(crate) fn watching(
    inner: Arc<dyn ControllerFactory + Send + Sync>,
    path: Arc<Path>,
) -> Arc<dyn ControllerFactory + Send + Sync> {
    Arc::new(Watching { inner, path })
}

struct Watching {
    inner: Arc<dyn ControllerFactory + Send + Sync>,
    path: Arc<Path>,
}

impl ControllerFactory for Watching {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        Box::new(Watched {
            inner: self.inner.clone().build(now, mtu),
            path: self.path.clone(),
        })
    }
}

struct Watched {
    inner: Box<dyn Controller>,
    path: Arc<Path>,
}

impl Controller for Watched {
    fn on_sent(&mut self, now: Instant, bytes: u64, last_packet_number: u64) {
        self.path.look(|trial| trial.sent(now, bytes));
        self.inner.on_sent(now, bytes, last_packet_number);
    }

    fn on_ack(
        &mut self,
        now: Instant,
        sent: Instant,
        bytes: u64,
        app_limited: bool,
        rtt: &quinn_proto::RttEstimator,
    ) {
        self.inner.on_ack(now, sent, bytes, app_limited, rtt);
    }

    fn on_end_acks(
        &mut self,
        now: Instant,
        in_flight: u64,
        app_limited: bool,
        largest_packet_num_acked: Option<u64>,
    ) {
        self.path.look(|trial| trial.acked(now));
        self.inner
            .on_end_acks(now, in_flight, app_limited, largest_packet_num_acked);
    }

    fn on_congestion_event(
        &mut self,
        now: Instant,
        sent: Instant,
        is_persistent_congestion: bool,
        lost_bytes: u64,
    ) {
        self.inner
            .on_congestion_event(now, sent, is_persistent_congestion, lost_bytes);
    }

    fn on_mtu_update(&mut self, new_mtu: u16) {
        self.inner.on_mtu_update(new_mtu);
    }

    fn window(&self) -> u64 {
        self.inner.window()
    }

    fn metrics(&self) -> quinn_proto::congestion::ControllerMetrics {
        self.inner.metrics()
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(Self {
            inner: self.inner.clone_box(),
            path: self.path.clone(),
        })
    }

    fn initial_window(&self) -> u64 {
        self.inner.initial_window()
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self.inner.into_any()
    }
}

/// Tells Apple's systems what the socket carries: "responsive multimedia
/// audio/video ... e.g. screen sharing" (`sys/socket.h`). It chooses the
/// Wi-Fi category, on this device's side of the air only.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn service_type(socket: &socket2::Socket) {
    use std::os::fd::AsRawFd;
    const SO_NET_SERVICE_TYPE: libc::c_int = 0x1116;
    let screen_sharing: libc::c_int = 5; // NET_SERVICE_TYPE_RV
    // SAFETY: a live socket, and an int that outlives the call with its
    // size. A refusal leaves the socket as it was.
    unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            SO_NET_SERVICE_TYPE,
            (&raw const screen_sharing).cast(),
            size_of::<libc::c_int>() as libc::socklen_t,
        );
    }
}

#[cfg(unix)]
pub(crate) use socket::Socket;

#[cfg(unix)]
mod socket {
    use super::{CLASS, marked};
    use std::{
        io,
        net::{IpAddr, SocketAddr},
        os::fd::AsRawFd,
        pin::Pin,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        task::{Context, Poll, ready},
    };
    use tokio::io::Interest;

    /// A system socket that sends to marked peers with the mark, and is
    /// quinn's own in everything else.
    #[derive(Debug)]
    pub(crate) struct Socket {
        io: tokio::net::UdpSocket,
        inner: quinn::udp::UdpSocketState,
        /// The system refused a marked packet and took the same one
        /// unmarked: it is not asked again.
        refused: AtomicBool,
    }

    impl Socket {
        /// Call it inside the runtime that is to drive the socket.
        pub(crate) fn new(socket: std::net::UdpSocket) -> io::Result<Self> {
            Ok(Self {
                inner: quinn::udp::UdpSocketState::new((&socket).into())?,
                io: tokio::net::UdpSocket::from_std(socket)?,
                refused: AtomicBool::new(false),
            })
        }
    }

    impl quinn::AsyncUdpSocket for Socket {
        fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn quinn::UdpPoller>> {
            Box::pin(Writable(self))
        }

        fn try_send(&self, transmit: &quinn::udp::Transmit) -> io::Result<()> {
            let with_mark = !self.refused.load(Ordering::Relaxed) && marked(&transmit.destination);
            self.io.try_io(Interest::WRITABLE, || {
                let mut refused = false;
                if with_mark {
                    match send(&self.io, transmit) {
                        Ok(()) => return Ok(()),
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Err(e),
                        Err(e) => {
                            refused = matches!(
                                e.raw_os_error(),
                                Some(libc::EPERM | libc::EACCES | libc::EINVAL)
                            );
                        }
                    }
                }
                // Quinn's own send knows which errors pass, and gives up
                // segmentation where a driver cannot do it.
                let segments = self.inner.max_gso_segments();
                let sent = self.inner.try_send((&self.io).into(), transmit);
                if refused && sent.is_ok() && segments == self.inner.max_gso_segments() {
                    self.refused.store(true, Ordering::Relaxed);
                }
                match sent {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => Err(e),
                    // As any network may, this one lost the packet.
                    _ => Ok(()),
                }
            })
        }

        fn poll_recv(
            &self,
            cx: &mut Context,
            bufs: &mut [io::IoSliceMut<'_>],
            meta: &mut [quinn::udp::RecvMeta],
        ) -> Poll<io::Result<usize>> {
            loop {
                ready!(self.io.poll_recv_ready(cx))?;
                if let Ok(got) = self.io.try_io(Interest::READABLE, || {
                    self.inner.recv((&self.io).into(), bufs, meta)
                }) {
                    return Poll::Ready(Ok(got));
                }
            }
        }

        fn local_addr(&self) -> io::Result<SocketAddr> {
            self.io.local_addr()
        }

        fn may_fragment(&self) -> bool {
            self.inner.may_fragment()
        }

        fn max_transmit_segments(&self) -> usize {
            self.inner.max_gso_segments()
        }

        fn max_receive_segments(&self) -> usize {
            self.inner.gro_segments()
        }
    }

    #[derive(Debug)]
    struct Writable(Arc<Socket>);

    impl quinn::UdpPoller for Writable {
        fn poll_writable(self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
            self.0.io.poll_send_ready(cx)
        }
    }

    /// Room for the three messages below, aligned as they must be.
    #[repr(C, align(8))]
    struct Control([u8; 128]);

    /// Sends `transmit` as quinn does (`quinn-udp`'s `prepare_msg`), with
    /// the mark beside ECN in the traffic class byte.
    fn send(io: &tokio::net::UdpSocket, transmit: &quinn::udp::Transmit) -> io::Result<()> {
        let to = socket2::SockAddr::from(transmit.destination);
        let mut data = libc::iovec {
            iov_base: transmit.contents.as_ptr().cast_mut().cast(),
            iov_len: transmit.contents.len(),
        };
        let mut control = Control([0; 128]);
        // SAFETY: all zeros is a valid msghdr: no name, no data.
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_name = to.as_ptr().cast_mut().cast();
        msg.msg_namelen = to.len();
        msg.msg_iov = &mut data;
        msg.msg_iovlen = 1;
        msg.msg_control = control.0.as_mut_ptr().cast();

        let class = libc::c_int::from(CLASS | transmit.ecn.map_or(0, |ecn| ecn as u8));
        let mut used = if transmit.destination.is_ipv4() {
            put(&mut control, 0, libc::IPPROTO_IP, libc::IP_TOS, class)
        } else {
            put(
                &mut control,
                0,
                libc::IPPROTO_IPV6,
                libc::IPV6_TCLASS,
                class,
            )
        };
        // Several datagrams in one call, which only these take.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if let Some(size) = transmit
            .segment_size
            .filter(|size| *size < transmit.contents.len())
        {
            const UDP_SEGMENT: libc::c_int = 103;
            used = put(&mut control, used, libc::SOL_UDP, UDP_SEGMENT, size as u16);
        }
        used = match transmit.src_ip {
            #[cfg(any(target_os = "linux", target_os = "android"))]
            Some(IpAddr::V4(ip)) => {
                let from = libc::in_pktinfo {
                    ipi_ifindex: 0,
                    ipi_spec_dst: libc::in_addr {
                        s_addr: u32::from_ne_bytes(ip.octets()),
                    },
                    ipi_addr: libc::in_addr { s_addr: 0 },
                };
                put(&mut control, used, libc::IPPROTO_IP, libc::IP_PKTINFO, from)
            }
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            Some(IpAddr::V4(ip)) => {
                let from = libc::in_addr {
                    s_addr: u32::from_ne_bytes(ip.octets()),
                };
                let kind = libc::IP_RECVDSTADDR;
                put(&mut control, used, libc::IPPROTO_IP, kind, from)
            }
            Some(IpAddr::V6(ip)) => {
                let from = libc::in6_pktinfo {
                    ipi6_ifindex: 0,
                    ipi6_addr: libc::in6_addr {
                        s6_addr: ip.octets(),
                    },
                };
                let kind = libc::IPV6_PKTINFO;
                put(&mut control, used, libc::IPPROTO_IPV6, kind, from)
            }
            None => used,
        };
        msg.msg_controllen = used as _;
        loop {
            // SAFETY: every pointer in `msg` is to a local, or to
            // `transmit`'s bytes, all of which outlive the call; sendmsg
            // writes to none of them.
            if unsafe { libc::sendmsg(io.as_raw_fd(), &msg, 0) } >= 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }

    /// Writes one control message at `at` and returns where the next goes.
    fn put<T: Copy>(
        control: &mut Control,
        at: usize,
        level: libc::c_int,
        kind: libc::c_int,
        value: T,
    ) -> usize {
        // SAFETY: arithmetic on a size.
        let (len, space) = unsafe {
            (
                libc::CMSG_LEN(size_of::<T>() as _) as usize,
                libc::CMSG_SPACE(size_of::<T>() as _) as usize,
            )
        };
        assert!(at + space <= control.0.len());
        // SAFETY: `space` bytes from `at` are inside the buffer (above),
        // `at` is a sum of CMSG_SPACE and the buffer aligned for a header,
        // and the value is written unaligned.
        unsafe {
            let head = control.0.as_mut_ptr().add(at).cast::<libc::cmsghdr>();
            (*head).cmsg_level = level;
            (*head).cmsg_type = kind;
            (*head).cmsg_len = len as _;
            libc::CMSG_DATA(head).cast::<T>().write_unaligned(value);
        }
        at + space
    }
}

/// Windows' quality-of-service flows (qWAVE): the mark there, which no
/// socket option sets. Every call goes to a system service and may take a
/// while, so all are made on the thread `write_behind` keeps.
#[cfg(windows)]
pub mod flows {
    use std::{
        net::SocketAddr,
        os::windows::io::{AsRawSocket, RawSocket},
        sync::{Arc, Mutex, OnceLock, Weak},
    };
    use windows::{
        Win32::{
            Foundation::HANDLE,
            Networking::WinSock::SOCKADDR,
            System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        },
        core::{BOOL, s, w},
    };

    /// `QOSTrafficTypeAudioVideo`.
    const AUDIO_VIDEO: i32 = 3;
    /// `QOS_NON_ADAPTIVE_FLOW`: the mark alone, and no probing of the
    /// path with packets of Windows' own.
    const NON_ADAPTIVE: u32 = 2;

    #[repr(C)]
    struct Version {
        major: u16,
        minor: u16,
    }
    type Create = unsafe extern "system" fn(*const Version, *mut HANDLE) -> BOOL;
    type Add =
        unsafe extern "system" fn(HANDLE, usize, *const SOCKADDR, i32, u32, *mut u32) -> BOOL;
    type Remove = unsafe extern "system" fn(HANDLE, usize, u32, u32) -> BOOL;

    struct Qwave {
        handle: HANDLE,
        add: Add,
        remove: Remove,
    }
    // SAFETY: qWAVE's handle may be used from any thread.
    unsafe impl Send for Qwave {}
    // SAFETY: as above.
    unsafe impl Sync for Qwave {}

    /// The library is asked for by name when it is first needed: Windows
    /// Server has it only as a feature someone added, and a program that
    /// named it as an import would not start there.
    fn qwave() -> Result<&'static Qwave, String> {
        static QWAVE: OnceLock<Result<Qwave, String>> = OnceLock::new();
        let opened = QWAVE.get_or_init(|| {
            let missing = |e: windows::core::Error| e.message();
            // SAFETY: a system library by its fixed name, from the system
            // folder alone; the functions have the types qos2.h gives
            // them, and the out-pointers are to locals.
            unsafe {
                let library = LoadLibraryExW(w!("qwave.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                    .map_err(missing)?;
                let find = |name| {
                    GetProcAddress(library, name)
                        .ok_or_else(|| windows::core::Error::from_thread().message())
                };
                let create: Create = std::mem::transmute(find(s!("QOSCreateHandle"))?);
                let add: Add = std::mem::transmute(find(s!("QOSAddSocketToFlow"))?);
                let remove: Remove = std::mem::transmute(find(s!("QOSRemoveSocketFromFlow"))?);
                let mut handle = HANDLE::default();
                create(&Version { major: 1, minor: 0 }, &mut handle)
                    .ok()
                    .map_err(missing)?;
                Ok(Qwave {
                    handle,
                    add,
                    remove,
                })
            }
        });
        opened.as_ref().map_err(Clone::clone)
    }

    /// Whether Windows can mark packets here, or its reason it cannot.
    pub fn available() -> Result<(), String> {
        qwave().map(|_| ())
    }

    type Shared = dyn quinn::AsyncUdpSocket;
    /// Quinn's sockets still in use. A socket's number is only its own
    /// while it is open, which the strong half says.
    static SOCKETS: Mutex<Vec<(Weak<Shared>, RawSocket)>> = Mutex::new(Vec::new());
    static FLOWS: Mutex<Vec<Flow>> = Mutex::new(Vec::new());

    /// What one socket sends to one peer, by Windows' number for it.
    struct Flow {
        peer: SocketAddr,
        socket: Weak<Shared>,
        number: RawSocket,
        id: u32,
    }

    /// The number of a socket about to be wrapped.
    pub(crate) fn number(socket: &std::net::UdpSocket) -> RawSocket {
        socket.as_raw_socket()
    }

    pub(crate) fn wrapped(socket: &Arc<Shared>, number: RawSocket) {
        let mut sockets = SOCKETS.lock().unwrap_or_else(|e| e.into_inner());
        sockets.retain(|(s, _)| s.strong_count() > 0);
        sockets.push((Arc::downgrade(socket), number));
    }

    /// Marks what every socket here that can reach `peer` sends to it. A
    /// connection does not say which socket it is on; the others send
    /// nothing there, and their flow marks nothing.
    pub(super) fn add(peer: SocketAddr) {
        crate::write_behind(move || {
            let qwave = match qwave() {
                Ok(qwave) => qwave,
                Err(why) => {
                    tracing::debug!("packets go unmarked: {why}");
                    return;
                }
            };
            let sockets: Vec<_> = SOCKETS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .filter_map(|(s, number)| Some((s.upgrade()?, *number)))
                .collect();
            let to = socket2::SockAddr::from(peer);
            for (socket, number) in sockets {
                if socket
                    .local_addr()
                    .is_ok_and(|at| at.is_ipv4() != peer.is_ipv4())
                {
                    continue;
                }
                let mut id = 0u32;
                // SAFETY: `socket` keeps the number's socket open across the
                // call, `to` is a whole address and `id` a local set to 0,
                // as a new flow asks.
                let added = unsafe {
                    (qwave.add)(
                        qwave.handle,
                        number as usize,
                        to.as_ptr().cast(),
                        AUDIO_VIDEO,
                        NON_ADAPTIVE,
                        &mut id,
                    )
                };
                if let Err(e) = added.ok() {
                    tracing::debug!("packets to {peer} go unmarked: {}", e.message());
                    continue;
                }
                FLOWS.lock().unwrap_or_else(|e| e.into_inner()).push(Flow {
                    peer,
                    socket: Arc::downgrade(&socket),
                    number,
                    id,
                });
            }
        });
    }

    pub(super) fn remove(peer: SocketAddr) {
        crate::write_behind(move || {
            let Ok(qwave) = qwave() else {
                return;
            };
            let gone: Vec<_> = {
                let mut flows = FLOWS.lock().unwrap_or_else(|e| e.into_inner());
                flows.extract_if(.., |flow| flow.peer == peer).collect()
            };
            for flow in gone {
                // A socket that closed took its flows with it.
                if let Some(_open) = flow.socket.upgrade() {
                    // SAFETY: the socket is open, held by `_open`.
                    let _ =
                        unsafe { (qwave.remove)(qwave.handle, flow.number as usize, flow.id, 0) };
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A connection has to outlive a network that drops what is marked,
    /// and nobody would see why it did not.
    #[test]
    fn a_network_that_drops_marks_is_sent_none_and_an_outage_ends_them_only_for_itself() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        // A frame, and then QUIC's probes, which are a few bytes each.
        let silence = |trial: &mut Trial, from: u64| {
            (0..=10).find_map(|n| {
                let bytes = if n == 0 { 1200 } else { 36 };
                trial
                    .sent(at(from + n * 100), bytes)
                    .map(|turn| (n * 100, turn))
            })
        };

        let mut trial = Trial::default();
        assert_eq!(trial.acked(at(0)), None, "the handshake goes unmarked");
        trial.open = true;
        assert_eq!(trial.acked(at(10)), Some(Turn::On));
        // What was on its way before the mark is still acknowledged.
        assert_eq!(trial.acked(at(30)), None);
        assert_eq!(silence(&mut trial, 40), Some((1000, Turn::Off)));
        assert_eq!(trial.acked(at(1100)), None, "it is not tried again");

        let mut trial = Trial {
            open: true,
            ..Trial::default()
        };
        assert_eq!(trial.acked(at(0)), Some(Turn::On));
        assert_eq!(trial.acked(at(5000)), None);
        assert_eq!(silence(&mut trial, 5000), Some((1000, Turn::Off)));
        assert_eq!(trial.acked(at(9000)), Some(Turn::On), "an outage ended");
    }
}
