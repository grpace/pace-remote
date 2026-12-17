//! When the window draws. Its swap does not wait for the display's
//! refresh (vsync off), as the viewer's does not: a picture that arrives
//! is drawn and handed to the system at once, not queued behind the
//! refresh. That made a tab 38 ms slower than the viewer's window on an
//! RTX 3070 under KWin (docs/performance.md, "The App's Tabs").
//!
//! With nothing waiting on the refresh, the window would draw as often as
//! egui asks: every animation frame, every movement of a mouse that
//! reports a thousand times a second. So a drawing that brings no new
//! picture waits until a refresh interval has passed since the last one
//! ([`Pacer`]), and a picture never waits. `PACE_VSYNC=1` waits for the
//! refresh instead, as the viewer's `--vsync` does, for a display that
//! tears.
//!
//! On Wayland eframe has winit hold each drawing until the compositor says
//! it showed the last one (its frame callback), which there is the only
//! pacing; a picture waited for it, and was shown a refresh later than in
//! the viewer's window (23 against 5.3 ms from capture to presented under
//! KWin). A new picture is drawn at once there too.

use pace_network::lock::Locked;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::window::Window;

/// Whether the window's swap waits for the display's refresh.
pub fn vsync() -> bool {
    std::env::var("PACE_VSYNC").as_deref() == Ok("1")
}

/// When the window's swap last returned, on `pace_client::pacing_clock_ns`,
/// while it waits for the refresh: a refresh's time, for the screens'
/// present pacers. 0 before one.
static SWAPPED_AT: AtomicI64 = AtomicI64::new(0);

/// The last refresh the window's swap waited for (`PACE_VSYNC=1`).
pub fn swapped_at() -> Option<i64> {
    Some(SWAPPED_AT.load(Ordering::Relaxed)).filter(|&at| at > 0)
}

/// Pictures handed to the window since it started, by every screen.
static PICTURES: AtomicU64 = AtomicU64::new(0);

/// A drawing waits ([`Pacer::hold`]). egui then still counts the drawing
/// it asked for as coming, and does not wake the event loop again when a
/// screen asks for one: the picture wakes it itself.
static HELD: AtomicBool = AtomicBool::new(false);

/// What wakes the event loop from another thread.
static WAKER: Mutex<Option<EventLoopProxy<eframe::UserEvent>>> = Mutex::new(None);

/// The window is a Wayland one: every picture wakes the event loop, as
/// egui's own wake waits behind the drawing winit holds.
static WAYLAND: AtomicBool = AtomicBool::new(false);

/// The window has drawn at least once, so `Pacer::wake` has a `last` time
/// and can drive redraws directly when `picture_arrived` wakes the loop.
static STARTED: AtomicBool = AtomicBool::new(false);

/// The event loop the window's drawings are paced on, and whether its
/// windows are Wayland ones.
pub fn set_waker(proxy: EventLoopProxy<eframe::UserEvent>, wayland: bool) {
    *WAKER.locked() = Some(proxy);
    WAYLAND.store(wayland, Ordering::Relaxed);
}

/// A screen has a new picture to draw. From the frame thread. Returns true
/// when this already woke the event loop and `Pacer::wake` will trigger the
/// redraw (so the caller need not send a second repaint event).
pub fn picture_arrived() -> bool {
    // Sequentially consistent, with `Pacer::hold`: either it sees this
    // picture, or this sees the drawing held.
    PICTURES.fetch_add(1, Ordering::SeqCst);
    let held = HELD.load(Ordering::SeqCst);
    let wayland = WAYLAND.load(Ordering::Relaxed);
    if (held || wayland)
        && let Some(proxy) = WAKER.locked().as_ref()
    {
        // eframe takes it for a repaint it already made and does nothing;
        // the loop wakes, and `Pacer::wake` asks for the drawing.
        let sent = proxy
            .send_event(eframe::UserEvent::RequestRepaint {
                viewport_id: eframe::egui::ViewportId::ROOT,
                when: Instant::now(),
                cumulative_pass_nr: 0,
            })
            .is_ok();
        return sent && STARTED.load(Ordering::Relaxed) && (held || (wayland && !vsync()));
    }
    false
}

