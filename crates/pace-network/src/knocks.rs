//! Addresses that keep failing to prove anything are heard less.
//!
//! The lock on every way in is the device key, and a stranger gets no
//! further than the handshake. What a stranger can still do is try again,
//! at the cost of a handshake's work each time, for as long as it likes.
//! So a host counts the **strikes** against each address, and past
//! [`Rules::strikes`] of them it **bars** the address for a while, longer
//! each time.
//!
//! Three things keep this from becoming a way to lock the owner out:
//!
//! - **Only a failed proof is a strike:** a key the fleet does not list, a
//!   wrong recovery code or invite, or an SSH connection from outside the
//!   tailnet that ended before logging in without signing with any key.
//!   Each comes after the caller has answered the host's own packets
//!   (TCP's handshake is that, for SSH), so its address is really its own.
//!   A QUIC handshake that merely never finished is not a strike, because
//!   anyone can send that first packet with someone else's address on it.
//! - **A barred address still gets a try now and then** ([`Rules::wicket`]).
//!   Several people can share one address behind a router, so the owner's
//!   device gets in at its next try, and that clears the address.
//! - **An address a listed key just came from is not struck**
//!   ([`Rules::vouched_for`]), so a stranger on the same network as the
//!   owner cannot get that network barred.
//!
//! IPv6 addresses are counted by their /64: one machine usually holds a
//! whole one, and could otherwise step to a new address for every try. This
//! machine's own loopback is never barred. The table is memory, bounded,
//! and gone when the host stops.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

/// Addresses remembered at once. A stranger with many addresses cannot
/// grow the host past this.
const MOST: usize = 4096;

/// How the count works: a host's are [`Rules::default`].
#[derive(Debug, Clone, Copy)]
pub struct Rules {
    /// Failed proofs that bar an address.
    pub strikes: u32,
    /// How close together they must be. Older ones are forgotten.
    pub within: Duration,
    /// The first bar. Each further one is twice as long.
    pub bar: Duration,
    /// The longest bar.
    pub longest: Duration,
    /// A barred address gets one try this often.
    pub wicket: Duration,
    /// How long an address a listed key came from is not struck.
    pub vouched_for: Duration,
    /// Whether this machine's own loopback counts: only for a test, whose
    /// callers are all there.
    pub loopback: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            strikes: 8,
            within: Duration::from_secs(10 * 60),
            bar: Duration::from_secs(60),
            longest: Duration::from_secs(60 * 60),
            wicket: Duration::from_secs(15),
            vouched_for: Duration::from_secs(60 * 60),
            loopback: false,
        }
    }
}

/// What is counted against: an IPv4 address, or an IPv6 address's /64.
/// The other counts a host keeps per caller (handshakes, SSH logins not
/// yet made, short answers) key by it too, so one machine's /64 is one
/// caller there as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    V4([u8; 4]),
    V6([u8; 8]),
}

