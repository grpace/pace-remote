//! Asking the home router to open the guest port, and only that, for as
//! long as an invite to someone elsewhere lives.
//!
//! Three ways of asking, tried in this order: UPnP's Internet Gateway
//! Device, PCP (RFC 6887) and NAT-PMP (RFC 6886). UPnP comes first because
//! only it can read what the router already holds and whose it is. A router
//! that speaks all three may let PCP or NAT-PMP take over a person's own
//! forward to this port, and then taking "ours" away would remove theirs
//! (seen with miniupnpd). Nothing but one UDP port is ever asked for: a
//! [`Target`] holds the guest port, every request is built from it, and no
//! function here takes another.
//!
//! What was opened is written down *before* the router is asked, so a host
//! that crashes takes its mapping away at its next start
//! ([`clear_leftover`]). A lease of an hour means most routers forget it by
//! themselves as well.
//!
//! Under `PACE_STANDIN_ONLY` nothing is sent to any router unless a test
//! gateway is named ([`GATEWAY_VARIABLE`]): a trial never asks the real one.
//!
//! IPv6 has no NAT to map through, only the router's firewall: [`six`]
//! opens a pinhole there, or uses the public address as it stands.

mod gateway;
// Public to the fuzz targets alone (`fuzz/`): what a router answers.
#[cfg(not(fuzzing))]
mod pcp;
#[cfg(fuzzing)]
pub mod pcp;
pub mod six;
#[cfg(not(fuzzing))]
mod upnp;
#[cfg(fuzzing)]
pub mod upnp;

use crate::standin;
use pace_protocol::control::{DoorBlocked, OpenedBy};
use serde::{Deserialize, Serialize};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::RwLock,
    time::Duration,
};

/// How long the router is asked to hold the port, seconds. It is renewed
/// at half of this while an invite lives.
pub const LEASE_SECS: u32 = 3600;

/// What the mapping is called in the router's own list. It is also how a
/// mapping of ours is told from one a person made.
pub const DESCRIPTION: &str = "Pace Remote guest port";

/// Names the gateway a stand-in machine may ask. Read only under
/// `PACE_STANDIN_ONLY`; without that guard it means nothing.
pub const GATEWAY_VARIABLE: &str = "PACE_TEST_GATEWAY";

/// How often a mapping with no lease is checked on.
const PERMANENT_CHECK: Duration = Duration::from_secs(600);

/// Why the guest port could not be opened: the reason the apps put in
/// words, and the detail for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub why: DoorBlocked,
    pub detail: String,
}

impl Failure {
    fn new(why: DoorBlocked, detail: impl Into<String>) -> Self {
        Self {
            why,
            detail: detail.into(),
        }
    }
}

/// What may be asked for: this machine's address towards the router, and
/// the guest port on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub gateway: Ipv4Addr,
    pub local: Ipv4Addr,
    pub port: u16,
    /// The gateway was named for a trial: it alone is spoken to, never the
    /// network's multicast group.
    pub named: bool,
}

/// The gateway to ask. Under the stand-in guard it is the one named, and
/// the system's default route is not even looked at; without the guard
/// the name means nothing.
pub fn choose_gateway(
    stand_in: bool,
    named: Option<&str>,
    system: impl FnOnce() -> Option<Ipv4Addr>,
) -> Result<(Ipv4Addr, bool), Failure> {
    if stand_in {
        let Some(named) = named.filter(|n| !n.is_empty()) else {
            return Err(Failure::new(
                DoorBlocked::NotAsked,
                format!(
                    "{} is set, so no router is asked unless {GATEWAY_VARIABLE} names a test one",
                    standin::VARIABLE
                ),
            ));
        };
        let ip: Ipv4Addr = named.parse().map_err(|_| {
            Failure::new(
                DoorBlocked::NotAsked,
                format!("{GATEWAY_VARIABLE} isn't an IPv4 address"),
            )
        })?;
        if !ip.is_private() {
            return Err(Failure::new(
                DoorBlocked::NotAsked,
                format!("{GATEWAY_VARIABLE} must be a private address"),
            ));
        }
        return Ok((ip, true));
    }
    system()
        .map(|ip| (ip, false))
        .ok_or_else(|| Failure::new(DoorBlocked::NotAsked, "this computer has no default route"))
}

