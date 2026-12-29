//! Pictures for an agent: the newest decoded picture of a computer's
//! screen, kept until a screenshot wants it; whether the screen is still
//! changing; the size a screenshot is sent at, which a model reads without
//! resizing it; and the way back from a screenshot's pixel to the
//! computer's.

use pace_protocol::{
    input::pixel_to_wire,
    monitor::{Area, Monitors, Shown},
};
use pace_viewer::{
    convert,
    decode::{ColorInfo, Layout, Picture},
    pipeline::Fresh,
};
use std::{
    sync::{Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// What a model reads without resizing a picture: its longest side, and
/// its tokens, `ceil(width / 28) × ceil(height / 28)`. A picture past
/// either is shrunk before the model sees it, or refused, and the model's
/// coordinates would then be in pixels of a picture nobody here made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub edge: u32,
    pub tokens: u32,
}

/// What every current model reads as it is: Claude's standard limits.
pub const STANDARD: Limits = Limits {
    edge: 1568,
    tokens: 1568,
};

/// Claude's high-resolution limits, for Claude Opus 4.7 and later.
pub const LARGE: Limits = Limits {
    edge: 2576,
    tokens: 4784,
};

/// The size a picture of `width` × `height` is sent at: its own when it
/// fits `limits`, else the largest of its shape that does. Ties round to
/// the even neighbor, as the model's own resizing does, so a picture made
/// here is one it never resizes again.
pub fn fit(width: u32, height: u32, limits: Limits) -> (u32, u32) {
    let (width, height) = (width.max(1), height.max(1));
    let fits = |w: u32, h: u32| {
        w.div_ceil(28) * 28 <= limits.edge
            && h.div_ceil(28) * 28 <= limits.edge
            && w.div_ceil(28) * h.div_ceil(28) <= limits.tokens
    };
    if fits(width, height) {
        return (width, height);
    }
    if height > width {
        let (h, w) = fit(height, width, limits);
        return (w, h);
    }
    let aspect = width as f64 / height as f64;
    let shape = |w: u32| ((w as f64 / aspect).round_ties_even() as u32).max(1);
    // `low` always fits and `high` never does.
    let (mut low, mut high) = (1, width);
    while low + 1 < high {
        let mid = (low + high) / 2;
        if fits(mid, shape(mid)) {
            low = mid;
        } else {
            high = mid;
        }
    }
    (low, shape(low))
}

/// A screenshot's place: the part of the computer's desktop it shows, in
/// the computer's pixels, and the size it is sent at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    /// What the picture shows: a monitor, or every monitor as one picture.
    pub area: Area,
    pub width: u32,
    pub height: u32,
}

impl View {
    /// The view of `area`, sent within `limits`.
    pub fn of(area: Area, limits: Limits) -> Self {
        let (width, height) = fit(area.width, area.height, limits);
        Self {
            area,
            width,
            height,
        }
    }

    /// The computer's pixels to one of the screenshot's, across.
    pub fn scale(&self) -> f64 {
        self.area.width as f64 / self.width.max(1) as f64
    }

    /// Where a point of the screenshot is on the wire: the computer's pixel
    /// under the middle of the screenshot's pixel at (`x`, `y`), as a viewer
    /// sends a pointer there (0 to 65535 across the picture, section 6 of
    /// the protocol). `None` outside the screenshot.
    pub fn wire(&self, x: f64, y: f64) -> Option<(u16, u16)> {
        let inside = |v: f64, side: u32| v.is_finite() && v > -0.5 && v < side as f64 - 0.5 + 1e-9;
        if !inside(x, self.width) || !inside(y, self.height) {
            return None;
        }
        let pixel = |v: f64, side: u32, of: u32| {
            let p = ((v.max(0.0) + 0.5) * of as f64 / side as f64).floor() as u32;
            pixel_to_wire(p.min(of.max(1) - 1), of)
        };
        Some((
            pixel(x, self.width, self.area.width),
            pixel(y, self.height, self.area.height),
        ))
    }