impl Source {
    /// The source `ip` is counted as.
    pub fn of(ip: IpAddr) -> Self {
        match ip.to_canonical() {
            IpAddr::V4(v4) => Self::V4(v4.octets()),
            IpAddr::V6(v6) => {
                let octets = v6.octets();
                let mut prefix = [0; 8];
                prefix.copy_from_slice(&octets[..8]);
                Self::V6(prefix)
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    strikes: u32,
    /// When the first of the strikes being counted came.
    since: Instant,
    /// When the last thing happened, for forgetting it.
    last: Instant,
    /// Barred until then.
    barred: Option<Instant>,
    /// How many times it has been barred, for how long the next one is.
    bars: u32,
    /// The last try a barred address was given.
    tried: Option<Instant>,
    /// Not struck until then.
    vouched: Option<Instant>,
}

/// The count, for every listener of a host.
#[derive(Debug, Default)]
pub struct Knocks {
    rules: Rules,
    table: Mutex<HashMap<Source, Entry>>,
}

/// The host's own count. One for the process, so it outlives a listener
/// that is closed and opened again, and the screen's port and SSH's share it.
pub fn shared() -> Arc<Knocks> {
    static SHARED: OnceLock<Arc<Knocks>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

/// The guest port's own count, apart from [`shared`]: what a caller there
/// fails at without knowing any invite (HTTP/3 no browser speaks, a page
/// that is not the project's, no session or no invite named in time, an
/// invite that is over). A stranger behind the same public address as a
/// guest, at a cafe or behind a carrier's NAT, could otherwise get that
/// address barred from the fleet's own port; this table bars it from the
/// guest port alone.
pub fn guest_port() -> Arc<Knocks> {
    static GUEST_PORT: OnceLock<Arc<Knocks>> = OnceLock::new();
    GUEST_PORT.get_or_init(Arc::default).clone()
}

impl Knocks {
    /// Knocks counted by `rules`.
    pub fn with(rules: Rules) -> Self {
        Self {
            rules,
            table: Mutex::default(),
        }
    }

    fn counts(&self, ip: IpAddr) -> bool {
        self.rules.loopback || !ip.to_canonical().is_loopback()
    }

    /// Whether `ip` is barred now.
    pub fn barred(&self, ip: IpAddr) -> bool {
        self.barred_at(ip, Instant::now())
    }

    fn barred_at(&self, ip: IpAddr, now: Instant) -> bool {
        if !self.counts(ip) {
            return false;
        }
        let table = self.table.lock().unwrap_or_else(|e| e.into_inner());
        table
            .get(&Source::of(ip))
            .and_then(|entry| entry.barred)
            .is_some_and(|until| now < until)
    }

    /// Whether a barred `ip` may try now, which takes its turn: the
    /// address of a person sharing it with a stranger gets through at the
    /// next try of theirs after this opens.
    pub fn wicket(&self, ip: IpAddr) -> bool {
        self.wicket_at(ip, Instant::now())
    }

    fn wicket_at(&self, ip: IpAddr, now: Instant) -> bool {
        let mut table = self.table.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = table.get_mut(&Source::of(ip)) else {
            return true;
        };
        if entry
            .tried
            .is_some_and(|at| now.duration_since(at) < self.rules.wicket)
        {
            return false;
        }
        entry.tried = Some(now);
        entry.last = now;
        true
    }

    /// `ip` failed to prove anything: a key the fleet does not list, a
    /// wrong code. Says how long it is now barred for, if this barred it.
    pub fn strike(&self, ip: IpAddr) -> Option<Duration> {
        let barred = self.strike_at(ip, Instant::now());
        if let Some(bar) = barred {
            tracing::warn!(
                "{ip} kept failing to prove a key or a code: it is heard once every {}s for the \
                 next {}s",
                self.rules.wicket.as_secs(),
                bar.as_secs()
            );
        }
        barred
    }

    fn strike_at(&self, ip: IpAddr, now: Instant) -> Option<Duration> {
        if !self.counts(ip) {
            return None;
        }
        let source = Source::of(ip);
        let mut table = self.table.lock().unwrap_or_else(|e| e.into_inner());
        if !table.contains_key(&source) && !Self::room(&mut table, now, &self.rules) {
            return None;
        }
        let entry = table.entry(source).or_insert(Entry {
            strikes: 0,
            since: now,
            last: now,
            barred: None,
            bars: 0,
            tried: None,
            vouched: None,
        });
        entry.last = now;
        if entry.vouched.is_some_and(|until| now < until) {
            return None;
        }
        if let Some(until) = entry.barred {
            if now < until {
                // Still at it, through the wicket: the bar runs from here.
                entry.barred = Some(now + self.bar_of(entry.bars));
                return None;
            }
            entry.barred = None;
            entry.tried = None;
            entry.strikes = 0;
        }
        if entry.strikes == 0 || now.duration_since(entry.since) > self.rules.within {
            entry.strikes = 0;
            entry.since = now;
        }
        entry.strikes += 1;
        if entry.strikes < self.rules.strikes {
            return None;
        }
        entry.bars = entry.bars.saturating_add(1);
        entry.strikes = 0;
        entry.tried = None;
        let bar = self.bar_of(entry.bars);
        entry.barred = Some(now + bar);
        Some(bar)
    }

    /// A key the fleet lists came from `ip`: what stood against the
    /// address is gone, and for a while nothing is counted against it.
    pub fn vouch(&self, ip: IpAddr) {
        self.vouch_at(ip, Instant::now());
    }

    fn vouch_at(&self, ip: IpAddr, now: Instant) {
        if !self.counts(ip) {
            return;
        }
        let source = Source::of(ip);
        let mut table = self.table.lock().unwrap_or_else(|e| e.into_inner());
        if !table.contains_key(&source) && !Self::room(&mut table, now, &self.rules) {
            return;
        }
        table.insert(
            source,
            Entry {
                strikes: 0,
                since: now,
                last: now,
                barred: None,
                bars: 0,
                tried: None,
                vouched: Some(now + self.rules.vouched_for),
            },
        );
    }

    /// The length of bar number `bars`.
    fn bar_of(&self, bars: u32) -> Duration {
        let doubled = 1u32 << bars.saturating_sub(1).min(16);
        self.rules
            .bar
            .saturating_mul(doubled)
            .min(self.rules.longest)
    }

    /// Makes room for one more address: what has run out goes first, then
    /// the one heard from longest ago that is not barred. A table full of
    /// barred addresses takes no more: those stay barred.
    fn room(table: &mut HashMap<Source, Entry>, now: Instant, rules: &Rules) -> bool {
        if table.len() < MOST {
            return true;
        }
        table.retain(|_, entry| {
            entry.barred.is_some_and(|until| now < until)
                || entry.vouched.is_some_and(|until| now < until)
                || now.duration_since(entry.last) < rules.within
        });
        if table.len() < MOST {
            return true;
        }
        let oldest = table
            .iter()
            .filter(|(_, entry)| !entry.barred.is_some_and(|until| now < until))
            .min_by_key(|(_, entry)| entry.last)
            .map(|(source, _)| *source);
        match oldest {
            Some(source) => {
                table.remove(&source);
                true
            }
            None => false,
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.table.lock().unwrap().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv6Addr;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    /// An IPv6 address inside the /64 `ip` is in.
    fn same_64(ip: Ipv6Addr, low: u64) -> IpAddr {
        let mut octets = ip.octets();
        octets[8..].copy_from_slice(&low.to_be_bytes());
        IpAddr::V6(Ipv6Addr::from(octets))
    }

    fn strike_out(knocks: &Knocks, who: IpAddr, now: Instant) {
        let rules = knocks.rules;
        for n in 1..rules.strikes {
            assert_eq!(knocks.strike_at(who, now), None, "strike {n}");
            assert!(!knocks.barred_at(who, now), "barred after {n} strikes");
        }
        assert_eq!(knocks.strike_at(who, now), Some(rules.bar));
        assert!(knocks.barred_at(who, now));
    }

    /// Enough failed proofs bar one address, and no other.
    #[test]
    fn an_address_that_keeps_failing_is_barred_and_no_other() {
        let knocks = Knocks::default();
        let now = Instant::now();
        let (bad, good) = (ip("203.0.113.9"), ip("203.0.113.10"));
        strike_out(&knocks, bad, now);
        assert!(!knocks.barred_at(good, now));
        // Over: it starts from nothing.
        let later = now + knocks.rules.bar;
        assert!(!knocks.barred_at(bad, later));
        assert_eq!(knocks.strike_at(bad, later), None);
    }

    /// A few failures spread out are a person with a stale device, not a
    /// stranger at the door.
    #[test]
    fn slow_failures_are_forgotten() {
        let knocks = Knocks::default();
        let mut at = Instant::now();
        let who = ip("203.0.113.9");
        for _ in 0..knocks.rules.strikes * 3 {
            assert_eq!(knocks.strike_at(who, at), None);
            at += knocks.rules.within / (knocks.rules.strikes - 1) + Duration::from_secs(1);
        }
        assert!(!knocks.barred_at(who, at));
    }

    /// Each bar is longer than the last, up to the longest.
    #[test]
    fn a_bar_grows_each_time() {
        let knocks = Knocks::default();
        let rules = knocks.rules;
        let who = ip("198.51.100.4");
        let mut now = Instant::now();
        let mut expected = rules.bar;
        for _ in 0..12 {
            for _ in 1..rules.strikes {
                assert_eq!(knocks.strike_at(who, now), None);
            }
            assert_eq!(knocks.strike_at(who, now), Some(expected));
            now += expected;
            expected = (expected * 2).min(rules.longest);
        }
        assert_eq!(expected, rules.longest);
    }

    /// The wicket: a barred address gets one try each period, so a
    /// person who shares it with a stranger gets in, and getting in clears
    /// it.
    #[test]
    fn a_listed_key_gets_in_past_a_bar_and_clears_it() {
        let knocks = Knocks::default();
        let now = Instant::now();
        let shared = ip("203.0.113.20");
        strike_out(&knocks, shared, now);
        assert!(knocks.wicket_at(shared, now));
        assert!(!knocks.wicket_at(shared, now + Duration::from_secs(1)));
        assert!(knocks.wicket_at(shared, now + knocks.rules.wicket));

        knocks.vouch_at(shared, now + knocks.rules.wicket);
        assert!(!knocks.barred_at(shared, now + knocks.rules.wicket));
    }

    /// A stranger still trying through the wicket stays barred for as long
    /// as it keeps on.
    #[test]
    fn trying_through_the_wicket_keeps_the_bar() {
        let knocks = Knocks::default();
        let rules = knocks.rules;
        let who = ip("203.0.113.30");
        let mut now = Instant::now();
        strike_out(&knocks, who, now);
        for _ in 0..20 {
            now += rules.wicket;
            assert!(knocks.barred_at(who, now));
            assert!(knocks.wicket_at(who, now));
            assert_eq!(knocks.strike_at(who, now), None);
        }
        assert!(knocks.barred_at(who, now + rules.bar - Duration::from_secs(1)));
        assert!(!knocks.barred_at(who, now + rules.bar));
    }

    /// A stranger on the owner's network cannot get it barred while the
    /// owner's devices are coming from it.
    #[test]
    fn an_address_a_listed_key_came_from_is_not_struck() {
        let knocks = Knocks::default();
        let now = Instant::now();
        let home = ip("198.51.100.77");
        knocks.vouch_at(home, now);
        for _ in 0..knocks.rules.strikes * 4 {
            assert_eq!(knocks.strike_at(home, now), None);
        }
        assert!(!knocks.barred_at(home, now));
        // Once that has run out, it is counted like any other.
        let later = now + knocks.rules.vouched_for;
        strike_out(&knocks, home, later);
    }

    /// One machine holds a whole /64, so stepping through it is no way
    /// around the count; its neighbors' /64 is another matter.
    #[test]
    fn ipv6_is_counted_by_its_64() {
        let knocks = Knocks::default();
        let now = Instant::now();
        let base: Ipv6Addr = "2001:db8:1:2::".parse().unwrap();
        for n in 1..knocks.rules.strikes {
            assert_eq!(knocks.strike_at(same_64(base, n as u64), now), None);
        }
        assert!(knocks.strike_at(same_64(base, 999), now).is_some());
        assert!(knocks.barred_at(same_64(base, 12345), now));
        assert!(!knocks.barred_at(ip("2001:db8:1:3::1"), now));
    }

    /// The same machine over IPv4 and as an IPv4-mapped address.
    #[test]
    fn a_mapped_address_is_the_same_address() {
        let knocks = Knocks::default();
        let now = Instant::now();
        strike_out(&knocks, ip("192.0.2.7"), now);
        assert!(knocks.barred_at(ip("::ffff:192.0.2.7"), now));
    }

    /// This machine's own programs are never kept out by it.
    #[test]
    fn loopback_is_never_barred() {
        let knocks = Knocks::default();
        let now = Instant::now();
        for who in [ip("127.0.0.1"), ip("127.0.0.2"), ip("::1")] {
            for _ in 0..knocks.rules.strikes * 3 {
                assert_eq!(knocks.strike_at(who, now), None);
            }
            assert!(!knocks.barred_at(who, now));
        }
        assert_eq!(knocks.len(), 0);
    }

    /// However many addresses a stranger has, the table stays bounded and
    /// the addresses already barred stay barred.
    #[test]
    fn the_table_is_bounded() {
        let knocks = Knocks::default();
        let now = Instant::now();
        let barred = ip("203.0.113.1");
        strike_out(&knocks, barred, now);
        for n in 0..(MOST as u32 * 2) {
            let each = IpAddr::V4(std::net::Ipv4Addr::from(0x0A00_0000 + n));
            knocks.strike_at(each, now);
        }
        assert!(knocks.len() <= MOST, "{}", knocks.len());
        assert!(knocks.barred_at(barred, now));
    }
}
