//! The guest port on IPv6, where there is no NAT to map through.
//!
//! A home computer's IPv6 address is already public. What stands in a
//! caller's way is the firewall on the router, so the router is asked for a
//! **pinhole**: UDP to this one address and port, for an hour at a time.
//! PCP (RFC 6887) is asked first, because a PCP mapping carries a nonce and
//! so can only ever be removed by whoever made it. Then UPnP's
//! `WANIPv6FirewallControl`. A router that answers neither may have no
//! firewall to open, so the address is still named, as
//! [`OpenedBy::Direct`]: only this computer's own firewall is then known to
//! stand in the way. A router that answers and says no is believed, and the
//! address is not named.
//!
//! As on IPv4, what is asked for is written down first, so a host that
//! crashes takes its pinhole away at its next start, and under
//! `PACE_STANDIN_ONLY` nothing is asked or listened on unless a test
//! gateway is named ([`GATEWAY_VARIABLE`]).

use super::{LEASE_SECS, Leftover, gateway, judge_lease, now, pcp, random_nonce, upnp};
use crate::{reach, standin};
use pace_protocol::control::OpenedBy;
use serde::{Deserialize, Serialize};
use std::{
    net::{IpAddr, Ipv6Addr, SocketAddr, SocketAddrV6},
    path::{Path, PathBuf},
    time::Duration,
};

/// Names the IPv6 gateway a stand-in machine may ask, with its interface
/// (`fe80::1%eth0`). Read only under `PACE_STANDIN_ONLY`.
pub const GATEWAY_VARIABLE: &str = "PACE_TEST_GATEWAY6";

/// How often an address with nothing to renew is checked on.
const DIRECT_CHECK: Duration = Duration::from_secs(600);

/// What may be asked for: this machine's public IPv6 address, the guest
/// port on it, and the gateway to ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub gateway: Ipv6Addr,
    /// The interface the gateway is on.
    pub scope: u32,
    pub local: Ipv6Addr,
    pub port: u16,
    /// The gateway was named for a trial: it alone is spoken to, never the
    /// link's multicast group.
    pub named: bool,
}

/// The interface called `name`, or numbered so.
pub(super) fn interface_index(name: &str) -> Option<u32> {
    if let Ok(index) = name.parse() {
        return Some(index);
    }
    #[cfg(unix)]
    {
        let name = std::ffi::CString::new(name).ok()?;
        // SAFETY: `name` is a valid NUL-terminated string for the call,
        // which only reads it.
        let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
        (index != 0).then_some(index)
    }
    #[cfg(not(unix))]
    None
}

/// The gateway to ask. Under the stand-in guard it is the one named, which
/// must be a link-local or unique-local address, and the system's default
/// route is not even looked at; without the guard the name means nothing.
pub fn choose_gateway(
    stand_in: bool,
    named: Option<&str>,
    system: impl FnOnce() -> Option<(Ipv6Addr, u32)>,
) -> Option<(Ipv6Addr, u32, bool)> {
    if !stand_in {
        return system().map(|(ip, scope)| (ip, scope, false));
    }
    let (ip, interface) = named?.split_once('%')?;
    let ip: Ipv6Addr = ip.parse().ok()?;
    let local = ip.segments()[0] & 0xffc0 == 0xfe80 || ip.segments()[0] & 0xfe00 == 0xfc00;
    local.then_some(())?;
    Some((ip, interface_index(interface)?, true))
}

fn gateway_now() -> Option<(Ipv6Addr, u32, bool)> {
    let named = std::env::var(GATEWAY_VARIABLE).ok();
    choose_gateway(standin::only(), named.as_deref(), gateway::default_v6)
}

/// The public IPv6 addresses the guest port should listen on: the one this
/// computer's traffic leaves by, and `held`, the one a live invite names,
/// which stays while the system moves on to a newer temporary address.
pub fn door_addresses(held: Option<Ipv6Addr>) -> Vec<Ipv6Addr> {
    if gateway_now().is_none() {
        return Vec::new();
    }
    let here = reach::local_ip_addresses();
    let mut out: Vec<Ipv6Addr> = held
        .into_iter()
        .filter(|ip| here.contains(&IpAddr::V6(*ip)))
        .collect();
    if let Some(ip) = reach::outbound_v6().filter(|ip| reach::is_public_v6(*ip))
        && !out.contains(&ip)
    {
        out.push(ip);
    }
    out
}

