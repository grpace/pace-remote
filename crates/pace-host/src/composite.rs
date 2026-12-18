//! Every monitor as one picture: several captured sources (a Wayland
//! stream, a DXGI output, a ScreenCaptureKit display) drawn into one frame
//! at their places on the desktop, which is what the encoder reads.
//!
//! - **Places.** The frame is the smallest rectangle holding the monitors
//!   shown, in physical pixels; each monitor sits at its place in it and
//!   the gaps between monitors of different sizes stay black (the frame
//!   starts zeroed and nothing draws there).
//! - **Only what changed.** A source hands over the rectangle that changed
//!   in it, and only that is copied (or scaled) into the frame; the frame's
//!   changed box is the union of what was drawn since the last grab. A
//!   monitor that is still costs nothing.
//! - **Scaled down to fit.** Three 4K monitors side by side are 11520 pixels
//!   wide, more than H.264 and most hardware encoders take. The all-monitors
//!   frame is fitted within the encoders' limits and the viewer's screen
//!   (`all_size`), and each monitor is then scaled into its own rectangle
//!   with a box filter (each frame pixel the average of the source pixels
//!   it covers), so neighbors never bleed into each other and a changed
//!   rectangle maps to a changed rectangle. That runs on the CPU; a
//!   backend that can scale on the GPU (macOS) hands over frames already
//!   scaled and the composite only places them.
//! - **No allocation per frame.** The frame and the mirrors below are
//!   allocated when the layout changes (another monitor shown, a monitor
//!   plugged in, a new fit), never while frames flow.
//!
//! A source whose backend says nothing of what changed (the system
//! service's framebuffers, read whole) hands over its rows one at a time,
//! and each is compared with what is held of it as it is copied
//! (`Composite::take_row`): only the rows that differ are drawn on.
//!
//! A source whose backend keeps no picture of its own between frames (a
//! PipeWire buffer is handed back at once) is mirrored here when it is not
//! drawn straight into the frame: while it is hidden (another monitor is
//! shown, so it can come back at once with its picture) and while the frame
//! is scaled (a box can reach past the rectangle that changed). A backend
//! that keeps its own copy (DXGI's mirror, ScreenCaptureKit's newest frame)
//! is asked to draw again instead (`Composite::layout`'s answer).

use crate::platform::Rect;
use pace_protocol::monitor::Area;

/// The widest and tallest picture this host's encoders all take: NVENC's
/// H.264 limit, VideoToolbox's and OpenH264's at level 5.2.
pub const ENCODER_SIDE: u32 = 4096;
/// The most pixels in one picture the encoders all take: 36864
/// macroblocks, H.264 level 5.2's limit (4096 x 2304).
pub const ENCODER_PIXELS: u64 = 4096 * 2304;

/// The size a desktop of `size` (every monitor as one picture) is sent
/// at: itself (even-sided) when it fits the encoders and `limit` (the
/// viewer's screen, or less for the network), else the largest size of its
/// shape within both, a multiple of 16 wide and 8 high (`fit_within`).
pub fn all_size(size: (u32, u32), limit: Option<(u32, u32)>) -> (u32, u32) {
    let (w, h) = (size.0.max(2) as f64, size.1.max(2) as f64);
    let mut r = 1f64
        .min(ENCODER_SIDE as f64 / w)
        .min(ENCODER_SIDE as f64 / h)
        .min((ENCODER_PIXELS as f64 / (w * h)).sqrt());
    if let Some((lw, lh)) = limit {
        r = r.min(lw.max(16) as f64 / w).min(lh.max(8) as f64 / h);
    }
    if r >= 1.0 {
        return (size.0 & !1, size.1 & !1);
    }
    let cap = ((w * r).floor() as u32, (h * r).floor() as u32);
    crate::platform::fit_within(size, cap)
}

/// Places monitors that their system lays out in logical units (a Wayland
/// compositor's coordinates, macOS's points), each with its own size in
/// pixels, on one grid of physical pixels, every monitor keeping its own
/// pixels (rule 1 of "Scaling and Display Density": sizes come from the
/// captured pixels).
///
/// Along each axis, a monitor that comes wholly after others starts where
/// the furthest of them ends, in their pixels: monitors that touch on the
/// desk touch in the picture, whatever their scales, so a 100% monitor
/// beside a 150% one leaves no band the desk does not have. A logical gap
/// between them is counted at the largest scale of any monitor (pixels per
/// unit), as is the corner of one with none before it. Monitors never
/// overlap: two that share a span on one axis are one after the other on
/// the other.
#[cfg_attr(windows, allow(dead_code))]
pub fn place(logical: &[Area], pixels: &[(u32, u32)]) -> Vec<Area> {
    let k = logical
        .iter()
        .zip(pixels)
        .map(|(l, p)| p.0 as f64 / l.width.max(1) as f64)
        .fold(0.0f64, f64::max);
    let k = if k.is_finite() && k > 0.0 { k } else { 1.0 };
    let n = logical.len().min(pixels.len());
    let xs = along(
        &logical[..n]
            .iter()
            .map(|l| (l.x as i64, l.width as i64))
            .collect::<Vec<_>>(),
        &pixels[..n].iter().map(|p| p.0).collect::<Vec<_>>(),
        k,
    );
    let ys = along(
        &logical[..n]
            .iter()
            .map(|l| (l.y as i64, l.height as i64))
            .collect::<Vec<_>>(),
        &pixels[..n].iter().map(|p| p.1).collect::<Vec<_>>(),
        k,
    );
    (0..n)
        .map(|i| Area {
            x: xs[i],
            y: ys[i],
            width: pixels[i].0,
            height: pixels[i].1,
        })
        .collect()
}

/// Each monitor's place as its system arranges it, for a viewer to draw
/// the desk as its person set it up (`Monitor::arranged`), where the system
/// lays its desktop out in other units than [`place`]'s pixels: every
/// monitor's then, or none's.
#[cfg_attr(windows, allow(dead_code))]
pub fn arranged(logical: &[Area], pixels: &[(u32, u32)]) -> Vec<Option<Area>> {
    let differs = logical
        .iter()
        .zip(pixels)
        .any(|(l, p)| (l.width, l.height) != *p);
    logical.iter().map(|l| differs.then_some(*l)).collect()
}

