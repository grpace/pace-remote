//! Waking a sleeping machine through another machine of the fleet.
//!
//! A sleeping computer is off the tailnet, and Wake-on-LAN's magic packet
//! does not travel over Tailscale: it is a broadcast on the sleeping
//! machine's own local network. So:
//!
//! - Each host, while awake, reads what waking it needs (its adapters'
//!   hardware addresses, the local network each is on, whether each wakes
//!   on a packet: [`local`]), signs that with its own device key (a
//!   [`WakeCard`]) and offers it in every fleet exchange with a viewing
//!   member, beside the newest cards it holds of the fleet's other hosts.
//! - Every member keeps the newest card of each host it has seen
//!   (`wake.json` in its fleet directory), so it still has a machine's
//!   card when that machine is asleep and cannot be asked.
//! - To wake one, a member hands its card to a host that is awake on the
//!   same network ([`request`]); that host checks the card against its own
//!   roster and sends the packet to the hardware addresses the card names
//!   ([`serve`]).
//!
//! The card lives outside the roster on purpose: the roster is signed by
//! the root key and changes only on an admin device, while a host's
//! adapters and settings are its own facts and change without an admin.
//! A card is signed by the key the roster lists for that host, so a member
//! that relays another host's card cannot change what it says.

pub mod local;

use crate::{
    Fingerprint, Identity, NetError,
    fleet::{FleetDir, Roster},
    pairing::P256_SPKI_PREFIX,
    recv_control, send_control,
};
use pace_protocol::{
    control::Control,
    wake::{Adapter, WAKE_PORT, WakeCard, WakeFacts, WakeSent, magic_packet},
};
use quinn::Connection;
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    sync::Mutex,
    time::{Duration, Instant},
};

/// Prefixed to a card's bytes before signing, so a card's signature can
/// never pass for anything else a device key signs.
pub const CARD_CONTEXT: &[u8] = b"paceremote wake card v1\0";

/// The file in the fleet directory that keeps the newest card of each
/// host.
const CACHE: &str = "wake.json";

/// Why a card was not taken.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CardError {
    #[error("its key isn't a P-256 key")]
    BadKey,
    #[error("its signature doesn't verify")]
    BadSignature,
    #[error("it can't be read: {0}")]
    Malformed(String),
    #[error("it was signed by another key than the one it names")]
    WrongKey,
    #[error("the fleet's list doesn't list its key as a computer")]
    NotInRoster,
    #[error("it lists more than {MAX_ADAPTERS} network adapters")]
    TooManyAdapters,
    #[error("an adapter in it isn't one a computer would describe: {0}")]
    BadAdapter(&'static str),
}

/// The most network adapters a card may list. A host lists its own
/// physical ones; more than this is a card made to be read, not one read
/// from a machine.
pub const MAX_ADAPTERS: usize = 8;

/// The longest adapter name a card may give, in characters.
const MAX_ADAPTER_NAME: usize = 64;