/// What to ask for, given where the guest port is open on IPv6. `None`
/// when this computer has no public IPv6 address with a way out.
pub fn target(door: &[SocketAddr]) -> Option<Target> {
    let (gateway, scope, named) = gateway_now()?;
    let outward = reach::outbound_v6();
    // Only an address this machine still has: the system may have moved on
    // since the door opened.
    let here = reach::local_ip_addresses();
    let door: Vec<&SocketAddr> = door
        .iter()
        .filter(|at| at.is_ipv6() && here.contains(&at.ip()))
        .collect();
    let at = door
        .iter()
        .find(|at| matches!(at.ip(), IpAddr::V6(ip) if Some(ip) == outward))
        .or_else(|| door.first())?;
    let IpAddr::V6(local) = at.ip() else {
        return None;
    };
    reach::is_public_v6(local).then_some(Target {
        gateway,
        scope,
        local,
        port: at.port(),
        named,
    })
}

/// How a pinhole was opened, and so how it is renewed and undone.
#[derive(Debug, Clone)]
enum How {
    Pcp {
        nonce: [u8; 12],
    },
    Upnp {
        firewall: upnp::Firewall,
        id: u32,
    },
    /// Nothing was asked of the router.
    Direct,
}

/// The guest port, open to the internet on IPv6.
#[derive(Debug)]
pub struct Pinhole {
    pub by: OpenedBy,
    /// The address and port the link names.
    pub public: SocketAddrV6,
    target: Target,
    how: How,
    lease: u32,
    file: PathBuf,
}

/// What is written down before a router is asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    by: OpenedBy,
    gateway: Ipv6Addr,
    local: Ipv6Addr,
    port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nonce: Option<String>,
    /// The router's number for a UPnP pinhole, and where to call it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    http_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path: Option<String>,
}

impl Record {
    fn new(target: Target, by: OpenedBy, lease: u32) -> Self {
        Self {
            by,
            gateway: target.gateway,
            local: target.local,
            port: target.port,
            until: Some(now() + lease as u64),
            nonce: None,
            id: None,
            http_port: None,
            path: None,
        }
    }

    /// Not asking is the safe way to fail: a pinhole nobody wrote down
    /// could outlive the host.
    fn write(&self, file: &Path) -> Result<(), String> {
        let text = serde_json::to_vec(self).expect("a record serializes");
        let wrote = (|| {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let part = file.with_extension("part");
            std::fs::write(&part, text)?;
            std::fs::rename(&part, file)
        })();
        wrote.map_err(|e| format!("can't write down the pinhole at {}: {e}", file.display()))
    }
}

/// One way of asking, and what it came to.
enum Attempt {
    Opened(Pinhole),
    /// Nothing answers this way of asking.
    Silent,
    /// Answered, and would not.
    Refused(String),
    /// Answered that it has no firewall turned on.
    NoFirewall,
}

/// Opens the guest port on IPv6. `Err` says why the address should not be
/// named: the router answered and refused.
pub async fn open(target: Target, file: &Path) -> Result<Pinhole, String> {
    let mut refused = None;
    let mut no_firewall = false;
    for attempt in 0..2 {
        let tried = if attempt == 0 {
            open_pcp(target, file).await
        } else {
            open_upnp(target, file).await
        };
        match tried? {
            Attempt::Opened(pinhole) => return Ok(pinhole),
            Attempt::Silent => {
                let _ = std::fs::remove_file(file);
            }
            Attempt::Refused(why) => {
                let _ = std::fs::remove_file(file);
                refused = Some(why);
            }
            Attempt::NoFirewall => {
                let _ = std::fs::remove_file(file);
                no_firewall = true;
            }
        }
    }
    match refused {
        Some(why) if !no_firewall => Err(why),
        _ => Ok(Pinhole {
            by: OpenedBy::Direct,
            public: SocketAddrV6::new(target.local, target.port, 0, 0),
            target,
            how: How::Direct,
            lease: 0,
            file: file.to_owned(),
        }),
    }
}