/// Holds back drawings that bring no new picture to one a refresh.
pub struct Pacer {
    on: bool,
    /// When the window last drew, and how many pictures had arrived then.
    last: Option<(Instant, u64)>,
    /// A drawing waits.
    held: bool,
    /// The display's refresh interval, and when it was read.
    interval: Duration,
    read: Option<Instant>,
}

impl Default for Pacer {
    fn default() -> Self {
        Self {
            on: !vsync(),
            last: None,
            held: false,
            interval: Duration::from_micros(16_667),
            read: None,
        }
    }
}

impl Pacer {
    /// The refresh interval of the display `window` is on, read again every
    /// few seconds (it may have moved to another): 60 Hz when unknown.
    fn interval(&mut self, window: &Window, now: Instant) -> Duration {
        if self
            .read
            .is_none_or(|at| now.duration_since(at) > Duration::from_secs(3))
        {
            self.read = Some(now);
            let hz = window
                .current_monitor()
                .and_then(|m| m.refresh_rate_millihertz())
                .map_or(60.0, |mhz| f64::from(mhz) / 1000.0)
                .clamp(30.0, 500.0);
            self.interval = Duration::from_secs_f64(1.0 / hz);
        }
        self.interval
    }

    /// Whether the drawing `window` was asked for waits: it brings no new
    /// picture and comes within a refresh of the last.
    pub fn hold(&mut self, window: &Window, now: Instant) -> bool {
        let Some((last, pictures)) = self.last.filter(|_| self.on) else {
            return false;
        };
        if PICTURES.load(Ordering::SeqCst) != pictures || now >= last + self.interval(window, now) {
            return false;
        }
        HELD.store(true, Ordering::SeqCst);
        // A picture that came as it was held, and found it not yet held.
        if PICTURES.load(Ordering::SeqCst) != pictures {
            HELD.store(false, Ordering::SeqCst);
            return false;
        }
        self.held = true;
        true
    }

    /// The pictures that arrived so far, read before a drawing.
    pub fn before_drawing(&self) -> u64 {
        PICTURES.load(Ordering::Relaxed)
    }

    /// The window drew, with the pictures counted before it.
    pub fn drew(&mut self, pictures: u64) {
        self.last = Some((Instant::now(), pictures));
        if vsync() {
            SWAPPED_AT.store(pace_client::pacing_clock_ns(), Ordering::Relaxed);
        }
        STARTED.store(true, Ordering::Relaxed);
        self.held = false;
        HELD.store(false, Ordering::Relaxed);
    }

    /// Before the event loop sleeps: a drawing that waits is asked for
    /// once its time comes, or at once when a picture came meanwhile, and
    /// the loop wakes for it. True when the window is to draw now, without
    /// asking winit: a new picture on Wayland, where winit would hold the
    /// drawing until the compositor's frame callback.
    pub fn wake(&mut self, event_loop: &ActiveEventLoop, window: &Window) -> bool {
        let Some((last, pictures)) = self.last else {
            return false;
        };
        let fresh = PICTURES.load(Ordering::Relaxed) != pictures;
        if self.on && fresh && WAYLAND.load(Ordering::Relaxed) {
            self.held = false;
            HELD.store(false, Ordering::Relaxed);
            return true;
        }
        if !self.held {
            return false;
        }
        let now = Instant::now();
        let at = last + self.interval(window, now);
        if now >= at || fresh {
            self.held = false;
            HELD.store(false, Ordering::Relaxed);
            window.request_redraw();
            return false;
        }
        match event_loop.control_flow() {
            ControlFlow::Poll => {}
            ControlFlow::WaitUntil(t) if t <= at => {}
            _ => event_loop.set_control_flow(ControlFlow::WaitUntil(at)),
        }
        false
    }
}
