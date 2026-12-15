//! The pointer's shape on macOS. The capture leaves the pointer out and
//! the viewer draws it, as on the other platforms.
//!
//! macOS tells no other process when the cursor changes, so the watcher
//! reads the system cursor (`NSCursor.currentSystemCursor`) a few dozen
//! times a second and sends it when its picture or hot spot differs. It
//! is drawn at the display's backing scale times the stream's scale, so
//! its image is in the same pixels as the stream.

use super::shown_display;
use crate::platform::{PointerWatcher, Screen};
use pace_protocol::control::{Control, MAX_CURSOR_SIDE};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

unsafe extern "C" {
    fn pace_cursor_current(
        scale: f64,
        rgba: *mut u8,
        max_side: u32,
        width: *mut u32,
        height: *mut u32,
        hot_x: *mut u32,
        hot_y: *mut u32,
    ) -> i32;
}

/// How often the cursor is read.
const POLL: Duration = Duration::from_millis(25);

pub struct CursorWatcher {
    /// Pixels per point on the display shown, and which display that is.
    scale: f64,
    display: u32,
    buffer: Vec<u8>,
}

impl CursorWatcher {
    /// The cursor now, as a `Control::Cursor`, or `None` when macOS has
    /// none to give.
    pub fn current(&mut self) -> Option<Control> {
        // Another display shown may have another scale.
        if super::shown_display_id() != self.display {
            self.display = super::shown_display_id();
            self.scale = shown_display().1;
        }
        let side = MAX_CURSOR_SIDE as u32;
        let (mut w, mut h, mut hot_x, mut hot_y) = (0, 0, 0, 0);
        // SAFETY: the buffer holds `side * side` RGBA pixels, the most the
        // shim draws; the out-pointers are locals.
        let got = unsafe {
            pace_cursor_current(
                // Points to screen pixels, then to the stream's pixels when
                // it is scaled to fit the viewer.
                self.scale * super::stream_scale(),
                self.buffer.as_mut_ptr(),
                side,
                &mut w,
                &mut h,
                &mut hot_x,
                &mut hot_y,
            )
        };
        if got != 1 {
            return None;
        }
        let mut rgba = self.buffer[..(w * h * 4) as usize].to_vec();
        // AppKit draws with premultiplied alpha; the wire carries it
        // straight.
        for px in rgba.as_chunks_mut::<4>().0 {
            let a = px[3] as u32;
            if a > 0 && a < 255 {
                for c in &mut px[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        Some(Control::Cursor {
            width: w as u16,
            height: h as u16,
            hot_x: hot_x as u16,
            hot_y: hot_y as u16,
            rgba,
        })
    }
}

impl PointerWatcher for CursorWatcher {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        let (_, scale) = shown_display();
        let side = MAX_CURSOR_SIDE as usize;
        Ok(Self {
            scale,
            display: super::shown_display_id(),
            buffer: vec![0; side * side * 4],
        })
    }

    fn watch(
        mut self,
        stop: &AtomicBool,
        mut send: impl FnMut(Control) -> bool,
    ) -> anyhow::Result<()> {
        let mut last: Option<Control> = None;
        while !stop.load(Ordering::Relaxed) {
            if let Some(cursor) = self.current()
                && last.as_ref() != Some(&cursor)
            {
                last = Some(cursor.clone());
                if !send(cursor) {
                    break;
                }
            }
            std::thread::sleep(POLL);
        }
        Ok(())
    }
}