fn gateway_now() -> Result<(Ipv4Addr, bool), Failure> {
    let named = std::env::var(GATEWAY_VARIABLE).ok();
    choose_gateway(standin::only(), named.as_deref(), gateway::default_v4)
}

/// Works out what to ask for: the gateway, this machine's address towards
/// it, and the port the guest door hears on at that address. `door` is
/// where the guest port is open; nothing else can be mapped.
pub fn target(door: &[SocketAddr]) -> Result<Target, Failure> {
    let (gateway, named) = gateway_now()?;
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .and_then(|s| s.connect((gateway, pcp::PORT)).map(|()| s))
        .map_err(|e| Failure::new(DoorBlocked::NotAsked, format!("no route to {gateway}: {e}")))?;
    let local = match socket.local_addr() {
        Ok(SocketAddr::V4(at)) => *at.ip(),
        _ => {
            return Err(Failure::new(
                DoorBlocked::NotAsked,
                "no IPv4 address towards the router",
            ));
        }
    };
    let port = door
        .iter()
        .find(|at| at.ip() == IpAddr::V4(local))
        .map(SocketAddr::port)
        .ok_or_else(|| {
            Failure::new(
                DoorBlocked::NotAsked,
                format!("the guest port isn't open at {local}, the address towards the router"),
            )
        })?;
    Ok(Target {
        gateway,
        local,
        port,
        named,
    })
}

/// What a router's own outside address says about reaching it from the
/// internet.
pub fn judge_outside(ip: Ipv4Addr) -> Result<(), DoorBlocked> {
    let [a, b, ..] = ip.octets();
    if ip.is_unspecified() {
        // The router has no outside address yet.
        Err(DoorBlocked::Refused)
    } else if a == 100 && (64..128).contains(&b) {
        Err(DoorBlocked::CarrierNat)
    } else if ip.is_private() || ip.is_link_local() || ip.is_loopback() {
        Err(DoorBlocked::DoubleNat)
    } else {
        Ok(())
    }
}

/// Whether a caller may be heard at a guest listener on a local address.
/// A caller from a local network always may; one from beyond only at an
/// address that is open to the internet now: the one the router holds the
/// port for, an IPv4 port a person forwarded by hand, or the IPv6 address
/// an invite for someone elsewhere names. Read for every handshake.
#[derive(Debug, Default)]
pub struct DoorGate(RwLock<GateOpen>);

#[derive(Debug, Default, Clone, Copy)]
struct GateOpen {
    v4: Option<Ipv4Addr>,
    /// Forwarded by hand, to whichever IPv4 address.
    by_hand: bool,
    v6: Option<Ipv6Addr>,
}

impl DoorGate {
    fn set(&self, change: impl FnOnce(&mut GateOpen)) {
        change(&mut self.0.write().unwrap_or_else(|e| e.into_inner()));
    }

    fn read(&self) -> GateOpen {
        *self.0.read().unwrap_or_else(|e| e.into_inner())
    }

    /// The router holds the guest port for `ip`.
    pub fn open_at(&self, ip: Ipv4Addr) {
        self.set(|open| {
            open.v4 = Some(ip);
            open.by_hand = false;
        });
    }

    /// A person forwarded the port on their router.
    pub fn open_by_hand(&self) {
        self.set(|open| {
            open.v4 = None;
            open.by_hand = true;
        });
    }

    /// Callers from the internet are heard at this IPv6 address.
    pub fn open_v6(&self, ip: Ipv6Addr) {
        self.set(|open| open.v6 = Some(ip));
    }

    /// The IPv6 address open to the internet, if one is.
    pub fn open_v6_at(&self) -> Option<Ipv6Addr> {
        self.read().v6
    }

    /// Nothing from beyond the local network is heard on IPv4.
    pub fn close_v4(&self) {
        self.set(|open| {
            open.v4 = None;
            open.by_hand = false;
        });
    }

