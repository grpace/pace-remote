//! The agent's mark on an X11 desktop, and how the host's X11 capture
//! leaves it out.
//!
//! Each piece is an override-redirect window above everything. With a
//! compositing manager it has an ARGB visual and its light is blended;
//! without one it is shaped to its drawn pixels. Only the chip takes
//! clicks: every other piece has an empty input shape.
//!
//! Nothing on X11 leaves a window out of a grab of the screen. So before a
//! piece is shown, the sign copies what lies under it into a pixmap on the
//! server, and lists each piece on the root window
//! (`_PACE_AGENT_MARKS`): where it is, its pixmap, and the rows of its
//! shape. The host's capture ([`Under`]) reads the list when it changes,
//! fetches each pixmap once, and puts those pixels back over the piece's
//! shape in every grab. What is under a piece is as it was when the piece
//! appeared: the outline is a few pixels at the edges, and the pointer
//! moves with every step the agent takes. The list names a window of the
//! sign's own, which goes with its process: when it is destroyed the
//! capture forgets the list, so a sign that crashed leaves nothing behind.

use super::{Backend, Heard, Kind, Located, Rect, Slot};
use anyhow::{Context, bail};
use pace_protocol::monitor::Monitor;
use std::collections::HashMap;
use tiny_skia::Pixmap;
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        shape::{self, ConnectionExt as _},
        xproto::{
            self, AtomEnum, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux,
            EventMask, ImageFormat, PropMode, StackMode, SubwindowMode, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

/// The root window's list of the pieces shown.
pub const MARKS_ATOM: &[u8] = b"_PACE_AGENT_MARKS";
const MAGIC: u32 = 0x5041_4d31; // "PAM1"

/// A piece's window.
struct Piece {
    window: u32,
    rect: Rect,
    /// What lay under it when it appeared, on the server.
    under: Option<u32>,
    serial: u32,
    /// Its shape, row by row: (y, x0, x1) from its corner.
    spans: Vec<(u16, u16, u16)>,
    mapped: bool,
}

/// The mark's windows on this X display.
pub struct Marks {
    conn: RustConnection,
    root: u32,
    root_depth: u8,
    depth: u8,
    visual: u32,
    colormap: u32,
    /// A compositing manager blends ARGB windows; without one they are
    /// shaped to what they draw.
    blended: bool,
    gc: u32,
    atom: u32,
    /// A window that lives as long as this connection, named in the list.
    owner: u32,
    art: f64,
    pieces: HashMap<Slot, Piece>,
    serial: u32,
}

impl Marks {
    pub fn open() -> anyhow::Result<Self> {
        let (conn, n) = RustConnection::connect(None).context("cannot reach the X display")?;
        conn.shape_query_version()?
            .reply()
            .context("the X server has no SHAPE extension")?;
        let screen = conn.setup().roots[n].clone();
        let root = screen.root;
        let cm = conn
            .intern_atom(false, format!("_NET_WM_CM_S{n}").as_bytes())?
            .reply()?
            .atom;
        let composited = conn.get_selection_owner(cm)?.reply()?.owner != x11rb::NONE;
        let argb = screen
            .allowed_depths
            .iter()
            .filter(|d| d.depth == 32)
            .flat_map(|d| d.visuals.iter())
            .find(|v| v.class == xproto::VisualClass::TRUE_COLOR)
            .map(|v| v.visual_id);
        let (blended, depth, visual, colormap) = match (composited, argb) {
            (true, Some(visual)) => {
                let colormap = conn.generate_id()?;
                conn.create_colormap(xproto::ColormapAlloc::NONE, colormap, root, visual)?;
                (true, 32, visual, colormap)
            }
            _ => (
                false,
                screen.root_depth,
                screen.root_visual,
                screen.default_colormap,
            ),
        };
        let gc = conn.generate_id()?;
        conn.create_gc(
            gc,
            root,
            &CreateGCAux::new().subwindow_mode(SubwindowMode::INCLUDE_INFERIORS),
        )?;
        let atom = conn.intern_atom(false, MARKS_ATOM)?.reply()?.atom;
        let owner = conn.generate_id()?;
        conn.create_window(
            0,
            owner,
            root,
            -1,
            -1,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new().override_redirect(1),
        )?;
        let art = resource_dpi(&conn, root).map_or(1.0, |dpi| (dpi / 96.0).max(1.0));
        conn.flush()?;
        tracing::info!(
            "agent marks on X11, {}",
            if blended {
                "blended by the compositing manager"
            } else {
                "shaped to their pixels"
            }
        );
        Ok(Self {
            conn,
            root,
            root_depth: screen.root_depth,
            depth,
            visual,
            colormap,
            blended,
            gc,
            atom,
            owner,
            art,
            pieces: HashMap::new(),
            serial: 0,
        })
    }

    fn window(&self, clickable: bool) -> anyhow::Result<u32> {
        let window = self.conn.generate_id()?;
        let mut events = EventMask::NO_EVENT;
        if clickable {
            events = EventMask::BUTTON_PRESS
                | EventMask::BUTTON_RELEASE
                | EventMask::POINTER_MOTION
                | EventMask::LEAVE_WINDOW;
        }
        self.conn.create_window(
            self.depth,
            window,
            self.root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            self.visual,
            &CreateWindowAux::new()
                .background_pixel(0)
                .border_pixel(0)
                .colormap(self.colormap)
                .override_redirect(1)
                .save_under(0)
                .event_mask(events),
        )?;
        if !clickable {
            // Clicks go through to what is under it.
            self.conn.shape_rectangles(
                shape::SO::SET,
                shape::SK::INPUT,
                xproto::ClipOrdering::UNSORTED,
                window,
                0,
                0,
                &[],
            )?;
        }
        let name = b"Pace Remote Agent Mark";
        self.conn.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            name,
        )?;
        Ok(window)
    }

    /// Lists the pieces on the root window, for the host's capture.
    fn publish(&self) {
        let mut list = vec![MAGIC, self.owner, self.pieces.len() as u32];
        for piece in self.pieces.values() {
            let Some(under) = piece.under.filter(|_| piece.mapped) else {
                continue;
            };
            list.extend([
                piece.serial,
                piece.rect.x as u32,
                piece.rect.y as u32,
                piece.rect.w as u32,
                piece.rect.h as u32,
                under,
                piece.spans.len() as u32,
            ]);
            list.extend(
                piece
                    .spans
                    .iter()
                    .flat_map(|&(y, x0, x1)| [(u32::from(y) << 16) | u32::from(x0), u32::from(x1)]),
            );
        }
        list[2] = self
            .pieces
            .values()
            .filter(|p| p.mapped && p.under.is_some())
            .count() as u32;
        let _ = self.conn.change_property32(
            PropMode::REPLACE,
            self.root,
            self.atom,
            AtomEnum::CARDINAL,
            &list,
        );
    }

    fn try_put(
        &mut self,
        slot: Slot,
        rect: Rect,
        pixels: &Pixmap,
        clickable: bool,
    ) -> anyhow::Result<()> {
        let (w, h) = (pixels.width(), pixels.height());
        if w == 0 || h == 0 || w > 16384 || h > 16384 {
            bail!("a piece of {w}x{h}");
        }
        if !self.pieces.contains_key(&slot) {
            let window = self.window(clickable)?;
            self.pieces.insert(
                slot,
                Piece {
                    window,
                    rect,
                    under: None,
                    serial: 0,
                    spans: Vec::new(),
                    mapped: false,
                },
            );
        }
        let moved = {
            let piece = &self.pieces[&slot];
            !piece.mapped || piece.rect != rect
        };
        if moved {
            let piece = self.pieces.get_mut(&slot).expect("added above");
            if piece.mapped {
                self.conn.unmap_window(piece.window)?;
                piece.mapped = false;
            }
            if let Some(old) = piece.under.take() {
                self.conn.free_pixmap(old)?;
            }
            piece.rect = rect;
            self.conn.configure_window(
                piece.window,
                &ConfigureWindowAux::new()
                    .x(rect.x)
                    .y(rect.y)
                    .width(w)
                    .height(h)
                    .stack_mode(StackMode::ABOVE),
            )?;
            // What is under it, before it shows: the host's capture puts
            // it back. Its own other pieces may be there, and are put back
            // themselves (newest first).
            let under = self.conn.generate_id()?;
            self.conn
                .create_pixmap(self.root_depth, under, self.root, w as u16, h as u16)?;
            self.conn.copy_area(
                self.root,
                under,
                self.gc,
                rect.x as i16,
                rect.y as i16,
                0,
                0,
                w as u16,
                h as u16,
            )?;
            self.serial = self.serial.wrapping_add(1);
            piece.under = Some(under);
            piece.serial = self.serial;
        }
        let piece = self.pieces.get_mut(&slot).expect("added above");
        // Its pixels, as the window's visual has them: premultiplied BGRA
        // for a blended window, and for a shaped one the colors alone.
        let data = pixels.data();
        let mut image = Vec::with_capacity(data.len());
        let mut spans = Vec::new();
        for y in 0..h as usize {
            let mut run: Option<usize> = None;
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                let (r, g, b, a) = (data[i], data[i + 1], data[i + 2], data[i + 3]);
                if self.blended {
                    image.extend([b, g, r, a]);
                } else {
                    let un = |c: u8| {
                        if a == 0 {
                            0
                        } else {
                            ((u16::from(c) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8
                        }
                    };
                    image.extend([un(b), un(g), un(r), 255]);
                }
                // A shaped window keeps what is mostly drawn; a blended
                // one is covered wherever it draws at all.
                let shown = if self.blended { a > 0 } else { a >= 96 };
                match (shown, run) {
                    (true, None) => run = Some(x),
                    (false, Some(x0)) => {
                        spans.push((y as u16, x0 as u16, x as u16));
                        run = None;
                    }
                    _ => {}
                }
            }
            if let Some(x0) = run {
                spans.push((y as u16, x0 as u16, w as u16));
            }
        }
        if !self.blended {
            let rects: Vec<xproto::Rectangle> = spans
                .iter()
                .map(|&(y, x0, x1)| xproto::Rectangle {
                    x: x0 as i16,
                    y: y as i16,
                    width: x1 - x0,
                    height: 1,
                })
                .collect();
            self.conn.shape_rectangles(
                shape::SO::SET,
                shape::SK::BOUNDING,
                xproto::ClipOrdering::Y_SORTED,
                piece.window,
                0,
                0,
                &rects,
            )?;
        }
        piece.spans = spans;
        // The pixels go into a pixmap that is the window's background, so
        // the server draws them again whenever the window is uncovered.
        // Rows at a time, well within a request's size.
        let depth = if self.blended { 32 } else { self.depth };
        let stride = w as usize * 4;
        let rows = (200_000 / stride).max(1);
        let back = self.conn.generate_id()?;
        self.conn
            .create_pixmap(depth, back, piece.window, w as u16, h as u16)?;
        let gc = self.conn.generate_id()?;
        self.conn.create_gc(gc, back, &CreateGCAux::new())?;
        for (n, chunk) in image.chunks(stride * rows).enumerate() {
            let height = (chunk.len() / stride) as u16;
            self.conn.put_image(
                ImageFormat::Z_PIXMAP,
                back,
                gc,
                w as u16,
                height,
                0,
                (n * rows) as i16,
                0,
                depth,
                chunk,
            )?;
        }
        self.conn.free_gc(gc)?;
        self.conn.change_window_attributes(
            piece.window,
            &xproto::ChangeWindowAttributesAux::new().background_pixmap(back),
        )?;
        self.conn.free_pixmap(back)?;
        self.conn.clear_area(true, piece.window, 0, 0, 0, 0)?;
        if !piece.mapped {
            self.conn.map_window(piece.window)?;
            piece.mapped = true;
        }
        self.conn.configure_window(
            piece.window,
            &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
        )?;
        self.publish();
        self.conn.flush()?;
        Ok(())
    }
}

impl Backend for Marks {
    fn locate(&mut self, monitor: &Monitor) -> Option<Located> {
        // The host reads this same desktop: its monitors are in the root
        // window's pixels.
        Some(Located {
            screen: 0,
            x: f64::from(monitor.x),
            y: f64::from(monitor.y),
            w: f64::from(monitor.width),
            h: f64::from(monitor.height),
            art: self.art,
            buffer: 1.0,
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
        if let Err(e) = self.try_put(slot, rect, pixels, clickable) {
            tracing::debug!("cannot draw a piece of the agent's mark: {e:#}");
        }
    }

    fn remove(&mut self, slot: Slot) {
        if let Some(piece) = self.pieces.remove(&slot) {
            let _ = self.conn.destroy_window(piece.window);
            if let Some(under) = piece.under {
                let _ = self.conn.free_pixmap(under);
            }
            self.publish();
            let _ = self.conn.flush();
        }
    }

    fn heard(&mut self) -> Vec<Heard> {
        let mut out = Vec::new();
        while let Ok(Some(event)) = self.conn.poll_for_event() {
            let slot_of = |window: u32| {
                self.pieces
                    .iter()
                    .find(|(s, p)| p.window == window && s.kind == Kind::Chip)
                    .map(|(s, _)| *s)
            };
            match event {
                Event::MotionNotify(e) => {
                    if let Some(slot) = slot_of(e.event) {
                        let down = u16::from(e.state) & u16::from(xproto::KeyButMask::BUTTON1) != 0;
                        out.push(Heard::Pointer {
                            slot,
                            x: f64::from(e.event_x),
                            y: f64::from(e.event_y),
                            down,
                        });
                    }
                }
                Event::ButtonPress(e) if e.detail == 1 => {
                    if let Some(slot) = slot_of(e.event) {
                        out.push(Heard::Pointer {
                            slot,
                            x: f64::from(e.event_x),
                            y: f64::from(e.event_y),
                            down: true,
                        });
                    }
                }
                Event::ButtonRelease(e) if e.detail == 1 => {
                    if let Some(slot) = slot_of(e.event) {
                        out.push(Heard::Release {
                            slot,
                            x: f64::from(e.event_x),
                            y: f64::from(e.event_y),
                        });
                    }
                }
                Event::LeaveNotify(e) => {
                    if let Some(slot) = slot_of(e.event) {
                        out.push(Heard::Left { slot });
                    }
                }
                _ => {}
            }
        }
        out
    }
}

impl Drop for Marks {
    fn drop(&mut self) {
        let _ = self.conn.delete_property(self.root, self.atom);
        let _ = self.conn.destroy_window(self.owner);
        let _ = self.conn.flush();
    }
}

/// `Xft.dpi` from the root window's resources: the desktop's scale.
fn resource_dpi(conn: &RustConnection, root: u32) -> Option<f64> {
    let reply = conn
        .get_property(
            false,
            root,
            AtomEnum::RESOURCE_MANAGER,
            AtomEnum::STRING,
            0,
            1 << 16,
        )
        .ok()?
        .reply()
        .ok()?;
    let text = String::from_utf8_lossy(&reply.value).into_owned();
    text.lines()
        .find_map(|l| l.strip_prefix("Xft.dpi:"))
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|d| *d > 0.0)
}

// ---------------------------------------------------------------------
// The host's side: what the capture puts back.

/// One piece as the capture knows it.
struct Covered {
    serial: u32,
    rect: Rect,
    spans: Vec<(u16, u16, u16)>,
    /// What lay under it, BGRX rows of `rect.w`.
    under: Vec<u8>,
}

/// The agent marks on this display, for the capture to leave out. Empty,
/// and costing nothing, while there are none.
#[derive(Default)]
pub struct Under {
    atom: u32,
    /// The sign's window the list names, watched for its end.
    owner: u32,
    pieces: Vec<Covered>,
}

impl Under {
    /// Watches the root window's list. The caller has the root's
    /// `PROPERTY_CHANGE` events selected.
    pub fn new(conn: &RustConnection, root: u32) -> Self {
        let atom = conn
            .intern_atom(false, MARKS_ATOM)
            .ok()
            .and_then(|c| c.reply().ok())
            .map_or(0, |r| r.atom);
        let mut me = Self {
            atom,
            owner: 0,
            pieces: Vec::new(),
        };
        me.read(conn, root);
        me
    }

    /// Whether a root window property change is the list's.
    pub fn is_list(&self, atom: u32) -> bool {
        self.atom != 0 && atom == self.atom
    }

    /// Reads the list again, and what is under each new piece.
    pub fn read(&mut self, conn: &RustConnection, root: u32) {
        if self.atom == 0 {
            return;
        }
        let Some(reply) = conn
            .get_property(false, root, self.atom, AtomEnum::CARDINAL, 0, 1 << 22)
            .ok()
            .and_then(|c| c.reply().ok())
        else {
            return;
        };
        let words: Vec<u32> = reply.value32().map(Iterator::collect).unwrap_or_default();
        let mut next = Vec::new();
        // The sign that wrote the list is still there, and its end is
        // heard: a list left by one that crashed is no list.
        let owner = words.get(1).copied().unwrap_or(0);
        let alive = words.len() >= 3
            && words[0] == MAGIC
            && owner != 0
            && conn
                .change_window_attributes(
                    owner,
                    &xproto::ChangeWindowAttributesAux::new()
                        .event_mask(EventMask::STRUCTURE_NOTIFY),
                )
                .ok()
                .and_then(|c| c.check().ok())
                .is_some();
        self.owner = if alive { owner } else { 0 };
        if alive {
            let mut at = 3;
            for _ in 0..words[2].min(64) {
                let Some(head) = words.get(at..at + 7) else {
                    break;
                };
                let (serial, n) = (head[0], head[6] as usize);
                let rect = Rect {
                    x: head[1] as i32,
                    y: head[2] as i32,
                    w: head[3] as i32,
                    h: head[4] as i32,
                };
                let under = head[5];
                at += 7;
                let Some(raw) = words.get(at..at + 2 * n) else {
                    break;
                };
                at += 2 * n;
                if rect.w <= 0 || rect.h <= 0 || rect.w > 16384 || rect.h > 16384 {
                    continue;
                }
                let spans: Vec<(u16, u16, u16)> = raw
                    .chunks(2)
                    .map(|c| ((c[0] >> 16) as u16, c[0] as u16, c[1] as u16))
                    .filter(|&(y, x0, x1)| {
                        i32::from(y) < rect.h && x0 < x1 && i32::from(x1) <= rect.w
                    })
                    .collect();
                // The pixels once per piece: kept from the last read.
                let kept = self
                    .pieces
                    .iter()
                    .position(|p| p.serial == serial && p.rect == rect);
                let under = match kept {
                    Some(i) => std::mem::take(&mut self.pieces[i].under),
                    None => {
                        let Some(image) = conn
                            .get_image(
                                ImageFormat::Z_PIXMAP,
                                under,
                                0,
                                0,
                                rect.w as u16,
                                rect.h as u16,
                                !0,
                            )
                            .ok()
                            .and_then(|c| c.reply().ok())
                        else {
                            continue;
                        };
                        if image.data.len() < (rect.w * rect.h * 4) as usize {
                            continue;
                        }
                        image.data
                    }
                };
                next.push(Covered {
                    serial,
                    rect,
                    spans,
                    under,
                });
            }
        }
        // Newest first: a piece shown over another took that one's pixels
        // with what lay under it, which the older piece then puts right.
        next.sort_by_key(|p| std::cmp::Reverse(p.serial));
        self.pieces = next;
    }

    /// Puts back what lies under the marks in `pixels`: BGRX rows `stride`
    /// apart holding the root window's rectangle `at` (x, y, w, h).
    pub fn cover(&self, pixels: &mut [u8], stride: usize, at: (i32, i32, i32, i32)) {
        let (ax, ay, aw, ah) = at;
        for piece in &self.pieces {
            let r = piece.rect;
            if r.x >= ax + aw || r.y >= ay + ah || r.x + r.w <= ax || r.y + r.h <= ay {
                continue;
            }
            for &(y, x0, x1) in &piece.spans {
                let ry = r.y + i32::from(y);
                if ry < ay || ry >= ay + ah {
                    continue;
                }
                let from = (r.x + i32::from(x0)).max(ax);
                let to = (r.x + i32::from(x1)).min(ax + aw);
                if from >= to {
                    continue;
                }
                let src = (i32::from(y) * r.w + (from - r.x)) as usize * 4;
                let dst = (ry - ay) as usize * stride + (from - ax) as usize * 4;
                let n = (to - from) as usize * 4;
                if let (Some(s), Some(d)) =
                    (piece.under.get(src..src + n), pixels.get_mut(dst..dst + n))
                {
                    d.copy_from_slice(s);
                }
            }
        }
    }

    /// Whether there is anything to put back.
    pub fn any(&self) -> bool {
        !self.pieces.is_empty()
    }

    /// A window was destroyed: when it is the sign's, its marks went with
    /// it.
    pub fn destroyed(&mut self, window: u32) {
        if window != 0 && window == self.owner {
            self.owner = 0;
            self.pieces.clear();
        }
    }
}

/// So the capture's root event mask can include the list's changes.
pub fn root_events() -> EventMask {
    EventMask::PROPERTY_CHANGE
}
