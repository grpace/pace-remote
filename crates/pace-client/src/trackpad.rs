//! Trackpad mode's pointer between the touches and the screen: where it is
//! drawn at each display frame, and where a step takes it on the
//! computer's desk of monitors.
//!
//! Touches arrive in their own rhythm (on an iPhone, two samples every
//! 8.3 ms, drifting in phase against the 120 Hz display), so a pointer
//! placed as each arrives moves none, one, two or three steps a frame and
//! looks jittery while the finger is smooth. The pointer is drawn instead
//! from the steered path, read at each frame's time less a short lag that
//! keeps the read between two known places: each frame's step follows the
//! finger's speed. What is sent to the computer is not delayed.

use pace_protocol::monitor::{Area, Monitors, Shown};
use std::collections::VecDeque;

/// How much of the steered path is kept, in milliseconds.
const KEPT_MS: f64 = 150.0;
/// A step this long after the last one starts a new stroke.
const STROKE_GAP_MS: f64 = 80.0;
/// How many deliveries' lateness the drawing lag is read from.
const LATE_KEPT: usize = 40;
/// The share of deliveries that reach the screen within the lag, so the
/// drawn pointer seldom runs out of path and stalls.
const LATE_SHARE: f64 = 0.9;
/// The longest lag: past it the drawn pointer trails the finger too far.
const LAG_MOST_MS: f64 = 40.0;
/// The pointer is drawn at the path's average over this long, about one
/// touch delivery on a phone.
const SMOOTH_MS: f64 = 8.0;
/// A stroke's first step, which holds what the finger moved before it
/// counted as a move, is drawn over the time it took, at most this long,
/// and the pointer catches up over four times that.
const FIRST_STEP_MOST_MS: f64 = 32.0;
const EASE_CATCH_UP: f64 = 4.0;

/// The steered path, and where it is drawn at a frame's time.
#[derive(Debug, Default)]
pub(crate) struct Path {
    /// Times on the touches' clock, with the pointer's place then, as
    /// fractions of the picture.
    points: VecDeque<(f64, (f64, f64))>,
    /// How late each delivery was at the first frame that could show it,
    /// in milliseconds.
    lates: VecDeque<f64>,
    /// The newest point at the last frame, so each delivery counts once.
    seen: f64,
    /// A new stroke's extra lag, how much and from which frame.
    ease: Option<(f64, Option<f64>)>,
}

impl Path {
    /// The pointer went from `from` to `to` between `since` and `at`.
    pub(crate) fn push(&mut self, since: f64, at: f64, from: (f64, f64), to: (f64, f64)) {
        let fresh = self
            .points
            .back()
            .is_some_and(|&(t, _)| at >= t && at - t < STROKE_GAP_MS);
        if !fresh {
            self.points.clear();
            let span = (at - since).clamp(0.0, FIRST_STEP_MOST_MS);
            self.points.push_back((at - span, from));
            self.ease = (span > 0.0).then_some((span, None));
        }
        match self.points.back_mut() {
            Some(last) if last.0 == at => last.1 = to,
            _ => self.points.push_back((at, to)),
        }
        while self.points.len() > 2 && self.points.front().is_some_and(|&(t, _)| at - t > KEPT_MS) {
            self.points.pop_front();
        }
    }

    /// Forgets the path: the pointer is somewhere it was not steered to.
    pub(crate) fn clear(&mut self) {
        self.points.clear();
        self.ease = None;
    }