/// One axis of [`place`]: where each monitor starts, in pixels, from its
/// logical start and length (`spans`) and its length in pixels.
fn along(spans: &[(i64, i64)], pixels: &[u32], k: f64) -> Vec<i32> {
    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by_key(|&i| spans[i].0);
    let mut at = vec![0i64; spans.len()];
    let units = |n: i64| (n as f64 * k).round() as i64;
    for &i in &order {
        let start = spans[i].0;
        // Every monitor wholly before this one was placed already: the
        // order is by start, and each of those starts sooner.
        let before = |j: usize| j != i && spans[j].0 + spans[j].1 <= start;
        at[i] = (0..spans.len())
            .filter(|&j| before(j))
            // One with another monitor wholly between it and this one is
            // that monitor's to count from: the logical space between is
            // that monitor's, not a gap.
            .filter(|&j| {
                let end = spans[j].0 + spans[j].1;
                !(0..spans.len()).any(|k| k != j && before(k) && spans[k].0 >= end)
            })
            .map(|j| at[j] + pixels[j] as i64 + units(start - (spans[j].0 + spans[j].1)))
            .max()
            .unwrap_or_else(|| units(start));
    }
    at.into_iter()
        .map(|v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
        .collect()
}

/// Pixels a source hands over: pixel (`x`, `y`) of the source is at
/// `data[(y - origin.1) * stride + (x - origin.0) * 4]`, four bytes BGRX
/// (RGBX when `swap`).
pub struct Pixels<'a> {
    pub data: &'a [u8],
    pub stride: usize,
    pub origin: (u32, u32),
    pub swap: bool,
}

impl Pixels<'_> {
    fn at(&self, x: u32, y: u32) -> usize {
        (y - self.origin.1) as usize * self.stride + (x - self.origin.0) as usize * 4
    }
}

struct Source {
    /// What its backend knows it by, so a new list of sources keeps the
    /// pictures of those still there.
    key: u64,
    /// Where it is on the desktop, at full size.
    area: Area,
    /// Where it is drawn in the frame, when it is shown.
    dst: Option<Rect>,
    /// When the frame is scaled: for each frame column (row) of `dst`, the
    /// source columns (rows) its box covers, start and end.
    xs: Vec<(u32, u32)>,
    ys: Vec<(u32, u32)>,
    /// Its picture, BGRX, `area.width * 4` bytes a row, when it is kept
    /// here (empty otherwise).
    mirror: Vec<u8>,
    /// What [`Composite::take_row`] found changed since [`Composite::took`]
    /// last drew it, in the source's own pixels.
    changed: Option<Rect>,
}

/// Several sources as one picture.
pub struct Composite {
    /// Whether sources are mirrored here when not drawn straight into the
    /// frame (their backend keeps no picture between frames).
    keep: bool,
    sources: Vec<Source>,
    /// What the frame shows on the desktop, at full size.
    desktop: Area,
    width: u32,
    height: u32,
    scaled: bool,
    /// One source shown alone is fitted within the limit too, as the
    /// sources are when every one is shown: a backend that scales on the
    /// GPU (the system service's) has it drawn there at the size sent.
    fit_one: bool,
    frame: Vec<u8>,
    pending: Option<Rect>,
    /// Column sums while scaling (four a pixel), kept so scaling does not
    /// allocate.
    acc: Vec<u32>,
    /// The pointer drawn over the frame as it is grabbed, while the picture
    /// carries it (`set_pointer`), and what the frame held under it, put
    /// back before anything else touches the frame.
    pointer: Option<Pointer>,
    under: Option<(Rect, Vec<u8>)>,
}

/// Blends `pointer` (its place in the same pixels as `at`) over `buf`,
/// which holds rectangle `at` of a picture at full size, `stride` bytes a
/// row: for a capture that copies its grabs out at full size.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn blend_pointer(buf: &mut [u8], stride: usize, at: Rect, pointer: &Pointer) {
    let (px, py) = (pointer.x as i64, pointer.y as i64);
    let x0 = px.max(at.x as i64);
    let y0 = py.max(at.y as i64);
    let x1 = (px + pointer.width as i64).min(at.x as i64 + at.width as i64);
    let y1 = (py + pointer.height as i64).min(at.y as i64 + at.height as i64);
    for y in y0..y1 {
        let row = (y - at.y as i64) as usize * stride;
        let from = ((y - py) as usize * pointer.width as usize) * 4;
        for x in x0..x1 {
            let d = row + (x - at.x as i64) as usize * 4;
            let s = from + (x - px) as usize * 4;
            let (Some(d), Some(s)) = (buf.get_mut(d..d + 4), pointer.pixels.get(s..s + 4)) else {
                continue;
            };
            let keep = 255 - s[3] as u32;
            for c in 0..3 {
                d[c] = (s[c] as u32 + (d[c] as u32 * keep + 127) / 255).min(255) as u8;
            }
        }
    }
}

/// The pointer as the picture carries it: its image at its place on the
/// desktop, at full size.
#[derive(Clone, PartialEq, Eq)]
pub struct Pointer {
    /// Where its top left corner is on the desktop.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// BGRA, the color multiplied by alpha, `width * 4` bytes a row.
    pub pixels: Vec<u8>,
}

impl Composite {
    /// Sources at these places on the desktop, none shown yet, known by
    /// their index.
    pub fn new(areas: &[Area], keep: bool) -> Self {
        let keyed: Vec<(u64, Area)> = areas
            .iter()
            .enumerate()
            .map(|(i, a)| (i as u64, *a))
            .collect();
        Self::keyed(&keyed, keep)
    }

    /// Sources at these places on the desktop, each known by its key.
    pub fn keyed(areas: &[(u64, Area)], keep: bool) -> Self {
        Self {
            keep,
            sources: areas
                .iter()
                .map(|&(key, area)| Source {
                    key,
                    area,
                    dst: None,
                    xs: Vec::new(),
                    ys: Vec::new(),
                    mirror: Vec::new(),
                    changed: None,
                })
                .collect(),
            desktop: Area::default(),
            width: 0,
            height: 0,
            scaled: false,
            fit_one: false,
            frame: Vec::new(),
            pending: None,
            acc: Vec::new(),
            pointer: None,
            under: None,
        }
    }