/// Whether what a card says of its adapters is what a host reads from its
/// own system: at most [`MAX_ADAPTERS`]; each with a plain name, a
/// hardware address and, when it names a network, an IPv4 network in
/// `address/prefix` form whose broadcast address is the one it states, and
/// no broadcast address without a network. A host never sends to a
/// card's addresses ([`send_packets`]), but a card that says anything else
/// is refused whole by every host and member that receives it.
pub fn check_facts(facts: &WakeFacts) -> Result<(), CardError> {
    if facts.adapters.len() > MAX_ADAPTERS {
        return Err(CardError::TooManyAdapters);
    }
    if !(facts.os.is_empty() || pace_protocol::text::is_plain(&facts.os, 16)) {
        return Err(CardError::BadAdapter(
            "the system's name isn't a plain word",
        ));
    }
    for a in &facts.adapters {
        if !pace_protocol::text::is_plain(&a.name, MAX_ADAPTER_NAME) {
            return Err(CardError::BadAdapter("its name isn't a plain name"));
        }
        if a.hardware().is_none() {
            return Err(CardError::BadAdapter("its hardware address isn't one"));
        }
        if a.gateway
            .as_deref()
            .is_some_and(|g| pace_protocol::wake::parse_mac(g).is_none())
        {
            return Err(CardError::BadAdapter(
                "its gateway's hardware address isn't one",
            ));
        }
        match (&a.network, &a.broadcast) {
            (None, None) => {}
            (None, Some(_)) => {
                return Err(CardError::BadAdapter(
                    "it names a broadcast address and no network",
                ));
            }
            (Some(network), broadcast) => {
                let (address, prefix) = parse_network(network)
                    .ok_or(CardError::BadAdapter("its network isn't an IPv4 network"))?;
                let (canonical, own) = local::network(address, prefix);
                if canonical != *network {
                    return Err(CardError::BadAdapter("its network isn't an IPv4 network"));
                }
                if broadcast.as_deref().is_some_and(|b| b != own.to_string()) {
                    return Err(CardError::BadAdapter(
                        "its broadcast address isn't its own network's",
                    ));
                }
            }
        }
    }
    Ok(())
}

/// `192.168.1.0/24` as its address and prefix.
fn parse_network(text: &str) -> Option<(Ipv4Addr, u8)> {
    let (address, prefix) = text.split_once('/')?;
    let prefix: u8 = prefix.parse().ok()?;
    (prefix <= 32).then_some(())?;
    Some((address.parse().ok()?, prefix))
}

/// Signs `facts` with this host's device key.
pub fn sign(identity: &Identity, facts: &WakeFacts) -> Result<WakeCard, NetError> {
    let card = serde_json::to_string(facts).map_err(|e| NetError::Fleet(e.to_string()))?;
    let signature = identity
        .sign(CARD_CONTEXT, card.as_bytes())
        .map_err(|e| NetError::Fleet(e.to_string()))?;
    Ok(WakeCard {
        card,
        key: identity.public_key_info().to_vec(),
        signature,
    })
}

/// The facts a card says, if its signature verifies under the key it
/// carries and that key is the host it names. Says nothing about whether
/// the fleet trusts that host: see [`check`].
pub fn open(card: &WakeCard) -> Result<(Fingerprint, WakeFacts), CardError> {
    let point = card
        .key
        .strip_prefix(&P256_SPKI_PREFIX[..])
        .filter(|p| p.len() == 65 && p[0] == 4)
        .ok_or(CardError::BadKey)?;
    let mut message = CARD_CONTEXT.to_vec();
    message.extend_from_slice(card.card.as_bytes());
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, point)
        .verify(&message, &card.signature)
        .map_err(|_| CardError::BadSignature)?;
    let key = Fingerprint::from_bytes(Sha256::digest(&card.key).into());
    let facts: WakeFacts =
        serde_json::from_str(&card.card).map_err(|e| CardError::Malformed(e.to_string()))?;
    if facts.host.parse::<Fingerprint>().ok() != Some(key) {
        return Err(CardError::WrongKey);
    }
    check_facts(&facts)?;
    Ok((key, facts))
}

/// [`open`], and the roster lists the signing key as a host it trusts.
pub fn check(card: &WakeCard, roster: &Roster) -> Result<(Fingerprint, WakeFacts), CardError> {
    let (key, facts) = open(card)?;
    if !roster.trusts_host(&key) {
        return Err(CardError::NotInRoster);
    }
    Ok((key, facts))
}

/// A card this device holds, checked against its roster now.
#[derive(Debug, Clone)]
pub struct Known {
    pub host: Fingerprint,
    /// The member's name in the roster.
    pub name: String,
    pub facts: WakeFacts,
    pub card: WakeCard,
}

