//! One set of touch gestures, for every device with a touchscreen.
//!
//! An app feeds this the raw touches on its picture (an id, a position, a
//! phase and a time) and gets back what to do: what to send to the computer,
//! what to draw and when to buzz. Nothing here knows a platform, a session or
//! the picture's transform, so an iPhone, an Android tablet and a touchscreen
//! laptop all behave the same, and every timing lives in this file.
//!
//! The vocabulary is a laptop trackpad's, since that is what hands know:
//!
//! - **Both modes.** A tap is a left click, a double tap a double click on
//!   the same pixel, a two-finger tap a right click and a three-finger tap a
//!   middle click. Two fingers moving scroll, with momentum after a flick. A
//!   pinch zooms this device's view. Two fingers held still in an
//!   all-monitors picture choose a monitor.
//! - **Trackpad mode** (one finger steers a drawn pointer). Dragging works
//!   three ways: touch and hold, then move; tap, then touch again and move;
//!   or three fingers moving. A finger lifted mid-drag keeps the button down
//!   for a moment so it can be put down again (drag lock), and a drag that
//!   reaches the surface's edge keeps the pointer going that way (edge
//!   glide). The pointer speeds up as a Mac's does (`trackpad_gain`), and
//!   a zoomed view follows it toward an edge (`follow_pointer`). While
//!   typing, what is typed into stays in view (`keep_field_in_view`).
//! - **Direct mode** (touches land where they are). One finger moving drags,
//!   and touch and hold right clicks, with a ring filling first.
//!
//! The app calls [`TouchGestures::touches`] for each batch of changes and
//! [`TouchGestures::tick`] when the output's `wake_after_ms` comes due.
//! Positions are in the app's own view units; `units_per_point` says how
//! many make a point (a 160th of an inch), which is what every distance
//! below is in.

use crate::MouseButton;
use pace_network::lock::Locked;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

// ---- Telling a tap from a move ----

/// How far a finger may wander and still be a tap or a hold. A resting
/// finger drifts a little before it picks up; more than this is a move.
pub const TAP_SLOP_PT: f64 = 8.0;
/// The same for the second touch of a double tap in trackpad mode: a little
/// looser, as UIKit's own press allows (10 points), because a tap-and-drag
/// hangs on it and a double tap that moves a little must stay two clicks.
pub const TAP_DRAG_SLOP_PT: f64 = 10.0;
/// A finger that moved within this long of landing may yet be joined by a
/// second finger, so direct mode holds its press back this long. Without it
/// the start of a two-finger scroll, one finger landing first and already
/// moving, was a stray drag on the computer.
pub const CHORD_GRACE_MS: f64 = 50.0;
/// Trackpad mode: a finger rolls a little as it lands, so for this long
/// only a move past `TAP_SLOP_PT` steers the pointer.
pub const SETTLE_MS: f64 = 60.0;
/// Trackpad mode: once it has settled, a finger steers the pointer when it
/// moves this far from where it settled, so a slow nudge starts at once
/// instead of after a tap's slop (8 points: 80 ms at 100 points a second,
/// and a nudge smaller than that never moved the pointer at all). A touch
/// that steered a little and lifted quickly was still a tap: the pointer
/// goes back to where it was and clicks there.
pub const STEER_START_PT: f64 = 3.0;
/// How quickly a touch that steered a little must lift to be a tap.
pub const TAP_DRIFT_MS: f64 = 250.0;

// ---- Clicks ----

/// A second tap this soon after the first, and this close, clicks the same
/// pixel, so the computer sees a double click and not two clicks a few
/// pixels apart.
pub const DOUBLE_TAP_MS: f64 = 400.0;
/// How close the second tap must be to the first, in points.
pub const DOUBLE_TAP_REACH_PT: f64 = 24.0;
/// The longest double-click time a computer keeps by default (Windows' and
/// a Mac's; Linux desktops use 400 ms). A press sooner than this after a
/// click would be the second half of a double click, which selects words
/// or maximizes a window by its title bar. So a drag picked up that soon
/// after a tap waits out the rest of it, holding the pointer where the drag
/// began, and the movement made meanwhile follows at once.
pub const HOST_DOUBLE_CLICK_MS: f64 = 500.0;
/// All the fingers of a two- or three-finger tap are off the glass within
/// this long of the last one landing.
pub const MULTI_TAP_MS: f64 = 350.0;

// A tap presses the moment the finger lifts, with nothing held back to see
// what comes next: waiting for the whole click cost 366 ms on UIKit's
// double-tap and drag recognizers. In trackpad mode, with Tap-and-Drag on,
// only its release waits, for `TAP_DRAG_WINDOW_MS`, as a laptop's trackpad
// does: a touch in that time and moving carries the same press on as a
// drag, so the computer never sees a second press it would read as a
// double click. A second tap is simply a second click, which the computer
// makes a double click by itself.

// ---- Holding ----

/// Trackpad mode: how long a finger rests before it picks the button up.
/// Long enough that a finger settling before it moves rarely does, short
/// enough to feel like pressing a trackpad's button.
pub const PICK_UP_MS: f64 = 400.0;
/// Direct mode: how long a touch is held for a right click.
pub const LONG_PRESS_MS: f64 = 450.0;
/// Direct mode: the ring starts this long after the touch, so a quick tap
/// never flashes one.
pub const RING_DELAY_MS: f64 = 120.0;
/// How long two fingers are held still to choose a monitor. A hold rather
/// than a two-finger double tap, whose first tap is a right click: taking
/// it would hold every right click back to wait for a second tap.
pub const MONITOR_HOLD_MS: f64 = 500.0;
/// How far the two fingers may drift and still be held still, in points.
pub const MONITOR_SLOP_PT: f64 = 12.0;

// ---- Tap-and-drag, drag lock and edge glide ----

/// How soon after a tap a touch can start a tap-and-drag: the tap's button
/// stays down this long. Anywhere on the surface, as on a laptop's
/// trackpad, where the finger's place means nothing.
pub const TAP_DRAG_WINDOW_MS: f64 = 250.0;
/// How long the button stays down after a finger lifts mid-drag.
pub const DRAG_LOCK_MS: f64 = 600.0;
/// A finger still moving this fast as it lifts means to carry on, and gets
/// drag lock. One that stopped first has arrived, and lets go at once, so an
/// ordinary drop is never held back.
pub const DRAG_LOCK_SPEED_PT_PER_MS: f64 = 0.04;
/// How near the surface's edge a dragging finger keeps the pointer going.
pub const GLIDE_BAND_PT: f64 = 20.0;
/// Edge glide's slowest start. A finger that reaches the edge moving
/// faster starts the glide at the pointer's own speed, so arriving there
/// never brakes it.
pub const GLIDE_SLOW_PT_PER_S: f64 = 240.0;
/// Edge glide's speed once it has eased in.
pub const GLIDE_FAST_PT_PER_S: f64 = 900.0;
/// How long edge glide takes to ease from its start to fast.
pub const GLIDE_RAMP_MS: f64 = 500.0;

// ---- Steering the pointer ----

// Trackpad mode's acceleration: how many times as far as the picture shows
// the pointer goes, by the finger's speed, `gain(v) = REST + (CEILING -
// REST) * v² / (v² + HALF²)`. Modeled on a Mac's trackpad (the parametric
// curves of Apple's IOHIDFamily) and libinput's touchpad profile, both of
// which slow the slowest movement below one to one for precision and
// accelerate through the speeds a hand points at. Unlike libinput's
// straight pieces, or the clamped ramp this replaced (one to one below 150
// points a second, then rising steeply to four times at 1,500 and flat
// after), this is smooth everywhere: flat at rest, so a hand slowing to aim
// does not change it; spread over a tenfold range of speeds (10% to 90% of
// the way between 300 and 2,700 points a second), so a stroke speeding up
// feels one motion; and nearing its ceiling the way Apple's meets a
// straight line, with no corner where a quicker flick stops counting.
// Every value is multiplied by Pointer Speed.

/// The gain of a finger barely moving: below one to one, so a pixel can be
/// reached on a picture drawn small. One to one at about 200 points a
/// second.
pub const GAIN_AT_REST: f64 = 0.8;
/// The gain a quicker and quicker flick nears: across the whole picture
/// in a stroke of about a sixth of it, so a 4K screen between two upright
/// ones is crossed in one quick stroke on a phone held sideways.
pub const GAIN_CEILING: f64 = 6.0;
/// The finger speed at which the gain is halfway between, in points per
/// millisecond (900 points a second, about 14 cm a second).
pub const GAIN_HALF_PT_PER_MS: f64 = 0.9;
/// A steering finger's speed is read over this much of its recent path,
/// by the times the touches carry: about five touches at 120 a second.
/// Read from when each touch reached the app, one touch held up and the
/// next hurried made the speed, and with it the pointer, jump.
pub const STEER_WINDOW_MS: f64 = 40.0;

