//! Finding the fleet's computers on a local network.
//!
//! A host that listens on its local network says so there with DNS-SD
//! (the service `_paceremote._udp`, over multicast DNS), and a device on
//! the same network looks for the hosts of its own fleet.
//!
//! What a host says is a **tag**, not its name or its key: a hash of its
//! fleet and its host key, which a member of the fleet can work out for
//! each computer in the roster and nobody else can read anything from.
//! The network sees that some Pace Remote host is there, and the same tag
//! each time.
//!
//! Nothing found this way is trusted. It is only where to try: the
//! computer that answers there must still prove the host key the roster
//! lists, in the same handshake as on any other way, so a false
//! announcement costs an attempt and gains nothing.

use crate::Fingerprint;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::Mutex,
    time::{Duration, Instant},
};

/// The DNS-SD service a host announces.
pub const SERVICE: &str = "_paceremote._udp.local.";
/// The same, as the phones' own browsers want it.
pub const SERVICE_TYPE: &str = "_paceremote._udp";

/// How long a sighting counts when nothing took it back: a host that left
/// without saying so is forgotten.
const FRESH: Duration = Duration::from_secs(300);

/// Most tags kept at once. A local network is not trusted: anyone on it
/// can announce any number of services, and none of that may grow this
/// device.
const MOST: usize = 256;

/// What a host of fleet `fleet` (its ID) with key `host` announces
/// itself as: 24 hex characters.
pub fn tag(fleet: &str, host: &Fingerprint) -> String {
    let mut hash = Sha256::new();
    hash.update(b"paceremote lan v1\0");
    hash.update(fleet.as_bytes());
    hash.update([0]);
    hash.update(host.as_bytes());
    hex::encode(&hash.finalize()[..12])
}

/// Whether `text` could be a tag: nothing else is kept.
fn is_tag(text: &str) -> bool {
    text.len() == 24 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

static SEEN: Mutex<Option<HashMap<String, (SocketAddr, Instant)>>> = Mutex::new(None);

/// Notes that a host announcing `tag` was seen at `addr`. Only an address
/// of a local network is kept: an announcement cannot point a device at
/// the wider internet.
pub fn found(tag: &str, addr: SocketAddr) {
    if !is_tag(tag) || !crate::reach::is_nearby(addr.ip()) {
        return;
    }
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(HashMap::new);
    let now = Instant::now();
    if seen.len() >= MOST && !seen.contains_key(tag) {
        seen.retain(|_, (_, at)| now.duration_since(*at) < FRESH);
        if seen.len() >= MOST {
            return;
        }
    }
    seen.insert(tag.to_ascii_lowercase(), (addr, now));
}

/// Notes that the host announcing `tag` took its announcement back.
pub fn lost(tag: &str) {
    if let Some(seen) = SEEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        seen.remove(&tag.to_ascii_lowercase());
    }
}

/// Where the host announcing `tag` was last seen, if it was lately.
pub fn where_is(tag: &str) -> Option<SocketAddr> {
    let seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let (addr, at) = seen.as_ref()?.get(tag)?;
    (at.elapsed() < FRESH).then_some(*addr)
}

/// Every host seen on the local network lately, whatever its fleet: where
/// a device in no fleet looks for its computers with a recovery code
/// (each must still take the code, and prove what it gives).
pub fn seen() -> Vec<SocketAddr> {
    let seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let mut all: Vec<SocketAddr> = seen
        .as_ref()
        .map(|seen| {
            seen.values()
                .filter(|(_, at)| at.elapsed() < FRESH)
                .map(|(addr, _)| *addr)
                .collect()
        })
        .unwrap_or_default();
    all.sort();
    all.dedup();
    all
}

/// Where the host with key `host` of fleet `fleet` was last seen on the
/// local network.
pub fn host_at(fleet: &str, host: &Fingerprint) -> Option<SocketAddr> {
    where_is(&tag(fleet, host))
}