fn cached(dir: &FleetDir) -> Vec<WakeCard> {
    dir.read(CACHE)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// The cards this device holds, each checked against its roster now: a
/// host removed since is left out.
pub fn known(dir: &FleetDir) -> Vec<Known> {
    let Some(fleet) = dir.load().ok().flatten() else {
        return Vec::new();
    };
    cached(dir)
        .into_iter()
        .filter_map(|card| {
            let (host, facts) = check(&card, &fleet.roster).ok()?;
            let name = fleet.roster.member_with(&host)?.name.clone();
            Some(Known {
                host,
                name,
                facts,
                card,
            })
        })
        .collect()
}

/// The card this device holds for `host`, if any.
pub fn known_for(dir: &FleetDir, host: &Fingerprint) -> Option<Known> {
    known(dir).into_iter().find(|k| k.host == *host)
}

/// The file in the fleet directory that says which hosts this device is
/// waking now, and since when: a session opened meanwhile, in this
/// program or another, waits for the host to wake instead of giving up.
const WAKING: &str = "waking.json";

/// How long a wake is waited for: past this a note of one is stale.
pub const WAKE_WAIT: Duration = Duration::from_secs(120);

fn waking_notes(dir: &FleetDir) -> HashMap<String, u64> {
    std::fs::read_to_string(dir.path().join(WAKING))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Notes that this device is waking `host`, or that it no longer is.
/// Only a hint for sessions: a note that can't be written changes no
/// wake.
pub fn note_waking(dir: &FleetDir, host: &Fingerprint, waking: bool) {
    let now = unix_now();
    let mut notes = waking_notes(dir);
    notes.retain(|_, since| now.saturating_sub(*since) < WAKE_WAIT.as_secs());
    if waking {
        notes.insert(host.to_string(), now);
    } else if notes.remove(&host.to_string()).is_none() {
        return;
    }
    let path = dir.path().join(WAKING);
    let written = if notes.is_empty() {
        std::fs::remove_file(&path).or_else(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(e),
        })
    } else {
        let temp = dir
            .path()
            .join(format!(".{WAKING}.{}.tmp", std::process::id()));
        std::fs::write(&temp, serde_json::to_string(&notes).unwrap_or_default())
            .and_then(|()| std::fs::rename(&temp, &path))
    };
    if let Err(e) = written {
        tracing::debug!("couldn't note the wake of {host}: {e}");
    }
}

/// How long ago this device began waking `host`, while it still is.
pub fn waking_since(dir: &FleetDir, host: &Fingerprint) -> Option<Duration> {
    let since = *waking_notes(dir).get(&host.to_string())?;
    let ago = Duration::from_secs(unix_now().saturating_sub(since));
    (ago < WAKE_WAIT).then_some(ago)
}

/// Keeps each card that verifies, belongs to a host of this device's
/// fleet, and is newer than the one held for that host. Returns how many
/// were taken. Outside a fleet nothing is kept.
pub fn remember(dir: &FleetDir, cards: &[WakeCard]) -> Result<usize, NetError> {
    if cards.is_empty() {
        return Ok(0);
    }
    let Some(fleet) = dir.load().map_err(|e| NetError::Fleet(e.to_string()))? else {
        return Ok(0);
    };
    let mut held: HashMap<Fingerprint, (u64, WakeCard)> = HashMap::new();
    for card in cached(dir) {
        if let Ok((host, facts)) = check(&card, &fleet.roster) {
            held.insert(host, (facts.made, card));
        }
    }
    let mut taken = 0;
    for card in cards {
        match check(card, &fleet.roster) {
            Ok((host, facts)) => {
                if held.get(&host).is_none_or(|(made, _)| facts.made > *made) {
                    held.insert(host, (facts.made, card.clone()));
                    taken += 1;
                }
            }
            Err(e) => tracing::debug!("passed over a wake card: {e}"),
        }
    }
    if taken > 0 {
        let mut all: Vec<WakeCard> = held.into_values().map(|(_, card)| card).collect();
        all.sort_by(|a, b| a.card.cmp(&b.card));
        let text =
            serde_json::to_string_pretty(&all).map_err(|e| NetError::Fleet(e.to_string()))?;
        dir.write(CACHE, &text)
            .map_err(|e| NetError::Fleet(e.to_string()))?;
    }
    Ok(taken)
}

/// What a host offers a viewing member in its welcome: its own card
/// first, then the newest it holds of the fleet's other hosts.
pub fn offer(dir: &FleetDir, own: Option<&WakeCard>) -> Vec<WakeCard> {
    let own_host = own.and_then(|c| open(c).ok()).map(|(host, _)| host);
    own.cloned()
        .into_iter()
        .chain(
            known(dir)
                .into_iter()
                .filter(|k| Some(k.host) != own_host)
                .map(|k| k.card),
        )
        .collect()
}

/// Why a host would not send a wake packet.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Refusal {
    #[error("this computer is in no fleet, so it has no list to check the device against")]
    NotInFleet,
    #[error("this device isn't a device of the computer's fleet")]
    NotAMember,
    #[error("the device's wake card was refused: {0}")]
    Card(CardError),
    #[error("this computer is the device asked to wake, and it is awake")]
    ItsMe,
    #[error(
        "too many wake requests from this device: at most {MAX_REQUESTS} a minute. Wait a \
         minute and try again"
    )]
    TooMany,
}