// ---- Two and three fingers moving ----

/// How much the distance between two fingers changes before it is a pinch.
pub const PINCH_SLOP_PT: f64 = 16.0;
/// How far two fingers travel together before they scroll.
pub const SCROLL_SLOP_PT: f64 = 8.0;
/// How far three fingers travel together before they drag.
pub const THREE_FINGER_SLOP_PT: f64 = 10.0;
/// About one wheel notch for every 30 points the fingers travel.
pub const WHEEL_PER_POINT: f64 = 4.0;
/// A scroll this much more along one axis than the other stays on it.
pub const AXIS_LOCK_RATIO: f64 = 2.0;

// ---- Momentum ----

/// How fast a flick must be to coast, in points per millisecond.
pub const COAST_MIN_PT_PER_MS: f64 = 0.25;
/// The fastest a coast starts.
pub const COAST_MAX_PT_PER_MS: f64 = 4.0;
/// A coast has stopped below this.
pub const COAST_STOP_PT_PER_MS: f64 = 0.02;
/// How quickly a coast dies away: its speed falls by e in this long.
pub const COAST_TIME_CONSTANT_MS: f64 = 400.0;
/// The fingers of a flick do not lift together: the second has this long.
pub const SCROLL_LIFT_GRACE_MS: f64 = 80.0;
/// A finger's speed is read over this much of its recent path.
pub const VELOCITY_WINDOW_MS: f64 = 100.0;
/// A finger that has not moved for this long before lifting had stopped.
pub const VELOCITY_STALE_MS: f64 = 60.0;

// ---- The screen's edges, and the frame ----

/// A touch this near the left or right edge may be a swipe to the next
/// open thing, when the app takes those.
pub const EDGE_BAND_PT: f64 = 24.0;
/// How far such a swipe travels to count.
pub const EDGE_SWIPE_PT: f64 = 60.0;
/// How often something animated asks to be woken: a frame of a 120 Hz
/// screen, so an edge glide or a coast moves every frame there.
pub const FRAME_MS: f64 = 8.0;

/// How touches drive the remote pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum GestureMode {
    /// You touch where you want the pointer.
    Direct,
    /// The surface is a trackpad: one finger steers the pointer.
    Trackpad,
}

/// What happened to a touch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TouchPhase {
    /// A finger touched the view.
    Down,
    /// It moved.
    Moved,
    /// It lifted.
    Up,
    /// The system took the touch away.
    Canceled,
}

/// One touch's change, in the view's own units.
#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct RawTouch {
    /// Stays the same for as long as this finger is down.
    pub id: u64,
    /// Where it is, from the view's left edge.
    pub x: f64,
    /// Where it is, from the view's top edge.
    pub y: f64,
    /// What happened to it.
    pub phase: TouchPhase,
}

/// A place in the view, in the units the touches came in.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct TouchPoint {
    /// From the view's left edge.
    pub x: f64,
    /// From the view's top edge.
    pub y: f64,
}

impl TouchPoint {
    fn dist(self, other: Self) -> f64 {
        (self.x - other.x).hypot(self.y - other.y)
    }

    fn mid(self, other: Self) -> Self {
        Self {
            x: (self.x + other.x) / 2.0,
            y: (self.y + other.y) / 2.0,
        }
    }
}

/// What a person chose, and what this surface can do.
#[derive(Debug, Clone, uniffi::Record)]
pub struct GestureSettings {
    /// How touches are read: as the pointer itself, or as a trackpad.
    pub mode: GestureMode,
    /// How many of the view's units make a point: 1 on an iPhone, the
    /// density on Android, the scale factor on a desktop.
    pub units_per_point: f64,
    /// Pointer Speed: what a finger's movement is multiplied by.
    pub pointer_speed: f64,
    /// Natural Scrolling: the content follows the fingers.
    pub natural_scrolling: bool,
    /// Tap-and-Drag: tap, then touch again and move.
    pub tap_and_drag: bool,
    /// Three-Finger Drag: three fingers moving hold the button down.
    pub three_finger_drag: bool,
    /// A pinch zooms this view.
    pub zoomable: bool,
    /// Two fingers held still choose a monitor.
    pub picks_monitors: bool,
    /// A swipe in from the left or right edge goes to the next open thing.
    pub edge_swipes: bool,
}

/// How firmly a device buzzes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HapticKind {
    /// A click.
    Light,
    /// A drag picked up or let go, a held right click, a monitor chosen.
    Firm,
}

/// What to do, in order.
#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum TouchAction {
    /// Move the pointer to where this point of the view shows.
    PointerTo {
        /// The point of the view.
        at: TouchPoint,
    },
    /// Move the pointer by this much of the view, acceleration and Pointer
    /// Speed already applied (`Session::trackpad_move`).
    PointerBy {
        /// How far right, in the view's units.
        dx: f64,
        /// How far down, in the view's units.
        dy: f64,
        /// When the movement began and when it got there, on the touches'
        /// clock (the same where it was made at once): what the pointer is
        /// drawn along, frame by frame (`Session::pointer_drawn`).
        since_ms: f64,
        at_ms: f64,
    },
    /// Press a button where the pointer is.
    Press {
        /// The button to press.
        button: MouseButton,
    },
    /// Let a button go where the pointer is.
    Release {
        /// The button to let go.
        button: MouseButton,
    },
    /// A click: at this point of the view, or where the pointer is.
    Click {
        /// The button to click.
        button: MouseButton,
        /// The point of the view, or `None` for where the pointer is.
        at: Option<TouchPoint>,
    },
    /// Scroll, in 1/120ths of a wheel notch. Positive `dy` scrolls up.
    Scroll {
        /// How far sideways.
        dx: i32,
        /// How far up.
        dy: i32,
    },
    /// A pinch began here: what is at this point stays under the fingers.
    ZoomBegin {
        /// The point between the fingers.
        at: TouchPoint,
    },
    /// The zoom since `ZoomBegin` is multiplied by `scale`, and what was at
    /// the fingers then is now at `at`.
    Zoom {
        /// What the zoom at `ZoomBegin` is multiplied by.
        scale: f64,
        /// Where what was under the fingers then is now.
        at: TouchPoint,
    },
    /// The pinch ended.
    ZoomEnd,
    /// Two fingers held still here: show the monitor under them, or go
    /// back to all of them.
    ChooseMonitor {
        /// The point between the fingers.
        at: TouchPoint,
    },
    /// A swipe in from an edge: -1 from the left, 1 from the right.
    EdgeSwipe {
        /// -1 from the left, 1 from the right.
        direction: i32,
    },
    /// Give this feedback, on a device that can.
    Haptic {
        /// Which feedback.
        kind: HapticKind,
    },
    /// Draw a brief mark where a click landed: here, or at the pointer.
    Mark {
        /// The point of the view, or `None` for the pointer.
        at: Option<TouchPoint>,
    },
    /// Draw the hold's ring here, this full (0 to 1).
    Ring {
        /// The point of the view.
        at: TouchPoint,
        /// How full, 0 to 1.
        progress: f64,
    },
    /// Stop drawing the hold's ring.
    RingEnd,
    /// Show or hide the Dragging chip: drag lock is holding the button.
    DragChip {
        /// Whether it shows.
        shown: bool,
    },
}

/// What a call returns.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TouchOutput {
    /// What to do, in order.
    pub actions: Vec<TouchAction>,
    /// Call `tick` this long from now, if set. A later output replaces it.
    pub wake_after_ms: Option<u32>,
}

/// One surface's gestures. Safe to call from any thread, though touches
/// come from one.
#[derive(uniffi::Object)]
pub struct TouchGestures {
    inner: Mutex<Recognizer>,
}

