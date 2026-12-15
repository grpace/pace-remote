//! The agent's mark on a Mac: each piece a borderless panel above every
//! window, at the screen saver's level, on every Space and over a full
//! screen app. Only the chip takes the mouse. Its windows' `sharingType`
//! is none, and the host's ScreenCaptureKit streams leave them out by
//! their number (`pace_sck_exclude_marks`), which ScreenCaptureKit needs
//! since macOS 15.
//!
//! Units are points from the top left of the main display, as
//! CoreGraphics counts them; each display's backing scale is its pixels
//! per point. A window is never released while the sign runs, only
//! ordered out and used again, so the host's list of them stays right.

use super::{Backend, Heard, Kind, Located, Rect, Slot};
use pace_protocol::monitor::Monitor;
use std::{collections::HashMap, ffi::c_void, time::Instant};
use tiny_skia::Pixmap;

unsafe extern "C" {
    fn pace_mark_window(clickable: i32) -> *mut c_void;
    fn pace_mark_put(
        window: *mut c_void,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        rgba: *const u8,
        pw: u32,
        ph: u32,
        front: i32,
    );
    fn pace_mark_front(window: *mut c_void);
    fn pace_mark_hide(window: *mut c_void);
    fn pace_mark_heard(window: *mut *mut c_void, kind: *mut i32, x: *mut f64, y: *mut f64) -> i32;
    fn pace_mark_display(
        id: u32,
        x: *mut f64,
        y: *mut f64,
        w: *mut f64,
        h: *mut f64,
        scale: *mut f64,
    ) -> i32;
}

/// How long after its windows are made the mark first shows: the host's
/// capture is asked to leave them out as an agent arrives, and takes a
/// moment to find them. What is put before then waits, drawn, and shows
/// at the next `heard`.
const FIRST_SHOW: std::time::Duration = std::time::Duration::from_millis(900);

pub struct Marks {
    /// Windows in use, by piece, and those put away for use again.
    shown: HashMap<Slot, (*mut c_void, bool)>,
    spare: Vec<(*mut c_void, bool)>,
    /// Windows put before `FIRST_SHOW`, to show once it has passed.
    waiting: Vec<*mut c_void>,
    opened: Instant,
}

impl Marks {
    pub fn open() -> Self {
        let mut spare = Vec::new();
        // Made now, before any agent's mark shows, so the host's capture
        // already knows them by the time one does.
        for clickable in [true, false, false, false, false, false] {
            // SAFETY: AppKit is running on this, the main, thread.
            let w = unsafe { pace_mark_window(i32::from(clickable)) };
            if !w.is_null() {
                spare.push((w, clickable));
            }
        }
        Self {
            shown: HashMap::new(),
            spare,
            waiting: Vec::new(),
            opened: Instant::now(),
        }
    }

    fn window(&mut self, clickable: bool) -> *mut c_void {
        if let Some(i) = self.spare.iter().position(|(_, c)| *c == clickable) {
            return self.spare.swap_remove(i).0;
        }
        // SAFETY: as in `open`.
        unsafe { pace_mark_window(i32::from(clickable)) }
    }
}

impl Backend for Marks {
    fn locate(&mut self, monitor: &Monitor) -> Option<Located> {
        let id: u32 = monitor.id.parse().ok()?;
        let (mut x, mut y, mut w, mut h, mut scale) = (0.0, 0.0, 0.0, 0.0, 1.0);
        // SAFETY: out-pointers are locals.
        if unsafe { pace_mark_display(id, &mut x, &mut y, &mut w, &mut h, &mut scale) } == 0 {
            return None;
        }
        Some(Located {
            screen: 0,
            x,
            y,
            w,
            h,
            art: 1.0,
            buffer: scale.max(1.0),
        })
    }

    fn put(
        &mut self,
        slot: Slot,
        _located: &Located,
        rect: Rect,
        pixels: &Pixmap,
        clickable: bool,
    ) {
        let w = match self.shown.get(&slot) {
            Some(&(w, c)) if c == clickable => w,
            _ => {
                self.remove(slot);
                let w = self.window(clickable);
                if w.is_null() {
                    return;
                }
                self.shown.insert(slot, (w, clickable));
                w
            }
        };
        let front = self.opened.elapsed() >= FIRST_SHOW;
        if !front && !self.waiting.contains(&w) {
            self.waiting.push(w);
        }
        // SAFETY: a window from `pace_mark_window`; the pixels are the
        // pixmap's, `width * height * 4` bytes, read before this returns.
        unsafe {
            pace_mark_put(
                w,
                f64::from(rect.x),
                f64::from(rect.y),
                f64::from(rect.w),
                f64::from(rect.h),
                pixels.data().as_ptr(),
                pixels.width(),
                pixels.height(),
                i32::from(front),
            )
        };
    }

    fn remove(&mut self, slot: Slot) {
        if let Some(entry) = self.shown.remove(&slot) {
            self.waiting.retain(|w| *w != entry.0);
            // SAFETY: a window from `pace_mark_window`, kept for later.
            unsafe { pace_mark_hide(entry.0) };
            self.spare.push(entry);
        }
    }

    fn heard(&mut self) -> Vec<Heard> {
        if !self.waiting.is_empty() && self.opened.elapsed() >= FIRST_SHOW {
            for w in self.waiting.drain(..) {
                // SAFETY: a window from `pace_mark_window`, in use.
                unsafe { pace_mark_front(w) };
            }
        }
        let mut out = Vec::new();
        let (mut w, mut kind, mut x, mut y) = (std::ptr::null_mut(), 0, 0.0, 0.0);
        // SAFETY: out-pointers are locals.
        while unsafe { pace_mark_heard(&mut w, &mut kind, &mut x, &mut y) } == 1 {
            let Some(slot) = self
                .shown
                .iter()
                .find(|(s, (window, _))| *window == w && s.kind == Kind::Chip)
                .map(|(s, _)| *s)
            else {
                continue;
            };
            out.push(match kind {
                0 => Heard::Pointer {
                    slot,
                    x,
                    y,
                    down: false,
                },
                1 => Heard::Pointer {
                    slot,
                    x,
                    y,
                    down: true,
                },
                2 => Heard::Release { slot, x, y },
                _ => Heard::Left { slot },
            });
        }
        out
    }
}

impl Drop for Marks {
    fn drop(&mut self) {
        let slots: Vec<Slot> = self.shown.keys().copied().collect();
        for slot in slots {
            self.remove(slot);
        }
    }
}