    /// The pointer the picture carries from the next grab on, or `None`
    /// for none. One where it already is changes nothing.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn set_pointer(&mut self, pointer: Option<Pointer>) {
        if pointer == self.pointer {
            return;
        }
        self.lift();
        self.pointer = pointer;
        if let Some(r) = self.pointer_rect() {
            self.pending = Some(self.pending.map_or(r, |p| p.union(r)));
        }
    }

    /// Where the pointer lands in the frame, cut to it.
    fn pointer_rect(&self) -> Option<Rect> {
        let p = self.pointer.as_ref()?;
        let (fx, fy) = self.to_frame(p.x, p.y)?;
        let (ex, ey) = self.to_frame(p.x + p.width as i32, p.y + p.height as i32)?;
        let (x0, y0) = (
            fx.clamp(0, self.width as i64),
            fy.clamp(0, self.height as i64),
        );
        let (x1, y1) = (
            ex.clamp(0, self.width as i64),
            ey.clamp(0, self.height as i64),
        );
        (x1 > x0 && y1 > y0).then(|| Rect {
            x: x0 as u32,
            y: y0 as u32,
            width: (x1 - x0) as u32,
            height: (y1 - y0) as u32,
        })
    }

    /// A point of the desktop in the frame's pixels.
    fn to_frame(&self, x: i32, y: i32) -> Option<(i64, i64)> {
        let d = self.desktop;
        if d.width == 0 || d.height == 0 {
            return None;
        }
        let fx = (x as i64 - d.x as i64) * self.width as i64 / d.width as i64;
        let fy = (y as i64 - d.y as i64) * self.height as i64 / d.height as i64;
        Some((fx, fy))
    }

    /// Puts back what the frame held under the pointer, as anything that
    /// writes or reads the frame's picture first does.
    fn lift(&mut self) {
        let Some((r, saved)) = self.under.take() else {
            return;
        };
        let stride = self.width as usize * 4;
        let len = r.width as usize * 4;
        for row in 0..r.height as usize {
            let at = (r.y as usize + row) * stride + r.x as usize * 4;
            if let Some(dst) = self.frame.get_mut(at..at + len) {
                dst.copy_from_slice(&saved[row * len..][..len]);
            }
        }
        self.pending = Some(self.pending.map_or(r, |p| p.union(r)));
    }

    /// Draws the pointer over the frame, keeping what was under it, for a
    /// grab. Returns where.
    fn lay_pointer(&mut self) -> Option<Rect> {
        if self.under.is_some() {
            return None;
        }
        let r = self.pointer_rect()?;
        let p = self.pointer.as_ref()?;
        let (ox, oy) = self.to_frame(p.x, p.y)?;
        let (pw, ph) = (p.width as i64, p.height as i64);
        let (span_w, span_h) = (
            self.frame_span(p.width, true),
            self.frame_span(p.height, false),
        );
        let stride = self.width as usize * 4;
        let len = r.width as usize * 4;
        let mut saved = Vec::with_capacity(len * r.height as usize);
        let Self { frame, pointer, .. } = self;
        let pixels = &pointer.as_ref()?.pixels;
        for row in 0..r.height {
            let at = (r.y + row) as usize * stride + r.x as usize * 4;
            let dst = frame.get_mut(at..at + len)?;
            saved.extend_from_slice(dst);
            // Each frame pixel takes the image's pixel over its middle:
            // nearest, as a pointer is drawn, at the frame's scale.
            let sy = (((r.y + row) as i64 - oy) * ph * 2 + ph) / (2 * span_h);
            if !(0..ph).contains(&sy) {
                continue;
            }
            for (col, d) in dst.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let sx = (((r.x as usize + col) as i64 - ox) * pw * 2 + pw) / (2 * span_w);
                if !(0..pw).contains(&sx) {
                    continue;
                }
                let at = (sy * pw + sx) as usize * 4;
                let s = &pixels[at..at + 4];
                let keep = 255 - s[3] as u32;
                for c in 0..3 {
                    d[c] = (s[c] as u32 + (d[c] as u32 * keep + 127) / 255).min(255) as u8;
                }
            }
        }
        self.under = Some((r, saved));
        Some(r)
    }

    /// How many frame pixels `n` desktop pixels span, across or down.
    fn frame_span(&self, n: u32, across: bool) -> i64 {
        let (frame, desk) = if across {
            (self.width, self.desktop.width)
        } else {
            (self.height, self.desktop.height)
        };
        (n as i64 * frame as i64 / desk.max(1) as i64).max(1)
    }

    /// Replaces the sources (one plugged in, unplugged, resized or moved),
    /// keeping the picture of each that is still there at the same size,
    /// so a monitor that did not change does not go black. `layout` must
    /// follow.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn set_sources(&mut self, areas: &[(u64, Area)]) {
        if self.keep {
            self.save();
        }
        let mut old = std::mem::take(&mut self.sources);
        self.sources = areas
            .iter()
            .map(|&(key, area)| {
                let mirror = old
                    .iter_mut()
                    .find(|s| {
                        s.key == key && (s.area.width, s.area.height) == (area.width, area.height)
                    })
                    .map(|s| std::mem::take(&mut s.mirror))
                    .unwrap_or_default();
                Source {
                    key,
                    area,
                    dst: None,
                    xs: Vec::new(),
                    ys: Vec::new(),
                    mirror,
                    changed: None,
                }
            })
            .collect();
    }

    /// Lays the frame out for one source (`Some`) or all of them (`None`,
    /// fitted within the encoders' limits and `limit`). Returns the
    /// sources the backend must draw whole again (`put`), which is none
    /// when this composite keeps them. The next grab must be `grab_all`.
    pub fn layout(&mut self, shown: Option<usize>, limit: Option<(u32, u32)>) -> Vec<usize> {
        self.lift();
        self.under = None;
        if self.keep {
            self.save();
        }
        let shows = |i: usize| shown.is_none_or(|s| s == i);
        self.desktop = Area::bounding(
            self.sources
                .iter()
                .enumerate()
                .filter(|(i, _)| shows(*i))
                .map(|(_, s)| s.area),
        );
        let d = self.desktop;
        let full = (d.width & !1, d.height & !1);
        let (width, height) = match shown {
            None => all_size((d.width, d.height), limit),
            Some(_) if self.fit_one => limit.map_or(full, |limit| {
                crate::platform::fit_within((d.width, d.height), limit)
            }),
            Some(_) => full,
        };
        (self.width, self.height) = (width.max(2), height.max(2));
        self.scaled = (width, height) != full;
        let (sx, sy) = (
            width as f64 / d.width.max(1) as f64,
            height as f64 / d.height.max(1) as f64,
        );
        let scaled = self.scaled;
        let (fw, fh) = (self.width, self.height);
        for (i, s) in self.sources.iter_mut().enumerate() {
            s.xs.clear();
            s.ys.clear();
            s.changed = None;
            if !shows(i) {
                s.dst = None;
                continue;
            }
            let (ox, oy) = ((s.area.x - d.x) as u32, (s.area.y - d.y) as u32);
            s.dst = if scaled {
                let x0 = (ox as f64 * sx).round() as u32;
                let y0 = (oy as f64 * sy).round() as u32;
                // Never wider than the source, so the boxes tile it.
                let x1 = (((ox + s.area.width) as f64 * sx).round() as u32)
                    .min(fw)
                    .min(x0 + s.area.width);
                let y1 = (((oy + s.area.height) as f64 * sy).round() as u32)
                    .min(fh)
                    .min(y0 + s.area.height);
                s.xs = boxes(s.area.width, x1.saturating_sub(x0));
                s.ys = boxes(s.area.height, y1.saturating_sub(y0));
                Some(Rect {
                    x: x0,
                    y: y0,
                    width: x1.saturating_sub(x0),
                    height: y1.saturating_sub(y0),
                })
            } else {
                Some(Rect {
                    x: ox,
                    y: oy,
                    width: s.area.width.min(fw.saturating_sub(ox)),
                    height: s.area.height.min(fh.saturating_sub(oy)),
                })
            }
            .filter(|r| r.width > 0 && r.height > 0);
        }
        self.frame = vec![0; fw as usize * fh as usize * 4];
        self.pending = None;
        let mut redraw = Vec::new();
        for i in 0..self.sources.len() {
            let s = &mut self.sources[i];
            let direct = s.dst.is_some() && !scaled;
            if !self.keep {
                if s.dst.is_some() {
                    redraw.push(i);
                }
                continue;
            }
            if s.mirror.is_empty() {
                s.mirror = vec![0; s.area.width as usize * s.area.height as usize * 4];
            }
            if s.dst.is_some() {
                let mirror = std::mem::take(&mut s.mirror);
                let whole = Rect {
                    x: 0,
                    y: 0,
                    width: s.area.width,
                    height: s.area.height,
                };
                let stride = s.area.width as usize * 4;
                self.draw(
                    i,
                    &Pixels {
                        data: &mirror,
                        stride,
                        origin: (0, 0),
                        swap: false,
                    },
                    whole,
                );
                // A source drawn straight into the frame is kept there.
                if !direct {
                    self.sources[i].mirror = mirror;
                }
            }
        }
        self.pending = None;
        redraw
    }

    /// Moves what the frame holds of each source drawn straight into it
    /// into that source's mirror, before the layout changes.
    fn save(&mut self) {
        self.lift();
        if self.scaled {
            return;
        }
        let fstride = self.width as usize * 4;
        for s in &mut self.sources {
            let Some(dst) = s.dst else { continue };
            if !s.mirror.is_empty() {
                continue;
            }
            let stride = s.area.width as usize * 4;
            s.mirror = vec![0; stride * s.area.height as usize];
            let len = dst.width as usize * 4;
            for row in 0..dst.height as usize {
                let from = (dst.y as usize + row) * fstride + dst.x as usize * 4;
                if from + len <= self.frame.len() {
                    s.mirror[row * stride..][..len].copy_from_slice(&self.frame[from..][..len]);
                }
            }
        }
    }

    /// Takes rectangle `r` (in the source's own pixels) of source `i` as
    /// changed: mirrors it when the source is kept here, and draws it into
    /// the frame when it is shown. Returns whether the frame changed.
    pub fn put(&mut self, i: usize, px: &Pixels, r: Rect) -> bool {
        self.lift();
        let Some(s) = self.sources.get_mut(i) else {
            return false;
        };
        let Some(r) = clip(r, s.area.width, s.area.height) else {
            return false;
        };
        if !s.mirror.is_empty() {
            let stride = s.area.width as usize * 4;
            copy(px, r, &mut s.mirror, stride, (r.x, r.y));
            if s.dst.is_none() {
                return false;
            }
            // Drawn from the mirror, which holds the whole source.
            let mirror = std::mem::take(&mut self.sources[i].mirror);
            let changed = self.draw(
                i,
                &Pixels {
                    data: &mirror,
                    stride,
                    origin: (0, 0),
                    swap: false,
                },
                r,
            );
            self.sources[i].mirror = mirror;
            return changed;
        }
        self.draw(i, px, r)
    }

    /// Draws rectangle `r` of source `i` into the frame, copied or scaled.
    fn draw(&mut self, i: usize, px: &Pixels, r: Rect) -> bool {
        let s = &self.sources[i];
        let Some(dst) = s.dst else { return false };
        let fstride = self.width as usize * 4;
        let out = if self.scaled {
            // The frame's pixels whose boxes reach into `r`.
            let x0 = s.xs.partition_point(|b| b.1 <= r.x) as u32;
            let x1 = s.xs.partition_point(|b| b.0 < r.x + r.width) as u32;
            let y0 = s.ys.partition_point(|b| b.1 <= r.y) as u32;
            let y1 = s.ys.partition_point(|b| b.0 < r.y + r.height) as u32;
            if x1 <= x0 || y1 <= y0 {
                return false;
            }
            // Each frame row: the source rows of its boxes summed column by
            // column (one add per source pixel), then each box's columns
            // summed and divided.
            let c0 = s.xs[x0 as usize].0;
            let cols = (s.xs[x1 as usize - 1].1 - c0) as usize;
            let mut acc = std::mem::take(&mut self.acc);
            acc.clear();
            acc.resize(cols * 4, 0);
            for oy in y0..y1 {
                let (sy0, sy1) = s.ys[oy as usize];
                acc.fill(0);
                for y in sy0..sy1 {
                    let at = px.at(c0, y);
                    // Byte by byte, which the compiler turns into vector
                    // adds; the fourth byte's sum is not used.
                    for (a, &p) in acc.iter_mut().zip(&px.data[at..at + cols * 4]) {
                        *a += p as u32;
                    }
                }
                let rows = sy1 - sy0;
                let line = &mut self.frame[(dst.y + oy) as usize * fstride..][..fstride];
                // The boxes tile the columns: one pass along them, a frame
                // pixel at each box's end.
                let (mut ox, mut sum, mut width) = (x0, [0u32; 4], 0u32);
                let mut end = s.xs[ox as usize].1;
                for (col, a) in (c0..).zip(acc.as_chunks::<4>().0) {
                    for c in 0..4 {
                        sum[c] += a[c];
                    }
                    width += 1;
                    if col + 1 < end {
                        continue;
                    }
                    let n = width * rows;
                    // A multiply in place of a divide.
                    let inv = RECIPROCALS
                        .get(n as usize)
                        .copied()
                        .unwrap_or_else(|| reciprocal(n));
                    let avg = |v: u32| ((v as u64 * inv as u64 + (1 << 23)) >> 24) as u8;
                    let (b, g, rr) = (avg(sum[0]), avg(sum[1]), avg(sum[2]));
                    let (b, rr) = if px.swap { (rr, b) } else { (b, rr) };
                    let at = (dst.x + ox) as usize * 4;
                    line[at..at + 4].copy_from_slice(&[b, g, rr, 255]);
                    ox += 1;
                    if ox == x1 {
                        break;
                    }
                    (sum, width, end) = ([0; 4], 0, s.xs[ox as usize].1);
                }
            }
            self.acc = acc;
            Rect {
                x: dst.x + x0,
                y: dst.y + y0,
                width: x1 - x0,
                height: y1 - y0,
            }
        } else {
            let Some(r) = clip(r, dst.width, dst.height) else {
                return false;
            };
            copy(px, r, &mut self.frame, fstride, (dst.x + r.x, dst.y + r.y));
            Rect {
                x: dst.x + r.x,
                y: dst.y + r.y,
                width: r.width,
                height: r.height,
            }
        };
        self.pending = Some(self.pending.map_or(out, |p| p.union(out)));
        true
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    /// Fits one source shown alone within the limit too, from the next
    /// `layout`.
    #[cfg(target_os = "linux")]
    pub fn fit_one(&mut self, on: bool) {
        self.fit_one = on;
    }

    /// Where source `i` is drawn in the frame, when it is shown.
    #[cfg(target_os = "linux")]
    pub fn placed(&self, i: usize) -> Option<Rect> {
        self.sources.get(i).and_then(|s| s.dst)
    }

    /// Has `fill` write the frame's rectangle `r`, and notes it changed: a
    /// backend that composes the frame itself (on the GPU) and reads it
    /// back. `fill` is handed the whole frame to own while it writes (a
    /// thread that may be left behind does), the offset of `r`'s first
    /// pixel and the stride, and gives the frame back; one it keeps leaves
    /// this composite without a frame, to be made anew.
    #[cfg(target_os = "linux")]
    pub fn fill(
        &mut self,
        r: Rect,
        fill: impl FnOnce(Vec<u8>, usize, usize) -> (Option<Vec<u8>>, anyhow::Result<()>),
    ) -> anyhow::Result<()> {
        self.lift();
        let r = clip(r, self.width, self.height).ok_or_else(|| {
            anyhow::anyhow!(
                "{}x{} at {},{} is not in the picture",
                r.width,
                r.height,
                r.x,
                r.y
            )
        })?;
        let stride = self.width as usize * 4;
        let start = r.y as usize * stride + r.x as usize * 4;
        let (frame, filled) = fill(std::mem::take(&mut self.frame), start, stride);
        self.frame = frame.unwrap_or_default();
        filled?;
        self.pending = Some(self.pending.map_or(r, |p| p.union(r)));
        Ok(())
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// What the frame shows on the desktop, at full size.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn desktop(&self) -> Area {
        self.desktop
    }

    /// Whether the frame is smaller than what it shows.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn scaled(&self) -> bool {
        self.scaled
    }

    /// Where `px`, the whole of source `i`'s newest picture, differs from
    /// what is held of it, outside `inside` (the damage the compositor
    /// said): a change the compositor never reported, which would stay in
    /// the picture until something redrew that part. Compared where the
    /// source is kept here whole (its mirror) or drawn unscaled; `None`
    /// when it matches or cannot be compared. For `PACE_DAMAGE_AUDIT`.
    #[cfg(target_os = "linux")]
    pub fn unreported(&mut self, i: usize, px: &Pixels, inside: Option<Rect>) -> Option<Rect> {
        self.lift();
        let s = self.sources.get(i)?;
        let (w, h) = (s.area.width, s.area.height);
        let (held, stride, at) = if !s.mirror.is_empty() {
            (&s.mirror[..], w as usize * 4, (0, 0))
        } else {
            let dst = s.dst.filter(|_| !self.scaled)?;
            (&self.frame[..], self.width as usize * 4, (dst.x, dst.y))
        };
        let within = |x: u32, y: u32, r: Rect| {
            x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
        };
        let mut found: Option<Rect> = None;
        for y in 0..h {
            let row = &held[(at.1 + y) as usize * stride + at.0 as usize * 4..][..w as usize * 4];
            let new = &px.data[px.at(0, y)..][..w as usize * 4];
            for x in 0..w {
                let (o, n) = (&row[x as usize * 4..][..3], &new[x as usize * 4..][..3]);
                let same = if px.swap {
                    o == [n[2], n[1], n[0]]
                } else {
                    o == n
                };
                if same || inside.is_some_and(|r| within(x, y, r)) {
                    continue;
                }
                let one = Rect {
                    x,
                    y,
                    width: 1,
                    height: 1,
                };
                found = Some(found.map_or(one, |f| f.union(one)));
            }
        }
        found
    }

    /// Takes as changed the box around every pixel outside `skip` where
    /// `px`, the whole of source `i`'s newest picture, differs from what is
    /// held of it: for a compositor whose damage (`skip`, copied already)
    /// cannot be trusted to hold every change. Comparing costs about what
    /// copying that much would; the box keeps what the encoder is told as
    /// small as what changed. Where it cannot be compared (red and blue
    /// swapped, or a scaled source kept nowhere whole) all of it is taken.
    /// Returns whether the frame changed, and the box when one was found.
    #[cfg(target_os = "linux")]
    pub fn put_changed(
        &mut self,
        i: usize,
        px: &Pixels,
        skip: Option<Rect>,
    ) -> (bool, Option<Rect>) {
        self.lift();
        let Some(s) = self.sources.get(i) else {
            return (false, None);
        };
        let (w, h) = (s.area.width, s.area.height);
        let held = if px.swap {
            None
        } else if !s.mirror.is_empty() {
            Some((&s.mirror[..], w as usize * 4, (0, 0), (w, h)))
        } else {
            s.dst.filter(|_| !self.scaled).map(|d| {
                (
                    &self.frame[..],
                    self.width as usize * 4,
                    (d.x, d.y),
                    (d.width.min(w), d.height.min(h)),
                )
            })
        };
        let Some((held, stride, at, (w, h))) = held else {
            let all = Rect {
                x: 0,
                y: 0,
                width: w,
                height: h,
            };
            return (self.put(i, px, all), Some(all));
        };
        // Compared a row at a time (a memcmp), and where a row differs, in
        // blocks of 16 pixels from each end, so the box is rounded out to
        // them.
        let skip = skip.and_then(|r| clip(r, w, h));
        let mut found: Option<(u32, u32, u32, u32)> = None;
        let mut note = |x0: u32, x1: u32, y: u32| {
            found = Some(match found {
                None => (x0, x1, y, y + 1),
                Some((a, b, top, _)) => (a.min(x0), b.max(x1), top, y + 1),
            });
        };
        for y in 0..h {
            let old = &held[(at.1 + y) as usize * stride + at.0 as usize * 4..][..w as usize * 4];
            let new = &px.data[px.at(0, y)..][..w as usize * 4];
            // The parts of the row outside `skip`.
            let parts = match skip {
                Some(r) if y >= r.y && y < r.y + r.height => [(0, r.x), (r.x + r.width, w)],
                _ => [(0, w), (w, w)],
            };
            for (x0, x1) in parts {
                if x1 <= x0 {
                    continue;
                }
                let (a, b) = (x0 as usize * 4, x1 as usize * 4);
                if let Some((d0, d1)) = differ(&old[a..b], &new[a..b]) {
                    note(x0 + d0, x0 + d1, y);
                }
            }
        }
        let Some((x0, x1, y0, y1)) = found else {
            return (false, None);
        };
        let r = Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        };
        (self.put(i, px, r), Some(r))
    }

    /// Takes row `y` of source `i`'s newest picture (`row`, BGRX, the
    /// source's whole width) from a backend that says nothing of what
    /// changed (a framebuffer the system service reads whole): the row is
    /// compared with what is held of it, the frame for a source drawn
    /// straight into it and its mirror otherwise, and copied only where it
    /// differs, which is noted for [`Composite::took`]. A row is read once
    /// and touched once: no copy of the whole picture is made to compare.
    #[cfg(target_os = "linux")]
    pub fn take_row(&mut self, i: usize, y: u32, row: &[u8]) {
        self.lift();
        let fstride = self.width as usize * 4;
        let scaled = self.scaled;
        let Self { sources, frame, .. } = self;
        let Some(s) = sources.get_mut(i) else {
            return;
        };
        if y >= s.area.height {
            return;
        }
        let (held, w) = if !s.mirror.is_empty() {
            let stride = s.area.width as usize * 4;
            (&mut s.mirror[y as usize * stride..][..stride], s.area.width)
        } else {
            match s.dst {
                // Drawn straight into the frame, which may be a pixel
                // narrower or shorter than the source (even sides).
                Some(d) if !scaled && y < d.height => {
                    let w = d.width.min(s.area.width);
                    let at = (d.y + y) as usize * fstride + d.x as usize * 4;
                    (&mut frame[at..][..w as usize * 4], w)
                }
                _ => return,
            }
        };
        let Some(new) = row.get(..w as usize * 4) else {
            return;
        };
        let Some((x0, x1)) = differ(held, new) else {
            return;
        };
        let (a, b) = (x0 as usize * 4, x1 as usize * 4);
        held[a..b].copy_from_slice(&new[a..b]);
        let one = Rect {
            x: x0,
            y,
            width: x1 - x0,
            height: 1,
        };
        s.changed = Some(s.changed.map_or(one, |c| c.union(one)));
    }

    /// Draws into the frame what [`Composite::take_row`] found changed in
    /// source `i` since the last call: scaled from its mirror, or, for a
    /// source drawn straight into the frame, already there and only
    /// noted. Returns whether the frame changed.
    #[cfg(target_os = "linux")]
    pub fn took(&mut self, i: usize) -> bool {
        self.lift();
        let Some(s) = self.sources.get_mut(i) else {
            return false;
        };
        let (Some(r), Some(dst)) = (s.changed.take(), s.dst) else {
            return false;
        };
        if s.mirror.is_empty() {
            let out = Rect {
                x: dst.x + r.x,
                y: dst.y + r.y,
                width: r.width,
                height: r.height,
            };
            self.pending = Some(self.pending.map_or(out, |p| p.union(out)));
            return true;
        }
        let stride = s.area.width as usize * 4;
        let mirror = std::mem::take(&mut s.mirror);
        let changed = self.draw(
            i,
            &Pixels {
                data: &mirror,
                stride,
                origin: (0, 0),
                swap: false,
            },
            r,
        );
        self.sources[i].mirror = mirror;
        changed
    }

    /// Whether the frame changed since the last grab.
    #[cfg(target_os = "linux")]
    pub fn changed(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether source `i` is shown.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn shows(&self, i: usize) -> bool {
        self.sources.get(i).is_some_and(|s| s.dst.is_some())
    }

    pub fn grab_all(&mut self) -> crate::platform::Grab<'_> {
        self.lay_pointer();
        self.pending = None;
        self.view(Rect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        })
    }

    pub fn grab_changed(&mut self) -> Option<crate::platform::Grab<'_>> {
        let pending = self.pending.take();
        let laid = pending.and_then(|_| self.lay_pointer());
        pending.map(|r| self.view(laid.map_or(r, |l| r.union(l))))
    }

    /// The frame, for an encoder that page-locks what it uploads from.
    pub fn memory(&self) -> (*mut u8, usize) {
        (self.frame.as_ptr() as *mut u8, self.frame.len())
    }

    fn view(&self, r: Rect) -> crate::platform::Grab<'_> {
        let stride = self.width as usize * 4;
        let start = r.y as usize * stride + r.x as usize * 4;
        let len = (r.height as usize).saturating_sub(1) * stride + r.width as usize * 4;
        crate::platform::Grab {
            rect: r,
            pixels: &self.frame[start..start + len],
            stride,
        }
    }
}

