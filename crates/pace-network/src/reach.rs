//! The ways a computer is reached, and what each one asks of a caller.
//!
//! Every way ends in the same handshake: mutually authenticated TLS in
//! which each side proves a device key, and a host admits only a key its
//! fleet's signed roster lists. That is the lock, and no way opens without
//! it: a [`crate::Listener`] cannot be made without the policy that
//! judges keys, and every listener a host opens is given the same one.
//!
//! What differs is what else a host can know about a caller:
//!
//! - over the tailnet, Tailscale says whose device it is (`WhoIs`), through
//!   the Tailscale app or through the node built into Pace Remote;
//! - on the local network, only that its address is a local one;
//! - open to the internet, nothing.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// How a computer is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Way {
    /// Over the tailnet, through the Tailscale app on this machine.
    Tailscale,
    /// Over the tailnet, through the node built into Pace Remote.
    BuiltIn,
    /// On the local network.
    Lan,
    /// On a port open to the internet.
    Open,
    /// On an address someone named (`--listen`): this machine itself, or
    /// a test's.
    Given,
}

/// What a host asks about a caller, beside the key it proved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asks {
    /// Tailscale, whether this is a device of the host's own user.
    Tailscale,
    /// That it calls from an address of a local network.
    LocalAddress,
    /// Nothing more: the key is the whole check.
    Nothing,
}

impl Way {
    /// What a host asks about a caller that arrives this way. The key is
    /// not in this list because no answer here can stand in for it.
    pub fn asks(self) -> Asks {
        match self {
            Self::Tailscale | Self::BuiltIn => Asks::Tailscale,
            Self::Lan => Asks::LocalAddress,
            Self::Open | Self::Given => Asks::Nothing,
        }
    }

    /// The way's name, where it labels something.
    pub fn label(self) -> &'static str {
        match self {
            Self::Tailscale => "Tailscale",
            // One label for either: which Tailscale carries it is the
            // device's own business, and a card said one, then the other.
            Self::BuiltIn => "Tailscale",
            Self::Lan => "Local Network",
            Self::Open => "Internet",
            Self::Given => "This Computer",
        }
    }

    /// The way's name in a sentence: "reached over …".
    pub fn words(self) -> &'static str {
        match self {
            Self::Tailscale => "Tailscale",
            Self::BuiltIn => "the built-in Tailscale",
            Self::Lan => "the local network",
            Self::Open => "the internet",
            Self::Given => "this computer",
        }
    }

    /// A word for files and `--json`.
    pub fn id(self) -> &'static str {
        match self {
            Self::Tailscale => "tailscale",
            Self::BuiltIn => "built-in",
            Self::Lan => "lan",
            Self::Open => "open",
            Self::Given => "given",
        }
    }
}

/// Every listener a host has open, heard as one: a session comes with
/// the way it arrived, which decides what else is asked about its caller
/// ([`Way::asks`]). Its key was judged in the handshake, by the policy its
/// listener was made with.
///
/// One can be added or closed while the rest go on ([`Listeners::add`],
/// [`Listeners::close_at`]), so that a change to one way in leaves the
/// sessions on the others alone.
pub struct Listeners {
    open: std::sync::Mutex<Vec<OpenListener>>,
    /// Handed to each listener's task. Let go by [`Listeners::close`], so
    /// that [`Listeners::accept`] ends when the last of them does.
    tx: std::sync::Mutex<Option<tokio::sync::mpsc::Sender<Heard>>>,
    heard: tokio::sync::Mutex<tokio::sync::mpsc::Receiver<Heard>>,
    /// Browsers, from the listeners of a guest port alone.
    browser: tokio::sync::mpsc::Sender<crate::web::Browser>,
    browsers: tokio::sync::Mutex<tokio::sync::mpsc::Receiver<crate::web::Browser>>,
}

struct OpenListener {
    way: Way,
    listener: std::sync::Arc<crate::Listener>,
    task: tokio::task::JoinHandle<()>,
}

/// One handshake's result, and the way its caller came.
pub type Heard = (Way, Result<crate::Session, crate::NetError>);