async fn open_pcp(target: Target, file: &Path) -> Result<Attempt, String> {
    let Ok(socket) = pcp::socket_v6(target).await else {
        return Ok(Attempt::Silent);
    };
    let nonce = random_nonce();
    let mut record = Record::new(target, OpenedBy::Pcp, LEASE_SECS);
    record.nonce = Some(hex::encode(nonce));
    record.write(file)?;
    let Some(reply) = pcp::map_v6(&socket, target, &nonce, target.port, LEASE_SECS).await else {
        return Ok(Attempt::Silent);
    };
    match reply.result {
        pcp::SUCCESS => {}
        pcp::UNSUPPORTED_VERSION => return Ok(Attempt::Silent),
        code => {
            return Ok(Attempt::Refused(format!(
                "the router's PCP said no ({code})"
            )));
        }
    }
    // A pinhole leads to this address. A router that names another one
    // (a translator) is believed only if that one is public too.
    if !reach::is_public_v6(*reply.external.ip()) {
        let _ = pcp::map_v6(&socket, target, &nonce, reply.external.port(), 0).await;
        return Ok(Attempt::Refused(format!(
            "the router's PCP named {}, which the internet can't reach",
            reply.external.ip()
        )));
    }
    record.until = Some(now() + reply.lifetime as u64);
    record.write(file)?;
    Ok(Attempt::Opened(Pinhole {
        by: OpenedBy::Pcp,
        public: reply.external,
        target,
        how: How::Pcp { nonce },
        lease: reply.lifetime,
        file: file.to_owned(),
    }))
}

async fn open_upnp(target: Target, file: &Path) -> Result<Attempt, String> {
    let Some(firewall) = upnp::discover_firewall(target).await else {
        return Ok(Attempt::Silent);
    };
    let mut record = Record::new(target, OpenedBy::Upnp, LEASE_SECS);
    record.http_port = Some(firewall.http_port);
    record.path = Some(firewall.path.clone());
    record.write(file)?;
    match firewall.add(LEASE_SECS).await {
        Ok(id) => {
            record.id = Some(id);
            record.write(file)?;
            Ok(Attempt::Opened(Pinhole {
                by: OpenedBy::Upnp,
                public: SocketAddrV6::new(target.local, target.port, 0, 0),
                target,
                how: How::Upnp { firewall, id },
                lease: LEASE_SECS,
                file: file.to_owned(),
            }))
        }
        Err(e) if e.code() == Some(upnp::FIREWALL_OFF) => Ok(Attempt::NoFirewall),
        Err(e) => Ok(Attempt::Refused(format!("the router's UPnP: {e}"))),
    }
}

impl Pinhole {
    /// The address on this machine callers are heard at.
    pub fn internal(&self) -> Ipv6Addr {
        self.target.local
    }

    /// How long until it should be renewed.
    pub fn renew_in(&self) -> Duration {
        if self.lease == 0 {
            DIRECT_CHECK
        } else {
            Duration::from_secs((self.lease as u64 / 2).max(30))
        }
    }

    /// Asks the router to go on holding it. An address this machine no
    /// longer has is never renewed: the pinhole would lead to whoever has
    /// it now.
    pub async fn renew(&mut self) -> Result<(), String> {
        if !reach::local_ip_addresses().contains(&IpAddr::V6(self.target.local)) {
            return Err(format!(
                "this computer no longer has the address {}",
                self.target.local
            ));
        }
        match &self.how {
            How::Direct => return Ok(()),
            How::Pcp { nonce } => {
                let socket = pcp::socket_v6(self.target)
                    .await
                    .map_err(|e| e.to_string())?;
                let reply =
                    pcp::map_v6(&socket, self.target, nonce, self.public.port(), LEASE_SECS)
                        .await
                        .filter(|r| {
                            r.result == pcp::SUCCESS && reach::is_public_v6(*r.external.ip())
                        })
                        .ok_or("the router's PCP didn't renew it")?;
                self.public = reply.external;
                self.lease = reply.lifetime;
            }
            How::Upnp { firewall, id } => {
                firewall
                    .renew(*id, LEASE_SECS)
                    .await
                    .map_err(|e| format!("the router's UPnP: {e}"))?;
                self.lease = LEASE_SECS;
            }
        }
        let mut record = Record::new(self.target, self.by, self.lease);
        match &self.how {
            How::Pcp { nonce } => record.nonce = Some(hex::encode(nonce)),
            How::Upnp { firewall, id } => {
                record.id = Some(*id);
                record.http_port = Some(firewall.http_port);
                record.path = Some(firewall.path.clone());
            }
            How::Direct => {}
        }
        record.write(&self.file)
    }