    /// The part of the screenshot from (`x0`, `y0`) to (`x1`, `y1`), as
    /// fractions of it: for a closer look.
    pub fn fractions(&self, [x0, y0, x1, y1]: [f64; 4]) -> Option<[f64; 4]> {
        let (w, h) = (self.width as f64, self.height as f64);
        let (l, r) = (x0.min(x1).max(0.0), x0.max(x1).min(w));
        let (t, b) = (y0.min(y1).max(0.0), y0.max(y1).min(h));
        (r - l >= 1.0 && b - t >= 1.0).then_some([l / w, t / h, r / w, b / h])
    }
}

/// The part of the desktop a picture of `list` shows now, in the
/// computer's pixels: the monitor shown, every monitor, or the screen made
/// for a device. `None` where the list does not say (a screen made for a
/// device the host gave no place).
pub fn shown_area(list: &Monitors) -> Option<Area> {
    let area = match &list.shown {
        Shown::All => list.desktop(),
        Shown::Monitor(id) => list.monitors.iter().find(|m| m.id == *id)?.area(),
        Shown::Fitted => list.added?,
    };
    (area.width > 0 && area.height > 0).then_some(area)
}

/// How much of a picture has to change, as a share of it, for the screen
/// to count as still changing: a window opening or a page drawing, not a
/// caret blinking or a clock ticking.
const SIGNIFICANT: f64 = 0.001;

/// The brightest a pixel of a wholly black picture may be, of 255: black
/// comes back from an encoder a step or two off, and black in the studio
/// range is 16.
const BLACK: u8 = 2;

/// The side of a square of the change grid, in the picture's pixels.
const CELL: usize = 16;

/// A decoded picture in buffers of its own.
#[derive(Default)]
struct Owned {
    width: usize,
    height: usize,
    layout: Layout,
    planes: [Vec<u8>; 3],
    strides: [usize; 3],
    color: ColorInfo,
}

impl Owned {
    fn picture(&self) -> Picture<'_> {
        Picture {
            width: self.width,
            height: self.height,
            layout: self.layout,
            planes: [&self.planes[0], &self.planes[1], &self.planes[2]],
            strides: self.strides,
            color: self.color,
            decode_us: 0,
            download_us: 0,
            gpu: None,
        }
    }

    /// The brightness of each square of the grid, averaged over a few
    /// samples: what two pictures are compared by.
    fn grid(&self, out: &mut Vec<u8>) {
        let (cols, rows) = (self.width.div_ceil(CELL), self.height.div_ceil(CELL));
        out.clear();
        out.reserve(cols * rows);
        // Packed V, U, Y, X: brightness is each pixel's third byte.
        let (step, offset) = match self.layout {
            Layout::Vuyx => (4, 2),
            _ => (1, 0),
        };
        let luma = &self.planes[0];
        for row in 0..rows {
            for col in 0..cols {
                let (mut sum, mut n) = (0u32, 0u32);
                for dy in (0..CELL).step_by(4) {
                    let y = (row * CELL + dy).min(self.height - 1);
                    for dx in (0..CELL).step_by(4) {
                        let x = (col * CELL + dx).min(self.width - 1);
                        if let Some(v) = luma.get(y * self.strides[0] + x * step + offset) {
                            sum += *v as u32;
                            n += 1;
                        }
                    }
                }
                out.push((sum / n.max(1)) as u8);
            }
        }
    }
}

/// The newest picture and what is known of how the screen has changed.
#[derive(Default)]
struct Newest {
    picture: Owned,
    /// Pictures decoded so far; 0 before the first.
    number: u64,
    /// When the picture last changed at all, and when by a share past
    /// [`SIGNIFICANT`].
    touched: Option<Instant>,
    changed: Option<Instant>,
    grid: Vec<u8>,
    spare: Vec<u8>,
    /// The grid as of `changed`: what a slow fade, whose every picture is
    /// close to the one before, still moves away from.
    since: Vec<u8>,
}

