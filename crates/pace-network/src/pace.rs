//! QUIC's congestion window, led by the session's own rate controller.
//!
//! QUIC's controllers are loss-based (Cubic) or experimental (quinn's BBR
//! says so of itself). Cubic fills a cellular link's queue before it backs
//! off, which is seconds of lag, and on a long lossy path it holds the rate
//! far below what the link carries: at a 300 ms round trip and 2% random
//! loss its window allows a few hundred kilobits a second. The host's own
//! controller (`pace-host`'s `rate` module) watches the one-way delay to
//! the viewer instead, and sets the rate the session sends at. This module
//! makes QUIC's window follow that rate, with room for a round trip and a
//! frame's burst, so QUIC never holds back what the application decided to
//! send, yet still bounds what is in flight if the application's estimate
//! is wrong. Persistent congestion (an outage) does not collapse the
//! window either, so a session resumes at its rate when the link returns.
//!
//! **An outage is probed, not waited out.** While the link is down nothing
//! is acknowledged, so QUIC's window stays full of packets that are gone,
//! and its probe timer doubles each time it fires: after a second of
//! silence the next probe is half a second away, after five seconds
//! several. The first word that the link is back would then be whatever
//! the viewer happens to send next. Instead, once data has gone
//! unacknowledged for longer than a live path leaves it (`quiet_after`),
//! the window grows by one packet every `PROBE_EVERY` past what is in
//! flight, so something leaves that often, and the acknowledgment of the
//! first one to get through frees the window (QUIC then declares the rest
//! lost) within a round trip of the link's return. If the first word from
//! the peer acknowledges only what arrived before the outage, QUIC has not
//! yet declared anything lost and the window is still full of packets that
//! are gone: the window then has room for as much again, so the present
//! leaves at once instead of a round trip later. [`RateHandle::silent_for`] tells the session how
//! long that silence has lasted, so it stops sending video into it and
//! knows the moment it ends.
//!
//! A connection whose handle was never set (every client, and a host
//! connection that is not a viewing session) keeps Cubic.