    /// Asks the router to let go. If it cannot be reached the record
    /// stays, for the next start.
    pub async fn close(self) -> bool {
        let gone = match &self.how {
            How::Direct => true,
            How::Pcp { nonce } => undo_pcp(self.target, nonce, self.public.port()).await,
            How::Upnp { firewall, id } => firewall.delete(*id).await.is_ok(),
        };
        if gone {
            let _ = std::fs::remove_file(&self.file);
        }
        gone
    }
}

async fn undo_pcp(target: Target, nonce: &[u8; 12], external: u16) -> bool {
    let Ok(socket) = pcp::socket_v6(target).await else {
        return false;
    };
    pcp::map_v6(&socket, target, nonce, external, 0)
        .await
        .is_some_and(|r| r.result == pcp::SUCCESS)
}

/// At a host's start: takes away a pinhole an earlier run left behind by
/// crashing, at the gateway it was made on and nowhere else.
pub async fn clear_leftover(file: &Path) {
    let Ok(text) = std::fs::read(file) else {
        return;
    };
    let Ok(record) = serde_json::from_slice::<Record>(&text) else {
        tracing::warn!("{} is not a pinhole record: ignored", file.display());
        let _ = std::fs::remove_file(file);
        return;
    };
    let gateway = gateway_now();
    let same = gateway.is_some_and(|(ip, ..)| ip == record.gateway);
    match judge_lease(record.until, same, now()) {
        Leftover::Lapsed => {
            let _ = std::fs::remove_file(file);
            return;
        }
        Leftover::Keep => {
            tracing::info!(
                "a guest port pinhole on the router at {} may be left over; it is taken away \
                 when this computer is back on that network",
                record.gateway
            );
            return;
        }
        Leftover::Undo => {}
    }
    let Some((gateway, scope, named)) = gateway else {
        return;
    };
    let target = Target {
        gateway,
        scope,
        local: record.local,
        port: record.port,
        named,
    };
    let gone = match (&record.by, &record.nonce, record.id) {
        (OpenedBy::Pcp, Some(nonce), _) => {
            let mut bytes = [0u8; 12];
            match hex::decode_to_slice(nonce, &mut bytes) {
                Ok(()) => undo_pcp(target, &bytes, record.port).await,
                Err(_) => true,
            }
        }
        (OpenedBy::Upnp, _, Some(id)) => match (record.http_port, record.path.clone()) {
            (Some(http_port), Some(path)) => upnp::Firewall {
                target,
                http_port,
                path,
            }
            .delete(id)
            .await
            .is_ok(),
            _ => true,
        },
        // Asked, and never told its number: its lease ends it.
        _ => true,
    };
    if gone {
        tracing::info!(
            "took away the guest port pinhole an earlier run left on the router at {}",
            record.gateway
        );
        let _ = std::fs::remove_file(file);
    } else {
        tracing::warn!(
            "could not take away the guest port pinhole an earlier run left on the router at \
             {}: it is tried again at the next start",
            record.gateway
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trial never reaches for the real router: with the guard on, the
    /// system's route is not read, and only a named link-local or
    /// unique-local address with its interface is asked.
    #[test]
    fn a_stand_in_asks_only_an_ipv6_router_it_was_given() {
        let real = || -> Option<(Ipv6Addr, u32)> { panic!("the real default route was read") };
        assert_eq!(choose_gateway(true, None, real), None);
        for bad in [
            "",
            "fe80::1",
            "2001:db8::1%1",
            "nonsense%1",
            "fe80::1%no-such-if",
        ] {
            assert_eq!(choose_gateway(true, Some(bad), real), None, "{bad}");
        }
        assert_eq!(
            choose_gateway(true, Some("fe80::1%7"), real),
            Some(("fe80::1".parse().unwrap(), 7, true))
        );
        // Without the guard the variable means nothing.
        let system = ("fe80::9".parse().unwrap(), 3);
        assert_eq!(
            choose_gateway(false, Some("fe80::1%7"), || Some(system)),
            Some((system.0, 3, false))
        );
    }

    /// Only an address the internet can route to is ever offered.
    #[test]
    fn only_a_public_address_is_offered() {
        for public in ["2a0e:77:7700:1::2", "2600::1"] {
            assert!(reach::is_public_v6(public.parse().unwrap()), "{public}");
        }
        for not in [
            "::1",
            "fe80::1",
            "fd7a:115c:a1e0::1",
            "2001:db8::1",
            "3fff::1",
            "2001::1",
            "2002:c000:201::1",
            "ff02::c",
        ] {
            assert!(!reach::is_public_v6(not.parse().unwrap()), "{not}");
        }
    }
}
