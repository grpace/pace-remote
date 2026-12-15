//! The addresses the user set for fleet hosts, and turning a host's name
//! into an address.

use pace_network::tailscale::is_tailnet_or_loopback;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    path::Path,
};

/// A host in the app's list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SavedHost {
    /// What the user calls it.
    pub name: String,
    /// Tailnet name or address, as `host:port`, lowercased.
    pub address: String,
    /// Set when this is the address chosen for a fleet host, by its name
    /// in the roster, rather than a host added by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    /// That computer's host key, as text: the address stays with it
    /// whatever it is called (`pace_cli::SetAddress`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_key: Option<String>,
}

pub fn read_saved(path: &Path) -> Vec<SavedHost> {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn write_saved(path: &Path, hosts: &[SavedHost]) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(hosts).map_err(|e| e.to_string())?;
    fs::write(path, text).map_err(|e| format!("Couldn't save your list of computers: {e}"))
}

/// A host as the user named it, as `host:port`, lowercased. The name, not
/// the address it resolves to, is what a saved key belongs to: tailnet
/// addresses can change.
pub fn normalize(input: &str) -> Result<String, String> {
    let input = input.trim().to_ascii_lowercase();
    if input.is_empty() {
        return Err("Enter the computer's tailnet name or address.".into());
    }
    if input.contains(char::is_whitespace) || input.contains('/') {
        return Err(format!(
            "\"{input}\" isn't a computer's name or address. Use its tailnet name, \
             such as my-desktop, or an address such as 100.101.102.103."
        ));
    }
    let has_port = input.parse::<SocketAddr>().is_ok()
        || (input.parse::<IpAddr>().is_err()
            && input
                .rsplit_once(':')
                .is_some_and(|(_, p)| p.parse::<u16>().is_ok()));
    Ok(if has_port {
        input
    } else if input.contains(':') {
        // A bare IPv6 address needs brackets before a port.
        format!("[{input}]:{}", pace_protocol::DEFAULT_PORT)
    } else {
        format!("{input}:{}", pace_protocol::DEFAULT_PORT)
    })
}

/// Finds the host's address with the system's resolver, which on a phone
/// on the tailnet knows the tailnet's names. Blocks.
pub fn resolve(target: &str) -> Result<SocketAddr, String> {
    if let Ok(addr) = target.parse::<SocketAddr>() {
        return Ok(addr);
    }
    let host = target.rsplit_once(':').map_or(target, |(h, _)| h);
    let not_found = || {
        format!(
            "Couldn't find a computer named {host}. Check the name, and that this \
             device is connected to your tailnet."
        )
    };
    let mut found: Vec<SocketAddr> = target.to_socket_addrs().map_err(|_| not_found())?.collect();
    // A tailnet address before any other the name also has (a LAN one,
    // say), then IPv4 first: every tailnet device has one.
    found.sort_by_key(|a| (!is_tailnet_or_loopback(a.ip()), a.is_ipv6()));
    found.into_iter().next().ok_or_else(not_found)
}

/// This device's own tailnet address, from its network interfaces: the
/// IPv4 address in 100.64.0.0/10 on the interface that also holds one in
/// Tailscale's own IPv6 range, fd7a:115c:a1e0::/48 (or that IPv6 address
/// alone). A cellular network uses 100.64.0.0/10 for its own customers
/// too (shared address space), so that range alone does not say
/// Tailscale: only Tailscale's interface carries both. `None` when
/// Tailscale is not connected here.
pub fn own_tailnet_ip() -> Option<IpAddr> {
    if NO_TAILNET.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    let found = interface_addresses();
    let tailscale: Vec<&str> = found
        .iter()
        .filter(|(_, ip)| is_tailscale_v6(*ip))
        .map(|(name, _)| name.as_str())
        .collect();
    let on_tailscale = || {
        found
            .iter()
            .filter(|(name, _)| tailscale.contains(&name.as_str()))
    };
    on_tailscale()
        .map(|(_, ip)| *ip)
        .find(|ip| matches!(ip, IpAddr::V4(v4) if v4.octets()[0] == 100 && v4.octets()[1] & 0xC0 == 64))
        .or_else(|| on_tailscale().map(|(_, ip)| *ip).find(|ip| is_tailscale_v6(*ip)))
}

static NO_TAILNET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// For trying the app in a simulator, whose network is its Mac's: behave
/// as if Tailscale were not connected here. Only a debug build of the app
/// calls it (`-PaceNoTailnet YES`).
#[uniffi::export]
pub fn pretend_no_tailnet(on: bool) {
    NO_TAILNET.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn is_tailscale_v6(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V6(v6) if v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0])
}

/// Each interface's name and addresses.
#[cfg(unix)]
fn interface_addresses() -> Vec<(String, IpAddr)> {
    use std::ffi::CStr;
    let mut out = Vec::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `head` with a list it allocated, or fails
    // and leaves it alone; the list is freed once below, after the walk.
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return out;
    }
    let mut at = head;
    while !at.is_null() {
        // SAFETY: `at` is a node of the list getifaddrs made, not yet
        // freed; its name is a C string and its address, when not null,
        // a sockaddr of the family it names.
        unsafe {
            let entry = &*at;
            let addr = entry.ifa_addr;
            if !addr.is_null() && !entry.ifa_name.is_null() {
                let name = CStr::from_ptr(entry.ifa_name)
                    .to_string_lossy()
                    .into_owned();
                match i32::from((*addr).sa_family) {
                    libc::AF_INET => {
                        let v4 = &*(addr as *const libc::sockaddr_in);
                        let ip = std::net::Ipv4Addr::from(u32::from_be(v4.sin_addr.s_addr));
                        out.push((name, IpAddr::V4(ip)));
                    }
                    libc::AF_INET6 => {
                        let v6 = &*(addr as *const libc::sockaddr_in6);
                        out.push((
                            name,
                            IpAddr::V6(std::net::Ipv6Addr::from(v6.sin6_addr.s6_addr)),
                        ));
                    }
                    _ => {}
                }
            }
            at = entry.ifa_next;
        }
    }
    // SAFETY: `head` came from getifaddrs and is freed once.
    unsafe { libc::freeifaddrs(head) };
    out
}

#[cfg(not(unix))]
fn interface_addresses() -> Vec<(String, IpAddr)> {
    Vec::new()
}