use quinn::congestion::{Controller, ControllerFactory, CubicConfig};
use std::{
    any::Any,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// What the atomics below count microseconds from.
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Microseconds since `EPOCH`, never 0 (which means "none").
fn micros(at: Instant) -> u64 {
    at.saturating_duration_since(*EPOCH).as_micros() as u64 + 1
}

/// The rate a connection's window follows; 0 leaves it to Cubic.
#[derive(Debug, Clone, Default)]
pub struct RateHandle(Arc<Shared>);

#[derive(Debug, Default)]
struct Shared {
    kbps: AtomicU64,
    burst: AtomicU64,
    /// When the oldest data not yet acknowledged was sent, counted from
    /// the last acknowledgment (`micros`); 0 while nothing is outstanding.
    unacked_since: AtomicU64,
    /// QUIC's smoothed round trip, microseconds.
    srtt_us: AtomicU64,
    /// When the peer last acknowledged anything new (`micros`); 0 before
    /// the first time.
    acked_at: AtomicU64,
    /// The session heard the peer again after a silence, before any
    /// acknowledgment said so (`RateHandle::peer_heard`).
    heard: AtomicBool,
    /// When the session heard the peer after a silence (`micros`;
    /// `RateHandle::heard_again`): a link quiet since before then is back.
    heard_at: AtomicU64,
    /// Silences of at least `OUTAGE_SPELL` that an acknowledgment ended.
    spells: AtomicU64,
}

impl RateHandle {
    /// Sets the rate everything on the connection is sent at, in kilobits
    /// per second. 0 hands the window back to Cubic.
    pub fn set_kbps(&self, kbps: u32) {
        self.0.kbps.store(kbps as u64, Ordering::Relaxed);
    }

    /// The rate it paces at now, in kilobits per second.
    pub fn kbps(&self) -> u32 {
        self.0.kbps.load(Ordering::Relaxed) as u32
    }

    /// Sets what the application lets leave at once, in bytes, while the
    /// path is not the limit; 0 while it is.
    ///
    /// quinn paces every packet by the window alone: 1.25 windows per round
    /// trip, in bursts of the window times 2 ms over the round trip. With a
    /// window of a round trip and a half at the rate, that spreads a frame
    /// over milliseconds once the round trip is tens of milliseconds (a
    /// 40 KB frame at 20 Mb/s over a 40 ms round trip: about 3 ms), which
    /// is latency on every frame for nothing while the path has room. The
    /// window then grows so quinn's burst holds this much, up to a bound.
    pub fn set_burst(&self, bytes: u64) {
        self.0.burst.store(bytes, Ordering::Relaxed);
    }

    fn burst(&self) -> u64 {
        self.0.burst.load(Ordering::Relaxed)
    }

    /// How long data has been on its way with nothing acknowledged since:
    /// `None` while nothing is outstanding. On a live path this stays
    /// under a round trip and QUIC's delay before an acknowledgment; when
    /// it grows past that, nothing is getting through, or nothing is
    /// getting back.
    pub fn silent_for(&self) -> Option<Duration> {
        match self.0.unacked_since.load(Ordering::Relaxed) {
            0 => None,
            since => Some(Duration::from_micros(
                micros(Instant::now()).saturating_sub(since),
            )),
        }
    }

    /// A mark that changes each time the peer acknowledges something new:
    /// compare two readings to learn whether anything was acknowledged in
    /// between.
    pub fn acked_mark(&self) -> u64 {
        self.0.acked_at.load(Ordering::Relaxed)
    }

    /// How long ago the peer last acknowledged anything new; `None` before
    /// the first time. A side that keeps sending (a viewer's reports come
    /// ten times a second) is acknowledged about as often on a live link,
    /// so a long time here means the link carries nothing.
    pub fn acked_ago(&self) -> Option<Duration> {
        match self.acked_mark() {
            0 => None,
            at => Some(Duration::from_micros(
                micros(Instant::now()).saturating_sub(at),
            )),
        }
    }

    /// Whether a viewer should send its empty reports often (every
    /// `SILENT_REPORT_EVERY`): its own reports, ten a second, have gone
    /// unacknowledged for `SILENT_AFTER`, so nothing is getting through
    /// either way, and not yet for so long that the link is gone
    /// (`SILENT_REPORTS_FOR`; the regular reports go on after it).
    pub fn link_silent(&self) -> bool {
        self.acked_ago()
            .is_some_and(|ago| ago >= SILENT_AFTER && ago < SILENT_AFTER + SILENT_REPORTS_FOR)
    }

    /// The session heard from the peer again after a silence (a datagram,
    /// a message), which QUIC's window does not know until something new
    /// is acknowledged: what is in flight was sent into the silence, and
    /// the window makes room for the present on top of it at once.
    pub fn peer_heard(&self) {
        self.0.heard.store(true, Ordering::Relaxed);
    }

    /// The session heard from the peer again after a silence long enough
    /// to be an outage: as [`RateHandle::peer_heard`], and the link is no
    /// longer quiet ([`RateHandle::quiet`]), though nothing new is
    /// acknowledged yet. A host that waits for the quiet to end before it
    /// captures again then captures at once, instead of when QUIC's backed
    /// off probe timer next sends something for the viewer to acknowledge.
    pub fn heard_again(&self) {
        self.peer_heard();
        self.0
            .heard_at
            .store(micros(Instant::now()), Ordering::Relaxed);
    }

    /// The silence after which the link counts as quiet and is probed: a
    /// round trip and a quarter, and the 25 ms a peer may hold an
    /// acknowledgment, with room for a late one. A live path that is sent
    /// to acknowledges within a round trip and that delay; the cost of
    /// taking a late acknowledgment for quiet is small: a packet every
    /// `PROBE_EVERY`, and a host that holds back its next frame until the
    /// acknowledgment comes (`quiet`). The cost of waiting longer is the picture after a
    /// short outage: with the window full of what was sent into it,
    /// nothing new leaves until the first probe, so the viewer cannot
    /// learn what it lacks before then (a 150 ms outage on a 40 ms round
    /// trip waited 50 to 120 ms past its end at 1.5 round trips and
    /// 75 ms).
    fn quiet_after(&self) -> Duration {
        Duration::from_micros(self.0.srtt_us.load(Ordering::Relaxed)).mul_f64(1.25) + QUIET_SLACK
    }

    /// How many times an acknowledgment has ended a silence long enough to
    /// be an outage (`OUTAGE_SPELL`, and a round trip and `SPELL_PAST_RTT`): compare two
    /// readings to learn whether the link came back from one in between.
    /// What QUIC then declares lost, and the delay of what waited through
    /// it, are the outage's, not the path's.
    pub fn outage_spells(&self) -> u64 {
        self.0.spells.load(Ordering::Relaxed)
    }

    /// QUIC's smoothed round trip, as last acknowledged.
    pub fn srtt(&self) -> Duration {
        Duration::from_micros(self.0.srtt_us.load(Ordering::Relaxed))
    }

    /// Whether the link is quiet: data has gone unacknowledged for longer
    /// than a live path leaves it, and QUIC lets out only the probes
    /// (`PROBE_EVERY`) past what is in flight.
    pub fn quiet(&self) -> bool {
        self.probes_due().is_some() && !self.heard_lately()
    }

    /// Whether the peer was heard after the silence began
    /// ([`RateHandle::heard_again`]), and lately enough that the
    /// acknowledgment of what is sent since is not yet due: if none comes
    /// by then, the link is quiet again.
    fn heard_lately(&self) -> bool {
        let heard = self.0.heard_at.load(Ordering::Relaxed);
        heard > self.0.unacked_since.load(Ordering::Relaxed)
            && Duration::from_micros(micros(Instant::now()).saturating_sub(heard))
                < self.quiet_after()
    }

    /// How many packets may have left by now while the link is quiet, or
    /// `None` while it is not: one when the silence passes `quiet_after`,
    /// and one more every `PROBE_EVERY` after it (every `PROBE_LATER` once
    /// `PROBE_SOON` of that has passed, so a long outage costs the host's
    /// uplink little).
    fn probes_due(&self) -> Option<u64> {
        let past = self.silent_for()?.checked_sub(self.quiet_after())?;
        let soon = past.min(PROBE_SOON).as_micros() / PROBE_EVERY.as_micros();
        let later = past.saturating_sub(PROBE_SOON).as_micros() / PROBE_LATER.as_micros();
        Some((1 + soon + later) as u64)
    }
}

/// How often a viewer sends an empty receiver report while it hears
/// nothing from its host, after how long a silence, and for how long
/// (`RateHandle::link_silent`). About 80 bytes each: 80 KB over a long outage.
pub const SILENT_REPORT_EVERY: Duration = Duration::from_millis(10);
const SILENT_AFTER: Duration = Duration::from_millis(300);
const SILENT_REPORTS_FOR: Duration = Duration::from_secs(10);

/// See `RateHandle::quiet_after`.
const QUIET_SLACK: Duration = Duration::from_millis(35);
/// A silence at least this long is an outage, not a radio's stall, which
/// lasts 30 to 80 ms on Wi-Fi (`RateHandle::outage_spells`); and at least
/// this much longer than a round trip, which is as long as a live path
/// that was idle leaves its first packet unacknowledged, with the 25 ms a
/// peer may hold an acknowledgment.
const OUTAGE_SPELL: Duration = Duration::from_millis(150);
const SPELL_PAST_RTT: Duration = Duration::from_millis(75);
/// While the link is quiet, a packet leaves this often for its first
/// `PROBE_SOON`, then every `PROBE_LATER`.
const PROBE_EVERY: Duration = Duration::from_millis(10);
const PROBE_SOON: Duration = Duration::from_secs(10);
const PROBE_LATER: Duration = Duration::from_millis(100);
/// A packet this small is an acknowledgment on its own (about 40 bytes),
/// which nothing need answer: it does not start the wait for one. A guess
/// by size, since QUIC does not say which packets it expects an answer to;
/// a wrong one only lets a packet or two out early.
const SMALL_PACKET: u64 = 50;

/// The window for a rate, the application's burst (0 when the path is the
/// limit) and the smoothed round trip.
fn window_for(kbps: u32, burst: u64, srtt: Duration) -> u64 {
    // A round trip and a half at the rate, plus the slack.
    let bytes_per_sec = kbps as f64 * 1000.0 / 8.0;
    let time = srtt.mul_f64(1.5) + SLACK;
    let base = ((bytes_per_sec * time.as_secs_f64()) as u64).max(MIN_WINDOW);
    if burst == 0 || srtt.is_zero() {
        return base;
    }
    // Wide enough that quinn's burst (window x 2 ms / round trip) holds
    // the application's, but no wider than the bound.
    let for_burst = (burst as f64 * srtt.as_secs_f64() / QUINN_BURST_INTERVAL.as_secs_f64()) as u64;
    let bound = (bytes_per_sec * (srtt * 2 + BURST_BOUND).as_secs_f64()) as u64;
    base.max(for_burst.min(bound))
}

/// The smallest window while the application leads: a few packets, so a
/// small frame is never held back by the formula. Above about 800 kb/s the
/// formula gives more. Sixteen packets until 2026-11-19, which at
/// 300 kb/s let half a second of video into flight if the controller's
/// estimate was wrong.
const MIN_WINDOW: u64 = 6 * 1200;
/// Room above a round trip's worth, for a frame's burst and the ACKs QUIC
/// delays on purpose: time at the rate, so it shrinks with it.
const SLACK: Duration = Duration::from_millis(70);
/// quinn's pacing burst is the window times this over the round trip
/// (`quinn-proto`'s `BURST_INTERVAL_NANOS`).
const QUINN_BURST_INTERVAL: Duration = Duration::from_millis(2);
/// While the window is widened for a burst, it stays under this much at
/// the rate on top of two round trips: what may be in flight if the path
/// drops before the rate controller sees it.
const BURST_BOUND: Duration = Duration::from_millis(200);

pub(crate) struct Factory {
    rate: RateHandle,
}

impl Factory {
    pub(crate) fn for_rate(rate: RateHandle) -> Arc<dyn ControllerFactory + Send + Sync> {
        Arc::new(Self { rate })
    }
}

impl ControllerFactory for Factory {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        Box::new(AppLed {
            rate: self.rate.clone(),
            cubic: Arc::new(CubicConfig::default()).build(now, mtu),
            srtt: Duration::ZERO,
            mtu,
            in_flight: 0,
            quiet_floor: AtomicU64::new(0),
            recover_floor: AtomicU64::new(0),
        })
    }
}

