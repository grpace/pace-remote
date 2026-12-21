//! When each decoded picture is shown: a small present queue locked to the
//! display's refresh, the same on every viewer.
//!
//! A picture shown the moment it is decoded lands on whichever refresh
//! comes next. Over Wi-Fi or a phone's radio, pictures sent evenly arrive a
//! few milliseconds early or late, so two land on one refresh (the first is
//! never seen) and the next refresh shows nothing new: at 60 or 120 frames
//! a second that reads as judder, though every frame came. [`Pacer`] holds
//! an early picture back just long enough that each one lands on its own
//! refresh, as far after the last as the host captured them apart.
//!
//! - **How long it holds** follows what the link does. Each picture's lag,
//!   from its capture to its decoding here, is compared with the least of
//!   the last [`LAGS`]: a picture is due when three in four of them would
//!   have come, never more than half a frame after the quickest would. A
//!   clean link holds nothing.
//! - **Which refresh** comes from the display's own clock where the
//!   platform says it ([`Pacer::vsync`]: a Mac's and an iPhone's display
//!   link, Android's Choreographer, a desktop window's swap that waits for
//!   the refresh): as many refreshes after the last picture's as they were
//!   captured apart, when it can be, so a stream at the display's rate
//!   keeps one picture to each refresh.
//! - **A delay is given back.** One late picture moves those after it a
//!   refresh on, and at the display's own rate nothing would ever bring
//!   them back: once most pictures would have made the refresh before
//!   theirs, one is dropped and the rest are a refresh sooner.
//! - **After a stall the newest picture shows at once.** A radio silent for
//!   100 ms hands over all it held together. Those pictures are late by
//!   their capture times, so each is due at once, the last to be decoded is
//!   the one seen, and none of them counts toward the hold.
//! - So is every picture while they come faster than the refresh the
//!   platform paces to (a display link held at 60 while 120 come), and the
//!   first after a still screen.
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
//! the same in every call. Capture times are the host's own, in
//! microseconds: only how they differ from one another counts.

use std::sync::{Arc, Mutex};

use pace_network::lock::Locked;

/// The most the hold aims at, in frames, however bad the jitter.
const MOST_HOLD_FRAMES: f64 = 0.5;
/// The lags remembered: half a second at 120 frames a second, a second at
/// 60. Long enough that one quick picture in a few frames is there, short
/// enough to follow a link that changed.
const LAGS: usize = 64;
/// A picture this many frames later than the quickest was held up by a
/// stall, not by jitter, up to `STALLED_NS`.
const STALLED_FRAMES: f64 = 3.0;
const STALLED_NS: f64 = 50_000_000.0;
/// This many such pictures in a row are no stall: the way to the host is
/// longer now, and the lags start over.
const SLOWER_WAY: u32 = 32;
/// Pictures captured more than this many frames apart: the screen was
/// still, and the next one waits for nothing.
const GAP_FRAMES: f64 = 3.0;
/// How many more pictures could have made the refresh before theirs than
/// could not, by `EARLY_BY` of a refresh, before one is dropped for it.
const GIVE_BACK_AFTER: u32 = 8;
const EARLY_BY: f64 = 0.1;

/// How many of the latest times between captures the interval is the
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

/// The last `N` of something measured per picture.
#[derive(Debug, Clone)]
struct Last<const N: usize> {
    kept: [f64; N],
    count: usize,
    next: usize,
}

impl<const N: usize> Default for Last<N> {
    fn default() -> Self {
        Self {
            kept: [0.0; N],
            count: 0,
            next: 0,
        }
    }
}

impl<const N: usize> Last<N> {
    fn push(&mut self, value: f64) {
        self.kept[self.next] = value;
        self.next = (self.next + 1) % N;
        self.count = (self.count + 1).min(N);
    }

    /// The value `quarters` of the way from the least to the most; `None`
    /// before the first.
    fn at(&self, quarters: usize) -> Option<f64> {
        let mut sorted = self.kept;
        let kept = &mut sorted[..self.count];
        let i = self.count.checked_sub(1)? * quarters / 4;
        Some(*kept.select_nth_unstable_by(i, f64::total_cmp).1)
    }
}