#[uniffi::export]
impl TouchGestures {
    /// A recognizer with these settings, and no finger down.
    #[uniffi::constructor]
    pub fn new(settings: GestureSettings) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Recognizer::new(settings)),
        })
    }

    /// New settings, at `time_ms` on the touches' clock. A change of mode
    /// lets go of anything under way; anything else keeps its wake, which
    /// the output carries on (a tap's release, a hold, drag lock).
    pub fn set_settings(&self, settings: GestureSettings, time_ms: f64) -> TouchOutput {
        let mut r = self.inner.locked();
        if r.settings.mode != settings.mode {
            r.abort();
        }
        r.settings = settings;
        r.output(Some(time_ms))
    }

    /// The size of the surface the touches are on, in its own units, for
    /// edge glide and edge swipes.
    pub fn set_surface(&self, width: f64, height: f64) {
        self.inner.locked().surface = (width, height);
    }

    /// A batch of changed touches. `time_ms` is on a clock that never goes
    /// back, the same one `tick` is given.
    pub fn touches(&self, touches: Vec<RawTouch>, time_ms: f64) -> TouchOutput {
        self.inner.locked().touches(&touches, time_ms)
    }

    /// The wake the last output asked for.
    pub fn tick(&self, time_ms: f64) -> TouchOutput {
        let mut r = self.inner.locked();
        r.advance(time_ms);
        r.output(Some(time_ms))
    }

    /// A trackpad attached to the device ended a two-finger scroll at this
    /// speed, in view units per millisecond along the movement it reported:
    /// the scroll coasts on, as a flick on the glass does. The trackpad's
    /// direction is the system's own setting, so Natural Scrolling is not
    /// applied to it a second time. A speed of zero just stops a coast.
    pub fn coast(&self, vx: f64, vy: f64, time_ms: f64) -> TouchOutput {
        let mut r = self.inner.locked();
        // Whatever was coasting stops: new fingers, or this one.
        r.coast = None;
        let sign = if r.settings.natural_scrolling {
            1.0
        } else {
            -1.0
        };
        r.start_coast((vx * sign, vy * sign), Axis::of(vx, vy), time_ms);
        r.output(Some(time_ms))
    }

    /// Lets go of everything: the app is leaving the front, or the session
    /// ending. Whatever is held on the computer is released.
    pub fn release_all(&self) -> TouchOutput {
        let mut r = self.inner.locked();
        r.abort();
        r.output(None)
    }
}

/// A finger on the glass.
struct Finger {
    id: u64,
    down: TouchPoint,
    at: TouchPoint,
    /// Where it was before its latest move.
    prev: TouchPoint,
    /// Where its movement was last taken from.
    seen: TouchPoint,
    /// When it was at `at`, `prev` and `seen`, on the touches' clock.
    at_t: f64,
    prev_t: f64,
    seen_t: f64,
}

/// A short memory of where something went, for how fast it was going.
#[derive(Default)]
struct Track(VecDeque<(f64, TouchPoint)>);

impl Track {
    fn clear(&mut self) {
        self.0.clear();
    }

    fn push(&mut self, t: f64, at: TouchPoint) {
        self.0.push_back((t, at));
        while self
            .0
            .front()
            .is_some_and(|(old, _)| t - old > VELOCITY_WINDOW_MS)
        {
            self.0.pop_front();
        }
    }

    /// Units per millisecond at time `now`, zero if it had stopped.
    fn velocity(&self, now: f64) -> (f64, f64) {
        let (Some(first), Some(last)) = (self.0.front(), self.0.back()) else {
            return (0.0, 0.0);
        };
        let span = last.0 - first.0;
        if span < 1.0 || now - last.0 > VELOCITY_STALE_MS {
            return (0.0, 0.0);
        }
        ((last.1.x - first.1.x) / span, (last.1.y - first.1.y) / span)
    }
}

/// How fast the steering finger is going, by the times its touches carry,
/// smoothed over about `STEER_WINDOW_MS`: what the pointer's acceleration
/// reads.
#[derive(Default)]
struct Steer {
    /// Points per millisecond.
    speed: f64,
    /// When the finger last moved, or landed.
    last: Option<f64>,
    /// Movement that came with no time of its own yet (two touches with
    /// the same time), counted with the next.
    owed: f64,
    /// Whether the speed has been measured since the finger landed.
    measured: bool,
}

impl Steer {
    /// A finger landed at `t`, at rest.
    fn start(&mut self, t: f64) {
        *self = Self {
            last: Some(t),
            ..Self::default()
        };
    }

    /// The finger went `points` by `t`: its speed now.
    fn went(&mut self, points: f64, t: f64) -> f64 {
        let last = *self.last.get_or_insert(t);
        let dt = t - last;
        if dt < 1.0 {
            self.owed += points;
            return self.speed;
        }
        // A finger that rested before this move is taken to have made it
        // in the window, not over the whole rest.
        let dt = dt.min(STEER_WINDOW_MS);
        let now = (points + std::mem::take(&mut self.owed)) / dt;
        // The first move is the finger's speed since it landed, a measure
        // of its own: smoothed from rest, a quick stroke's gain climbed
        // over its first four or five touches.
        if std::mem::replace(&mut self.measured, true) {
            self.speed += (now - self.speed) * (1.0 - (-dt / STEER_WINDOW_MS).exp());
        } else {
            self.speed = now;
        }
        self.last = Some(t);
        self.speed
    }
}

/// How many times as far as the picture shows the pointer goes, for a
/// finger at `speed` points per millisecond, before Pointer Speed: the
/// curve described at `GAIN_AT_REST`.
pub fn trackpad_gain(speed: f64) -> f64 {
    let v2 = speed * speed;
    let half2 = GAIN_HALF_PT_PER_MS * GAIN_HALF_PT_PER_MS;
    GAIN_AT_REST + (GAIN_CEILING - GAIN_AT_REST) * v2 / (v2 + half2)
}

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    Free,
    Vertical,
    Horizontal,
}

impl Axis {
    fn of(dx: f64, dy: f64) -> Self {
        if dy.abs() >= AXIS_LOCK_RATIO * dx.abs() {
            Self::Vertical
        } else if dx.abs() >= AXIS_LOCK_RATIO * dy.abs() {
            Self::Horizontal
        } else {
            Self::Free
        }
    }

    fn apply(self, (dx, dy): (f64, f64)) -> (f64, f64) {
        match self {
            Self::Free => (dx, dy),
            Self::Vertical => (0.0, dy),
            Self::Horizontal => (dx, 0.0),
        }
    }
}

/// One finger down: a tap, a hold or a move, not yet known.
struct One {
    id: u64,
    down_t: f64,
    /// A touch right after a tap, whose button is still down: moving or
    /// resting makes it a tap-and-drag, lifting a double click.
    armed: bool,
    /// Landed in the band along an edge the app takes swipes from.
    from_edge: bool,
    /// Direct mode: moved past the slop while a second finger may still
    /// come. The press waits for `CHORD_GRACE_MS`.
    crossed: bool,
    ringing: bool,
    /// Trackpad mode: where the finger was once it had settled
    /// (`SETTLE_MS`), which a move of `STEER_START_PT` from steers.
    settled: Option<TouchPoint>,
}

/// Trackpad mode: one finger steering the pointer.
struct Steering {
    id: u64,
    down_t: f64,
    /// Still a tap if it lifts soon (`TAP_DRIFT_MS`) and near where it
    /// landed (`TAP_SLOP_PT`): the pointer goes back by `moved` and
    /// clicks.
    tap: bool,
    /// How far this touch has moved the pointer, in view units.
    moved: (f64, f64),
}

/// The button is down, or about to be, and follows a finger.
struct Drag {
    driver: u64,
    /// A finger put back down during drag lock: when, and whether it has
    /// moved. Lifted again without moving, it was a tap that ends the drag.
    resumed_at: Option<f64>,
    moved: bool,
    /// The finger has been away from the edge, so reaching it means glide.
    glide_armed: bool,
    glide_since: Option<f64>,
    glide_last: f64,
    /// The speed the glide started at, in points a second.
    glide_from: f64,
}

impl Drag {
    fn new(driver: u64, resumed_at: Option<f64>) -> Self {
        Self {
            driver,
            resumed_at,
            moved: false,
            glide_armed: false,
            glide_since: None,
            glide_last: 0.0,
            glide_from: GLIDE_SLOW_PT_PER_S,
        }
    }
}

/// Two or three fingers down: a tap, a scroll, a pinch or a hold.
struct Several {
    peak: usize,
    last_down_t: f64,
    start_span: f64,
    start_mid: TouchPoint,
    tap_ok: bool,
    hold_ok: bool,
}

struct Scrolling {
    ids: [u64; 2],
    last_mid: TouchPoint,
    axis: Axis,
    track: Track,
}

