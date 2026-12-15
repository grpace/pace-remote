//! Places for a host's callers: every caller a host gives a task of its
//! own after the handshake takes a place in a count first, per key, per
//! address and in all, and is turned away when there is none
//! ([`Places::hold`]). So no device, and no stranger who can reach the
//! port, can tie the host up with connections that say nothing. An
//! address is counted as `pace_network::knocks` counts one: an IPv4
//! address, or an IPv6 address's /64.

use pace_network::{Fingerprint, knocks::Source};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
};

/// Short answers given at once, per key, per address and in all. Two
/// callers get one: a key the roster removed, which gets through the
/// handshake to be told so with proof, and — in a fleet with a recovery
/// code — a key the roster does not list, which gets through to prove the
/// code. Both read the roster and
/// can take seconds, so they are counted; past these, a further
/// connection is closed at once, untold.
///
/// Counted by address as well as by key, and with room for several
/// addresses, so that a stranger who can reach the port cannot hold the
/// owner's own device out of the recovery purpose: it can fill its own
/// address's share and no more.
pub const ANSWERS_PER_KEY: usize = 2;
pub const ANSWERS_PER_ADDR: usize = 4;
pub const ANSWERS_TOTAL: usize = 32;

/// Counts the short answers in progress, so a device that opens connection
/// after connection cannot start task after task.
pub struct Answers {
    state: Mutex<AnswerState>,
    /// Most at once for one key, for one address, and in all.
    limits: (usize, usize, usize),
}

impl Default for Answers {
    fn default() -> Self {
        Self::with(ANSWERS_PER_KEY, ANSWERS_PER_ADDR, ANSWERS_TOTAL)
    }
}

/// Fleet exchanges with devices the roster admits that the host has in
/// progress at once: for one key, for one address, and in all. More room
/// than for the short answers to strangers, since the caller is one of
/// the fleet's own and an app may sync, read the log and open the screen
/// in the same moment; bounded all the same, so that one device which
/// finishes its handshake and then says nothing holds its own share for
/// the few seconds an exchange may take, and nobody else's.
pub const EXCHANGES_PER_KEY: usize = 8;
pub const EXCHANGES_PER_ADDR: usize = 16;
pub const EXCHANGES_TOTAL: usize = 64;

/// Streams of audit entries a host keeps open at once for the fleet's
/// other computers: for one computer's key, for one address, and in all.
/// A computer hands its entries over on one connection that stays open,
/// so one is what an honest one holds, and a second is room for the
/// connection it replaces to end. Each is a connection and a timer for
/// as long as it lasts, which may be days: without a count, one computer
/// of the fleet could open them without number.
pub const STREAMS_PER_KEY: usize = 2;
pub const STREAMS_PER_ADDR: usize = 4;
pub const STREAMS_TOTAL: usize = 128;

/// Callers at the guest port that are proving an invite or waiting for a
/// person to let them in: for one key, for one address, and in all. Any
/// key gets this far while an invite lives, and one that asks holds its
/// place for up to two minutes, so the count is small, and by address as
/// well as by key: a stranger who found the port fills its own address's
/// share and no more.
pub const KNOCKS_PER_KEY: usize = 2;
pub const KNOCKS_PER_ADDR: usize = 4;
pub const KNOCKS_TOTAL: usize = 24;

/// The kind of caller: every one a host gives a task of its own after
/// the handshake, by what it is to the fleet's roster. Each takes a place in
/// one of the counts below before its task starts, and is turned away
/// when there is none ([`Places::hold`]): no kind is answered without
/// number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A key the roster removed: told so, with proof.
    Removed,
    /// Anyone, on a computer the fleet removed: heard only for the
    /// recovery code.
    AtARemovedHost,
    /// A key the roster does not list: heard only for the recovery code.
    Unlisted,
    /// Another computer of the fleet: rosters, and then perhaps a stream
    /// of its audit entries ([`Kind::KeepingEntries`]).
    Host,
    /// Another computer of the fleet, for as long as it keeps a stream
    /// of its audit entries open here.
    KeepingEntries,
    /// A viewing device: its fleet exchange, and what it came for that
    /// is not the screen (the audit log, a wake).
    Viewer,
    /// A caller at the guest port, until it is let in or turned away:
    /// any key at all, and a place held for as long as a person takes to
    /// answer.
    Guest,
}

