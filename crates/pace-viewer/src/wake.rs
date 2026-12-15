//! Waking the window's loop. The loop sleeps in SDL's wait until the
//! next thing it has to do of its own accord (`window::run`); input wakes
//! it, and so does an event of the viewer's own posted here from another
//! thread when a decoded picture is ready, the session says something, or
//! the app that started the viewer asks for something. Before this the
//! loop looked every millisecond, a thousand passes a second with nothing
//! to do.

use sdl3::sys::everything as sys;
use std::{
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

/// The event type posted, while the window's events run: `None` before
/// its loop starts and after it ends, so nothing is posted to an event
/// queue that is not there (SDL's queue goes away with SDL).
static ARMED: Mutex<Option<u32>> = Mutex::new(None);

/// An event posted and not yet seen by the loop: one waiting is enough.
static POSTED: AtomicBool = AtomicBool::new(false);

/// Whether SDL's video driver can sleep until an event (every desktop
/// system's can). SDL's offscreen and dummy drivers, which
/// `scripts/measure.sh` and tests use, would only look every millisecond:
/// there the loop sleeps on `RUNG` instead, which a wake rings at once.
static NATIVE: AtomicBool = AtomicBool::new(false);
static RUNG: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// Wakes the window's loop, from any thread. Call it after making what
/// it should look at visible (a picture in the hand-off, an event queued).
pub fn wake() {
    if POSTED.swap(true, Ordering::AcqRel) {
        return;
    }
    if !NATIVE.load(Ordering::Acquire) {
        *RUNG.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        RUNG.1.notify_one();
        return;
    }
    let armed = ARMED.lock().unwrap_or_else(|e| e.into_inner());
    let Some(kind) = *armed else {
        POSTED.store(false, Ordering::Release);
        return;
    };
    // SAFETY: SDL's events are running (the window armed this and
    // disarms it under the same lock before SDL stops), and posting an
    // event is allowed from any thread. The event is a plain value SDL
    // copies.
    unsafe {
        let mut event: sys::SDL_Event = std::mem::zeroed();
        event.user.r#type = kind;
        event.user.timestamp = sys::SDL_GetTicksNS();
        if !sys::SDL_PushEvent(&mut event) {
            POSTED.store(false, Ordering::Release);
        }
    }
}

/// The loop is looking now: what is posted from here on wakes it again.
/// Call before reading the hand-off and the session's events.
pub fn seen() {
    POSTED.store(false, Ordering::Release);
}

/// Sleeps until an event arrives (input, the window, or a [`wake`]) or
/// `until`, whichever comes first. Events are left in the queue.
pub fn wait(until: Instant) {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return;
    }
    if !NATIVE.load(Ordering::Acquire) {
        let rung = RUNG.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut rung = RUNG
            .1
            .wait_timeout_while(rung, left, |rung| !*rung)
            .unwrap_or_else(|e| e.into_inner())
            .0;
        *rung = false;
        return;
    }
    // SDL waits in whole milliseconds: never less than one, so a wait
    // asked for a fraction of one is not a busy loop.
    let ms = left.as_micros().div_ceil(1000).clamp(1, i32::MAX as u128) as i32;
    // SAFETY: called on the thread that runs SDL's events; a null event
    // leaves the next one in the queue for the loop to read.
    unsafe { sys::SDL_WaitEventTimeout(std::ptr::null_mut(), ms) };
}

/// Posting is on while this lives: made after SDL starts, dropped before
/// it stops.
pub struct Armed(());

impl Armed {
    /// `driver` is SDL's video driver's name. `None` when SDL has no event
    /// type left to give.
    pub fn new(driver: &str) -> Option<Self> {
        // SAFETY: SDL's events are running on this thread.
        let kind = unsafe { sys::SDL_RegisterEvents(1) };
        if kind == 0 {
            return None;
        }
        let native = matches!(driver, "x11" | "wayland" | "windows" | "cocoa");
        NATIVE.store(native, Ordering::Release);
        *ARMED.lock().unwrap_or_else(|e| e.into_inner()) = Some(kind);
        POSTED.store(false, Ordering::Release);
        Some(Self(()))
    }
}

impl Drop for Armed {
    fn drop(&mut self) {
        // Under the lock, so no post is under way when SDL stops.
        *ARMED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}