    /// Nothing from beyond the local network is heard on IPv6.
    pub fn close_v6(&self) {
        self.set(|open| open.v6 = None);
    }

    /// Nothing from beyond the local network is heard.
    pub fn close(&self) {
        self.set(|open| *open = GateOpen::default());
    }

    /// Whether a caller at `from` is heard on `listener`: one nearby always
    /// is, one from beyond only through a way that is open.
    pub fn hears(&self, from: IpAddr, listener: IpAddr) -> bool {
        // A neighbor on IPv6 mostly has an address from the public range:
        // the subnet says it is one, not the range.
        if crate::reach::is_nearby(from) {
            return true;
        }
        let open = self.read();
        match listener {
            IpAddr::V4(at) => open.by_hand || open.v4 == Some(at),
            IpAddr::V6(at) => open.v6 == Some(at),
        }
    }
}

/// How an open mapping was asked for, and so how it is renewed and undone.
#[derive(Debug, Clone)]
enum How {
    Pcp { nonce: [u8; 12] },
    NatPmp,
    Upnp(upnp::Igd),
}

/// The guest port, held open by the router.
#[derive(Debug)]
pub struct Mapping {
    pub by: OpenedBy,
    /// The public address and port the router answers on.
    pub public: SocketAddrV4,
    target: Target,
    how: How,
    /// Seconds the router said it holds it; 0 until told to let go.
    lease: u32,
    /// A mapping of ours, to take away at the end. A rule a person made
    /// for this same port is used and never removed.
    owned: bool,
    file: PathBuf,
}

/// What is written down before a router is asked, so a crash cannot leave
/// the port open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    by: OpenedBy,
    gateway: Ipv4Addr,
    local: Ipv4Addr,
    port: u16,
    external: u16,
    /// When the router forgets it by itself, seconds since the Unix
    /// epoch; absent for a mapping with no lease.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nonce: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    control: Option<upnp::Igd>,
}

fn now() -> u64 {
    pace_protocol::now_micros() / 1_000_000
}

impl Record {
    fn new(target: Target, by: OpenedBy, external: u16, lease: u32) -> Self {
        Self {
            by,
            gateway: target.gateway,
            local: target.local,
            port: target.port,
            external,
            until: (lease > 0).then(|| now() + lease as u64),
            nonce: None,
            control: None,
        }
    }

    fn write(&self, file: &Path) -> Result<(), Failure> {
        let text = serde_json::to_vec(self).expect("a record serializes");
        let wrote = (|| {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let part = file.with_extension("part");
            std::fs::write(&part, text)?;
            std::fs::rename(&part, file)
        })();
        // Not asking is the safe way to fail: a mapping nobody wrote down
        // could outlive the host.
        wrote.map_err(|e| {
            Failure::new(
                DoorBlocked::Refused,
                format!("can't write down the mapping at {}: {e}", file.display()),
            )
        })
    }
}

/// One way of asking, and what it came to.
enum Attempt {
    Mapped(Mapping),
    /// Nothing answers this way of asking.
    Silent,
    /// Answered, and would not.
    Refused(String),
    /// Answered, and no mapping would help: stop asking.
    DeadEnd(Failure),
}

/// Asks the router for the guest port: UPnP, then PCP, then NAT-PMP.
///
/// The record on disk only ever describes a mapping of ours: a way of
/// asking that came to nothing takes its record back before the next is
/// tried, so a later start cannot undo something that was never ours.
pub async fn open(target: Target, file: &Path) -> Result<Mapping, Failure> {
    let mut refused = None;
    for attempt in 0..3 {
        let tried = match attempt {
            0 => open_upnp(target, file).await,
            1 => open_pcp(target, file).await,
            _ => open_natpmp(target, file).await,
        };
        match tried {
            Ok(Attempt::Mapped(mapping)) => {
                if !mapping.owned {
                    let _ = std::fs::remove_file(file);
                }
                return Ok(mapping);
            }
            Ok(Attempt::Silent) => {
                let _ = std::fs::remove_file(file);
            }
            Ok(Attempt::Refused(why)) => {
                let _ = std::fs::remove_file(file);
                refused = Some(why);
            }
            Ok(Attempt::DeadEnd(failure)) | Err(failure) => {
                let _ = std::fs::remove_file(file);
                return Err(failure);
            }
        }
    }
    Err(match refused {
        Some(why) => Failure::new(DoorBlocked::Refused, why),
        None => Failure::new(
            DoorBlocked::NoRouter,
            format!("nothing at {} answers UPnP, PCP or NAT-PMP", target.gateway),
        ),
    })
}