/// When each picture is shown. One per stream, used from one thread at a
/// time (`PresentPacer` is the shared one).
#[derive(Debug, Default)]
pub struct Pacer {
    on: bool,
    refresh: Option<Refresh>,
    /// The times between captures.
    gaps: Last<GAPS>,
    /// Each picture's time from its capture to its decoding, less `lag_of`.
    lags: Last<LAGS>,
    /// The first picture's: the two clocks have nothing to do with each
    /// other, and what is left once it is taken off is small.
    lag_of: Option<i64>,
    /// Pictures held up by a stall, in a row.
    stalled: u32,
    last_capture: Option<i64>,
    /// When the last picture was due.
    last_due: Option<f64>,
    /// How many more pictures lately could have made the refresh before
    /// theirs than could not.
    early: u32,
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

    /// One frame: the median time between captures, so a picture the host
    /// skipped does not move it, or the refresh's period before that is
    /// known.
    fn frame(&self) -> f64 {
        self.gaps
            .at(2)
            .or(self.refresh.map(|r| r.period))
            .unwrap_or(0.0)
    }

    /// A picture captured at `capture_us` on the host's clock was decoded
    /// at `now`: when to show it. A time at or before `now` means at once.
    /// With the display's refresh known, the time is a refresh's.
    pub fn arrived(&mut self, now: i64, capture_us: u64) -> i64 {
        if !self.on {
            return now;
        }
        // The host's word, so nothing here overflows on it.
        let capture = (capture_us as i64).wrapping_mul(1000);
        let a = now as f64;
        let gap = self
            .last_capture
            .replace(capture)
            .map(|last| capture.wrapping_sub(last) as f64);
        let frame = self.frame();
        let moving = gap.filter(|&g| g > 0.0 && (frame == 0.0 || g <= GAP_FRAMES * frame));
        if let Some(gap) = moving {
            self.gaps.push(gap);
        }
        let frame = self.frame();

        let lag = now.wrapping_sub(capture);
        let lag = lag.wrapping_sub(*self.lag_of.get_or_insert(lag)) as f64;
        let held_up = self
            .lags
            .at(0)
            .is_some_and(|least| lag > least + (STALLED_FRAMES * frame).min(STALLED_NS));
        if held_up {
            self.stalled += 1;
            if self.stalled < SLOWER_WAY {
                return self.at_once(now);
            }
            self.lags = Last::default();
        }
        self.stalled = 0;
        self.lags.push(lag);
        let Some(gap) = moving else {
            return self.at_once(now);
        };
        if self.refresh.is_some_and(|r| frame < 0.9 * r.period) {
            // Each held for a refresh would only be dropped for the next.
            return self.at_once(now);
        }

        // Due when most would have come, never before this one did.
        let least = self.lags.at(0).unwrap_or(lag);
        let hold = (self.lags.at(3).unwrap_or(lag) - least).min(MOST_HOLD_FRAMES * frame);
        let mut due = (a + (least + hold - lag)).max(a);
        if let Some(refresh) = self.refresh {
            due = self.on_refresh(refresh, a, due, gap);
        }
        self.last_due = Some(due);
        due as i64
    }

    fn at_once(&mut self, now: i64) -> i64 {
        self.last_due = Some(now as f64);
        self.early = 0;
        now
    }

    /// `due` moved onto a refresh: as many after the last picture's as they
    /// were captured apart (`gap`), when this picture is in time for it and
    /// that is near `due`, so jitter cannot put two pictures on one refresh
    /// and none on the next; else the first refresh at or after `due`.
    fn on_refresh(&mut self, refresh: Refresh, a: f64, due: f64, gap: f64) -> f64 {
        let own = refresh.after(due);
        let steps = (gap / refresh.period).round().max(1.0);
        let next = refresh.nearest(self.last_due.unwrap_or(a) + steps * refresh.period);
        if next < a || (next - own).abs() >= 1.5 * refresh.period {
            self.early = 0;
            return own;
        }
        let before = next - refresh.period;
        if before < due + EARLY_BY * refresh.period {
            self.early = self.early.saturating_sub(1);
            return next;
        }
        self.early += 1;
        if self.early <= GIVE_BACK_AFTER {
            return next;
        }
        self.early = 0;
        before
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

    /// A picture captured at `capture_us` (`VideoFrame::capture_us`) was
    /// decoded at `now_ns`: when to show it (at once when it is not after
    /// `now_ns`).
    pub fn arrived(&self, now_ns: i64, capture_us: u64) -> i64 {
        self.inner.locked().arrived(now_ns, capture_us)
    }
}