impl Listeners {
    /// The listeners of each way in.
    pub fn new(listeners: Vec<(Way, crate::Listener)>) -> Self {
        // As many finished handshakes wait here as one listener keeps;
        // past that each listener holds its own, and refuses new callers.
        let (tx, rx) = tokio::sync::mpsc::channel(crate::HANDSHAKES_TOTAL);
        let (browser, browsers) = tokio::sync::mpsc::channel(crate::HANDSHAKES_TOTAL);
        let all = Self {
            open: std::sync::Mutex::default(),
            tx: std::sync::Mutex::new(Some(tx)),
            heard: tokio::sync::Mutex::new(rx),
            browser,
            browsers: tokio::sync::Mutex::new(browsers),
        };
        for (way, listener) in listeners {
            all.add(way, listener);
        }
        all
    }

    /// Starts hearing one more listener.
    pub fn add(&self, way: Way, listener: crate::Listener) {
        let Some(tx) = self
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        else {
            return;
        };
        let listener = std::sync::Arc::new(listener);
        let task = tokio::spawn({
            let (listener, browser) = (listener.clone(), self.browser.clone());
            async move {
                loop {
                    tokio::select! {
                        heard = listener.accept() => {
                            let Some(result) = heard else { return };
                            if tx.send((way, result)).await.is_err() {
                                return;
                            }
                        }
                        arrived = listener.accept_browser() => {
                            if browser.send(arrived).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            }
        });
        self.open
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(OpenListener {
                way,
                listener,
                task,
            });
    }

    /// Closes the listener of `way` at `at`, and with it the connections
    /// that came by it, telling each `reason`. The others go on.
    pub fn close_at(&self, way: Way, at: SocketAddr, reason: &[u8]) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        open.retain(|one| {
            if one.way != way || one.listener.local_addr() != at {
                return true;
            }
            one.listener.close_with(reason);
            one.task.abort();
            false
        });
    }

    /// The next finished handshake from any listener. `None` once every
    /// listener is closed. Dropping this future loses nothing.
    pub async fn accept(&self) -> Option<Heard> {
        self.heard.lock().await.recv().await
    }

    /// The next browser at a guest port, from any listener
    /// ([`crate::Listener::accept_browser`]).
    pub async fn accept_browser(&self) -> crate::web::Browser {
        match self.browsers.lock().await.recv().await {
            Some(browser) => browser,
            // `self` holds a sender.
            None => std::future::pending().await,
        }
    }

    /// Each way that is open, and where.
    pub fn places(&self) -> Vec<(Way, SocketAddr)> {
        self.open
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|one| (one.way, one.listener.local_addr()))
            .collect()
    }

    /// Whether no way is open.
    pub fn is_empty(&self) -> bool {
        self.open
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    /// Stops listening on every way; connections already open go on.
    pub fn close(&self) {
        self.tx.lock().unwrap_or_else(|e| e.into_inner()).take();
        for one in self.open.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            one.listener.close();
        }
    }

    /// Closes every connection with `reason` and gives the closes a
    /// moment to leave ([`crate::Listener::close_and_wait`]).
    pub async fn close_and_wait(&self, reason: &[u8]) {
        self.tx.lock().unwrap_or_else(|e| e.into_inner()).take();
        let open: Vec<_> = self
            .open
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|one| one.listener.clone())
            .collect();
        for listener in open {
            listener.close_and_wait(reason).await;
        }
    }
}

impl Drop for Listeners {
    fn drop(&mut self) {
        for one in self.open.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            one.task.abort();
        }
    }
}

/// This machine on its local networks: where a host listens for them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalNetworks {
    /// Its IPv4 addresses there, each listened on.
    pub v4: Vec<Ipv4Addr>,
    /// Whether it has IPv6 on one. IPv6 is heard on one socket for the
    /// whole machine rather than address by address, because a machine's
    /// IPv6 addresses come and go (privacy addresses are replaced daily)
    /// and a link-local one means nothing without its interface.
    pub v6: bool,
}

/// This machine's [`LocalNetworks`].
pub fn local_networks() -> LocalNetworks {
    LocalNetworks {
        v4: lan_addresses(),
        v6: local_interfaces()
            .iter()
            .any(|(ip, _)| ip.is_ipv6() && !ip.is_loopback() && !is_tailnet(*ip)),
    }
}