fn random_nonce() -> [u8; 12] {
    use ring::rand::SecureRandom;
    let mut nonce = [0u8; 12];
    ring::rand::SystemRandom::new()
        .fill(&mut nonce)
        .expect("the system's random source works");
    nonce
}

async fn open_pcp(target: Target, file: &Path) -> Result<Attempt, Failure> {
    let Ok(socket) = pcp::socket(target).await else {
        return Ok(Attempt::Silent);
    };
    let nonce = random_nonce();
    let mut record = Record::new(target, OpenedBy::Pcp, target.port, LEASE_SECS);
    record.nonce = Some(hex::encode(nonce));
    record.write(file)?;
    let Some(reply) = pcp::map(&socket, target, &nonce, target.port, LEASE_SECS).await else {
        return Ok(Attempt::Silent);
    };
    match reply.result {
        pcp::SUCCESS => {}
        // Speaks an older version: NAT-PMP is asked next.
        pcp::UNSUPPORTED_VERSION => return Ok(Attempt::Silent),
        code => {
            return Ok(Attempt::Refused(format!(
                "the router's PCP said no ({code})"
            )));
        }
    }
    if let Err(why) = judge_outside(*reply.external.ip()) {
        // Open for nobody: not left in place.
        let _ = pcp::map(&socket, target, &nonce, reply.external.port(), 0).await;
        return Ok(Attempt::DeadEnd(Failure::new(
            why,
            format!("the router's outside address is {}", reply.external.ip()),
        )));
    }
    record.external = reply.external.port();
    record.until = Some(now() + reply.lifetime as u64);
    record.write(file)?;
    Ok(Attempt::Mapped(Mapping {
        by: OpenedBy::Pcp,
        public: reply.external,
        target,
        how: How::Pcp { nonce },
        lease: reply.lifetime,
        owned: true,
        file: file.to_owned(),
    }))
}

async fn open_natpmp(target: Target, file: &Path) -> Result<Attempt, Failure> {
    let Ok(socket) = pcp::socket(target).await else {
        return Ok(Attempt::Silent);
    };
    // The outside address first: no mapping is made that would help nobody.
    let outside = match pcp::natpmp_outside(&socket).await {
        None => return Ok(Attempt::Silent),
        Some(Err(code)) => {
            return Ok(Attempt::Refused(format!(
                "the router's NAT-PMP said no ({code})"
            )));
        }
        Some(Ok(ip)) => ip,
    };
    if let Err(why) = judge_outside(outside) {
        return Ok(Attempt::DeadEnd(Failure::new(
            why,
            format!("the router's outside address is {outside}"),
        )));
    }
    let mut record = Record::new(target, OpenedBy::NatPmp, target.port, LEASE_SECS);
    record.write(file)?;
    let Some(reply) = pcp::natpmp_map(&socket, target.port, target.port, LEASE_SECS).await else {
        return Ok(Attempt::Silent);
    };
    if reply.result != 0 {
        return Ok(Attempt::Refused(format!(
            "the router's NAT-PMP said no ({})",
            reply.result
        )));
    }
    record.external = reply.external;
    record.until = Some(now() + reply.lifetime as u64);
    record.write(file)?;
    Ok(Attempt::Mapped(Mapping {
        by: OpenedBy::NatPmp,
        public: SocketAddrV4::new(outside, reply.external),
        target,
        how: How::NatPmp,
        lease: reply.lifetime,
        owned: true,
        file: file.to_owned(),
    }))
}