enum Phase {
    Idle,
    /// What is down does nothing more until every finger lifts.
    Spent,
    One(One),
    /// Trackpad mode: one finger steers the pointer.
    Steering(Steering),
    /// A swipe in from an edge.
    EdgePull {
        id: u64,
        start_x: f64,
        from_left: bool,
    },
    Drag(Drag),
    /// Drag lock: no finger down, the button still held.
    Locked {
        until: f64,
    },
    /// Trackpad mode: a tap's button is down, and comes up at `until`
    /// unless a touch lands first and drags.
    Tapped {
        until: f64,
    },
    Several(Several),
    Scroll(Scrolling),
    /// One finger of a scroll lifted; the other may follow as a flick.
    Lifting {
        velocity: (f64, f64),
        axis: Axis,
        until: f64,
    },
    Pinch {
        ids: [u64; 2],
        start_span: f64,
    },
}

/// A drag's press, waiting out the computer's double-click time, and the
/// movement held back meanwhile.
struct PendingPress {
    due: f64,
    held: (f64, f64),
}

struct LastTap {
    t: f64,
    /// Where the finger touched.
    finger: TouchPoint,
    /// Where the click went: the first tap's place, for a double tap.
    click: TouchPoint,
}

struct Coast {
    vx: f64,
    vy: f64,
    last: f64,
}

struct Recognizer {
    settings: GestureSettings,
    surface: (f64, f64),
    fingers: Vec<Finger>,
    phase: Phase,
    out: Vec<TouchAction>,
    last_tap: Option<LastTap>,
    last_click_at: f64,
    press: Option<PendingPress>,
    /// The left button is down on the computer, by this recognizer.
    button_down: bool,
    /// Scroll not yet sent: the wire carries whole 1/120ths.
    wheel_rest: (f64, f64),
    coast: Option<Coast>,
    drag_track: Track,
    steer: Steer,
}

impl Recognizer {
    fn new(settings: GestureSettings) -> Self {
        Self {
            settings,
            surface: (0.0, 0.0),
            fingers: Vec::with_capacity(5),
            phase: Phase::Idle,
            out: Vec::with_capacity(8),
            last_tap: None,
            last_click_at: f64::NEG_INFINITY,
            press: None,
            button_down: false,
            wheel_rest: (0.0, 0.0),
            coast: None,
            drag_track: Track::default(),
            steer: Steer::default(),
        }
    }

    /// Points in the view's units.
    fn pt(&self, points: f64) -> f64 {
        points * self.settings.units_per_point.max(0.01)
    }

    fn trackpad(&self) -> bool {
        self.settings.mode == GestureMode::Trackpad
    }

    fn finger(&self, id: u64) -> Option<&Finger> {
        self.fingers.iter().find(|f| f.id == id)
    }

    /// The finger's movement since this was last asked, and when that
    /// was.
    fn take_delta(&mut self, id: u64) -> ((f64, f64), f64) {
        match self.fingers.iter_mut().find(|f| f.id == id) {
            Some(f) => {
                let delta = (f.at.x - f.seen.x, f.at.y - f.seen.y);
                let since = f.seen_t;
                f.seen = f.at;
                f.seen_t = f.at_t;
                (delta, since)
            }
            None => ((0.0, 0.0), 0.0),
        }
    }

    fn mid(&self, ids: [u64; 2]) -> Option<(TouchPoint, f64)> {
        let (a, b) = (self.finger(ids[0])?, self.finger(ids[1])?);
        Some((a.at.mid(b.at), a.at.dist(b.at)))
    }

    /// The middle of every finger down.
    fn centroid(&self) -> TouchPoint {
        let n = self.fingers.len().max(1) as f64;
        let (x, y) = self
            .fingers
            .iter()
            .fold((0.0, 0.0), |(x, y), f| (x + f.at.x, y + f.at.y));
        TouchPoint { x: x / n, y: y / n }
    }

    fn output(&mut self, now: Option<f64>) -> TouchOutput {
        let wake_after_ms = now.and_then(|t| self.wake(t));
        TouchOutput {
            actions: std::mem::take(&mut self.out),
            wake_after_ms,
        }
    }

    fn touches(&mut self, batch: &[RawTouch], t: f64) -> TouchOutput {
        // A deadline that passed before this event counts first: a finger
        // held past its hold time was a hold, however late the timer was.
        self.advance(t);
        let mut any_moved = false;
        for r in batch.iter().filter(|r| r.phase == TouchPhase::Moved) {
            if let Some(f) = self.fingers.iter_mut().find(|f| f.id == r.id) {
                f.prev = f.at;
                f.prev_t = f.at_t;
                f.at = TouchPoint { x: r.x, y: r.y };
                f.at_t = t;
                any_moved = true;
            }
        }
        if any_moved {
            self.moved(t);
        }
        for r in batch.iter().filter(|r| r.phase == TouchPhase::Down) {
            self.down(r, t);
        }
        for r in batch.iter().filter(|r| r.phase == TouchPhase::Up) {
            if let Some(f) = self.fingers.iter_mut().find(|f| f.id == r.id) {
                f.at = TouchPoint { x: r.x, y: r.y };
            }
            self.up(r.id, t);
        }
        if batch.iter().any(|r| r.phase == TouchPhase::Canceled) {
            self.abort();
        }
        self.output(Some(t))
    }

    // ---- A finger lands ----

    fn down(&mut self, r: &RawTouch, t: f64) {
        self.coast = None;
        self.fingers.retain(|f| f.id != r.id);
        let at = TouchPoint { x: r.x, y: r.y };
        self.fingers.push(Finger {
            id: r.id,
            down: at,
            at,
            prev: at,
            seen: at,
            at_t: t,
            prev_t: t,
            seen_t: t,
        });
        let n = self.fingers.len();
        self.steer.start(t);
        let phase = std::mem::replace(&mut self.phase, Phase::Idle);
        self.phase = match phase {
            Phase::Idle => self.start_one(r.id, at, t, false),
            // In time after a tap, its button still down: what this touch
            // does decides between a drag and a double click.
            Phase::Tapped { .. } => self.start_one(r.id, at, t, true),
            Phase::Locked { .. } => {
                // Put back down in time: the drag carries on.
                self.out.push(TouchAction::DragChip { shown: false });
                self.drag_track.clear();
                self.drag_track.push(t, at);
                Phase::Drag(Drag::new(r.id, Some(t)))
            }
            Phase::One(mut one) => {
                self.end_ring(&mut one);
                // A second finger after a tap: the tap was a click.
                if one.armed {
                    self.end_tap();
                }
                Phase::Several(self.several(!one.crossed, t))
            }
            Phase::Steering(_) | Phase::EdgePull { .. } => Phase::Several(self.several(false, t)),
            Phase::Several(s) if n > 3 => {
                let _ = s;
                Phase::Spent
            }
            Phase::Several(mut s) => {
                s.peak = s.peak.max(n);
                s.last_down_t = t;
                s.start_mid = self.centroid();
                if n == 2 {
                    s.start_span = self.fingers[0].at.dist(self.fingers[1].at);
                }
                Phase::Several(s)
            }
            // A finger landing as a flick lifts is a hand still at work.
            Phase::Lifting { .. } => Phase::Spent,
            // A stray finger never ends a drag, a scroll or a pinch.
            other => other,
        };
    }

    /// One finger landed; `armed` when a tap's button is still down.
    fn start_one(&mut self, id: u64, at: TouchPoint, t: f64, armed: bool) -> Phase {
        let band = self.pt(EDGE_BAND_PT);
        let from_edge =
            !armed && self.settings.edge_swipes && (at.x < band || at.x > self.surface.0 - band);
        Phase::One(One {
            id,
            down_t: t,
            armed,
            from_edge,
            crossed: false,
            ringing: false,
            settled: None,
        })
    }

    fn several(&self, tap_ok: bool, t: f64) -> Several {
        let (a, b) = (self.fingers[0].at, self.fingers[1].at);
        Several {
            peak: self.fingers.len(),
            last_down_t: t,
            start_span: a.dist(b),
            start_mid: self.centroid(),
            tap_ok,
            hold_ok: true,
        }
    }

    // ---- Fingers move ----