/// A computer's screen as the agent sees it: the session's frame thread
/// hands every decoded picture here.
#[derive(Default)]
pub struct Pictures {
    newest: Mutex<Newest>,
    came: Condvar,
}

/// How the screen stands, for deciding whether it has settled.
#[derive(Debug, Clone, Copy)]
pub struct Standing {
    pub number: u64,
    pub touched: Option<Instant>,
    pub changed: Option<Instant>,
}

impl Pictures {
    /// Keeps a decoded picture, on the frame thread: its planes are copied
    /// into buffers kept from the last one, and compared with it.
    pub fn take(&self, fresh: Fresh<'_, '_>) {
        let p = &*fresh.picture;
        if p.gpu.is_some() || p.width == 0 || p.height == 0 {
            return;
        }
        let now = Instant::now();
        let mut n = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
        let newest = &mut *n;
        let o = &mut newest.picture;
        for (i, plane) in p.planes.iter().enumerate() {
            o.planes[i].clear();
            o.planes[i].extend_from_slice(plane);
        }
        let resized = (o.width, o.height) != (p.width, p.height);
        (o.width, o.height, o.layout) = (p.width, p.height, p.layout);
        o.strides = p.strides;
        o.color = p.color;
        o.grid(&mut newest.spare);
        let (moved, cells) = if resized || newest.grid.len() != newest.spare.len() {
            (true, newest.spare.len())
        } else {
            let apart = |from: &[u8]| {
                from.iter()
                    .zip(&newest.spare)
                    .filter(|(a, b)| a.abs_diff(**b) > 6)
                    .count()
            };
            let cells = apart(&newest.grid);
            (cells > 0, cells.max(apart(&newest.since)))
        };
        std::mem::swap(&mut newest.grid, &mut newest.spare);
        newest.number += 1;
        if moved || newest.number == 1 {
            newest.touched = Some(now);
        }
        if newest.number == 1 || cells as f64 > SIGNIFICANT * newest.grid.len() as f64 {
            newest.changed = Some(now);
            newest.since.clone_from(&newest.grid);
        }
        drop(n);
        self.came.notify_all();
    }

    pub fn standing(&self) -> Standing {
        let n = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
        Standing {
            number: n.number,
            touched: n.touched,
            changed: n.changed,
        }
    }

    /// Waits until a picture after `number` came, at most `wait`.
    pub fn wait_after(&self, number: u64, wait: Duration) -> bool {
        let n = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
        let (n, _) = self
            .came
            .wait_timeout_while(n, wait, |n| n.number <= number)
            .unwrap_or_else(PoisonError::into_inner);
        n.number > number
    }

    /// The decoded picture's size, once there is one.
    pub fn size(&self) -> Option<(u32, u32)> {
        let n = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
        (n.number > 0).then_some((n.picture.width as u32, n.picture.height as u32))
    }