/// 2^24 / n, rounded, for the box sizes scaling meets most.
const RECIPROCALS: [u32; 64] = {
    let mut t = [0u32; 64];
    let mut n = 1;
    while n < 64 {
        t[n] = reciprocal(n as u32);
        n += 1;
    }
    t
};

const fn reciprocal(n: u32) -> u32 {
    let n = if n == 0 { 1 } else { n } as u64;
    (((1u64 << 24) + n / 2) / n) as u32
}

/// For each of `out` frame pixels across, the source pixels (of `size`)
/// its box covers: consecutive, never empty, together covering them all.
fn boxes(size: u32, out: u32) -> Vec<(u32, u32)> {
    let (size, n) = (size as u64, out.max(1) as u64);
    (0..out as u64)
        .map(|k| {
            let start = (k * size / n) as u32;
            let end = (((k + 1) * size / n) as u32)
                .max(start + 1)
                .min(size as u32);
            (start.min(end.saturating_sub(1)), end)
        })
        .collect()
}

/// `r` clipped to a `width` by `height` picture.
fn clip(r: Rect, width: u32, height: u32) -> Option<Rect> {
    let (x1, y1) = ((r.x + r.width).min(width), (r.y + r.height).min(height));
    (x1 > r.x && y1 > r.y).then_some(Rect {
        x: r.x,
        y: r.y,
        width: x1 - r.x,
        height: y1 - r.y,
    })
}