    fn moved(&mut self, t: f64) {
        let phase = std::mem::replace(&mut self.phase, Phase::Idle);
        self.phase = match phase {
            Phase::One(one) => self.one_moved(one, t),
            Phase::Steering(mut s) => {
                let ((dx, dy), since) = self.take_delta(s.id);
                let by = self.pointer_by(dx, dy, since, t);
                s.moved = (s.moved.0 + by.0, s.moved.1 + by.1);
                let wandered = self
                    .finger(s.id)
                    .is_none_or(|f| f.down.dist(f.at) > self.pt(TAP_SLOP_PT));
                if wandered || t - s.down_t > TAP_DRIFT_MS {
                    s.tap = false;
                }
                Phase::Steering(s)
            }
            Phase::Drag(mut d) => {
                self.drag_moved(&mut d, t);
                Phase::Drag(d)
            }
            Phase::Several(s) => self.several_moved(s, t),
            Phase::Scroll(mut s) => {
                self.scroll_moved(&mut s, t);
                Phase::Scroll(s)
            }
            Phase::Pinch { ids, start_span } => {
                if let Some((at, span)) = self.mid(ids)
                    && start_span > 0.0
                {
                    self.out.push(TouchAction::Zoom {
                        scale: span / start_span,
                        at,
                    });
                }
                Phase::Pinch { ids, start_span }
            }
            other => other,
        };
    }

    fn one_moved(&mut self, mut one: One, t: f64) -> Phase {
        let Some(f) = self.finger(one.id) else {
            return Phase::One(one);
        };
        let (down, at, prev) = (f.down, f.at, f.prev);
        let slop = self.pt(if one.armed {
            TAP_DRAG_SLOP_PT
        } else {
            TAP_SLOP_PT
        });
        let past_slop = down.dist(at) > slop;
        // Trackpad mode: a settled finger steers once it moves a little,
        // and stays a tap if it lifts soon after (`Steering::tap`).
        let start = self.pt(STEER_START_PT);
        let nudged = self.trackpad()
            && !one.armed
            && t - one.down_t >= SETTLE_MS
            && one
                .settled
                // Where it landed, if it has not gone anywhere since (a
                // stroke begun slowly from the start); else where its roll
                // took it.
                .get_or_insert(if down.dist(prev) <= start { down } else { prev })
                .dist(at)
                > start;
        if !one.crossed && !past_slop && !nudged {
            return Phase::One(one);
        }
        self.end_ring(&mut one);
        if one.from_edge {
            let (dx, dy) = (at.x - down.x, at.y - down.y);
            let from_left = down.x < self.surface.0 / 2.0;
            if dx.abs() > dy.abs() && (dx > 0.0) == from_left {
                return Phase::EdgePull {
                    id: one.id,
                    start_x: down.x,
                    from_left,
                };
            }
            one.from_edge = false;
        }
        if !self.trackpad() {
            if t - one.down_t < CHORD_GRACE_MS {
                one.crossed = true;
                return Phase::One(one);
            }
            return self.direct_drag(one.id);
        }
        if one.armed {
            return self.pick_up(one.id, t, (at.x - down.x, at.y - down.y));
        }
        if let Some(f) = self.fingers.iter_mut().find(|f| f.id == one.id) {
            f.seen = prev;
            f.seen_t = f.prev_t;
        }
        let ((dx, dy), since) = self.take_delta(one.id);
        let moved = self.pointer_by(dx, dy, since, t);
        Phase::Steering(Steering {
            id: one.id,
            down_t: one.down_t,
            tap: !past_slop && t - one.down_t <= TAP_DRIFT_MS,
            moved,
        })
    }

    /// Direct mode: press where the finger came down, then follow it.
    fn direct_drag(&mut self, id: u64) -> Phase {
        let Some(f) = self.fingers.iter_mut().find(|f| f.id == id) else {
            return Phase::Spent;
        };
        f.seen = f.at;
        f.seen_t = f.at_t;
        let (down, at) = (f.down, f.at);
        self.out.push(TouchAction::PointerTo { at: down });
        self.press_left();
        self.out.push(TouchAction::Haptic {
            kind: HapticKind::Light,
        });
        self.out.push(TouchAction::PointerTo { at });
        Phase::Drag(Drag::new(id, None))
    }

    /// Trackpad mode: the button goes down where the pointer is, unless a
    /// tap's is down already, or a press now would be the second half of a
    /// double click, when it waits and the movement waits with it. `carry`
    /// is movement already made.
    fn pick_up(&mut self, id: u64, t: f64, carry: (f64, f64)) -> Phase {
        self.out.push(TouchAction::Haptic {
            kind: HapticKind::Firm,
        });
        let due = self.last_click_at + HOST_DOUBLE_CLICK_MS;
        let since = self.finger(id).map_or(t, |f| f.seen_t);
        let carry = self.steered(carry.0, carry.1, t);
        if !self.button_down && t < due {
            self.press = Some(PendingPress { due, held: carry });
        } else {
            if !self.button_down {
                self.press_left();
            }
            self.push_by(carry, since, t);
        }
        let mut at = None;
        if let Some(f) = self.fingers.iter_mut().find(|f| f.id == id) {
            f.seen = f.at;
            f.seen_t = f.at_t;
            at = Some(f.at);
        }
        self.drag_track.clear();
        if let Some(at) = at {
            self.drag_track.push(t, at);
        }
        Phase::Drag(Drag::new(id, None))
    }

    fn drag_moved(&mut self, d: &mut Drag, t: f64) {
        let Some(f) = self.finger(d.driver) else {
            return;
        };
        let (down, at) = (f.down, f.at);
        if down.dist(at) > self.pt(TAP_SLOP_PT) {
            d.moved = true;
        }
        if !self.trackpad() {
            self.take_delta(d.driver);
            self.out.push(TouchAction::PointerTo { at });
            return;
        }
        let ((dx, dy), since) = self.take_delta(d.driver);
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        self.drag_track.push(t, at);
        let by = self.steered(dx, dy, t);
        match &mut self.press {
            Some(press) => {
                press.held.0 += by.0;
                press.held.1 += by.1;
            }
            None => self.push_by(by, since, t),
        }
    }

    fn several_moved(&mut self, mut s: Several, t: f64) -> Phase {
        let wandered = self
            .fingers
            .iter()
            .map(|f| f.down.dist(f.at))
            .fold(0.0, f64::max);
        if wandered > self.pt(TAP_SLOP_PT) {
            s.tap_ok = false;
        }
        if wandered > self.pt(MONITOR_SLOP_PT) {
            s.hold_ok = false;
        }
        let n = self.fingers.len();
        if s.peak == 2 && n == 2 {
            let ids = [self.fingers[0].id, self.fingers[1].id];
            let (a, b) = (self.fingers[0].at, self.fingers[1].at);
            let (span, mid) = (a.dist(b), a.mid(b));
            let spread = (span - s.start_span).abs();
            let travel = mid.dist(s.start_mid);
            if self.settings.zoomable && spread > self.pt(PINCH_SLOP_PT) && spread > travel {
                self.out.push(TouchAction::ZoomBegin { at: mid });
                return Phase::Pinch {
                    ids,
                    start_span: span,
                };
            }
            if travel > self.pt(SCROLL_SLOP_PT) {
                // In direct mode what is under the fingers scrolls; in
                // trackpad mode, what is under the pointer.
                if !self.trackpad() {
                    self.out.push(TouchAction::PointerTo { at: s.start_mid });
                }
                let mut track = Track::default();
                track.push(t, mid);
                return Phase::Scroll(Scrolling {
                    ids,
                    last_mid: mid,
                    axis: Axis::of(mid.x - s.start_mid.x, mid.y - s.start_mid.y),
                    track,
                });
            }
        } else if s.peak == 3 && n == 3 {
            let travel = self.centroid().dist(s.start_mid);
            if travel > self.pt(THREE_FINGER_SLOP_PT) {
                if self.trackpad() && self.settings.three_finger_drag {
                    let id = self.fingers[0].id;
                    return self.pick_up(id, t, (0.0, 0.0));
                }
                return Phase::Spent;
            }
        }
        Phase::Several(s)
    }

    fn scroll_moved(&mut self, s: &mut Scrolling, t: f64) {
        let Some((mid, _)) = self.mid(s.ids) else {
            return;
        };
        let (dx, dy) = s.axis.apply((mid.x - s.last_mid.x, mid.y - s.last_mid.y));
        s.last_mid = mid;
        s.track.push(t, mid);
        self.wheel(dx, dy);
    }

    // ---- A finger lifts ----

