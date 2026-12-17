//! When each decoded picture is shown: a small present queue locked to the
//! display's refresh, the same on every viewer.
//!
//! A picture shown the moment it is decoded lands on whichever refresh
//! comes next. Over Wi-Fi or a phone's radio, pictures sent evenly arrive a
//! few milliseconds early or late, so two land on one refresh (the first is
//! never seen) and the next refresh shows nothing new: at 60 or 120 frames
//! a second that reads as judder, though every frame came. [`Pacer`] holds
//! an early picture back just long enough that each one lands on its own
//! refresh, evenly, as it was captured.
//!
//! - **How long it holds** follows the jitter it measures: the pictures'
//!   arrivals are matched to an even clock, and the hold is about twice
//!   their mean distance from it, so a clean link (loopback, a cable) is
//!   held about nothing and a Wi-Fi link half a frame to a frame and a
//!   half, and never more than 25 ms. A picture never waits more than
//!   [`MOST_HELD_FRAMES`] frames (34 ms at most): one that would wait
//!   longer replaces the one before it instead, so a burst after a stall
//!   costs frames, never latency.
//! - **Which refresh** comes from the display's own clock where the
//!   platform says it ([`Pacer::vsync`]: a Mac's and an iPhone's display
//!   link, Android's Choreographer, a desktop window's swap that waits for
//!   the refresh): a picture is due at a refresh, the one after the last
//!   picture's when it can be, so a stream at the display's rate keeps one
//!   picture to each refresh.
//! - **A late picture** is shown at once, and a picture that need not wait
//!   is too: with the pacer on, a clean link presents exactly as without.
//!   So is every picture while they come faster than the refresh the
//!   platform paces to (a display link held at 30 while 40 come).
//!
//! It is on for the presets that favor motion (Games, Smooth Motion, and
//! Balanced above 60 frames a second: those that give up the picture's
//! size first), where a picture a little later but evenly spaced is better
//! than one on time and uneven; for Work and Sharp Text a picture is shown
//! the moment it can be. A desktop window that does not wait for the
//! refresh (the viewer's default) or a variable-refresh display has no
//! refresh to lock to, and presents at once.
//!
//! Times are nanoseconds on whatever monotonic clock the caller uses
//! (`System.nanoTime()`, `CACurrentMediaTime()`, an `Instant`'s offset),
//! the same in every call.

use std::sync::{Arc, Mutex};

use pace_network::lock::Locked;

/// The most a picture waits, in frames: past this the one before it is
/// dropped instead.
pub const MOST_HELD_FRAMES: f64 = 2.0;
/// The most the hold aims at, in frames, however bad the jitter.
const MOST_HOLD_FRAMES: f64 = 1.5;
/// Nor, at a low frame rate, more than this long: a 30 frames a second
/// stream on a bad link would otherwise wait 50 ms.
const MOST_HOLD_NS: f64 = 25_000_000.0;
/// Nor does a picture wait longer than this.
const MOST_HELD_NS: f64 = 34_000_000.0;
/// How far each arrival moves the even clock toward it: slow enough that
/// jitter does not move it, fast enough to follow the host's own clock.
const CLOCK_FOLLOWS: f64 = 1.0 / 16.0;
/// How fast the jitter's measure follows a change in the link: about half
/// a second at 60 frames a second.
const JITTER_FOLLOWS: f64 = 1.0 / 32.0;
/// The hold is this many times the mean distance from the even clock:
/// about the 95th percentile of normal jitter, and all of uniform jitter.
const HOLD_PER_JITTER: f64 = 2.0;
/// Jitter under this is the decoder's and the system's own, held for
/// nothing.
const JITTER_FLOOR_NS: f64 = 1_000_000.0;
/// A wait between pictures longer than this many frames is a still
/// screen, or a stall: the next picture starts the clock again.
const GAP_FRAMES: f64 = 3.0;

/// How many of the latest times between pictures the interval is the
/// median of.
const GAPS: usize = 31;

/// A clock for the pacer on a desktop: nanoseconds since its first use.
pub fn pacing_clock_ns() -> i64 {
    static START: std::sync::LazyLock<std::time::Instant> =
        std::sync::LazyLock::new(std::time::Instant::now);
    START.elapsed().as_nanos() as i64
}