/// A few places on the router's outside to try when the guest port's own
/// number is taken there.
fn other_ports() -> [u16; 3] {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 6];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .expect("the system's random source works");
    [0, 2, 4].map(|i| {
        let n = u16::from_be_bytes([bytes[i], bytes[i + 1]]);
        49152 + n % (65535 - 49152)
    })
}

async fn open_upnp(target: Target, file: &Path) -> Result<Attempt, Failure> {
    let Some(igd) = upnp::discover(target).await else {
        return Ok(Attempt::Silent);
    };
    let outside = match igd.outside().await {
        Ok(ip) => ip,
        Err(e) => return Ok(Attempt::Refused(format!("the router's UPnP: {e}"))),
    };
    if let Err(why) = judge_outside(outside) {
        return Ok(Attempt::DeadEnd(Failure::new(
            why,
            format!("the router's outside address is {outside}"),
        )));
    }
    let [a, b, c] = other_ports();
    let mut refused = None;
    for external in [target.port, a, b, c] {
        // What is there now decides: never written over, and someone's
        // own forward of this very port is simply used.
        let there = igd.entry(external).await.unwrap_or(None);
        match upnp::judge_entry(there.as_ref(), target) {
            upnp::Existing::Someone => continue,
            upnp::Existing::ForwardedToUs => {
                return Ok(Attempt::Mapped(Mapping {
                    by: OpenedBy::ByHand,
                    public: SocketAddrV4::new(outside, external),
                    target,
                    how: How::Upnp(igd),
                    lease: 0,
                    owned: false,
                    file: file.to_owned(),
                }));
            }
            upnp::Existing::Free | upnp::Existing::Ours => {}
        }
        let mut record = Record::new(target, OpenedBy::Upnp, external, LEASE_SECS);
        record.control = Some(igd.clone());
        record.write(file)?;
        let mut lease = LEASE_SECS;
        let mut added = igd.add(external, target, lease).await;
        if matches!(&added, Err(e) if e.code() == Some(upnp::ONLY_PERMANENT)) {
            // An older router: no lease, so only our own removal, or the
            // next start's, takes it away.
            lease = 0;
            record.until = None;
            record.write(file)?;
            added = igd.add(external, target, 0).await;
        }
        match added {
            Ok(()) => {
                return Ok(Attempt::Mapped(Mapping {
                    by: OpenedBy::Upnp,
                    public: SocketAddrV4::new(outside, external),
                    target,
                    how: How::Upnp(igd),
                    lease,
                    owned: true,
                    file: file.to_owned(),
                }));
            }
            Err(e) if e.code() == Some(upnp::CONFLICT) => {}
            Err(e) => {
                refused = Some(format!("the router's UPnP: {e}"));
                break;
            }
        }
    }
    let _ = std::fs::remove_file(file);
    Ok(match refused {
        Some(why) => Attempt::Refused(why),
        None => Attempt::DeadEnd(Failure::new(
            DoorBlocked::Taken,
            "another device holds the port on the router",
        )),
    })
}

impl Mapping {
    /// The address on this machine the router sends callers to.
    pub fn internal(&self) -> Ipv4Addr {
        self.target.local
    }

    /// How long until it should be renewed.
    pub fn renew_in(&self) -> Duration {
        if self.lease == 0 {
            PERMANENT_CHECK
        } else {
            Duration::from_secs((self.lease as u64 / 2).max(30))
        }
    }