/// Where a host listens, by way: for its screen and for SSH alike.
///
/// - `given`: an address someone named (`--listen`). A host put there
///   keeps off the Tailscale app's address, so a trial never lands on a
///   person's own tailnet.
/// - `tailnet`: this machine's tailnet address and which Tailscale holds
///   it, when one is connected.
/// - `lan`: its local networks, when its owner turned the local network on
///   (empty otherwise). IPv4 address by address; IPv6 on `::`, where a
///   caller from beyond the local network is turned away unread
///   ([`is_nearby`]).
/// - `open`: its owner opened it to the internet. It then listens on
///   every address of the machine, IPv4 and IPv6, which takes the place of
///   the local network's listeners and of the Tailscale app's (one port
///   cannot be bound twice): a caller there is asked for its key and
///   nothing more. The built-in node's address is not the system's, and
///   stays its own.
///
/// Empty when there is nowhere to listen.
pub fn places(
    given: Option<IpAddr>,
    tailnet: Option<(Way, IpAddr)>,
    lan: &LocalNetworks,
    open: bool,
) -> Vec<(Way, IpAddr)> {
    let v6_any = IpAddr::V6(Ipv6Addr::UNSPECIFIED);
    let mut out = Vec::new();
    if let Some(ip) = given {
        out.push((Way::Given, ip));
    }
    match tailnet {
        Some((Way::BuiltIn, ip)) => out.push((Way::BuiltIn, ip)),
        Some((Way::Tailscale, ip)) if given.is_none() && !open => out.push((Way::Tailscale, ip)),
        _ => {}
    }
    if open {
        out.push((Way::Open, IpAddr::V4(Ipv4Addr::UNSPECIFIED)));
        if lan.v6 {
            out.push((Way::Open, v6_any));
        }
    } else {
        out.extend(lan.v4.iter().map(|ip| (Way::Lan, IpAddr::V4(*ip))));
        if lan.v6 {
            out.push((Way::Lan, v6_any));
        }
    }
    out
}

/// Whether `ip` is a Tailscale address: 100.64.0.0/10 or
/// fd7a:115c:a1e0::/48.
pub fn is_tailnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.octets()[0] == 100 && v4.octets()[1] & 0xC0 == 64,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_tailnet(IpAddr::V4(v4)),
            None => v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
        },
    }
}

/// Whether `ip` is an address of a local network: the private ranges
/// (10/8, 172.16/12, 192.168/16), link-local addresses, and IPv6's unique
/// local ones, Tailscale's own range apart. This machine itself counts.
/// Nothing a public network routes does.
pub fn is_local_network(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_local_network(IpAddr::V4(v4)),
            None => {
                v6.is_loopback()
                    || v6.segments()[0] & 0xffc0 == 0xfe80
                    || (v6.segments()[0] & 0xfe00 == 0xfc00 && !is_tailnet(ip))
            }
        },
    }
}

/// Whether a caller at `ip` is on one of this machine's local networks:
/// an address [`is_local_network`] knows by its range, or an IPv6 address
/// in a subnet this machine is on. Home networks mostly give IPv6 addresses
/// from the public range, so the range alone cannot say.
pub fn is_nearby(ip: IpAddr) -> bool {
    is_local_network(ip)
        || match ip.to_canonical() {
            IpAddr::V6(v6) => own_subnets().iter().any(|net| net.holds(v6)),
            IpAddr::V4(_) => false,
        }
}

/// An IPv6 subnet this machine has an address in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Subnet {
    network: u128,
    mask: u128,
}

impl Subnet {
    /// The subnet of `ip`, when it can stand for a local network: not
    /// loopback, link-local or a tailnet's, and no wider than a /48, so
    /// that a route to half the internet is not taken for a neighbor.
    fn of(ip: IpAddr, prefix: u8) -> Option<Self> {
        let IpAddr::V6(v6) = ip else { return None };
        if !(48..=128).contains(&prefix)
            || v6.is_loopback()
            || v6.to_ipv4_mapped().is_some()
            || v6.segments()[0] & 0xffc0 == 0xfe80
            || is_tailnet(ip)
        {
            return None;
        }
        let mask = u128::MAX << (128 - u32::from(prefix));
        Some(Self {
            network: v6.to_bits() & mask,
            mask,
        })
    }