/// The decision to send a wake packet: the caller is a viewing member of
/// this host's fleet (`roster`), the card is signed by a key the roster
/// trusts as a host, and that host is not this one. Returns the host and
/// what its card says; the packet goes only to the addresses in it.
pub fn admit(
    roster: Option<&Roster>,
    own: Fingerprint,
    caller: Fingerprint,
    card: &WakeCard,
) -> Result<(Fingerprint, WakeFacts), Refusal> {
    let roster = roster.ok_or(Refusal::NotInFleet)?;
    if !roster.admits_viewer(&caller) {
        return Err(Refusal::NotAMember);
    }
    let (host, facts) = check(card, roster).map_err(Refusal::Card)?;
    if host == own {
        return Err(Refusal::ItsMe);
    }
    Ok((host, facts))
}

/// Wake requests a host takes from one device per [`WINDOW`].
pub const MAX_REQUESTS: usize = 6;
/// The window [`MAX_REQUESTS`] counts over.
pub const WINDOW: Duration = Duration::from_secs(60);

/// Counts each caller's wake requests over the last [`WINDOW`]. A wake
/// gives no access, but a device that sent them without end would have
/// this host broadcasting on its network without end.
#[derive(Debug, Default)]
pub struct Limiter {
    seen: HashMap<Fingerprint, VecDeque<Instant>>,
}

impl Limiter {
    /// Whether `caller` may ask now; counts it if so.
    pub fn allow(&mut self, caller: Fingerprint, now: Instant) -> bool {
        let times = self.seen.entry(caller).or_default();
        while times
            .front()
            .is_some_and(|t| now.duration_since(*t) >= WINDOW)
        {
            times.pop_front();
        }
        if times.len() >= MAX_REQUESTS {
            return false;
        }
        times.push_back(now);
        true
    }
}