/// Where rows `a` and `b` (pixels, the same length) differ: the first
/// pixel and one past the last, rounded out to blocks of 16 pixels.
#[cfg(target_os = "linux")]
fn differ(a: &[u8], b: &[u8]) -> Option<(u32, u32)> {
    const BLOCK: usize = 64;
    if a == b {
        return None;
    }
    let blocks = || a.chunks(BLOCK).zip(b.chunks(BLOCK));
    let first = blocks().position(|(x, y)| x != y)?;
    let last = blocks().rposition(|(x, y)| x != y)?;
    Some((
        (first * BLOCK / 4) as u32,
        (((last + 1) * BLOCK).min(a.len()) / 4) as u32,
    ))
}

/// Copies rectangle `r` of `px` into `dst` (BGRX, `stride` bytes a row)
/// with its corner at `to`, swapping red and blue when `px` asks.
fn copy(px: &Pixels, r: Rect, dst: &mut [u8], stride: usize, to: (u32, u32)) {
    let len = r.width as usize * 4;
    for row in 0..r.height {
        let s = &px.data[px.at(r.x, r.y + row)..][..len];
        let d = &mut dst[(to.1 + row) as usize * stride + to.0 as usize * 4..][..len];
        if px.swap {
            for (d, s) in d
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(s.as_chunks::<4>().0)
            {
                *d = [s[2], s[1], s[0], s[3]];
            }
        } else {
            d.copy_from_slice(s);
        }
    }
}

