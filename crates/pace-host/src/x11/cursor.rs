//! The pointer's shape, read from the X server through XFIXES whenever it
//! changes. The screen grab does not include the pointer, by design: the
//! viewer draws it locally so it never waits for video.

use crate::platform::{PointerAt, PointerPlace, PointerWatcher, Screen};
use anyhow::Context;
use pace_protocol::control::{Control, MAX_CURSOR_SIDE};
use std::{
    os::fd::AsRawFd,
    sync::atomic::{AtomicBool, Ordering},
};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xfixes::{self, ConnectionExt as _},
        xproto::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

pub struct CursorWatcher {
    conn: RustConnection,
}

impl CursorWatcher {
    pub fn open(display: Option<&str>) -> anyhow::Result<Self> {
        let (conn, screen_num) =
            RustConnection::connect(display).context("cannot connect to the X display")?;
        let root = conn.setup().roots[screen_num].root;
        conn.xfixes_query_version(5, 0)?
            .reply()
            .context("the X server has no XFIXES extension")?;
        conn.xfixes_select_cursor_input(root, xfixes::CursorNotifyMask::DISPLAY_CURSOR)?
            .check()
            .context("cannot watch the pointer's shape")?;
        Ok(Self { conn })
    }

    /// The pointer as it looks now, or `None` if it has no usable image.
    pub fn current(&self) -> anyhow::Result<Option<Control>> {
        let image = self.conn.xfixes_get_cursor_image()?.reply()?;
        let (w, h) = (image.width, image.height);
        if w == 0 || h == 0 || w > MAX_CURSOR_SIDE || h > MAX_CURSOR_SIDE {
            return Ok(None);
        }
        // X gives one 32-bit word per pixel, alpha in the top byte, color
        // already multiplied by alpha. The wire carries straight RGBA.
        let mut rgba = Vec::with_capacity(image.cursor_image.len() * 4);
        for &pixel in &image.cursor_image {
            let [b, g, r, a] = pixel.to_le_bytes();
            let straight = |c: u8| match a {
                0 => 0,
                255 => c,
                a => ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8,
            };
            rgba.extend_from_slice(&[straight(r), straight(g), straight(b), a]);
        }
        Ok(Some(Control::Cursor {
            width: w,
            height: h,
            hot_x: image.xhot.min(w - 1),
            hot_y: image.yhot.min(h - 1),
            rgba,
        }))
    }
}

impl PointerWatcher for CursorWatcher {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        CursorWatcher::open(screen.display.as_deref())
    }

    /// Calls `send` with the pointer's shape now and after every change,
    /// until `stop` is set or `send` returns false.
    fn watch(self, stop: &AtomicBool, mut send: impl FnMut(Control) -> bool) -> anyhow::Result<()> {
        if let Some(cursor) = self.current()?
            && !send(cursor)
        {
            return Ok(());
        }
        while !stop.load(Ordering::Relaxed) {
            let mut changed = false;
            while let Some(event) = self.conn.poll_for_event()? {
                changed |= matches!(event, Event::XfixesCursorNotify(_));
            }
            if changed
                && let Some(cursor) = self.current()?
                && !send(cursor)
            {
                break;
            }
            let mut fd = libc::pollfd {
                fd: self.conn.stream().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // Wake often enough that a finished session is noticed at once.
            // SAFETY: one valid pollfd for the live connection's descriptor.
            unsafe { libc::poll(&mut fd, 1, 50) };
        }
        Ok(())
    }
}

/// Where the pointer is on the X display: the server's own word, on a
/// connection of its own so asking never waits behind capture or input.
pub struct X11Place {
    conn: RustConnection,
    root: u32,
}

impl PointerPlace for X11Place {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        let (conn, screen_num) = RustConnection::connect(screen.display.as_deref())
            .context("cannot connect to the X display")?;
        let root = conn.setup().roots[screen_num].root;
        Ok(Self { conn, root })
    }

    fn at(&mut self) -> Option<PointerAt> {
        let reply = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        // On another screen of a display with several: not on this one.
        reply
            .same_screen
            .then_some(PointerAt::Desktop(reply.root_x as i32, reply.root_y as i32))
    }
}