/// The display's refresh, as the platform last said it.
#[derive(Debug, Clone, Copy)]
struct Refresh {
    /// A refresh's time: when a picture handed over by then is shown.
    at: i64,
    period: f64,
}

impl Refresh {
    /// The first refresh at or after `t`.
    fn after(&self, t: f64) -> f64 {
        let at = self.at as f64;
        at + ((t - at) / self.period).ceil() * self.period
    }

    /// The refresh nearest `t`.
    fn nearest(&self, t: f64) -> f64 {
        let at = self.at as f64;
        at + ((t - at) / self.period).round() * self.period
    }
}

/// When each picture is shown. One per stream, used from one thread at a
/// time (`PresentPacer` is the shared one).
#[derive(Debug, Default)]
pub struct Pacer {
    on: bool,
    refresh: Option<Refresh>,
    /// The time between pictures: the median of the last few, so a
    /// picture the host skipped or two that came together do not move it;
    /// 0 before two came.
    interval: f64,
    gaps: [f64; GAPS],
    gaps_kept: usize,
    next_gap: usize,
    last_arrival: Option<i64>,
    /// When the last picture would have arrived on an even clock.
    even: f64,
    /// The mean distance of arrivals from that clock.
    jitter: f64,
    /// When the last picture was due.
    last_due: Option<f64>,
}

impl Pacer {
    pub fn new(on: bool) -> Self {
        Self {
            on,
            ..Self::default()
        }
    }