/// The parts of `desktop` no monitor covers, as rectangles relative to
/// its corner: what is black in the all-monitors picture. For a
/// capture that reads the desktop in one piece (X11's root window), which
/// may hold anything there.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn gaps(desktop: Area, monitors: &[Area]) -> Vec<Rect> {
    let mut xs: Vec<i32> = vec![desktop.x, desktop.right()];
    let mut ys: Vec<i32> = vec![desktop.y, desktop.bottom()];
    for m in monitors {
        xs.extend([m.x, m.right()]);
        ys.extend([m.y, m.bottom()]);
    }
    let inside = |v: &i32, lo: i32, hi: i32| *v >= lo && *v <= hi;
    xs.retain(|x| inside(x, desktop.x, desktop.right()));
    ys.retain(|y| inside(y, desktop.y, desktop.bottom()));
    xs.sort_unstable();
    xs.dedup();
    ys.sort_unstable();
    ys.dedup();
    let mut out: Vec<Rect> = Vec::new();
    for band in ys.windows(2) {
        let (top, bottom) = (band[0], band[1]);
        let mut run: Option<(i32, i32)> = None;
        for cell in xs.windows(2) {
            let (left, right) = (cell[0], cell[1]);
            let covered = monitors.iter().any(|m| m.contains(left, top));
            match (covered, run) {
                (false, None) => run = Some((left, right)),
                (false, Some((l, _))) => run = Some((l, right)),
                (true, Some((l, r))) => {
                    out.push(rel(desktop, l, top, r, bottom));
                    run = None;
                }
                (true, None) => {}
            }
        }
        if let Some((l, r)) = run {
            out.push(rel(desktop, l, top, r, bottom));
        }
    }
    out
}