    fn holds(&self, ip: Ipv6Addr) -> bool {
        ip.to_bits() & self.mask == self.network
    }
}

/// This machine's IPv6 subnets, read every few seconds at most: asked for
/// each caller at a local network's port, before its handshake.
fn own_subnets() -> Vec<Subnet> {
    use std::{
        sync::Mutex,
        time::{Duration, Instant},
    };
    static READ: Mutex<Option<(Instant, Vec<Subnet>)>> = Mutex::new(None);
    let mut read = READ.lock().unwrap_or_else(|e| e.into_inner());
    match &*read {
        Some((at, nets)) if at.elapsed() < Duration::from_secs(5) => nets.clone(),
        _ => {
            let nets: Vec<Subnet> = local_interfaces()
                .into_iter()
                .filter_map(|(ip, prefix)| Subnet::of(ip, prefix))
                .collect();
            *read = Some((Instant::now(), nets.clone()));
            nets
        }
    }
}

/// Where a device may be told to look for a computer of its fleet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dial {
    /// This machine, or a tailnet address.
    Tailnet,
    /// An address of a local network.
    Lan,
    /// Anywhere else, which only an address its person gave may be.
    Public,
}

/// What kind of address `ip` is, to a device about to connect to it.
pub fn dial(ip: IpAddr) -> Dial {
    if ip.is_loopback() || is_tailnet(ip) {
        Dial::Tailnet
    } else if is_nearby(ip) {
        Dial::Lan
    } else {
        Dial::Public
    }
}

/// Whether a device connects to `ip` for a computer of its fleet.
/// `by_person`: the address is one its person typed for that computer,
/// not one a name or the network led to.
///
/// A tailnet or local address is taken from anywhere, because a wrong one
/// costs only an attempt: the computer there must still prove the host key
/// the roster lists. A public address is taken only from the person, so
/// that a name's answer cannot send a device's attempts out to a stranger.
pub fn may_dial(ip: IpAddr, by_person: bool) -> bool {
    dial(ip) != Dial::Public || by_person
}

/// The way a device reaches `addr`, as far as the address says.
pub fn way_to(addr: SocketAddr, built_in: bool) -> Way {
    match dial(addr.ip()) {
        Dial::Tailnet if addr.ip().is_loopback() => Way::Given,
        Dial::Tailnet if built_in => Way::BuiltIn,
        Dial::Tailnet => Way::Tailscale,
        Dial::Lan => Way::Lan,
        Dial::Public => Way::Open,
    }
}

/// Where `addr` was tried, as the end of "no answer from 100.64.0.2…": "
/// over Tailscale", " on the local network", or nothing for an address
/// that says it itself.
pub fn over(addr: SocketAddr) -> &'static str {
    match way_to(addr, crate::tailnet::built_in().is_some()) {
        Way::Tailscale | Way::BuiltIn => " over Tailscale",
        Way::Lan => " on the local network",
        Way::Open | Way::Given => "",
    }
}

/// This machine's addresses on its local networks, IPv4, with the one its
/// default route leaves by first: where a host listens for the local
/// network, and what a machine waiting to join puts in its code.
pub fn lan_addresses() -> Vec<Ipv4Addr> {
    let mut found: Vec<Ipv4Addr> = local_ip_addresses()
        .into_iter()
        .filter_map(|ip| match ip {
            IpAddr::V4(v4) if !v4.is_loopback() && is_local_network(ip) => Some(v4),
            _ => None,
        })
        .collect();
    found.sort();
    found.dedup();
    if let Some(first) = outbound_v4()
        && let Some(at) = found.iter().position(|ip| *ip == first)
    {
        found.swap(0, at);
    }
    found
}

/// The address this machine's packets to the wider network leave from.
/// Nothing is sent: a UDP socket is only pointed at a documentation
/// address, and the system says which of its own it would use.
fn outbound_v4() -> Option<Ipv4Addr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(v4) => Some(v4),
        IpAddr::V6(_) => None,
    }
}