struct AppLed {
    rate: RateHandle,
    /// Leads while the rate is unset, and is kept current all along.
    cubic: Box<dyn Controller>,
    srtt: Duration,
    mtu: u16,
    /// Bytes on their way: QUIC's count at the last acknowledgment, plus
    /// what was sent and less what was declared lost since.
    in_flight: u64,
    /// While the link is quiet: what was in flight (or the window, if
    /// more) when the quiet began, which probes are let out on top of.
    /// 0 while it is not. Set from `window`, which cannot borrow mutably.
    quiet_floor: AtomicU64,
    /// After the quiet ended with the window still full of the silence's
    /// packets: a window with room for the present on top of them, until
    /// QUIC declares them lost or the flight fits the window again.
    recover_floor: AtomicU64,
}

impl Clone for AppLed {
    fn clone(&self) -> Self {
        Self {
            rate: self.rate.clone(),
            cubic: self.cubic.clone_box(),
            srtt: self.srtt,
            mtu: self.mtu,
            in_flight: self.in_flight,
            quiet_floor: AtomicU64::new(self.quiet_floor.load(Ordering::Relaxed)),
            recover_floor: AtomicU64::new(self.recover_floor.load(Ordering::Relaxed)),
        }
    }
}

impl AppLed {
    /// The window the session's rate asks for, or Cubic's where no rate
    /// was set (every client). The probing of a quiet link below applies
    /// to both: a viewer whose window is full of reports sent into an
    /// outage must not fall silent, since QUIC holds back even its
    /// acknowledgments while data waits behind a full window, and the host
    /// would hear nothing until the viewer's backed-off timer fired.
    fn led_window(&self) -> u64 {
        match self.rate.kbps() {
            0 => self.cubic.window(),
            kbps => window_for(kbps, self.rate.burst(), self.srtt),
        }
    }
}