    /// Whether the newest picture is black all over, every pixel of it: what
    /// a display that is off, or a screen saver, gives. A dark desktop has a
    /// pointer, a clock or a line of text somewhere.
    pub fn black(&self) -> bool {
        let n = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
        if n.number == 0 {
            return false;
        }
        let o = &n.picture;
        // The grid first: a picture with anything bright on it is told
        // apart without converting it.
        let floor = n.grid.iter().copied().min().unwrap_or(0);
        if n.grid.iter().any(|v| v - floor > BLACK) || floor > 16 + BLACK {
            return false;
        }
        let mut rgba = vec![0u8; o.width * o.height * 4];
        convert::to_rgba(&o.picture(), &mut rgba);
        rgba.as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[..3].iter().all(|v| *v <= BLACK))
    }

    /// The newest picture, or the part of it between fractions `part`
    /// (left, top, right, bottom), at `width` × `height`.
    pub fn render(&self, part: [f64; 4], width: u32, height: u32) -> Option<image::RgbaImage> {
        let n = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
        if n.number == 0 {
            return None;
        }
        let o = &n.picture;
        let mut rgba = vec![0u8; o.width * o.height * 4];
        convert::to_rgba(&o.picture(), &mut rgba);
        let (pw, ph) = (o.width as u32, o.height as u32);
        drop(n);
        let mut full = image::RgbaImage::from_raw(pw, ph, rgba)?;
        let [l, t, r, b] = part;
        let x = ((l * pw as f64).floor() as u32).min(pw - 1);
        let y = ((t * ph as f64).floor() as u32).min(ph - 1);
        let w = (((r * pw as f64).ceil() as u32).min(pw) - x).max(1);
        let h = (((b * ph as f64).ceil() as u32).min(ph) - y).max(1);
        let cut = if (x, y, w, h) == (0, 0, pw, ph) {
            full
        } else {
            image::imageops::crop(&mut full, x, y, w, h).to_image()
        };
        Some(if (w, h) == (width, height) {
            cut
        } else if width <= w && height <= h {
            // Each pixel the average of those it covers: text stays as
            // legible as the size allows.
            image::imageops::thumbnail(&cut, width, height)
        } else {
            image::imageops::resize(&cut, width, height, image::imageops::FilterType::CatmullRom)
        })
    }
}

/// A picture's bytes as a file, and their type.
pub struct Encoded {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

/// How a screenshot is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    Png,
    Jpeg,
}