#[cfg(test)]
impl Kind {
    /// Every kind there is.
    pub const ALL: [Kind; 7] = [
        Kind::Removed,
        Kind::AtARemovedHost,
        Kind::Unlisted,
        Kind::Host,
        Kind::KeepingEntries,
        Kind::Viewer,
        Kind::Guest,
    ];
}

/// The counts a host's callers are held under, one place each.
#[derive(Clone)]
pub struct Places {
    /// Short answers to keys the roster does not admit.
    answers: Arc<Answers>,
    /// Fleet exchanges with members of the fleet.
    exchanges: Arc<Answers>,
    /// Streams of audit entries kept open.
    streams: Arc<Answers>,
    /// Callers at the guest port that are not let in yet.
    guests: Arc<Answers>,
}

impl Default for Places {
    fn default() -> Self {
        Self {
            answers: Arc::new(Answers::default()),
            exchanges: Arc::new(Answers::for_exchanges()),
            streams: Arc::new(Answers::with(
                STREAMS_PER_KEY,
                STREAMS_PER_ADDR,
                STREAMS_TOTAL,
            )),
            guests: Arc::new(Answers::with(KNOCKS_PER_KEY, KNOCKS_PER_ADDR, KNOCKS_TOTAL)),
        }
    }
}

impl Places {
    /// A place for a caller of this kind, with `key` at `addr`, held
    /// until the guard drops; `None` when its count is full, and the
    /// caller is then turned away without a task.
    pub fn hold(&self, caller: Kind, key: Fingerprint, addr: IpAddr) -> Option<Answering> {
        let count = match caller {
            Kind::Removed | Kind::AtARemovedHost | Kind::Unlisted => &self.answers,
            Kind::Host | Kind::Viewer => &self.exchanges,
            Kind::KeepingEntries => &self.streams,
            Kind::Guest => &self.guests,
        };
        count.hold(key, addr)
    }
}

#[derive(Default)]
struct AnswerState {
    per_key: HashMap<Fingerprint, usize>,
    /// By address as `knocks` counts one: an IPv6 /64 is one address.
    per_addr: HashMap<Source, usize>,
    total: usize,
}

/// One short answer in progress, counted until dropped.
pub struct Answering {
    answers: Arc<Answers>,
    key: Fingerprint,
    addr: Source,
}

impl Drop for Answering {
    fn drop(&mut self) {
        let mut s = self.answers.state.lock().unwrap_or_else(|e| e.into_inner());
        s.total -= 1;
        if let Some(n) = s.per_key.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                s.per_key.remove(&self.key);
            }
        }
        if let Some(n) = s.per_addr.get_mut(&self.addr) {
            *n -= 1;
            if *n == 0 {
                s.per_addr.remove(&self.addr);
            }
        }
    }
}

impl Answers {
    /// A count with limits of its own: for one key, for one address, and
    /// in all.
    pub fn with(per_key: usize, per_addr: usize, total: usize) -> Self {
        Self {
            state: Mutex::default(),
            limits: (per_key, per_addr, total),
        }
    }

    /// The count for fleet exchanges with admitted devices.
    pub fn for_exchanges() -> Self {
        Self::with(EXCHANGES_PER_KEY, EXCHANGES_PER_ADDR, EXCHANGES_TOTAL)
    }

