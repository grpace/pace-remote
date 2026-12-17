//! How much of the host callers may hold before and after they log in:
//! the places for connections that have not logged in yet, a pool for
//! each kind of caller, and the bound on logins open at once per device.

use pace_network::{Fingerprint, knocks::Source, reach::Way};
use std::{
    net::IpAddr,
    sync::{Arc, Mutex},
};

/// SSH logins open now, by the key they logged in with.
pub(super) type Logins = Arc<Mutex<std::collections::HashMap<Fingerprint, usize>>>;

/// At most this many SSH logins open at once per device key. A device is
/// its owner's, so this is no limit on what it may do, only on how much
/// of the host one device can hold: each login is a connection, a task
/// and the files its sessions open, and a device whose program loops on
/// `ssh` (or a device someone else got hold of) would otherwise hold
/// them until the host had none left to serve its screen or write its
/// audit log. The app holds one per terminal tab and Files tab, and a
/// computer keeps at most 10 shells for it, so a person at work is far
/// below this.
pub const DEVICE_LOGINS: usize = 64;

/// One login counted against its key's bound ([`DEVICE_LOGINS`]);
/// dropping it frees the place.
pub(super) struct LoginSlot {
    key: Fingerprint,
    counts: Logins,
}

impl LoginSlot {
    /// A place for one more login with `key`; `None` when it holds `most`
    /// already.
    pub(super) fn take(counts: &Logins, key: Fingerprint, most: usize) -> Option<Self> {
        let mut held = counts.lock().unwrap_or_else(|e| e.into_inner());
        let n = held.entry(key).or_default();
        if *n >= most {
            if *n == 0 {
                held.remove(&key);
            }
            return None;
        }
        *n += 1;
        Some(Self {
            key,
            counts: counts.clone(),
        })
    }
}

impl Drop for LoginSlot {
    fn drop(&mut self) {
        let mut held = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = held.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                held.remove(&self.key);
            }
        }
    }
}

/// Connections that have not logged in yet, at once: in all, and from
/// one address. Opening TCP to the port is all it takes to be one, which
/// another user of a shared tailnet can do, or a device the fleet
/// removed, or a machine in it for AI agents only; without a limit each
/// gets a task and an open file for as long as it cares to hold the
/// socket, and a host out of files serves no screen and writes no audit
/// log. Past these a connection is closed as it is accepted, with nothing
/// read.
///
/// A device that restores a dozen terminal tabs at once is that many
/// connections for a fraction of a second each, so one address has room
/// for those; what it cannot do is hold them.
///
/// Each kind of caller has places of its own ([`Pool`]), so callers from
/// the internet cannot take the places the owner's tailnet devices need,
/// and an address is counted as `pace_network::knocks` counts one: an IPv4
/// address, or an IPv6 address's /64.
pub const UNPROVEN: usize = 64;
pub const UNPROVEN_PER_SOURCE: usize = 16;

/// Whose places a caller waits in until it logs in: each kind has
/// [`UNPROVEN`] of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pool {
    /// Over the tailnet (Tailscale routes these, so nobody off it can
    /// call from one of its addresses), or on an address named for a
    /// trial on this machine.
    Tailnet,
    /// From an address of a local network.
    Nearby,
    /// From anywhere else: a port opened to the internet.
    Internet,
}

impl Pool {
    /// The pool of a caller at `peer` that reached this server at `local`
    /// by `way`. Decided by where the connection is from and to, both of
    /// which TCP's handshake has shown are real, never by anything the
    /// caller says.
    pub(super) fn of(way: Way, peer: IpAddr, local: Option<IpAddr>) -> Self {
        use pace_network::reach::{is_nearby, is_tailnet};
        match way {
            Way::Tailscale | Way::BuiltIn | Way::Given => Self::Tailnet,
            // The open port listens on every address, the tailnet's
            // among them: a device that called the tailnet address from
            // a tailnet address came over the tailnet.
            Way::Lan | Way::Open => {
                if is_tailnet(peer) && local.is_some_and(is_tailnet) {
                    Self::Tailnet
                } else if is_nearby(peer) {
                    Self::Nearby
                } else {
                    Self::Internet
                }
            }
        }
    }
}

/// The connections that have not logged in, counted for one pool.
#[derive(Default)]
struct Count {
    total: usize,
    per_source: std::collections::HashMap<Source, usize>,
}

/// The connections that have not logged in, counted, one count a pool.
#[derive(Default)]
pub(super) struct Unproven {
    pools: [Count; 3],
}

/// One connection's place among those that have not logged in, given
/// back when it logs in, runs out of time, or ends.
pub(super) struct Place {
    unproven: Arc<Mutex<Unproven>>,
    pub(super) pool: Pool,
    source: Source,
}

impl Place {
    /// A place for a connection from `source` in `pool`; `None` when
    /// there are as many waiting to log in there as there may be.
    pub(super) fn hold(
        unproven: &Arc<Mutex<Unproven>>,
        pool: Pool,
        source: IpAddr,
    ) -> Option<Self> {
        let source = Source::of(source);
        let mut u = unproven.lock().unwrap_or_else(|e| e.into_inner());
        let count = &mut u.pools[pool as usize];
        if count.total >= UNPROVEN
            || count.per_source.get(&source).copied().unwrap_or(0) >= UNPROVEN_PER_SOURCE
        {
            return None;
        }
        count.total += 1;
        *count.per_source.entry(source).or_default() += 1;
        Some(Self {
            unproven: unproven.clone(),
            pool,
            source,
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut u = self.unproven.lock().unwrap_or_else(|e| e.into_inner());
        let count = &mut u.pools[self.pool as usize];
        count.total -= 1;
        if let Some(n) = count.per_source.get_mut(&self.source) {
            *n -= 1;
            if *n == 0 {
                count.per_source.remove(&self.source);
            }
        }
    }
}