/// Where a magic packet for the adapter `target` goes from this machine,
/// whose adapters are `locals`: from each local adapter on the target's
/// network, to that adapter's own broadcast address; when none is, from
/// each local adapter with an address, to 255.255.255.255 (which stays on
/// that adapter's link). Never to an address the card names: a card is a
/// host's own word, and a host that lied in it must not be able to make
/// another send packets anywhere it likes. The second value says whether
/// a local adapter shared the target's network.
pub fn destinations<'a>(
    target: &Adapter,
    locals: &'a [local::Local],
) -> (Vec<(&'a local::Local, SocketAddr)>, bool) {
    let with_address = || locals.iter().filter(|l| l.address.is_some());
    let shared: Vec<_> = with_address()
        .filter(|l| l.adapter.shares_network(target))
        .map(|l| {
            let to = l.broadcast.unwrap_or(Ipv4Addr::BROADCAST);
            (l, SocketAddr::from((to, WAKE_PORT)))
        })
        .collect();
    if !shared.is_empty() {
        return (shared, true);
    }
    let anywhere = with_address()
        .map(|l| (l, SocketAddr::from((Ipv4Addr::BROADCAST, WAKE_PORT))))
        .collect();
    (anywhere, false)
}

/// Sends the magic packet for each adapter of `target` that can wake it,
/// from this machine whose adapters are `locals`, to the places
/// [`destinations`] gives. The second value is `false` when no local
/// adapter shared the target's network.
pub async fn send_packets(target: &WakeFacts, locals: &[local::Local]) -> (Vec<WakeSent>, bool) {
    let test = local::seam().and_then(|s| s.send_to);
    let mut plan: Vec<(&local::Local, SocketAddr, [u8; 6])> = Vec::new();
    let mut same_network = false;
    for adapter in target.wakeable() {
        let Some(mac) = adapter.hardware() else {
            continue;
        };
        let (to, shared) = destinations(adapter, locals);
        same_network |= shared;
        plan.extend(to.into_iter().map(|(l, to)| (l, to, mac)));
    }
    let mut sent = Vec::new();
    for (from, to, mac) in plan {
        // The test seam delivers every packet to its listener instead; the
        // report still says where it was meant for.
        let deliver = test.unwrap_or(to);
        // The test seam's stand-in adapters have addresses this machine
        // does not: its packets leave from loopback.
        let bind = match from.address {
            _ if test.is_some() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            Some(address) => IpAddr::V4(address),
            None => continue,
        };
        let result = (|| -> std::io::Result<()> {
            let socket = UdpSocket::bind((bind, 0))?;
            socket.set_broadcast(true)?;
            let packet = magic_packet(mac);
            for _ in 0..3 {
                socket.send_to(&packet, deliver)?;
            }
            Ok(())
        })();
        let via = from.adapter.name.clone();
        match result {
            Ok(()) => sent.push(WakeSent {
                mac: pace_protocol::wake::format_mac(mac),
                to: to.to_string(),
                via: Some(via),
            }),
            Err(e) => tracing::warn!("could not send a wake packet to {to} from {via}: {e}"),
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (sent, same_network)
}

/// The member's side: after a fleet exchange with purpose `wake`, asks
/// the host to wake the machine `card` describes. Returns where the host
/// sent the packet, and whether it shares that machine's network.
pub async fn request(conn: &Connection, card: WakeCard) -> Result<(Vec<WakeSent>, bool), NetError> {
    let (mut send, mut recv) = conn.open_bi().await?;
    send_control(&mut send, &Control::WakeRequest { card }).await?;
    let _ = send.finish();
    match recv_control(&mut recv).await? {
        Some(Control::WakeReport { sent, same_network }) => {
            // The host's words: shown nowhere with a line break or escape.
            let shown = |s: &str| pace_protocol::text::shown(s).into_owned();
            let sent = sent
                .into_iter()
                .map(|s| WakeSent {
                    mac: shown(&s.mac),
                    to: shown(&s.to),
                    via: s.via.as_deref().map(shown),
                })
                .collect();
            Ok((sent, same_network))
        }
        Some(Control::Bye { reason }) => Err(NetError::Refused(reason)),
        Some(other) => Err(NetError::Control(format!(
            "unexpected answer to a wake request: {other:?}"
        ))),
        None => Err(NetError::Control(
            "the computer closed the stream without answering the wake request".into(),
        )),
    }
}

/// The host's side, after a fleet exchange whose purpose was `wake`:
/// reads the request, decides with [`admit`] and the `limiter`, and sends
/// the packet. `own` is this host's key and `peer` the caller's.
pub async fn serve(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    peer: Fingerprint,
    limiter: &Mutex<Limiter>,
) -> Result<(), NetError> {
    let (mut send, mut recv) = conn.accept_bi().await?;
    let card = match recv_control(&mut recv).await? {
        Some(Control::WakeRequest { card }) => card,
        _ => {
            crate::exchange::refuse(&mut send, "expected a wake request").await;
            return Err(NetError::Control("expected a wake request".into()));
        }
    };
    let decided = if limiter.lock().unwrap().allow(peer, Instant::now()) {
        let fleet = dir.load().map_err(|e| NetError::Fleet(e.to_string()))?;
        admit(fleet.as_ref().map(|f| &f.roster), own, peer, &card)
    } else {
        Err(Refusal::TooMany)
    };
    let (host, facts) = match decided {
        Ok(ok) => ok,
        Err(why) => {
            let reason = why.to_string();
            crate::exchange::refuse(&mut send, &reason).await;
            return Err(NetError::Refused(reason));
        }
    };
    // Learn the card, and use the newest this host holds for that machine.
    let _ = remember(dir, std::slice::from_ref(&card));
    let facts = match known_for(dir, &host) {
        Some(k) if k.facts.made > facts.made => k.facts,
        _ => facts,
    };
    let locals = tokio::task::spawn_blocking(local::read)
        .await
        .unwrap_or_default();
    let (sent, same_network) = send_packets(&facts, &locals).await;
    tracing::info!(
        %peer,
        "sent {} for {host} ({}), {}",
        pace_protocol::text::count(sent.len(), "wake packet"),
        sent.iter()
            .map(|s| format!("{} to {}", s.mac, s.to))
            .collect::<Vec<_>>()
            .join(", "),
        if same_network {
            "on its network"
        } else {
            "not on its network: tried every broadcast address"
        }
    );
    send_control(&mut send, &Control::WakeReport { sent, same_network }).await?;
    crate::exchange::finish(&mut send).await;
    Ok(())
}

/// What this host says about waking it now: its adapters, read from the
/// system. Runs programs: call it off async threads. Sign it with [`sign`].
pub fn own_facts(host: Fingerprint) -> WakeFacts {
    // The chassis: Default::default(),
    // The adapters that can wake it first, and no more than a card may
    // list; a name that is not plain is made so.
    let mut adapters: Vec<Adapter> = local::read()
        .into_iter()
        .map(|l| l.adapter)
        .filter(|a| a.hardware().is_some())
        .collect();
    adapters.sort_by_key(|a| !matches!(a.wake, pace_protocol::wake::WakeOn::On));
    adapters.truncate(MAX_ADAPTERS);
    for a in &mut adapters {
        let name: String = pace_protocol::text::shown(&a.name)
            .chars()
            .take(MAX_ADAPTER_NAME)
            .collect();
        a.name = if name.trim().is_empty() {
            "adapter".into()
        } else {
            name
        };
    }
    WakeFacts {
        host: host.to_string(),
        made: pace_protocol::now_micros() / 1_000_000,
        os: std::env::consts::OS.to_owned(),
        chassis: local::chassis(),
        adapters,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::Role;

    fn facts(identity: &Identity, made: u64) -> WakeFacts {
        WakeFacts {
            host: identity.fingerprint().to_string(),
            made,
            os: "linux".into(),
            chassis: Default::default(),
            adapters: vec![Adapter {
                name: "enp5s0".into(),
                mac: "00:11:22:33:44:55".into(),
                kind: pace_protocol::wake::AdapterKind::Wired,
                network: Some("192.168.1.0/24".into()),
                broadcast: Some("192.168.1.255".into()),
                gateway: None,
                wake: pace_protocol::wake::WakeOn::On,
            }],
        }
    }

    /// Only a viewing member of this host's fleet may ask, only for a
    /// host of that fleet, with a card that host signed, and not more than
    /// the limit allows.
    #[test]
    fn who_may_ask_for_a_wake() {
        let (this_host, studio, stranger_host) = (
            Identity::generate().unwrap(),
            Identity::generate().unwrap(),
            Identity::generate().unwrap(),
        );
        let (laptop, removed, agent) = (
            Identity::generate().unwrap().fingerprint(),
            Identity::generate().unwrap().fingerprint(),
            Identity::generate().unwrap().fingerprint(),
        );
        let mut roster = Roster::new();
        roster
            .enroll("desk", Role::Host, this_host.fingerprint(), None, 0)
            .unwrap();
        roster
            .enroll("studio", Role::Host, studio.fingerprint(), None, 0)
            .unwrap();
        roster
            .enroll("laptop", Role::Viewer, laptop, None, 0)
            .unwrap();
        roster
            .enroll("old", Role::Viewer, removed, None, 0)
            .unwrap();
        roster.remove("old");
        let own = this_host.fingerprint();
        let card = sign(&studio, &facts(&studio, 10)).unwrap();

        // A member, for a host of the fleet, with that host's own card.
        let (host, said) = admit(Some(&roster), own, laptop, &card).unwrap();
        assert_eq!(host, studio.fingerprint());
        assert_eq!(said.adapters[0].mac, "00:11:22:33:44:55");

        // Not in a fleet; a removed device; a key the roster never listed
        // (an agent's); a host's key, which cannot view.
        assert_eq!(admit(None, own, laptop, &card), Err(Refusal::NotInFleet));
        for caller in [removed, agent, studio.fingerprint()] {
            assert_eq!(
                admit(Some(&roster), own, caller, &card),
                Err(Refusal::NotAMember)
            );
        }
        // A host outside the roster, even with a well-signed card.
        let outside = sign(&stranger_host, &facts(&stranger_host, 10)).unwrap();
        assert_eq!(
            admit(Some(&roster), own, laptop, &outside),
            Err(Refusal::Card(CardError::NotInRoster))
        );
        // A card naming studio but signed by another key; one whose
        // addresses were changed after signing; one with its key swapped.
        let forged = sign(&stranger_host, &facts(&studio, 10)).unwrap();
        assert_eq!(
            admit(Some(&roster), own, laptop, &forged),
            Err(Refusal::Card(CardError::WrongKey))
        );
        let mut changed = card.clone();
        changed.card = changed
            .card
            .replace("00:11:22:33:44:55", "66:77:88:99:aa:bb");
        assert_eq!(
            admit(Some(&roster), own, laptop, &changed),
            Err(Refusal::Card(CardError::BadSignature))
        );
        let mut swapped = card.clone();
        swapped.key = stranger_host.public_key_info().to_vec();
        assert_eq!(
            admit(Some(&roster), own, laptop, &swapped),
            Err(Refusal::Card(CardError::BadSignature))
        );
        // This host itself.
        let mine = sign(&this_host, &facts(&this_host, 10)).unwrap();
        assert_eq!(
            admit(Some(&roster), own, laptop, &mine),
            Err(Refusal::ItsMe)
        );
        // A host removed since its card was made.
        roster.remove("studio");
        assert_eq!(
            admit(Some(&roster), own, laptop, &card),
            Err(Refusal::Card(CardError::NotInRoster))
        );

        // The limit counts per caller, and frees up after the window.
        let mut limiter = Limiter::default();
        let start = Instant::now();
        for _ in 0..MAX_REQUESTS {
            assert!(limiter.allow(laptop, start));
        }
        assert!(!limiter.allow(laptop, start + Duration::from_secs(1)));
        assert!(limiter.allow(agent, start + Duration::from_secs(1)));
        assert!(limiter.allow(laptop, start + WINDOW));
    }

    /// A card that says more than a host reads from itself is refused when
    /// it is received: too many adapters, a broadcast address that is not
    /// its own network's, a name that could draw lines of its own.
    #[test]
    fn a_card_is_refused_unless_it_describes_a_host() {
        let studio = Identity::generate().unwrap();
        let laptop = Identity::generate().unwrap().fingerprint();
        let mut roster = Roster::new();
        roster
            .enroll("studio", Role::Host, studio.fingerprint(), None, 0)
            .unwrap();
        roster
            .enroll("laptop", Role::Viewer, laptop, None, 0)
            .unwrap();
        let own = Identity::generate().unwrap().fingerprint();
        let admitted = |facts: &WakeFacts| {
            admit(Some(&roster), own, laptop, &sign(&studio, facts).unwrap()).map(|_| ())
        };
        let good = facts(&studio, 10);
        assert_eq!(admitted(&good), Ok(()));

        let mut many = good.clone();
        many.adapters = vec![good.adapters[0].clone(); MAX_ADAPTERS + 1];
        assert_eq!(
            admitted(&many),
            Err(Refusal::Card(CardError::TooManyAdapters))
        );
        let changes: [fn(&mut Adapter); 6] = [
            |a| a.broadcast = Some("8.8.8.8".into()),
            |a| a.broadcast = Some("100.64.0.1".into()),
            |a| a.network = Some("192.168.1.7/24".into()),
            |a| a.network = None,
            |a| a.name = "enp5s0\n  To: everywhere\x1b[1A".into(),
            |a| a.mac = "not a mac".into(),
        ];
        for (i, change) in changes.iter().enumerate() {
            let mut bad = good.clone();
            change(&mut bad.adapters[0]);
            assert!(
                matches!(admitted(&bad), Err(Refusal::Card(CardError::BadAdapter(_)))),
                "change {i}"
            );
        }
    }

    /// A host sends only to its own adapters' broadcast addresses, or to
    /// 255.255.255.255 out of its own adapters: never where a card points.
    #[test]
    fn a_wake_packet_goes_only_to_a_local_broadcast() {
        let local = |name: &str, address: [u8; 4], prefix: u8| {
            let (network, broadcast) = local::network(address.into(), prefix);
            local::Local {
                adapter: Adapter {
                    name: name.into(),
                    mac: "02:00:00:00:00:01".into(),
                    kind: pace_protocol::wake::AdapterKind::Wired,
                    network: Some(network),
                    broadcast: Some(broadcast.to_string()),
                    gateway: None,
                    wake: pace_protocol::wake::WakeOn::Unknown,
                },
                address: Some(address.into()),
                broadcast: Some(broadcast),
            }
        };
        let locals = [
            local("eth0", [192, 168, 1, 20], 24),
            local("eth1", [10, 1, 2, 3], 16),
        ];
        let target = |network: &str, broadcast: &str| Adapter {
            name: "enp5s0".into(),
            mac: "00:11:22:33:44:55".into(),
            kind: pace_protocol::wake::AdapterKind::Wired,
            network: Some(network.into()),
            broadcast: Some(broadcast.into()),
            gateway: None,
            wake: pace_protocol::wake::WakeOn::On,
        };
        let to = |t: &Adapter| {
            let (d, shared) = destinations(t, &locals);
            let d: Vec<(String, String)> = d
                .into_iter()
                .map(|(l, a)| (l.adapter.name.clone(), a.to_string()))
                .collect();
            (d, shared)
        };
        // On a network this host shares: that adapter's own broadcast.
        assert_eq!(
            to(&target("192.168.1.0/24", "192.168.1.255")),
            (vec![("eth0".into(), "192.168.1.255:9".into())], true)
        );
        // A card that pointed elsewhere on that network changes nothing.
        assert_eq!(
            to(&target("192.168.1.0/24", "192.168.1.7")).0,
            vec![("eth0".to_owned(), "192.168.1.255:9".to_owned())]
        );
        // On no network it shares: 255.255.255.255 out of each adapter,
        // never the card's own address.
        let (d, shared) = to(&target("203.0.113.0/24", "203.0.113.255"));
        assert!(!shared);
        assert_eq!(
            d,
            vec![
                ("eth0".to_owned(), "255.255.255.255:9".to_owned()),
                ("eth1".to_owned(), "255.255.255.255:9".to_owned())
            ]
        );
    }
}