    /// Room to answer `key` at `addr` now, held until the guard drops;
    /// `None` at a limit.
    pub fn hold(self: &Arc<Self>, key: Fingerprint, addr: IpAddr) -> Option<Answering> {
        let (per_key, per_addr, total) = self.limits;
        let addr = Source::of(addr);
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.total >= total
            || s.per_key.get(&key).copied().unwrap_or(0) >= per_key
            || s.per_addr.get(&addr).copied().unwrap_or(0) >= per_addr
        {
            return None;
        }
        s.total += 1;
        *s.per_key.entry(key).or_default() += 1;
        *s.per_addr.entry(addr).or_default() += 1;
        Some(Answering {
            answers: self.clone(),
            key,
            addr,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_answers_leave_room_for_another_address() {
        let answers = Arc::new(Answers::default());
        let key = |n: u8| Fingerprint::from_bytes([n; 32]);
        let addr: IpAddr = "100.64.0.2".parse().unwrap();
        let owner: IpAddr = "100.64.0.9".parse().unwrap();

        let held: Vec<_> = (0..ANSWERS_PER_KEY)
            .map(|_| answers.hold(key(1), addr).unwrap())
            .collect();
        assert!(answers.hold(key(1), addr).is_none());
        // A stranger with a fresh key for every connection fills its
        // address's share, and no more.
        let mut flood = held;
        for n in 0..ANSWERS_PER_ADDR - ANSWERS_PER_KEY {
            flood.push(answers.hold(key(10 + n as u8), addr).unwrap());
        }
        assert!(answers.hold(key(99), addr).is_none());
        // The owner's device, at its own address, still gets in.
        assert!(answers.hold(key(7), owner).is_some());
        drop(flood);
        assert!(answers.hold(key(1), addr).is_some());

        // One machine's IPv6 /64 is one address, however many of its
        // addresses it calls from.
        let answers = Arc::new(Answers::default());
        let in_64 = |n: u16| -> IpAddr { format!("2001:db8:5:6::{n:x}").parse().unwrap() };
        let held: Vec<_> = (0..ANSWERS_PER_ADDR)
            .map(|n| {
                answers
                    .hold(key(30 + n as u8), in_64(n as u16 + 1))
                    .unwrap()
            })
            .collect();
        assert!(answers.hold(key(60), in_64(999)).is_none());
        assert!(
            answers
                .hold(key(61), "2001:db8:5:7::1".parse().unwrap())
                .is_some()
        );
        drop(held);

        // And all the addresses together are bounded: a key of its own
        // and an address of its own each time, as a flood would have.
        let answers = Arc::new(Answers::default());
        let mut many = Vec::new();
        for n in 0..ANSWERS_TOTAL {
            let each: IpAddr = format!("100.64.1.{n}").parse().unwrap();
            many.push(answers.hold(key(n as u8), each).unwrap());
        }
        let one_more =
            |answers: &Arc<Answers>| answers.hold(key(200), "100.64.2.1".parse().unwrap());
        assert!(one_more(&answers).is_none());
        many.pop();
        assert!(one_more(&answers).is_some());
    }

    /// Who is bounded: every kind of caller a host gives a task to. One
    /// key that connects without end runs out of places, whatever kind
    /// it is, and another key at another address still gets one.
    #[test]
    fn every_kind_of_caller_runs_out_of_places() {
        let key = |n: u8| Fingerprint::from_bytes([n; 32]);
        let (flood, owner): (IpAddr, IpAddr) =
            ("100.64.0.9".parse().unwrap(), "100.64.0.1".parse().unwrap());
        for caller in Kind::ALL {
            let places = Places::default();
            let mut held = Vec::new();
            while let Some(place) = places.hold(caller, key(1), flood) {
                held.push(place);
                assert!(held.len() <= EXCHANGES_TOTAL, "{caller:?} is not bounded");
            }
            assert!(!held.is_empty(), "{caller:?} is never answered");
            // Its own share, and nobody else's.
            assert!(places.hold(caller, key(2), owner).is_some(), "{caller:?}");
            // And the place comes back when the caller is done.
            held.pop();
            assert!(places.hold(caller, key(1), flood).is_some(), "{caller:?}");
        }
        // A computer of the fleet holds two streams of entries at most,
        // and the fleet's own members eight exchanges each.
        let places = Places::default();
        let count = |caller| {
            let mut held = Vec::new();
            while let Some(place) = places.hold(caller, key(3), flood) {
                held.push(place);
            }
            held.len()
        };
        assert_eq!(count(Kind::KeepingEntries), STREAMS_PER_KEY);
        assert_eq!(count(Kind::Viewer), EXCHANGES_PER_KEY);
        assert_eq!(count(Kind::Removed), ANSWERS_PER_KEY);
        // A caller at the guest port may be anyone: two places a key.
        assert_eq!(count(Kind::Guest), KNOCKS_PER_KEY);
        // A kind that is added must be listed, or it is not tested.
        let listed = |caller: Kind| match caller {
            Kind::Removed
            | Kind::AtARemovedHost
            | Kind::Unlisted
            | Kind::Host
            | Kind::KeepingEntries
            | Kind::Viewer
            | Kind::Guest => Kind::ALL.contains(&caller),
        };
        assert!(Kind::ALL.into_iter().all(listed));
    }
}