fn rel(d: Area, l: i32, t: i32, r: i32, b: i32) -> Rect {
    Rect {
        x: (l - d.x) as u32,
        y: (t - d.y) as u32,
        width: (r - l) as u32,
        height: (b - t) as u32,
    }
}

/// Blackens whatever of `gaps` lies in `at`, a rectangle of the desktop
/// whose pixels are `pixels`, `stride` bytes a row.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn blacken(pixels: &mut [u8], stride: usize, at: Rect, gaps: &[Rect]) {
    for g in gaps {
        let (l, t) = (g.x.max(at.x), g.y.max(at.y));
        let (r, b) = (
            (g.x + g.width).min(at.x + at.width),
            (g.y + g.height).min(at.y + at.height),
        );
        if r <= l || b <= t {
            continue;
        }
        let len = (r - l) as usize * 4;
        for y in t..b {
            let start = (y - at.y) as usize * stride + (l - at.x) as usize * 4;
            pixels[start..start + len].fill(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{DesktopArea, Piece, desktop_to_pointer, pointer_to_piece};

    fn area(x: i32, y: i32, width: u32, height: u32) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    /// A source picture whose every pixel says where it is: blue the
    /// source, green and red the column and row (mod 256).
    fn picture(i: u8, a: Area) -> Vec<u8> {
        let mut v = Vec::with_capacity((a.width * a.height * 4) as usize);
        for y in 0..a.height {
            for x in 0..a.width {
                v.extend_from_slice(&[i + 1, x as u8, y as u8, 0]);
            }
        }
        v
    }

    /// Three monitors of different sizes, one left of and above the
    /// primary, as Windows and X11 lay them out. Each lands in the frame
    /// at its place with every pixel where it belongs, the gaps are black,
    /// and a click aimed at any pixel of any monitor in the whole picture
    /// lands on that pixel of that monitor (`pointer_to_piece`, the one
    /// mapping input uses); a click in a gap lands on the nearest monitor's
    /// nearest pixel. Then the same scaled down to fit a small screen:
    /// every click still lands on the monitor aimed at, within a scaled
    /// pixel of the pixel.
    /// Whether two placed monitors share a pixel.
    fn overlap(a: &Area, b: &Area) -> bool {
        a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
    }

    /// Monitors at different scales that touch on the desk touch in the
    /// picture (no band the desk does not have), never overlap, keep their
    /// order, and a click at the edge between them lands on the monitor it
    /// was aimed at: the maintainer's desk, a 100% portrait monitor each
    /// side of a 150% 4K one.
    #[test]
    fn monitors_that_touch_on_the_desk_touch_in_the_picture() {
        let logical = [
            area(0, 137, 1080, 1920),
            area(1080, 329, 2560, 1440),
            area(3640, 0, 1080, 1920),
        ];
        let pixels = [(1080, 1920), (3840, 2160), (1080, 1920)];
        let placed = place(&logical, &pixels);
        assert_eq!(
            placed[0].right(),
            placed[1].x,
            "a band between left and center"
        );
        assert_eq!(
            placed[1].right(),
            placed[2].x,
            "a band between center and right"
        );
        assert_eq!(
            placed
                .iter()
                .map(|a| (a.width, a.height))
                .collect::<Vec<_>>(),
            pixels.to_vec(),
            "a monitor lost its own pixels"
        );
        let screen = DesktopArea::of(Area::bounding(placed.iter().copied()));
        let pieces: Vec<Piece> = placed
            .iter()
            .enumerate()
            .map(|(i, a)| Piece {
                area: DesktopArea::of(*a),
                key: i as u32,
                within: (0, 0),
                source: (a.width, a.height),
            })
            .collect();
        // The last column of the left monitor and the first of the center.
        for (x, key, column) in [(placed[0].right() - 1, 0, 1079), (placed[1].x, 1, 0)] {
            let y = placed[1].y + 10;
            let (wx, wy) = desktop_to_pointer(x, y, screen);
            let (piece, hit) = pointer_to_piece(wx, wy, screen, &pieces);
            let piece = piece.expect("a monitor");
            assert_eq!(piece.key, key);
            assert_eq!(hit.0 - piece.area.left, column);
        }
        // A row whose last monitor is the scaled one (a login screen's
        // own settings): the middle one fills the space between the first
        // and the last, which is no gap counted at the last one's scale.
        let logical = [
            area(0, 0, 1280, 800),
            area(1280, 0, 2160, 5120),
            area(3440, 0, 1896, 800),
        ];
        let pixels = [(1280, 800), (2160, 5120), (5120, 2160)];
        let placed = place(&logical, &pixels);
        assert_eq!(placed[1].x, 1280, "a band after the first");
        assert_eq!(placed[2].x, 1280 + 2160, "a band after the middle");
        // Stacked: a laptop centered under a monitor, at another scale, and
        // a monitor left of the primary at negative places.
        let logical = [
            area(0, 0, 2560, 1440),
            area(640, 1440, 1280, 800),
            area(-1920, 200, 1920, 1080),
        ];
        let pixels = [(5120, 2880), (2560, 1600), (1920, 1080)];
        let placed = place(&logical, &pixels);
        assert_eq!(placed[0].bottom(), placed[1].y, "a band above the laptop");
        assert_eq!(
            placed[2].right(),
            placed[0].x,
            "a band right of the negative monitor"
        );
        assert!(
            placed[2].x < 0,
            "a monitor left of the primary moved right of it"
        );
        for (i, a) in placed.iter().enumerate() {
            for b in &placed[i + 1..] {
                assert!(!overlap(a, b), "{a:?} overlaps {b:?}");
            }
        }
        // A gap on the desk stays a gap, at the largest scale.
        let placed = place(
            &[area(0, 0, 1920, 1080), area(2020, 0, 1920, 1080)],
            &[(1920, 1080), (3840, 2160)],
        );
        assert_eq!(placed[1].x - placed[0].right(), 200);
    }

    #[test]
    fn monitors_at_mixed_offsets_compose_into_one_frame_and_back() {
        let desk = [
            area(0, 0, 1600, 900),
            area(1600, 100, 1280, 720),
            area(-800, -100, 800, 600),
        ];
        let pictures: Vec<Vec<u8>> = desk
            .iter()
            .enumerate()
            .map(|(i, a)| picture(i as u8, *a))
            .collect();
        let mut c = Composite::new(&desk, true);
        let whole = |a: &Area| Rect {
            x: 0,
            y: 0,
            width: a.width,
            height: a.height,
        };
        c.layout(None, None);
        // Within the encoders' limits: full size, no scaling.
        assert_eq!((c.width(), c.height()), (3680, 1000));
        for (i, a) in desk.iter().enumerate() {
            let px = Pixels {
                data: &pictures[i],
                stride: a.width as usize * 4,
                origin: (0, 0),
                swap: false,
            };
            assert!(c.put(i, &px, whole(a)));
        }
        let d = c.desktop();
        assert_eq!(d, area(-800, -100, 3680, 1000));
        let screen = DesktopArea {
            left: d.x,
            top: d.y,
            width: d.width,
            height: d.height,
        };
        let pieces: Vec<Piece> = desk
            .iter()
            .enumerate()
            .map(|(i, a)| Piece {
                area: DesktopArea {
                    left: a.x,
                    top: a.y,
                    width: a.width,
                    height: a.height,
                },
                key: i as u32,
                within: (0, 0),
                source: (a.width, a.height),
            })
            .collect();
        let g = c.grab_all();
        let pixel = |x: i32, y: i32| {
            let at = (y - d.y) as usize * g.stride + (x - d.x) as usize * 4;
            [g.pixels[at], g.pixels[at + 1], g.pixels[at + 2]]
        };
        for (i, a) in desk.iter().enumerate() {
            for (dx, dy) in [
                (0, 0),
                (a.width - 1, a.height - 1),
                (a.width / 3, 7),
                (5, a.height / 2),
            ] {
                let (x, y) = (a.x + dx as i32, a.y + dy as i32);
                assert_eq!(
                    pixel(x, y),
                    [i as u8 + 1, dx as u8, dy as u8],
                    "{i} {dx},{dy}"
                );
                // A click there, as a viewer sends it, lands there.
                let (wx, wy) = desktop_to_pointer(x, y, screen);
                let (piece, hit) = pointer_to_piece(wx, wy, screen, &pieces);
                assert_eq!(hit, (x, y));
                assert_eq!(piece.map(|p| p.key), Some(i as u32));
            }
        }
        // The gaps are black, and a click there stops at the nearest
        // monitor's edge: below the right monitor, on its bottom row.
        assert_eq!(pixel(2000, 860), [0, 0, 0]);
        assert_eq!(pixel(-500, 700), [0, 0, 0]);
        let (wx, wy) = desktop_to_pointer(2000, 860, screen);
        let (piece, hit) = pointer_to_piece(wx, wy, screen, &pieces);
        assert_eq!((piece.map(|p| p.key), hit), (Some(1), (2000, 819)));
        let (wx, wy) = desktop_to_pointer(-500, 700, screen);
        let (piece, hit) = pointer_to_piece(wx, wy, screen, &pieces);
        assert_eq!((piece.map(|p| p.key), hit), (Some(2), (-500, 499)));

        // One monitor, then all again: each keeps its picture.
        c.layout(Some(1), None);
        assert_eq!((c.width(), c.height()), (1280, 720));
        let g = c.grab_all();
        assert_eq!(&g.pixels[..3], &[2, 0, 0]);

        // Fitted to a 1280x720 screen: about a third of the size.
        c.layout(None, Some((1280, 720)));
        assert!(c.scaled());
        assert!(c.width() <= 1280 && c.height() <= 720);
        let (w, h) = (c.width(), c.height());
        let g = c.grab_all();
        // Every frame pixel inside a monitor's scaled place comes from that
        // monitor; outside every place it is black.
        let s = (w as f64 / 3680.0, h as f64 / 1000.0);
        for (i, a) in desk.iter().enumerate() {
            let cx = ((a.x - d.x) as f64 + a.width as f64 / 2.0) * s.0;
            let cy = ((a.y - d.y) as f64 + a.height as f64 / 2.0) * s.1;
            let at = cy as usize * g.stride + cx as usize * 4;
            assert_eq!(g.pixels[at], i as u8 + 1);
        }
        let gx = ((2000 - d.x) as f64 * s.0) as usize;
        let gy = ((870 - d.y) as f64 * s.1) as usize;
        assert_eq!(g.pixels[gy * g.stride + gx * 4], 0);
        // A click aimed at a frame pixel inside a monitor's place lands on
        // that monitor, within a scaled pixel of where that pixel shows.
        for (i, a) in desk.iter().enumerate() {
            for (fx, fy) in [(0.02, 0.02), (0.5, 0.5), (0.97, 0.97)] {
                let x = a.x + (a.width as f64 * fx) as i32;
                let y = a.y + (a.height as f64 * fy) as i32;
                // The frame pixel showing (x, y), and the viewer's
                // fraction for it.
                let (px, py) = (
                    ((x - d.x) as f64 * s.0).floor(),
                    ((y - d.y) as f64 * s.1).floor(),
                );
                let wire = |p: f64, n: u32| ((p / n as f64) * 65535.0).round() as u16;
                let (piece, hit) = pointer_to_piece(wire(px, w), wire(py, h), screen, &pieces);
                assert_eq!(piece.map(|p| p.key), Some(i as u32));
                assert!((hit.0 - x).abs() as f64 <= 1.0 / s.0 + 1.0, "{hit:?} {x}");
                assert!((hit.1 - y).abs() as f64 <= 1.0 / s.1 + 1.0, "{hit:?} {y}");
            }
        }
        // A change of a few pixels redraws a few frame pixels, not more.
        let px = Pixels {
            data: &pictures[0],
            stride: 1600 * 4,
            origin: (0, 0),
            swap: false,
        };
        let changed = Rect {
            x: 1000,
            y: 600,
            width: 4,
            height: 4,
        };
        assert!(c.put(0, &px, changed));
        let g = c.grab_changed().unwrap();
        assert!(g.rect.width <= 3 && g.rect.height <= 3, "{:?}", g.rect);
        assert!(c.grab_changed().is_none());
    }
}