    /// Turns pacing on or off (the preset changed). Off, every picture is
    /// due when it arrives.
    pub fn set_on(&mut self, on: bool) {
        if on != self.on {
            *self = Self {
                refresh: self.refresh,
                ..Self::new(on)
            };
        }
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// The display refreshes at `at`, and every `period_ns` after. Called
    /// at each refresh, or now and then: only the phase and period are
    /// kept.
    ///
    /// A refresh told late (a callback the system ran late, a swap that
    /// returned late on a busy machine) is never earlier than the real
    /// one, so the phase follows an earlier one at once and a later one
    /// only slowly, as the display's clock drifts.
    pub fn vsync(&mut self, at: i64, period_ns: i64) {
        if period_ns <= 0 {
            return;
        }
        let period = period_ns as f64;
        let at = match self.refresh {
            Some(known) if (known.period - period).abs() < period / 100.0 => {
                let grid = known.nearest(at as f64);
                let late = at as f64 - grid;
                if late < 0.0 {
                    at
                } else {
                    (grid + late / 16.0) as i64
                }
            }
            _ => at,
        };
        self.refresh = Some(Refresh { at, period });
    }

    /// The display's refresh is no longer known (a window moved to a
    /// display that does not wait for it).
    pub fn no_vsync(&mut self) {
        self.refresh = None;
    }

    /// What the pacer holds a picture for now, in milliseconds: for a log.
    pub fn hold_ms(&self) -> f64 {
        if !self.on {
            return 0.0;
        }
        self.hold() / 1e6
    }

    fn hold(&self) -> f64 {
        let frame = self.frame();
        let hold = (HOLD_PER_JITTER * self.jitter - JITTER_FLOOR_NS).max(0.0);
        if frame > 0.0 {
            hold.min(MOST_HOLD_FRAMES * frame).min(MOST_HOLD_NS)
        } else {
            0.0
        }
    }

    /// One frame: the time between pictures, or the refresh's period
    /// before that is known.
    fn frame(&self) -> f64 {
        if self.interval > 0.0 {
            self.interval
        } else {
            self.refresh.map_or(0.0, |r| r.period)
        }
    }

    /// A picture was decoded at `now`: when to show it. A time at or
    /// before `now` means at once. With the display's refresh known, the
    /// time is a refresh's.
    pub fn arrived(&mut self, now: i64) -> i64 {
        if !self.on {
            return now;
        }
        let a = now as f64;
        let gap = self
            .last_arrival
            .replace(now)
            .map(|last| (now - last) as f64);
        let frame = self.frame();
        let fresh = match gap {
            None => true,
            Some(gap) => frame > 0.0 && gap > GAP_FRAMES * frame,
        };
        if let Some(gap) = gap.filter(|&g| g > 0.0 && !fresh) {
            self.gaps[self.next_gap] = gap;
            self.next_gap = (self.next_gap + 1) % GAPS;
            self.gaps_kept = (self.gaps_kept + 1).min(GAPS);
            let mut sorted = self.gaps;
            let kept = &mut sorted[..self.gaps_kept];
            kept.sort_unstable_by(f64::total_cmp);
            self.interval = kept[kept.len() / 2];
        }
        if fresh {
            // The first picture, or the first after a still screen: it is
            // shown at once, and the clock starts from it.
            self.even = a;
            self.last_due = Some(a);
            return now;
        }
        let interval = self.frame();
        if self.refresh.is_some_and(|r| interval < 0.9 * r.period) {
            // Pictures come faster than the refresh that paces them (a
            // display link held at 30 while 40 come): each is shown at
            // once, the newest winning, as a picture held for a refresh
            // would only be dropped.
            self.even = a;
            self.last_due = Some(a);
            return now;
        }
        // Where an even clock says this picture would have come, and how
        // far it is from that.
        let mut expected = self.even + interval;
        let mut off = a - expected;
        if off > 0.5 * interval {
            // The host skipped pictures: the clock moves on by as many.
            let skipped = (off / interval).round();
            expected += skipped * interval;
            off -= skipped * interval;
        }
        self.even = expected + CLOCK_FOLLOWS * off;
        self.jitter += (off.abs() - self.jitter) * JITTER_FOLLOWS;
        let hold = self.hold();
        let most = a + (MOST_HELD_FRAMES * interval).min(MOST_HELD_NS);
        // Due a hold after the even clock, never before it came, never
        // later than the most a picture waits.
        let mut due = (self.even + hold).clamp(a, most);
        if let Some(refresh) = self.refresh {
            due = self.on_refresh(refresh, a, due, most);
        }
        self.last_due = Some(due);
        due as i64
    }

    /// `due` moved onto a refresh: the one after the last picture's, a
    /// frame on, when this picture is in time for it and that keeps it
    /// near `due`, so jitter cannot put two pictures on one refresh and
    /// none on the next; else the first refresh at or after `due`.
    fn on_refresh(&self, refresh: Refresh, a: f64, due: f64, most: f64) -> f64 {
        let mut own = refresh.after(due);
        if own > most {
            // Never past the most a picture waits: the refresh before.
            own = (own - refresh.period).max(a);
        }
        let Some(last) = self.last_due else {
            return own;
        };
        let step = (self.frame() / refresh.period).round().max(1.0);
        let next = refresh.nearest(last + step * refresh.period);
        let near = (next - own).abs() <= 1.5 * refresh.period;
        if near && next >= a && next <= most {
            return next;
        }
        // Never on the last picture's refresh while the next one is in
        // reach: the last would never be seen. The frame rate changed (the
        // host stepped down or up), and the interval has yet to follow.
        let after_last = refresh.nearest(last) + refresh.period;
        if own < after_last && after_last <= most {
            after_last
        } else {
            own
        }
    }
}

/// A [`Pacer`] the phone apps share between their decoder's thread and
/// their display's.
#[derive(uniffi::Object)]
pub struct PresentPacer {
    inner: Mutex<Pacer>,
}

#[uniffi::export]
impl PresentPacer {
    #[uniffi::constructor]
    pub fn new(on: bool) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Pacer::new(on)),
        })
    }

    /// Pacing on (a preset that favors motion) or off.
    pub fn set_on(&self, on: bool) {
        self.inner.locked().set_on(on);
    }

    pub fn is_on(&self) -> bool {
        self.inner.locked().is_on()
    }

    /// A refresh of the display at `at_ns`, every `period_ns`.
    pub fn vsync(&self, at_ns: i64, period_ns: i64) {
        self.inner.locked().vsync(at_ns, period_ns);
    }

    /// A picture decoded at `now_ns`: when to show it (at once when it is
    /// not after `now_ns`).
    pub fn arrived(&self, now_ns: i64) -> i64 {
        self.inner.locked().arrived(now_ns)
    }

    /// What a picture is held for now, in milliseconds.
    pub fn hold_ms(&self) -> f64 {
        self.inner.locked().hold_ms()
    }
}