    /// Where to draw the pointer for a frame shown at `frame` on the
    /// touches' clock; `None` with no path.
    pub(crate) fn drawn(&mut self, frame: f64) -> Option<(f64, f64)> {
        let &(newest, _) = self.points.back()?;
        if newest != self.seen {
            self.seen = newest;
            let late = frame - newest;
            if (0.0..=LAG_MOST_MS * 2.0).contains(&late) {
                if self.lates.len() == LATE_KEPT {
                    self.lates.pop_front();
                }
                self.lates.push_back(late);
            }
        }
        let mut sorted: Vec<f64> = self.lates.iter().copied().collect();
        sorted.sort_by(f64::total_cmp);
        let lag = sorted
            .get(((sorted.len() as f64 * LATE_SHARE) as usize).min(sorted.len().saturating_sub(1)))
            .copied()
            .unwrap_or(0.0)
            .min(LAG_MOST_MS);
        let mut read = frame - lag;
        if let Some((span, start)) = &mut self.ease {
            let start = *start.get_or_insert(frame);
            let left = 1.0 - (frame - start) / (*span * EASE_CATCH_UP);
            if left <= 0.0 {
                self.ease = None;
            } else {
                read -= *span * left;
            }
        }
        // The path's average over the touch period before `read`: a finger
        // sampled to a third of a point, and a gain that follows its speed,
        // make steps that alternate long and short; averaged over one
        // delivery they follow the finger's speed.
        const N: usize = 6;
        let (mut x, mut y) = (0.0, 0.0);
        for i in 0..N {
            let p = self.at(read - SMOOTH_MS * (i as f64 + 0.5) / N as f64);
            x += p.0;
            y += p.1;
        }
        Some((x / N as f64, y / N as f64))
    }

    /// The place on the path at `read`, held at its ends.
    fn at(&self, read: f64) -> (f64, f64) {
        let Some(&(newest, last)) = self.points.back() else {
            return (0.5, 0.5);
        };
        if read >= newest {
            return last;
        }
        let mut before = self.points[0];
        if read <= before.0 {
            return before.1;
        }
        for &(t, p) in self.points.iter().skip(1) {
            if read <= t {
                let k = (read - before.0) / (t - before.0).max(1e-9);
                return (
                    before.1.0 + (p.0 - before.1.0) * k,
                    before.1.1 + (p.1 - before.1.1) * k,
                );
            }
            before = (t, p);
        }
        last
    }
}

/// One trackpad step from `at` by `by` fractions of the picture. `list`
/// is the computer's monitors as last listed, and `showing` what the
/// picture shows. On one monitor, or anything else shown as one picture,
/// the pointer stays in the picture: pushed past an edge it stops there,
/// and moves off it the moment the finger turns back, never held. To
/// change monitor a person picks another, or every monitor as one
/// picture. On every monitor as one picture it stays on the monitors,
/// never in the gaps between monitors of different sizes, and slides
/// along the nearest edge rather than stopping.
pub(crate) fn step(
    list: Option<&Monitors>,
    showing: Option<&Shown>,
    at: (f64, f64),
    by: (f64, f64),
) -> (f64, f64) {
    let held = ((at.0 + by.0).clamp(0.0, 1.0), (at.1 + by.1).clamp(0.0, 1.0));
    match (list, showing) {
        (Some(list), Some(Shown::All)) => on_a_monitor(list, held),
        _ => held,
    }
}

/// On every monitor as one picture: `at` as it is when it is on a
/// monitor, else moved to the nearest place on one. A place on a monitor
/// is never moved, even within a pixel of its edge, so steps smaller than
/// a pixel add up and carry on to the monitor beside it.
fn on_a_monitor(list: &Monitors, at: (f64, f64)) -> (f64, f64) {
    let desk = list.desktop();
    if desk.width == 0 || desk.height == 0 {
        return at;
    }
    let (x, y) = (
        desk.x as f64 + at.0 * desk.width as f64,
        desk.y as f64 + at.1 * desk.height as f64,
    );
    let areas = || list.monitors.iter().map(|m| m.area()).chain(list.added);
    let on = |a: Area| {
        x >= a.x as f64 && x < a.right() as f64 && y >= a.y as f64 && y < a.bottom() as f64
    };
    if areas().any(on) {
        return at;
    }
    let mut best: Option<((f64, f64), f64)> = None;
    for a in areas() {
        // The last pixel's middle at most, so the pointer is on it.
        let nx = x.clamp(a.x as f64, a.right() as f64 - 0.5);
        let ny = y.clamp(a.y as f64, a.bottom() as f64 - 0.5);
        let d = (nx - x).powi(2) + (ny - y).powi(2);
        if best.is_none_or(|(_, b)| d < b) {
            best = Some(((nx, ny), d));
        }
    }
    match best {
        Some(((nx, ny), _)) => (
            (nx - desk.x as f64) / desk.width as f64,
            (ny - desk.y as f64) / desk.height as f64,
        ),
        None => at,
    }
}