impl Controller for AppLed {
    fn on_sent(&mut self, now: Instant, bytes: u64, last_packet_number: u64) {
        // The first data sent since the last acknowledgment starts the
        // wait for the next one.
        if bytes >= SMALL_PACKET {
            self.in_flight += bytes;
            let _ = self.rate.0.unacked_since.compare_exchange(
                0,
                micros(now),
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
        }
        self.cubic.on_sent(now, bytes, last_packet_number);
    }

    fn on_ack(
        &mut self,
        now: Instant,
        sent: Instant,
        bytes: u64,
        app_limited: bool,
        rtt: &quinn_proto::RttEstimator,
    ) {
        self.srtt = rtt.get();
        self.rate
            .0
            .srtt_us
            .store(self.srtt.as_micros() as u64, Ordering::Relaxed);
        self.cubic.on_ack(now, sent, bytes, app_limited, rtt);
    }

    fn on_end_acks(
        &mut self,
        now: Instant,
        in_flight: u64,
        app_limited: bool,
        largest_packet_num_acked: Option<u64>,
    ) {
        if self
            .rate
            .silent_for()
            .is_some_and(|silent| silent >= OUTAGE_SPELL.max(self.srtt + SPELL_PAST_RTT))
        {
            self.rate.0.spells.fetch_add(1, Ordering::Relaxed);
        }
        // The peer was heard: what is still on its way is awaited from
        // now, and nothing is awaited when nothing is.
        let since = if in_flight == 0 { 0 } else { micros(now) };
        self.rate.0.unacked_since.store(since, Ordering::Relaxed);
        self.rate.0.acked_at.store(micros(now), Ordering::Relaxed);
        self.in_flight = in_flight;
        // Heard after a quiet spell, and what is in flight still fills the
        // window: QUIC has not declared the outage's packets lost, since
        // this acknowledged only older ones. Let a few new ones out; their
        // acknowledgment declares the rest lost.
        let was_quiet = self.quiet_floor.swap(0, Ordering::Relaxed) != 0;
        if was_quiet {
            // What is in flight was sent into the silence and is as good
            // as lost: a window's worth may leave on top of it now.
            self.recover_floor
                .store(in_flight + self.led_window(), Ordering::Relaxed);
        } else if in_flight + u64::from(self.mtu) < self.led_window() {
            self.recover_floor.store(0, Ordering::Relaxed);
        }
        self.cubic
            .on_end_acks(now, in_flight, app_limited, largest_packet_num_acked);
    }

    fn on_congestion_event(
        &mut self,
        now: Instant,
        sent: Instant,
        is_persistent_congestion: bool,
        lost_bytes: u64,
    ) {
        // What was declared lost is no longer awaited, and QUIC does not
        // say what is left: the next data sent starts the wait again.
        self.rate.0.unacked_since.store(0, Ordering::Relaxed);
        self.in_flight = self.in_flight.saturating_sub(lost_bytes);
        self.recover_floor.store(0, Ordering::Relaxed);
        self.cubic
            .on_congestion_event(now, sent, is_persistent_congestion, lost_bytes);
    }

    fn on_mtu_update(&mut self, new_mtu: u16) {
        self.mtu = new_mtu;
        self.cubic.on_mtu_update(new_mtu);
    }

    fn window(&self) -> u64 {
        let base = self.led_window();
        if self.rate.0.heard.swap(false, Ordering::Relaxed) {
            self.recover_floor
                .store(self.in_flight + base, Ordering::Relaxed);
        }
        let recover = self.recover_floor.load(Ordering::Relaxed);
        match self.rate.probes_due() {
            Some(probes) => {
                let floor = match self.quiet_floor.load(Ordering::Relaxed) {
                    0 => {
                        let floor = base.max(self.in_flight).max(1);
                        self.quiet_floor.store(floor, Ordering::Relaxed);
                        floor
                    }
                    floor => floor,
                };
                (floor + probes * self.mtu as u64).max(recover)
            }
            None => {
                // The quiet ended without an acknowledgment (QUIC declared
                // the packets lost on its timer): the next one starts anew.
                if self.quiet_floor.load(Ordering::Relaxed) != 0 {
                    self.quiet_floor.store(0, Ordering::Relaxed);
                }
                base.max(recover)
            }
        }
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }

    fn initial_window(&self) -> u64 {
        self.cubic.initial_window()
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}
