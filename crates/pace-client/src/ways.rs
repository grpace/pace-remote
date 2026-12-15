//! Where a computer of the fleet is, and which way leads to it: over the
//! tailnet (through the Tailscale app, or the node built into Pace
//! Remote), on the local network, or at an address its person gave.
//!
//! Every lookup of a computer's address goes through here, for a screen, a
//! terminal, a file listing or a roster sync. Nothing found is trusted:
//! whichever address is tried, the computer there must prove the host key
//! the roster lists (`pace_network::reach`).

use crate::hosts;
use pace_network::{
    Fingerprint, Identity, ServerTrust,
    fleet::FleetDir,
    reach::{self, Way},
};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

/// One place to try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Found {
    pub addr: SocketAddr,
    pub way: Way,
}

fn found(addr: SocketAddr) -> Found {
    Found {
        addr,
        way: reach::way_to(addr, pace_network::tailnet::built_in().is_some()),
    }
}

/// The roster's host that `name` or `address` means, with its fleet's ID:
/// what it announces itself as on a local network is made of both.
fn host_key(fleet: &FleetDir, name: &str, address: &str) -> Option<(String, Fingerprint, bool)> {
    let fleet = fleet.load().ok().flatten()?;
    let same = |a: &str| hosts::normalize(a).is_ok_and(|a| a == address);
    let by_address = fleet
        .roster
        .members
        .iter()
        .find(|m| m.host.is_some() && m.address.as_deref().is_some_and(same));
    let host = address.rsplit_once(':').map_or(address, |(h, _)| h);
    let member = fleet
        .roster
        .members
        .iter()
        .find(|m| m.host.is_some() && m.name == name)
        .or(by_address)
        .or_else(|| {
            fleet
                .roster
                .members
                .iter()
                .find(|m| m.host.is_some() && m.name.eq_ignore_ascii_case(host))
        })?;
    Some((fleet.id(), member.host?, by_address.is_some()))
}

/// The host key the roster lists for the computer called `name` at
/// `address`: the only key a session with it may be answered by. `None`
/// for an address the roster does not know, which the fleet exchange then
/// judges by whether the key is any host's of the fleet.
pub(crate) fn roster_key(fleet: &FleetDir, name: &str, address: &str) -> Option<Fingerprint> {
    host_key(fleet, name, address).map(|(_, key, _)| key)
}

