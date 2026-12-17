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
/// A change in delivery timing may slow the read by at most 8%. Let a
/// late batch age out gently enough to avoid a burst of catch-up frames.
const MAX_ADJUSTMENT: f64 = 0.08;
const DECAY: f64 = 0.005;
/// Beyond this the drawn pointer trails the finger too far.
const LAG_MOST_MS: f64 = 40.0;
/// Count a missed refresh between samples up to 25 ms apart. A pause
/// while aiming should not add latency to the rest of the stroke.
const DELIVERY_GAP_MS: f64 = 25.0;
const SMOOTH_MS: f64 = 8.0;
/// Spread the first movement over at most a frame and a half at 120 Hz.
/// A long wait to distinguish a swipe from a tap is not drawing time.
const FIRST_STEP_MOST_MS: f64 = 12.0;

#[derive(Debug)]
struct Timing {
    frame: f64,
    newest: f64,
    /// Recent high-water mark of sample age, and the delay in use.
    target: f64,
    lag: f64,
}

impl Timing {
    fn read(&mut self, frame: f64, newest: f64) -> f64 {
        let frame = frame.max(self.frame);
        let elapsed = frame - self.frame;
        if newest > self.newest {
            // A 60 Hz touch feed on a 120 Hz display delivers nothing
            // every other frame. The previous frame's sample age counts
            // too, or the pointer alternates short and long steps.
            let mut age = frame - newest;
            if newest - self.newest <= DELIVERY_GAP_MS {
                age = age.max(self.frame - self.newest);
            }
            self.target = (self.target - elapsed * DECAY)
                .max(age)
                .clamp(0.0, LAG_MOST_MS);
            self.newest = newest;
        }
        // Changing the delay all at once can reread the path backwards.
        let limit = elapsed * MAX_ADJUSTMENT;
        self.lag += (self.target - self.lag).clamp(-limit, limit);
        self.frame = frame;
        frame - self.lag
    }
}

/// The steered path, and where it is drawn at a frame's time.
#[derive(Debug, Default)]
pub(crate) struct Path {
    /// Times on the touches' clock, with the pointer's place then, as
    /// fractions of the picture.
    points: VecDeque<(f64, (f64, f64))>,
    timing: Option<Timing>,
}

impl Path {
    /// The pointer went from `from` to `to` between `since` and `at`.
    pub(crate) fn push(&mut self, since: f64, at: f64, from: (f64, f64), to: (f64, f64)) {
        let fresh = self
            .points
            .back()
            .is_some_and(|&(t, _)| at >= t && at - t < STROKE_GAP_MS);
        if !fresh {
            self.clear();
            let span = (at - since).clamp(0.0, FIRST_STEP_MOST_MS);
            self.points.push_back((at - span, from));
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
        self.timing = None;
    }

    /// Where to draw the pointer for a frame shown at `frame` on the
    /// touches' clock; `None` with no path.
    pub(crate) fn drawn(&mut self, frame: f64) -> Option<(f64, f64)> {
        let &(newest, last) = self.points.back()?;
        let timing = self.timing.get_or_insert_with(|| {
            let target = (frame - newest).clamp(0.0, LAG_MOST_MS);
            // Start partway through the first delivery. Replaying all of
            // it leaves a fast flick trailing after the finger lifts.
            let span = (newest - self.points[0].0).min(FIRST_STEP_MOST_MS);
            Timing {
                frame,
                newest,
                target,
                lag: (target + span * 0.5).min(LAG_MOST_MS),
            }
        });
        let read = timing.read(frame, newest);
        if read - SMOOTH_MS >= newest {
            return Some(last);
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