    fn up(&mut self, id: u64, t: f64) {
        let Some(i) = self.fingers.iter().position(|f| f.id == id) else {
            return;
        };
        let finger = self.fingers.remove(i);
        let none_left = self.fingers.is_empty();
        let phase = std::mem::replace(&mut self.phase, Phase::Idle);
        self.phase = match phase {
            Phase::One(one) if one.id == id => self.one_lifted(one, &finger, t),
            Phase::Steering(s) if s.id == id => {
                // A tap that drifted: the pointer goes back to where the
                // finger found it, and clicks there.
                if s.tap
                    && none_left
                    && t - s.down_t <= TAP_DRIFT_MS
                    && finger.down.dist(finger.at) <= self.pt(TAP_SLOP_PT)
                {
                    self.push_by((-s.moved.0, -s.moved.1), t, t);
                    self.trackpad_tap(t)
                } else if none_left {
                    Phase::Idle
                } else {
                    Phase::Spent
                }
            }
            Phase::EdgePull {
                id: pulling,
                start_x,
                from_left,
            } if pulling == id => {
                let moved = finger.at.x - start_x;
                let needed = self.pt(EDGE_SWIPE_PT);
                if from_left && moved > needed {
                    self.out.push(TouchAction::EdgeSwipe { direction: -1 });
                } else if !from_left && moved < -needed {
                    self.out.push(TouchAction::EdgeSwipe { direction: 1 });
                }
                if none_left { Phase::Idle } else { Phase::Spent }
            }
            Phase::Drag(d) => self.drag_lifted(d, &finger, t),
            Phase::Several(s) => {
                if none_left {
                    self.several_lifted(&s, t);
                    Phase::Idle
                } else {
                    Phase::Several(s)
                }
            }
            Phase::Scroll(s) if s.ids.contains(&id) => {
                let velocity = s.track.velocity(t);
                if none_left {
                    self.start_coast(velocity, s.axis, t);
                    Phase::Idle
                } else {
                    Phase::Lifting {
                        velocity,
                        axis: s.axis,
                        until: t + SCROLL_LIFT_GRACE_MS,
                    }
                }
            }
            Phase::Lifting {
                velocity,
                axis,
                until,
            } => {
                if none_left {
                    if t <= until {
                        self.start_coast(velocity, axis, t);
                    }
                    Phase::Idle
                } else {
                    Phase::Lifting {
                        velocity,
                        axis,
                        until,
                    }
                }
            }
            Phase::Pinch { ids, .. } if ids.contains(&id) => {
                self.out.push(TouchAction::ZoomEnd);
                Phase::Spent
            }
            other => other,
        };
        if self.fingers.is_empty() && matches!(self.phase, Phase::Spent) {
            self.phase = Phase::Idle;
        }
    }

    fn one_lifted(&mut self, mut one: One, f: &Finger, t: f64) -> Phase {
        self.end_ring(&mut one);
        // A quick flick that never got its press: it was a drag.
        if one.crossed {
            self.out.push(TouchAction::PointerTo { at: f.down });
            self.press_left();
            self.out.push(TouchAction::PointerTo { at: f.at });
            self.release_left(t);
            return Phase::Idle;
        }
        if self.trackpad() {
            if one.armed {
                // A double tap: the first click ends, and the second is
                // whole, arming nothing more.
                self.end_tap();
                self.click(MouseButton::Left, None, HapticKind::Light, t);
                return Phase::Idle;
            }
            return self.trackpad_tap(t);
        }
        // A second tap soon after and close by clicks the same pixel, so
        // the computer sees a double click.
        let reach = self.pt(DOUBLE_TAP_REACH_PT);
        let at = match &self.last_tap {
            Some(l) if t - l.t < DOUBLE_TAP_MS && f.down.dist(l.finger) < reach => l.click,
            _ => f.down,
        };
        self.last_tap = Some(LastTap {
            t,
            finger: f.down,
            click: at,
        });
        self.click(MouseButton::Left, Some(at), HapticKind::Light, t);
        Phase::Idle
    }

    fn drag_lifted(&mut self, mut d: Drag, finger: &Finger, t: f64) -> Phase {
        if finger.id != d.driver {
            return Phase::Drag(d);
        }
        // Another finger of the drag carries it on.
        if let Some(next) = self.fingers.first_mut() {
            next.seen = next.at;
            next.seen_t = next.at_t;
            d.driver = next.id;
            return Phase::Drag(d);
        }
        if !self.trackpad() {
            self.flush_press(t);
            self.release_left(t);
            return Phase::Idle;
        }
        // A finger put back during drag lock and lifted without moving was
        // a tap: it ends the drag now.
        if d.resumed_at.is_some_and(|r| t - r < PICK_UP_MS) && !d.moved {
            self.drop_drag(t);
            return Phase::Idle;
        }
        let (vx, vy) = self.drag_track.velocity(t);
        let speed = vx.hypot(vy) / self.settings.units_per_point.max(0.01);
        if speed >= DRAG_LOCK_SPEED_PT_PER_MS || self.at_edge(finger.at) {
            self.out.push(TouchAction::DragChip { shown: true });
            return Phase::Locked {
                until: t + DRAG_LOCK_MS,
            };
        }
        self.drop_drag(t);
        Phase::Idle
    }

    fn several_lifted(&mut self, s: &Several, t: f64) {
        if !s.tap_ok || t - s.last_down_t > MULTI_TAP_MS {
            return;
        }
        let button = match s.peak {
            2 => MouseButton::Right,
            3 => MouseButton::Middle,
            _ => return,
        };
        let at = (!self.trackpad()).then_some(s.start_mid);
        self.last_tap = None;
        self.click(button, at, HapticKind::Light, t);
    }

    // ---- What goes out ----

    /// Trackpad mode: one finger tapped, where the pointer is.
    fn trackpad_tap(&mut self, t: f64) -> Phase {
        if !self.settings.tap_and_drag {
            self.click(MouseButton::Left, None, HapticKind::Light, t);
            return Phase::Idle;
        }
        // The press goes now; its release waits for a touch that would
        // carry it on as a drag.
        self.press_left();
        self.out.push(TouchAction::Haptic {
            kind: HapticKind::Light,
        });
        self.out.push(TouchAction::Mark { at: None });
        self.last_click_at = t;
        Phase::Tapped {
            until: t + TAP_DRAG_WINDOW_MS,
        }
    }

    fn click(&mut self, button: MouseButton, at: Option<TouchPoint>, kind: HapticKind, t: f64) {
        self.out.push(TouchAction::Click { button, at });
        self.out.push(TouchAction::Haptic { kind });
        self.out.push(TouchAction::Mark { at });
        self.last_click_at = t;
    }

    fn press_left(&mut self) {
        self.out.push(TouchAction::Press {
            button: MouseButton::Left,
        });
        self.button_down = true;
    }

    fn release_left(&mut self, t: f64) {
        self.out.push(TouchAction::Release {
            button: MouseButton::Left,
        });
        self.button_down = false;
        self.last_click_at = t;
    }

    /// A tap's button, held for a tap-and-drag that did not come, comes up:
    /// the click is whole. Its press is the click's time.
    fn end_tap(&mut self) {
        if self.button_down {
            self.out.push(TouchAction::Release {
                button: MouseButton::Left,
            });
            self.button_down = false;
        }
    }

    /// A press still waiting goes now, with the movement it held back.
    fn flush_press(&mut self, t: f64) {
        if let Some(press) = self.press.take() {
            self.press_left();
            self.push_by(press.held, t, t);
        }
    }

    /// The drag ends: the button goes up, with a firm tick.
    fn drop_drag(&mut self, t: f64) {
        self.flush_press(t);
        self.release_left(t);
        self.out.push(TouchAction::Haptic {
            kind: HapticKind::Firm,
        });
    }

    /// A steering finger's movement by `t`, in view units, as far as it
    /// moves the pointer: accelerated by its speed, and Pointer Speed.
    fn steered(&mut self, dx: f64, dy: f64, t: f64) -> (f64, f64) {
        if dx == 0.0 && dy == 0.0 {
            return (0.0, 0.0);
        }
        let unit = self.settings.units_per_point.max(0.01);
        let speed = self.steer.went(dx.hypot(dy) / unit, t);
        let k = trackpad_gain(speed) * self.settings.pointer_speed;
        (dx * k, dy * k)
    }

    /// Steers the pointer by a finger's movement from `since` to `t`;
    /// returns how far it went.
    fn pointer_by(&mut self, dx: f64, dy: f64, since: f64, t: f64) -> (f64, f64) {
        let by = self.steered(dx, dy, t);
        self.push_by(by, since, t);
        by
    }

    fn push_by(&mut self, (dx, dy): (f64, f64), since: f64, t: f64) {
        if dx != 0.0 || dy != 0.0 {
            self.out.push(TouchAction::PointerBy {
                dx,
                dy,
                since_ms: since.min(t),
                at_ms: t,
            });
        }
    }