/// Prefers an IPv4 address: every local network has them, and a
/// link-local IPv6 one needs a scope that an address alone does not
/// carry.
fn best(addresses: impl Iterator<Item = IpAddr>) -> Option<IpAddr> {
    let mut local: Vec<IpAddr> = addresses
        .filter(|ip| crate::reach::is_nearby(*ip) && !ip.is_loopback())
        .collect();
    local.sort_by_key(|ip| !ip.is_ipv4());
    local.into_iter().find(|ip| match ip {
        IpAddr::V4(_) => true,
        IpAddr::V6(v6) => v6.segments()[0] & 0xffc0 != 0xfe80,
    })
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod desktop {
    use super::*;
    use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
    use std::sync::OnceLock;

    /// One mDNS responder for the process, started when first needed.
    fn daemon() -> std::io::Result<&'static ServiceDaemon> {
        static DAEMON: OnceLock<Option<ServiceDaemon>> = OnceLock::new();
        DAEMON
            .get_or_init(|| match ServiceDaemon::new() {
                Ok(daemon) => {
                    // Only on local networks: nothing is said on a
                    // tailnet's interface (a tailnet has its own names),
                    // or from a public IPv4 address. A network whose IPv6
                    // addresses are public still has a link-local one,
                    // and that is the one multicast DNS speaks from.
                    let _ = daemon.disable_interface(mdns_sd::IfKind::Predicate(
                        mdns_sd::IfPredicate::new(|interface| {
                            is_a_tunnel(&interface.name)
                                || !crate::reach::is_local_network(interface.ip())
                        }),
                    ));
                    Some(daemon)
                }
                Err(e) => {
                    tracing::warn!("cannot use multicast DNS on this machine: {e}");
                    None
                }
            })
            .as_ref()
            .ok_or_else(|| std::io::Error::other("multicast DNS isn't available on this device"))
    }

    /// Whether an interface is a VPN's, by the names the systems give
    /// them: Tailscale's own, and the Mac's and phones' tunnels. Its
    /// link-local address says nothing about it being on a local network.
    fn is_a_tunnel(name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        ["tailscale", "utun", "tun", "wg", "ipsec"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
    }

    /// A host's announcement on the local network, taken back when
    /// dropped.
    pub struct Announced {
        fullname: String,
    }

    impl Drop for Announced {
        fn drop(&mut self) {
            if let Ok(daemon) = daemon() {
                let _ = daemon.unregister(&self.fullname);
            }
        }
    }

    /// Announces a host on the local network: its tag, the port it
    /// listens on, and the addresses it listens at.
    pub fn announce(tag: &str, port: u16, addresses: &[IpAddr]) -> std::io::Result<Announced> {
        let daemon = daemon()?;
        // The host name the addresses hang from is the tag too: the
        // machine's own name is not put on the network here.
        let host = format!("pace-{tag}.local.");
        let info = ServiceInfo::new(
            SERVICE,
            tag,
            &host,
            addresses,
            port,
            None::<HashMap<String, String>>,
        )
        .map_err(std::io::Error::other)?;
        let fullname = info.get_fullname().to_owned();
        daemon.register(info).map_err(std::io::Error::other)?;
        Ok(Announced { fullname })
    }

    /// Starts looking for hosts on the local network, once for the
    /// process; what is seen is kept for [`where_is`]. Harmless to call
    /// again. Returns whether it was looking already: a program that
    /// only now began has heard nothing yet.
    pub fn look() -> bool {
        static STARTED: OnceLock<()> = OnceLock::new();
        let already = STARTED.get().is_some();
        STARTED.get_or_init(|| {
            let Ok(events) =
                daemon().and_then(|d| d.browse(SERVICE).map_err(std::io::Error::other))
            else {
                return;
            };
            let run = move || {
                while let Ok(event) = events.recv() {
                    match event {
                        ServiceEvent::ServiceResolved(service) => {
                            let tag = instance(&service.fullname);
                            let ip = best(service.addresses.iter().map(|a| a.to_ip_addr()));
                            if let Some(ip) = ip {
                                found(&tag, SocketAddr::new(ip, service.port));
                            }
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => lost(&instance(&fullname)),
                        _ => {}
                    }
                }
            };
            let _ = std::thread::Builder::new()
                .name("lan-look".into())
                .spawn(run);
        });
        already
    }

    /// The instance name of a service's full name: what stands before the
    /// service type.
    fn instance(fullname: &str) -> String {
        fullname
            .strip_suffix(SERVICE)
            .map_or(fullname, |name| name.trim_end_matches('.'))
            .to_ascii_lowercase()
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub use desktop::{Announced, announce, look};

/// On a phone the app looks, with its system's own browser (Bonjour,
/// NsdManager), and reports what it sees with [`found`] and [`lost`].
#[cfg(any(target_os = "ios", target_os = "android"))]
pub fn look() -> bool {
    true
}

/// What a phone's browser resolved: `name` is the service's instance
/// name, `host` an address it gave.
pub fn found_by_system(name: &str, host: &str, port: u16) {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    // A scope on a link-local address is the phone's own; the address is
    // what is kept.
    let host = host.split('%').next().unwrap_or(host);
    if let Ok(ip) = host.parse::<IpAddr>()
        && let Some(ip) = best(std::iter::once(ip))
    {
        found(&name.to_ascii_lowercase(), SocketAddr::new(ip, port));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(byte: u8) -> Fingerprint {
        Fingerprint::from_bytes([byte; 32])
    }

    /// The tests below share `SEEN`, and one fills it to its bound,
    /// which would push out another's entry mid-test: they take turns.
    static TURN: Mutex<()> = Mutex::new(());

    #[test]
    fn a_tag_is_the_fleets_and_the_hosts_and_says_neither() {
        let tag = tag("fleet-a", &key(1));
        assert!(is_tag(&tag));
        assert_eq!(tag, super::tag("fleet-a", &key(1)));
        assert_ne!(tag, super::tag("fleet-b", &key(1)));
        assert_ne!(tag, super::tag("fleet-a", &key(2)));
        assert!(!hex::encode(key(1).as_bytes()).contains(&tag));
    }

    /// An announcement is anyone's to make, so what is kept of one is
    /// bounded and never an address beyond the local network.
    #[test]
    fn only_local_addresses_are_kept_and_only_so_many() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let tag = tag("fleet-seen", &key(7));
        found(&tag, "203.0.113.5:47600".parse().unwrap());
        assert_eq!(where_is(&tag), None, "a public address is not kept");
        found("not a tag", "192.168.1.5:47600".parse().unwrap());
        assert_eq!(where_is("not a tag"), None);

        found(&tag, "192.168.1.5:47600".parse().unwrap());
        assert_eq!(where_is(&tag), Some("192.168.1.5:47600".parse().unwrap()));
        assert_eq!(
            host_at("fleet-seen", &key(7)),
            Some("192.168.1.5:47600".parse().unwrap())
        );

        for n in 0..(MOST as u32 * 2) {
            found(&format!("{n:024x}"), "192.168.1.9:1".parse().unwrap());
        }
        let kept = SEEN.lock().unwrap().as_ref().unwrap().len();
        assert!(kept <= MOST, "{kept}");

        lost(&tag);
        assert_eq!(where_is(&tag), None);
    }

    #[test]
    fn a_phones_browser_reports_addresses_as_text() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let tag = tag("fleet-phone", &key(9));
        found_by_system(&tag.to_ascii_uppercase(), "192.168.4.20", 47600);
        assert_eq!(where_is(&tag), Some("192.168.4.20:47600".parse().unwrap()));
        let other = super::tag("fleet-phone", &key(10));
        found_by_system(&other, "fe80::1%en0", 47600);
        assert_eq!(where_is(&other), None, "link-local IPv6 has no scope here");
    }
}