/// The IPv6 address this machine's packets to the wider network leave
/// from, which the system picks (a temporary one, where it keeps them).
/// Nothing is sent: a UDP socket is only pointed at a documentation address.
pub fn outbound_v6() -> Option<Ipv6Addr> {
    let socket = std::net::UdpSocket::bind("[::]:0").ok()?;
    socket.connect("[2001:db8::1]:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V6(v6) => Some(v6),
        IpAddr::V4(_) => None,
    }
}

/// Whether an IPv6 address is one the internet can route to: global
/// unicast, and none of the ranges inside it that only look so
/// (documentation, Teredo, 6to4).
pub fn is_public_v6(ip: Ipv6Addr) -> bool {
    let [a, b, ..] = ip.segments();
    a & 0xe000 == 0x2000
        && !(a == 0x2001 && (b == 0x0db8 || b == 0))
        && a != 0x2002
        && !(a == 0x3fff && b & 0xf000 == 0)
}

/// This machine's IPv6 addresses a device on its local network can be
/// told to try, a few at most: not link-local, which means nothing without
/// its interface, and not a tailnet's.
pub fn lan_addresses_v6() -> Vec<Ipv6Addr> {
    let mut found: Vec<Ipv6Addr> = local_interfaces()
        .into_iter()
        .filter_map(|(ip, prefix)| Subnet::of(ip, prefix).and(Some(ip)))
        .filter_map(|ip| match ip {
            IpAddr::V6(v6) => Some(v6),
            IpAddr::V4(_) => None,
        })
        .collect();
    found.sort();
    found.dedup();
    found.truncate(4);
    found
}

/// Every address of this machine's network interfaces.
pub fn local_ip_addresses() -> Vec<IpAddr> {
    local_interfaces().into_iter().map(|(ip, _)| ip).collect()
}

/// Every address of this machine's network interfaces that are up, with
/// the length of its subnet's prefix.
#[cfg(unix)]
fn local_interfaces() -> Vec<(IpAddr, u8)> {
    let mut out = Vec::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `head` with a list it allocated, or fails
    // and leaves it alone; each entry is read while the list is alive,
    // and the list is freed once, after the walk. An address and its
    // netmask are read as the family the entry's own field names.
    unsafe {
        if libc::getifaddrs(&mut head) != 0 {
            return out;
        }
        let mut at = head;
        while !at.is_null() {
            let entry = &*at;
            at = entry.ifa_next;
            if entry.ifa_addr.is_null() || entry.ifa_flags & libc::IFF_UP as u32 == 0 {
                continue;
            }
            match (*entry.ifa_addr).sa_family as i32 {
                libc::AF_INET => {
                    let sin = &*(entry.ifa_addr as *const libc::sockaddr_in);
                    let prefix = if entry.ifa_netmask.is_null() {
                        32
                    } else {
                        let mask = &*(entry.ifa_netmask as *const libc::sockaddr_in);
                        u32::from_be(mask.sin_addr.s_addr).count_ones() as u8
                    };
                    out.push((
                        IpAddr::from(u32::from_be(sin.sin_addr.s_addr).to_be_bytes()),
                        prefix,
                    ));
                }
                libc::AF_INET6 => {
                    let sin6 = &*(entry.ifa_addr as *const libc::sockaddr_in6);
                    let prefix = if entry.ifa_netmask.is_null() {
                        128
                    } else {
                        let mask = &*(entry.ifa_netmask as *const libc::sockaddr_in6);
                        u128::from_be_bytes(mask.sin6_addr.s6_addr).count_ones() as u8
                    };
                    out.push((IpAddr::from(sin6.sin6_addr.s6_addr), prefix));
                }
                _ => {}
            }
        }
        libc::freeifaddrs(head);
    }
    out
}