    /// Scrolls by the fingers' movement, in view units. With Natural
    /// Scrolling the content follows them, as everywhere else on a phone.
    fn wheel(&mut self, dx: f64, dy: f64) {
        let per_unit = WHEEL_PER_POINT / self.settings.units_per_point.max(0.01);
        let sign = if self.settings.natural_scrolling {
            1.0
        } else {
            -1.0
        };
        self.wheel_rest.0 += -dx * per_unit * sign;
        self.wheel_rest.1 += dy * per_unit * sign;
        let (x, y) = (self.wheel_rest.0.trunc(), self.wheel_rest.1.trunc());
        if x == 0.0 && y == 0.0 {
            return;
        }
        self.wheel_rest.0 -= x;
        self.wheel_rest.1 -= y;
        self.out.push(TouchAction::Scroll {
            dx: x as i32,
            dy: y as i32,
        });
    }

    fn end_ring(&mut self, one: &mut One) {
        if std::mem::take(&mut one.ringing) {
            self.out.push(TouchAction::RingEnd);
        }
    }

    fn at_edge(&self, at: TouchPoint) -> bool {
        self.glide_way(at) != (0.0, 0.0)
    }

    /// Which way a finger at `at` glides: toward the edges it is near.
    fn glide_way(&self, at: TouchPoint) -> (f64, f64) {
        let (w, h) = self.surface;
        if w <= 0.0 || h <= 0.0 {
            return (0.0, 0.0);
        }
        let band = self.pt(GLIDE_BAND_PT);
        let way = |v: f64, size: f64| {
            if v < band {
                -1.0
            } else if v > size - band {
                1.0
            } else {
                0.0
            }
        };
        (way(at.x, w), way(at.y, h))
    }

    fn start_coast(&mut self, velocity: (f64, f64), axis: Axis, t: f64) {
        let (vx, vy) = axis.apply(velocity);
        let unit = self.settings.units_per_point.max(0.01);
        let speed = vx.hypot(vy) / unit;
        if speed < COAST_MIN_PT_PER_MS {
            return;
        }
        let scale = (COAST_MAX_PT_PER_MS / speed).min(1.0);
        self.wheel_rest = (0.0, 0.0);
        self.coast = Some(Coast {
            vx: vx * scale,
            vy: vy * scale,
            last: t,
        });
    }

    // ---- Time passes ----

    /// Whatever has come due by `t`.
    fn advance(&mut self, t: f64) {
        if self.press.as_ref().is_some_and(|p| t >= p.due) {
            self.flush_press(t);
        }
        let phase = std::mem::replace(&mut self.phase, Phase::Idle);
        self.phase = match phase {
            Phase::One(one) => self.one_waited(one, t),
            Phase::Several(s) => self.several_waited(s, t),
            Phase::Drag(mut d) => {
                self.glide(&mut d, t);
                Phase::Drag(d)
            }
            Phase::Locked { until } if t >= until => {
                self.out.push(TouchAction::DragChip { shown: false });
                self.drop_drag(t);
                Phase::Idle
            }
            Phase::Tapped { until } if t >= until => {
                self.end_tap();
                Phase::Idle
            }
            Phase::Lifting { until, .. } if t > until => {
                if self.fingers.is_empty() {
                    Phase::Idle
                } else {
                    Phase::Spent
                }
            }
            other => other,
        };
        self.coast_step(t);
    }

    fn one_waited(&mut self, mut one: One, t: f64) -> Phase {
        let held = t - one.down_t;
        if self.trackpad() {
            if held >= PICK_UP_MS {
                return self.pick_up(one.id, t, (0.0, 0.0));
            }
            return Phase::One(one);
        }
        if one.crossed {
            if held >= CHORD_GRACE_MS {
                return self.direct_drag(one.id);
            }
            return Phase::One(one);
        }
        let Some(at) = self.finger(one.id).map(|f| f.down) else {
            return Phase::One(one);
        };
        if held >= LONG_PRESS_MS {
            self.end_ring(&mut one);
            self.last_tap = None;
            self.click(MouseButton::Right, Some(at), HapticKind::Firm, t);
            return Phase::Spent;
        }
        if held >= RING_DELAY_MS {
            one.ringing = true;
            self.out.push(TouchAction::Ring {
                at,
                progress: (held - RING_DELAY_MS) / (LONG_PRESS_MS - RING_DELAY_MS),
            });
        }
        Phase::One(one)
    }

    fn several_waited(&mut self, s: Several, t: f64) -> Phase {
        if s.peak == 2
            && self.fingers.len() == 2
            && self.settings.picks_monitors
            && s.hold_ok
            && t - s.last_down_t >= MONITOR_HOLD_MS
        {
            self.out.push(TouchAction::Haptic {
                kind: HapticKind::Firm,
            });
            self.out.push(TouchAction::ChooseMonitor {
                at: self.centroid(),
            });
            return Phase::Spent;
        }
        Phase::Several(s)
    }

    /// A drag held at the surface's edge keeps the pointer going that way,
    /// easing up to speed.
    fn glide(&mut self, d: &mut Drag, t: f64) {
        if !self.trackpad() || self.press.is_some() {
            return;
        }
        let Some(at) = self.finger(d.driver).map(|f| f.at) else {
            return;
        };
        let (way_x, way_y) = self.glide_way(at);
        if way_x == 0.0 && way_y == 0.0 {
            // Away from the edge, so coming back to it is a glide. A drag
            // that started there does not glide until then.
            d.glide_armed = true;
            d.glide_since = None;
            return;
        }
        if !d.glide_armed {
            return;
        }
        if d.glide_since.is_none() {
            // At the pointer's own speed as the finger arrived, so reaching
            // the edge never brakes it.
            let arriving =
                self.steer.speed * trackpad_gain(self.steer.speed) * self.settings.pointer_speed;
            d.glide_from = (arriving * 1000.0).clamp(GLIDE_SLOW_PT_PER_S, GLIDE_FAST_PT_PER_S);
        }
        let since = *d.glide_since.get_or_insert(t);
        let from = if d.glide_last > since {
            d.glide_last
        } else {
            since
        };
        d.glide_last = t;
        let dt = (t - from).clamp(0.0, 50.0);
        let ramp = ((t - since) / GLIDE_RAMP_MS).min(1.0);
        // Eased in and out, so neither its start nor reaching full speed is
        // a step.
        let ease = ramp * ramp * (3.0 - 2.0 * ramp);
        let speed = d.glide_from + (GLIDE_FAST_PT_PER_S - d.glide_from) * ease;
        let step = self.pt(speed) * dt / 1000.0;
        if step > 0.0 {
            self.out.push(TouchAction::PointerBy {
                dx: way_x * step,
                dy: way_y * step,
                since_ms: from,
                at_ms: t,
            });
        }
    }

    fn coast_step(&mut self, t: f64) {
        let Some(mut c) = self.coast.take() else {
            return;
        };
        let dt = (t - c.last).clamp(0.0, 50.0);
        c.last = t;
        // What the decaying speed covers over this step.
        let decay = (-dt / COAST_TIME_CONSTANT_MS).exp();
        let covered = COAST_TIME_CONSTANT_MS * (1.0 - decay);
        let (dx, dy) = (c.vx * covered, c.vy * covered);
        c.vx *= decay;
        c.vy *= decay;
        self.wheel(dx, dy);
        let unit = self.settings.units_per_point.max(0.01);
        if c.vx.hypot(c.vy) / unit >= COAST_STOP_PT_PER_MS {
            self.coast = Some(c);
        }
    }

    /// How long until something is due.
    fn wake(&self, t: f64) -> Option<u32> {
        let mut due: Option<f64> = None;
        let mut at = |when: f64| due = Some(due.map_or(when, |d: f64| d.min(when)));
        if let Some(press) = &self.press {
            at(press.due);
        }
        match &self.phase {
            Phase::One(one) if self.trackpad() => at(one.down_t + PICK_UP_MS),
            Phase::One(one) if one.crossed => at(one.down_t + CHORD_GRACE_MS),
            Phase::One(one) => {
                let ring = one.down_t + RING_DELAY_MS;
                at(if t < ring { ring } else { t + FRAME_MS });
                at(one.down_t + LONG_PRESS_MS);
            }
            Phase::Several(s) if s.peak == 2 && s.hold_ok && self.settings.picks_monitors => {
                at(s.last_down_t + MONITOR_HOLD_MS);
            }
            Phase::Drag(d) if self.trackpad() && self.press.is_none() => {
                // Only while the glide can act: an idle drag asks nothing.
                if let Some(f) = self.finger(d.driver)
                    && self.at_edge(f.at)
                    && d.glide_armed
                {
                    at(t + FRAME_MS);
                }
            }
            Phase::Locked { until } | Phase::Tapped { until } => at(*until),
            Phase::Lifting { until, .. } => at(*until),
            _ => {}
        }
        if self.coast.is_some() {
            at(t + FRAME_MS);
        }
        due.map(|d| (d - t).ceil().clamp(1.0, 60_000.0) as u32)
    }