/// Every place the computer called `name`, at `address` (`host:port`, as
/// [`hosts::normalize`] leaves it), may be, the tailnet's first: the
/// recommended way, and the one Tailscale vouches for.
///
/// `any_address`: its person said to go wherever the address leads. An
/// address written out as numbers always is; so is a name its person set
/// on this device. A name from the roster leads only to this machine, a
/// tailnet or a local network: a name's answer is not its person's word.
pub(crate) async fn candidates(
    fleet: &FleetDir,
    name: &str,
    address: &str,
    any_address: bool,
) -> Result<Vec<Found>, String> {
    // Which Tailscale this device uses now: the app's, or the one built
    // into Pace Remote, whose sockets are its own.
    pace_network::tailnet::choose_lately(fleet.path()).await;
    let key = host_key(fleet, name, address);
    let mut out: Vec<Found> = Vec::new();
    let mut refused = None;
    let host = address.rsplit_once(':').map_or(address, |(h, _)| h);
    if let Ok(addr) = address.parse::<SocketAddr>() {
        // An address written out is taken as written.
        out.push(found(addr));
    } else {
        let Some(port) = address
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse::<u16>().ok())
        else {
            return Err(format!("{address} isn't a computer's name or address."));
        };
        // A name the roster did not give came from this device's person.
        let by_person = any_address || key.as_ref().is_none_or(|(_, _, from_roster)| !from_roster);
        // Among the tailnet's own devices first, so a machine of the same
        // name elsewhere cannot stand in for one.
        if let Some(api) = pace_network::tailscale::here()
            && let Ok(Ok(Some(ip))) =
                tokio::time::timeout(Duration::from_secs(2), api.resolve(host)).await
        {
            out.push(found(SocketAddr::new(ip, port)));
        }
        if out.is_empty() {
            let lookup = address.to_owned();
            match tokio::task::spawn_blocking(move || hosts::resolve(&lookup)).await {
                Ok(Ok(addr)) if reach::may_dial(addr.ip(), by_person) => out.push(found(addr)),
                Ok(Ok(addr)) => refused = Some(addr),
                _ => {}
            }
        }
    }
    // Where it says it is on the local network (`pace_network::lan`). A
    // program that began looking just now gives the answers a moment: up
    // to 1.2 s when it has nowhere else to try, and beside a place it has
    // already, a glance of 0.3 s, which a host on the same network
    // answers well within. Until 2026-12-15 that was 1.2 s as well, and a
    // viewer opened from the app, a process of its own, waited it at
    // every open before connecting at all.
    let looking = pace_network::lan::look();
    let most = match (out.is_empty(), looking) {
        (true, _) => 12,
        (false, false) => 3,
        (false, true) => 0,
    };
    if let Some((fleet_id, key, _)) = &key {
        let mut waited = 0;
        while pace_network::lan::host_at(fleet_id, key).is_none() && waited < most {
            waited += 1;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    if let Some((fleet_id, key, _)) = &key
        && let Some(addr) = pace_network::lan::host_at(fleet_id, key)
        && !out.iter().any(|f| f.addr == addr)
    {
        out.push(Found {
            addr,
            way: Way::Lan,
        });
    }
    if !out.is_empty() {
        return Ok(out);
    }
    Err(match refused {
        Some(addr) => format!(
            "{host} is at {}, which isn't a tailnet or local network address. To open a computer \
             over the internet, set its address on this device.",
            addr.ip()
        ),
        // Where this device looked: a device on no tailnet looks only on
        // its local network, and says so.
        None if pace_network::tailscale::here().is_some() => format!(
            "Couldn't find {host} on your tailnet or this local network. Check that it's on and \
             sharing, and that Tailscale is connected here."
        ),
        None => format!(
            "Couldn't find {host} on this local network, the only place this device looks while \
             it isn't on a tailnet. Check that it's on and sharing, and that this device is on \
             its network. To reach it from anywhere, set up Tailscale in Settings."
        ),
    })
}

/// Where nothing answered, as the end of "It isn't answering …": "over
/// Tailscale", "on the local network", "at 203.0.113.7:47600".
pub(crate) fn tried(way: Way, addr: SocketAddr) -> String {
    match way {
        Way::Tailscale | Way::BuiltIn => "over Tailscale".to_owned(),
        Way::Lan => "on the local network".to_owned(),
        Way::Open | Way::Given => format!("at {addr}"),
    }
}

/// What else to check for that way to reach a computer, as the end of
/// "Check that it's on and sharing…".
pub(crate) fn check(way: Way) -> &'static str {
    match way {
        Way::Tailscale | Way::BuiltIn => ", and that both are connected to Tailscale",
        Way::Lan => ", and that this device is on the same network",
        Way::Open => ", and that its router still forwards its port",
        Way::Given => "",
    }
}

/// How long the places race before the first is taken as it is.
const RACE: Duration = Duration::from_secs(4);

/// The place to use for the computer called `name` at `address`. With
/// more than one to try (it is on the tailnet and on this local network),
/// each is knocked on at once and the first to answer with the roster's
/// key is taken, the tailnet's when both do: so a computer whose Tailscale
/// is off is still opened where it can be reached. A lone place is not
/// knocked on: the session that follows pins [`roster_key`] itself.
pub(crate) async fn find(
    fleet: &FleetDir,
    identity: &Arc<Identity>,
    name: &str,
    address: &str,
    any_address: bool,
) -> Result<Found, String> {
    let places = candidates(fleet, name, address, any_address).await?;
    let chosen = match places.as_slice() {
        [only] => *only,
        _ => {
            let trust =
                roster_key(fleet, name, address).map_or(ServerTrust::FirstUse, ServerTrust::Pinned);
            let mut knocks = tokio::task::JoinSet::new();
            for (order, place) in places.iter().copied().enumerate() {
                let (identity, trust) = (identity.clone(), trust.clone());
                knocks.spawn(async move {
                    // The tailnet's place gets a head start: it wins
                    // whenever it answers at all.
                    tokio::time::sleep(Duration::from_millis(150 * order as u64)).await;
                    let answered = pace_network::connect(place.addr, &identity, trust).await;
                    answered.map(|session| {
                        session.conn.close(0u32.into(), b"only looking");
                        place
                    })
                });
            }
            let raced = tokio::time::timeout(RACE, async {
                while let Some(done) = knocks.join_next().await {
                    if let Ok(Ok(place)) = done {
                        return Some(place);
                    }
                }
                None
            })
            .await;
            raced.ok().flatten().unwrap_or(places[0])
        }
    };
    note(address, chosen.way);
    Ok(chosen)
}

static LAST: Mutex<Option<HashMap<String, Way>>> = Mutex::new(None);

/// Remembers the way `address` was last looked for by, to say beside it.
pub(crate) fn note(address: &str, way: Way) {
    LAST.lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(address.to_owned(), way);
}

/// The way the computer at `address` was last reached by.
pub(crate) fn last(address: &str) -> Option<Way> {
    LAST.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()?
        .get(address)
        .copied()
}