    /// Asks the router to go on holding the port. The public address may
    /// have moved; a router that will not is an error for the caller to
    /// say.
    pub async fn renew(&mut self) -> Result<(), Failure> {
        let lost = |detail: String| Failure::new(DoorBlocked::Lost, detail);
        // This machine moved off that address: renewing would keep a port
        // open to whichever device has it now.
        if !crate::reach::local_ip_addresses().contains(&IpAddr::V4(self.target.local)) {
            return Err(lost(format!(
                "this computer no longer has the address {}",
                self.target.local
            )));
        }
        match &self.how {
            How::Pcp { nonce } => {
                let socket = pcp::socket(self.target)
                    .await
                    .map_err(|e| lost(e.to_string()))?;
                let reply = pcp::map(&socket, self.target, nonce, self.public.port(), LEASE_SECS)
                    .await
                    .filter(|r| r.result == pcp::SUCCESS)
                    .ok_or_else(|| lost("the router's PCP didn't renew it".to_owned()))?;
                judge_outside(*reply.external.ip())
                    .map_err(|why| Failure::new(why, "the router's outside address moved"))?;
                self.public = reply.external;
                self.lease = reply.lifetime;
            }
            How::NatPmp => {
                let socket = pcp::socket(self.target)
                    .await
                    .map_err(|e| lost(e.to_string()))?;
                let reply =
                    pcp::natpmp_map(&socket, self.target.port, self.public.port(), LEASE_SECS)
                        .await
                        .filter(|r| r.result == 0)
                        .ok_or_else(|| lost("the router's NAT-PMP didn't renew it".to_owned()))?;
                let outside = match pcp::natpmp_outside(&socket).await {
                    Some(Ok(ip)) => ip,
                    _ => *self.public.ip(),
                };
                judge_outside(outside)
                    .map_err(|why| Failure::new(why, "the router's outside address moved"))?;
                self.public = SocketAddrV4::new(outside, reply.external);
                self.lease = reply.lifetime;
            }
            How::Upnp(igd) => {
                let outside = igd
                    .outside()
                    .await
                    .map_err(|e| lost(format!("the router's UPnP: {e}")))?;
                judge_outside(outside)
                    .map_err(|why| Failure::new(why, "the router's outside address moved"))?;
                if self.owned {
                    igd.add(self.public.port(), self.target, self.lease)
                        .await
                        .map_err(|e| lost(format!("the router's UPnP: {e}")))?;
                } else {
                    let there = igd.entry(self.public.port()).await.unwrap_or(None);
                    if upnp::judge_entry(there.as_ref(), self.target)
                        != upnp::Existing::ForwardedToUs
                    {
                        return Err(lost("the forward on the router is gone".to_owned()));
                    }
                }
                self.public = SocketAddrV4::new(outside, self.public.port());
            }
        }
        if self.owned {
            let mut record = Record::new(self.target, self.by, self.public.port(), self.lease);
            match &self.how {
                How::Pcp { nonce } => record.nonce = Some(hex::encode(nonce)),
                How::Upnp(igd) => record.control = Some(igd.clone()),
                How::NatPmp => {}
            }
            record.write(&self.file)?;
        }
        Ok(())
    }

    /// Asks the router to let go. What was not ours stays. If the router
    /// cannot be reached the record stays too, for the next start.
    pub async fn close(self) -> bool {
        if !self.owned {
            return true;
        }
        let gone = match &self.how {
            How::Pcp { nonce } => undo_pcp(self.target, nonce, self.public.port()).await,
            How::NatPmp => undo_natpmp(self.target).await,
            How::Upnp(igd) => undo_upnp(igd, self.target, self.public.port()).await,
        };
        if gone {
            let _ = std::fs::remove_file(&self.file);
        }
        gone
    }
}

async fn undo_pcp(target: Target, nonce: &[u8; 12], external: u16) -> bool {
    let Ok(socket) = pcp::socket(target).await else {
        return false;
    };
    pcp::map(&socket, target, nonce, external, 0)
        .await
        .is_some_and(|r| r.result == pcp::SUCCESS)
}

async fn undo_natpmp(target: Target) -> bool {
    let Ok(socket) = pcp::socket(target).await else {
        return false;
    };
    pcp::natpmp_map(&socket, target.port, 0, 0)
        .await
        .is_some_and(|r| r.result == 0)
}

/// Takes our mapping away, only if what the router holds there is ours.
async fn undo_upnp(igd: &upnp::Igd, target: Target, external: u16) -> bool {
    match igd.entry(external).await {
        Ok(there) => match upnp::judge_entry(there.as_ref(), target) {
            upnp::Existing::Ours => igd.delete(external).await.is_ok(),
            // Gone already, or no longer ours: nothing of ours is left.
            _ => true,
        },
        Err(_) => false,
    }
}