/// Every address of this machine's network adapters that are up, with the
/// length of its subnet's prefix, from the system's list of adapters.
#[cfg(windows)]
fn local_interfaces() -> Vec<(IpAddr, u8)> {
    use windows::Win32::{
        Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS},
        NetworkManagement::{
            IpHelper::{
                GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
                GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
            },
            Ndis::IfOperStatusUp,
        },
        Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6},
    };
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    // In u64s, for the alignment the adapter records need.
    let mut buffer = vec![0u64; 16 * 1024 / 8];
    let mut read = false;
    for _ in 0..3 {
        let mut size = (buffer.len() * 8) as u32;
        // SAFETY: the buffer is writable for `size` bytes and aligned for
        // the records written to it; the call says how much it needs when
        // that is too little.
        let result = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC.0),
                flags,
                None,
                Some(buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>()),
                &mut size,
            )
        };
        if result == ERROR_SUCCESS.0 {
            read = true;
            break;
        }
        if result != ERROR_BUFFER_OVERFLOW.0 {
            break;
        }
        buffer = vec![0u64; (size as usize).div_ceil(8)];
    }
    let mut out = Vec::new();
    if !read {
        // No list: the address the default route uses is the one a host
        // on a home network needs.
        return outbound_v4()
            .map(|ip| (IpAddr::V4(ip), 24))
            .into_iter()
            .collect();
    }
    let mut adapter = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    // SAFETY: on success the buffer holds a linked list of adapter records
    // whose pointers stay inside it, and it outlives this walk. Each
    // socket address is read as the family its own header names.
    unsafe {
        while let Some(entry) = adapter.as_ref() {
            adapter = entry.Next;
            if entry.OperStatus != IfOperStatusUp {
                continue;
            }
            let mut unicast = entry.FirstUnicastAddress;
            while let Some(address) = unicast.as_ref() {
                unicast = address.Next;
                let sockaddr = address.Address.lpSockaddr;
                if sockaddr.is_null() {
                    continue;
                }
                let prefix = address.OnLinkPrefixLength;
                match (*sockaddr).sa_family {
                    family if family == AF_INET => {
                        let v4 = &*sockaddr.cast::<SOCKADDR_IN>();
                        out.push((
                            IpAddr::from(u32::from_be(v4.sin_addr.S_un.S_addr).to_be_bytes()),
                            prefix,
                        ));
                    }
                    family if family == AF_INET6 => {
                        let v6 = &*sockaddr.cast::<SOCKADDR_IN6>();
                        out.push((IpAddr::from(v6.sin6_addr.u.Byte), prefix));
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    /// What each way asks about a caller. Written out in full, so that a
    /// way added later has to be put in one of these lists by hand: a way
    /// that asks nothing is a decision, not a default.
    #[test]
    fn each_way_asks_what_it_can_know() {
        for way in [Way::Tailscale, Way::BuiltIn] {
            assert_eq!(way.asks(), Asks::Tailscale, "{way:?}");
        }
        assert_eq!(Way::Lan.asks(), Asks::LocalAddress);
        for way in [Way::Open, Way::Given] {
            assert_eq!(way.asks(), Asks::Nothing, "{way:?}");
        }
    }

    /// Where a host listens. No way is opened that its owner did not
    /// turn on: the local network and the open port are off unless asked
    /// for, and a host with nothing to listen on listens nowhere.
    #[test]
    fn a_host_listens_only_where_its_owner_said() {
        let tailnet = Some((Way::Tailscale, ip("100.64.0.1")));
        let none = LocalNetworks::default();
        let lan = LocalNetworks {
            v4: vec!["192.168.1.5".parse().unwrap(), "10.0.0.5".parse().unwrap()],
            v6: false,
        };
        assert_eq!(
            places(None, tailnet, &none, false),
            [(Way::Tailscale, ip("100.64.0.1"))]
        );
        assert!(places(None, None, &none, false).is_empty());
        assert_eq!(
            places(None, tailnet, &lan, false),
            [
                (Way::Tailscale, ip("100.64.0.1")),
                (Way::Lan, ip("192.168.1.5")),
                (Way::Lan, ip("10.0.0.5")),
            ]
        );
        // Open takes every address, so nothing else of the system's is
        // bound beside it; the built-in node's port is not the system's.
        assert_eq!(
            places(None, tailnet, &lan, true),
            [(Way::Open, ip("0.0.0.0"))]
        );
        assert_eq!(
            places(None, Some((Way::BuiltIn, ip("100.64.0.7"))), &lan, true),
            [(Way::BuiltIn, ip("100.64.0.7")), (Way::Open, ip("0.0.0.0"))]
        );
        // A named address keeps a trial off the Tailscale app's.
        assert_eq!(
            places(Some(ip("127.0.0.2")), tailnet, &none, false),
            [(Way::Given, ip("127.0.0.2"))]
        );
        // With IPv6 on the machine, each of those ways hears it too, and
        // the owner's choice is still what opens them.
        let both = LocalNetworks {
            v6: true,
            ..lan.clone()
        };
        assert_eq!(
            places(None, None, &both, false),
            [
                (Way::Lan, ip("192.168.1.5")),
                (Way::Lan, ip("10.0.0.5")),
                (Way::Lan, ip("::")),
            ]
        );
        assert_eq!(
            places(None, tailnet, &both, true),
            [(Way::Open, ip("0.0.0.0")), (Way::Open, ip("::"))]
        );
        assert_eq!(
            places(None, tailnet, &none, false),
            [(Way::Tailscale, ip("100.64.0.1"))],
            "IPv6 is not opened by being there"
        );
    }

    /// A caller counts as nearby by a subnet this machine is on, never by
    /// a route so wide that it takes in strangers.
    #[test]
    fn a_subnet_is_only_as_wide_as_a_network() {
        let net = Subnet::of(ip("2001:db8:1:2::9"), 64).unwrap();
        let v6 = |s: &str| s.parse::<Ipv6Addr>().unwrap();
        assert!(net.holds(v6("2001:db8:1:2::1")));
        assert!(net.holds(v6("2001:db8:1:2:ffff:ffff:ffff:ffff")));
        assert!(!net.holds(v6("2001:db8:1:3::1")));
        for (not_a_network, prefix) in [
            ("2001:db8::1", 32),
            ("2001:db8::1", 47),
            ("fe80::1", 64),
            ("::1", 128),
            ("fd7a:115c:a1e0::5", 64),
            ("192.168.1.5", 64),
        ] {
            assert_eq!(
                Subnet::of(ip(not_a_network), prefix),
                None,
                "{not_a_network}/{prefix}"
            );
        }
    }

    #[test]
    fn local_and_tailnet_addresses_are_told_apart() {
        for local in [
            "10.0.0.2",
            "172.16.5.1",
            "172.31.255.254",
            "192.168.1.50",
            "169.254.10.10",
            "127.0.0.1",
            "::1",
            "fe80::1",
            "fd12:3456:789a::1",
            "::ffff:192.168.1.5",
        ] {
            assert!(is_local_network(ip(local)), "{local}");
        }
        for not_local in [
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "100.127.255.254",
            "203.0.113.9",
            "2001:db8::1",
            "fd7a:115c:a1e0::1",
            "::ffff:8.8.8.8",
        ] {
            assert!(!is_local_network(ip(not_local)), "{not_local}");
        }
        for tailnet in ["100.64.0.1", "100.127.255.254", "fd7a:115c:a1e0::1"] {
            assert!(is_tailnet(ip(tailnet)), "{tailnet}");
        }
        for not_tailnet in [
            "100.63.255.255",
            "100.128.0.1",
            "fd7a:115c:a1e1::1",
            "10.0.0.1",
        ] {
            assert!(!is_tailnet(ip(not_tailnet)), "{not_tailnet}");
        }
    }

    /// Where a device will go for a computer of its fleet: anywhere on a
    /// tailnet or a local network, and to a public address only when its
    /// person typed it.
    #[test]
    fn a_public_address_is_dialed_only_when_the_person_gave_it() {
        for anywhere in ["127.0.0.1", "100.64.0.9", "192.168.1.5", "fe80::1"] {
            assert!(may_dial(ip(anywhere), false), "{anywhere}");
        }
        for public in ["8.8.8.8", "203.0.113.9", "2001:db8::1"] {
            assert!(!may_dial(ip(public), false), "{public}");
            assert!(may_dial(ip(public), true), "{public}");
        }
    }
}