    /// Everything stops: the system took the touches, or the app is
    /// leaving. Whatever is held on the computer is let go, with no click.
    fn abort(&mut self) {
        let phase = std::mem::replace(&mut self.phase, Phase::Idle);
        match phase {
            Phase::One(mut one) => self.end_ring(&mut one),
            Phase::Pinch { .. } => self.out.push(TouchAction::ZoomEnd),
            Phase::Locked { .. } => self.out.push(TouchAction::DragChip { shown: false }),
            _ => {}
        }
        // A press that never went has nothing to let go.
        self.press = None;
        if self.button_down {
            self.out.push(TouchAction::Release {
                button: MouseButton::Left,
            });
            self.button_down = false;
        }
        self.fingers.clear();
        self.coast = None;
        self.drag_track.clear();
    }
}

/// Where to draw a pointer at `at`, fractions of a picture `width` by
/// `height` stream pixels: on the last pixel at most, where the computer
/// puts it. Steered to the right or bottom edge, a pointer is at 1, the
/// far side of that pixel, and drawn there its arrow, which hangs right
/// and down from its tip, was wholly out of sight; the computer's own
/// screen shows the tip on its last pixel. What is sent is unchanged, so
/// the last pixel can still be reached.
#[uniffi::export]
pub fn pointer_drawn_at(at: crate::StreamPoint, width: u32, height: u32) -> crate::StreamPoint {
    let last = |n: u32| 1.0 - 1.0 / f64::from(n.max(1));
    crate::StreamPoint {
        x: at.x.clamp(0.0, last(width)),
        y: at.y.clamp(0.0, last(height)),
    }
}

// ---- A zoomed view following the pointer ----

/// Zoomed in, the view starts to follow a pointer steered toward its edge
/// this far in from the edge, as a share of the part in view, times how
/// much of the picture is out of sight that way (`1 - seen/picture`): a
/// fifth at twice the size, three tenths at four times, so the more there
/// is to see, the nearer the middle the pointer stays. Before, the view
/// moved only once the pointer was 44 points from the edge, at any zoom.
pub const FOLLOW_SHARE: f64 = 0.4;
/// The most that inner margin is, as a share of the part in view.
pub const FOLLOW_MOST: f64 = 0.35;

/// Part of a view, in the view's own units.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct ViewArea {
    /// Its left edge.
    pub x: f64,
    /// Its top edge.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
}

/// Trackpad mode, with the picture larger than what can be seen of it
/// (zoomed in, or with the keyboard up): how far to move the picture, in
/// view units, after the pointer moved by `moved` to `at` (where the
/// picture shows it now), so it stays comfortably in `visible`, the part of
/// the view the picture can be seen in. `picture` is where it is drawn. The
/// app moves it by this much, keeps it covering what can be seen as
/// always, and draws the pointer, all in the same frame as the move.
///
/// Moving toward an edge, the pointer is free until it is `FOLLOW_SHARE`
/// in from it; from there the view takes up more and more of the movement,
/// smoothly, until at half that margin it takes all of it, so the pan
/// starts gently and the pointer never gets nearer the edge than that.
/// Moving back toward the middle, the view stays. A pointer out of sight
/// (the computer moved it, or a pinch left it there) is brought to that
/// nearest margin. Along a way the whole picture can be seen, nothing
/// moves.
#[uniffi::export]
pub fn follow_pointer(
    visible: ViewArea,
    picture: ViewArea,
    at: TouchPoint,
    moved: TouchPoint,
) -> TouchPoint {
    let x = follow_axis(visible.x, visible.width, picture.width, at.x, moved.x);
    let y = follow_axis(visible.y, visible.height, picture.height, at.y, moved.y);
    TouchPoint {
        x: x - at.x,
        y: y - at.y,
    }
}

/// Where the pointer, at `at` after moving `moved` along a span of the
/// view from `lo`, `len` long, over a picture `whole` long that way, is
/// kept: the view moves by the difference.
fn follow_axis(lo: f64, len: f64, whole: f64, at: f64, moved: f64) -> f64 {
    if len <= 0.0 || whole <= len {
        return at;
    }
    let share = (FOLLOW_SHARE * (1.0 - len / whole)).min(FOLLOW_MOST);
    let hi = lo + len;
    let inner = len * share;
    let outer = inner / 2.0;
    let kept = if moved > 0.0 {
        hi - kept_from_edge(hi - (at - moved), moved, inner, outer)
    } else if moved < 0.0 {
        lo + kept_from_edge((at - moved) - lo, -moved, inner, outer)
    } else {
        at
    };
    if kept < lo {
        lo + outer
    } else if kept > hi {
        hi - outer
    } else {
        kept
    }
}

/// How far from an edge a pointer `from` away from it ends up after
/// moving `by` toward it. Free until `inner`; then the share the view takes
/// grows in step with how far into the band it is, so the distance closes
/// on `outer` and never passes it. Already nearer than `outer`, it stays
/// where it is and the view takes all of the movement.
fn kept_from_edge(from: f64, by: f64, inner: f64, outer: f64) -> f64 {
    let free = (from - inner).max(0.0);
    if by <= free {
        return from - by;
    }
    let start = from.min(inner);
    let band = inner - outer;
    if start <= outer || band <= f64::EPSILON {
        return start;
    }
    outer + (start - outer) * (-(by - free) / band).exp()
}

// ---- The view while typing ----

/// While the on-screen keyboard is up, what is being typed into is kept at
/// least this far in from the edges of what can be seen, in points: a line
/// of text above and below a tap with no field to go by.
pub const TYPING_MARGIN_PT: f64 = 28.0;

/// While the on-screen keyboard is up (or comes up, moves, or its typing
/// bar does): how far to move the picture, in view units, so that `target`
/// stays in `visible`, the part of the view the keyboard and the typing
/// bar leave, `TYPING_MARGIN_PT` in from its edges. `target` is what is
/// being typed into, in view units: the field the computer says has the
/// focus, when it says where (a focus hint), else the pointer, which is
/// where the tap or click that chose the field landed, in either touch
/// mode (a point: a rectangle of no size). What can be seen stays where it
/// is on the screen; otherwise the picture moves the least that brings it
/// in. The app moves it, keeping it covering what can be seen, and keeps
/// its size: a picture fitted whole is raised, not shrunk to the room
/// above the keyboard.
#[uniffi::export]
pub fn keep_field_in_view(visible: ViewArea, target: ViewArea, units_per_point: f64) -> TouchPoint {
    let margin = TYPING_MARGIN_PT * units_per_point.max(0.01);
    TouchPoint {
        x: into_span(visible.x, visible.width, target.x, target.width, margin),
        y: into_span(visible.y, visible.height, target.y, target.height, margin),
    }
}

/// How far to move something at `at`, `len` long, so it lies in the span
/// from `lo`, `room` long, `margin` in from its ends: as little as can be.
/// Larger than the span, its start is kept in view.
fn into_span(lo: f64, room: f64, at: f64, len: f64, margin: f64) -> f64 {
    if room <= 0.0 {
        return 0.0;
    }
    let margin = margin.min(room / 4.0);
    let (first, last) = (lo + margin, lo + room - margin);
    if len > last - first || at < first {
        first - at
    } else if at + len > last {
        last - (at + len)
    } else {
        0.0
    }
}

/// What a phone says when a computer's screen opens zoomed in (a wide
/// desktop on a phone held upright starts at its readable size, from its
/// top-left corner): that the rest is there and how to see it, for
/// `computer` on this `device` ("phone", "iPad"). `deck`: the device is
/// stood up like a laptop, its picture on the lid, which does not turn
/// sideways. Said until the person has moved a picture once, in its turn
/// ([`crate::kit::WaitingNotice`]).
#[uniffi::export]
pub fn zoomed_hint(computer: String, device: String, deck: bool) -> crate::kit::WaitingNotice {
    let computer = pace_protocol::text::shown(&computer).into_owned();
    let detail = if deck {
        "It opens zoomed in, so you can read it. Pinch to see all of it.".to_owned()
    } else {
        format!(
            "It opens zoomed in, so you can read it. Pinch to see all of it, or turn your \
             {device} sideways."
        )
    };
    crate::kit::WaitingNotice {
        title: format!("Drag to see the rest of {computer}'s screen."),
        detail,
    }
}