/// What a leftover record asks of the gateway in force now.
#[derive(Debug, PartialEq, Eq)]
enum Leftover {
    /// The router has forgotten it by itself: only the record is left.
    Lapsed,
    /// Ask this gateway to take it away.
    Undo,
    /// Another network, or a trial with no gateway named: not asked, and
    /// kept for a later start.
    Keep,
}

fn judge_leftover(record: &Record, gateway: Result<Ipv4Addr, ()>, now: u64) -> Leftover {
    judge_lease(record.until, gateway == Ok(record.gateway), now)
}

/// What a record with this lease asks, given whether the gateway in force
/// now is the one it was made on.
fn judge_lease(until: Option<u64>, same_gateway: bool, now: u64) -> Leftover {
    if until.is_some_and(|until| now >= until) {
        Leftover::Lapsed
    } else if same_gateway {
        Leftover::Undo
    } else {
        Leftover::Keep
    }
}

/// At a host's start: takes away a mapping an earlier run left behind by
/// crashing. Returns whether anything was there.
pub async fn clear_leftover(file: &Path) -> bool {
    let Ok(text) = std::fs::read(file) else {
        return false;
    };
    let Ok(record) = serde_json::from_slice::<Record>(&text) else {
        tracing::warn!("{} is not a mapping record: ignored", file.display());
        let _ = std::fs::remove_file(file);
        return false;
    };
    let gateway = gateway_now().map(|(ip, _)| ip).map_err(|_| ());
    match judge_leftover(&record, gateway, now()) {
        Leftover::Lapsed => {
            let _ = std::fs::remove_file(file);
            return true;
        }
        Leftover::Keep => {
            tracing::info!(
                "a guest port mapping on the router at {} may be left over; it is taken away \
                 when this computer is back on that network",
                record.gateway
            );
            return true;
        }
        Leftover::Undo => {}
    }
    let target = Target {
        gateway: record.gateway,
        local: record.local,
        port: record.port,
        named: standin::only(),
    };
    let gone = match (&record.by, &record.nonce, &record.control) {
        (OpenedBy::Pcp, Some(nonce), _) => {
            let mut bytes = [0u8; 12];
            match hex::decode_to_slice(nonce, &mut bytes) {
                Ok(()) => undo_pcp(target, &bytes, record.external).await,
                Err(_) => true,
            }
        }
        (OpenedBy::NatPmp, ..) => undo_natpmp(target).await,
        (OpenedBy::Upnp, _, Some(igd)) => undo_upnp(igd, target, record.external).await,
        _ => true,
    };
    if gone {
        tracing::info!(
            "took away the guest port mapping an earlier run left on the router at {}",
            record.gateway
        );
        let _ = std::fs::remove_file(file);
    } else {
        tracing::warn!(
            "could not take away the guest port mapping an earlier run left on the router at {}: \
             it is tried again at the next start",
            record.gateway
        );
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    /// A trial never reaches for the real router: with the guard on, the
    /// system's default route is not even read, and only a private address
    /// that was named is asked.
    #[test]
    fn a_stand_in_asks_only_a_router_it_was_given() {
        let real = || -> Option<Ipv4Addr> { panic!("the real default route was read") };
        assert_eq!(
            choose_gateway(true, None, real).unwrap_err().why,
            DoorBlocked::NotAsked
        );
        assert!(choose_gateway(true, Some(""), real).is_err());
        assert!(choose_gateway(true, Some("not an address"), real).is_err());
        assert!(choose_gateway(true, Some("8.8.8.8"), real).is_err());
        assert_eq!(
            choose_gateway(true, Some("192.168.77.1"), real).unwrap(),
            ("192.168.77.1".parse().unwrap(), true)
        );
        // Without the guard the variable means nothing.
        let system = "10.0.0.1".parse().unwrap();
        assert_eq!(
            choose_gateway(false, Some("192.168.77.1"), || Some(system)).unwrap(),
            (system, false)
        );
    }

    /// A router whose outside address nobody can reach is said to be
    /// that, rather than opened for nothing.
    #[test]
    fn dead_ends_are_told_from_a_public_address() {
        for (outside, why) in [
            ("100.64.0.1", Some(DoorBlocked::CarrierNat)),
            ("100.127.255.254", Some(DoorBlocked::CarrierNat)),
            ("192.168.1.2", Some(DoorBlocked::DoubleNat)),
            ("10.20.30.40", Some(DoorBlocked::DoubleNat)),
            ("172.16.0.1", Some(DoorBlocked::DoubleNat)),
            ("169.254.1.1", Some(DoorBlocked::DoubleNat)),
            ("0.0.0.0", Some(DoorBlocked::Refused)),
            ("100.128.0.1", None),
            ("203.0.113.7", None),
        ] {
            assert_eq!(
                judge_outside(outside.parse().unwrap()).err(),
                why,
                "{outside}"
            );
        }
    }

    /// Beyond the local network, a caller is heard only while the router
    /// holds the port, and only at the address it holds it for.
    #[test]
    fn the_door_hears_the_internet_only_while_mapped() {
        let gate = DoorGate::default();
        let (lan, other) = (ip("192.168.1.20"), ip("192.168.2.20"));
        let (neighbor, stranger) = (ip("192.168.1.30"), ip("203.0.113.9"));
        assert!(gate.hears(neighbor, lan));
        assert!(!gate.hears(stranger, lan));
        gate.open_at("192.168.1.20".parse().unwrap());
        assert!(gate.hears(stranger, lan));
        assert!(!gate.hears(stranger, other));
        assert!(gate.hears(neighbor, other));
        gate.close();
        assert!(!gate.hears(stranger, lan));
        gate.open_by_hand();
        assert!(gate.hears(stranger, other));
        gate.close();
        assert!(!gate.hears(stranger, other));
    }

    /// On IPv6 too a stranger is heard only at the one address that is
    /// open, and a port forwarded by hand on IPv4 opens nothing on IPv6.
    #[test]
    fn the_door_hears_ipv6_only_at_the_address_that_is_open() {
        let gate = DoorGate::default();
        let (open, other) = (ip("2001:db8:1::20"), ip("2001:db8:1::21"));
        let stranger = ip("2001:db8:9::9");
        assert!(!gate.hears(stranger, open));
        gate.open_by_hand();
        assert!(!gate.hears(stranger, open));
        gate.close();
        gate.open_v6("2001:db8:1::20".parse().unwrap());
        assert!(gate.hears(stranger, open));
        assert!(!gate.hears(stranger, other));
        assert!(!gate.hears(stranger, ip("192.168.1.20")));
        gate.close_v6();
        assert!(!gate.hears(stranger, open));
        // A link-local or unique-local caller is a neighbor, as on IPv4.
        assert!(gate.hears(ip("fe80::5"), open));
        assert!(gate.hears(ip("fd12:3456::5"), open));
    }

    /// A leftover is only ever undone at the gateway it was made on, and
    /// never by a trial that was given no gateway.
    #[test]
    fn a_leftover_is_taken_away_only_at_its_own_router() {
        let target = Target {
            gateway: "192.168.77.1".parse().unwrap(),
            local: "192.168.77.2".parse().unwrap(),
            port: 47603,
            named: false,
        };
        let mut record = Record::new(target, OpenedBy::NatPmp, 47603, 0);
        record.until = Some(1000);
        assert_eq!(
            judge_leftover(&record, Ok(target.gateway), 999),
            Leftover::Undo
        );
        assert_eq!(
            judge_leftover(&record, Ok("10.0.0.1".parse().unwrap()), 999),
            Leftover::Keep
        );
        assert_eq!(judge_leftover(&record, Err(()), 999), Leftover::Keep);
        assert_eq!(judge_leftover(&record, Err(()), 1000), Leftover::Lapsed);
        // No lease: it never lapses by itself.
        record.until = None;
        assert_eq!(judge_leftover(&record, Err(()), u64::MAX), Leftover::Keep);
    }
}