impl Format {
    pub fn encode(self, picture: &image::RgbaImage) -> anyhow::Result<Encoded> {
        use image::ImageEncoder;
        let mut bytes = Vec::new();
        let (w, h) = picture.dimensions();
        Ok(match self {
            Format::Png => {
                image::codecs::png::PngEncoder::new_with_quality(
                    &mut bytes,
                    image::codecs::png::CompressionType::Fast,
                    image::codecs::png::FilterType::Adaptive,
                )
                .write_image(picture, w, h, image::ExtendedColorType::Rgba8)?;
                Encoded {
                    bytes,
                    mime: "image/png",
                }
            }
            Format::Jpeg => {
                let rgb = image::DynamicImage::ImageRgba8(picture.clone()).into_rgb8();
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 88).write_image(
                    &rgb,
                    w,
                    h,
                    image::ExtendedColorType::Rgb8,
                )?;
                Encoded {
                    bytes,
                    mime: "image/jpeg",
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pace_protocol::{input::wire_to_pixel, monitor::Monitor};

    fn monitor(id: &str, x: i32, y: i32, width: u32, height: u32) -> Monitor {
        Monitor {
            id: id.into(),
            name: id.into(),
            primary: id == "DP-2",
            x,
            y,
            width,
            height,
            arranged: None,
        }
    }

    /// A portrait monitor, a 4K one and another portrait one, side by
    /// side: the maintainer's desk.
    fn desk(shown: Shown) -> Monitors {
        Monitors {
            monitors: vec![
                monitor("DP-1", 0, 0, 1080, 1920),
                monitor("DP-2", 1080, 0, 3840, 2160),
                monitor("DP-3", 4920, 0, 1080, 1920),
            ],
            shown,
            all: true,
            chosen_on_host: false,
            all_size: Some([3000, 1080]),
            added: None,
            fitted: None,
            join: None,
            privacy: None,
            one_screen: None,
            withheld: None,
            only_screen: false,
        }
    }

    /// Where the host puts the pointer for a screenshot's pixel: the wire
    /// position mapped back by the host's own arithmetic, onto its desktop.
    fn lands(view: &View, x: f64, y: f64) -> (i32, i32) {
        let (wx, wy) = view.wire(x, y).expect("inside the screenshot");
        (
            view.area.x + wire_to_pixel(wx, view.area.width) as i32,
            view.area.y + wire_to_pixel(wy, view.area.height) as i32,
        )
    }

    /// A click on a screenshot of every monitor, or of one, lands on the
    /// monitor under it and on the computer's pixel under the middle of the
    /// screenshot's pixel, at every pixel of the screenshot: never one
    /// pixel off where the screenshot is the screen's own size, never on a
    /// neighbor monitor, and the far edges reachable.
    #[test]
    fn a_screenshot_pixel_lands_on_the_monitor_and_pixel_under_it() {
        for limits in [STANDARD, LARGE] {
            for shown in [
                Shown::All,
                Shown::Monitor("DP-1".into()),
                Shown::Monitor("DP-2".into()),
                Shown::Monitor("DP-3".into()),
            ] {
                let list = desk(shown.clone());
                let area = shown_area(&list).expect("an area");
                let view = View::of(area, limits);
                assert!(view.width <= limits.edge && view.height <= limits.edge);
                assert!(view.width.div_ceil(28) * view.height.div_ceil(28) <= limits.tokens);
                let scale = view.scale();
                for y in 0..view.height {
                    for x in (0..view.width).step_by(7).chain([view.width - 1]) {
                        let (px, py) = lands(&view, x as f64, y as f64);
                        // The computer's pixel under the middle of this one.
                        let want_x = area.x + ((x as f64 + 0.5) * scale).floor() as i32;
                        let want_y = area.y
                            + ((y as f64 + 0.5) * area.height as f64 / view.height as f64).floor()
                                as i32;
                        assert_eq!((px, py), (want_x, want_y), "{shown:?} at {x},{y}");
                        if let Shown::Monitor(id) = &shown {
                            let m = list.monitors.iter().find(|m| m.id == *id).unwrap();
                            assert!(m.area().contains(px, py), "{id} at {x},{y}");
                        }
                    }
                }
                // The corners of the screenshot are the corners of the area,
                // within one of its pixels.
                let near = lands(&view, 0.0, 0.0);
                let far = lands(&view, (view.width - 1) as f64, (view.height - 1) as f64);
                let within = scale.ceil() as i32;
                assert!(near.0 - area.x < within && near.1 - area.y < within);
                assert!(far.0 >= area.right() - within && far.0 < area.right());
                assert!(far.1 >= area.bottom() - within && far.1 < area.bottom());
            }
        }
        // Every monitor as one picture: the middle of each monitor in the
        // screenshot is the middle of that monitor on the desktop.
        let list = desk(Shown::All);
        let view = View::of(shown_area(&list).unwrap(), STANDARD);
        let d = list.desktop();
        for m in &list.monitors {
            let a = m.area();
            let x = (a.x + a.width as i32 / 2 - d.x) as f64 / view.scale();
            let y = (a.y + a.height as i32 / 2 - d.y) as f64 * view.height as f64 / d.height as f64;
            let (px, py) = lands(&view, x, y);
            assert!(a.contains(px, py), "{} at {x},{y}: {px},{py}", m.id);
            assert!((px - (a.x + a.width as i32 / 2)).abs() <= view.scale().ceil() as i32);
        }
        // A screen that fits is sent at its own size: a pixel of the
        // screenshot is a pixel of the screen, and nothing outside it is.
        let small = Area {
            x: 0,
            y: 0,
            width: 1280,
            height: 800,
        };
        let view = View::of(small, STANDARD);
        assert_eq!((view.width, view.height), (1280, 800));
        for x in 0..1280 {
            assert_eq!(lands(&view, x as f64, 0.0).0, x);
        }
        assert!(view.wire(1280.0, 0.0).is_none() && view.wire(-1.0, 0.0).is_none());
    }

    /// The sizes the model itself resizes to (Anthropic's vision guide).
    #[test]
    fn sizes_match_the_models_own() {
        assert_eq!(fit(1920, 1080, STANDARD), (1456, 819));
        assert_eq!(fit(1075, 1520, STANDARD), (924, 1307));
        assert_eq!(fit(1920, 1080, LARGE), (1920, 1080));
    }
}
