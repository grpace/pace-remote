//! The brand kit in the viewer's own window: its dark theme (always, over
//! any picture), its fonts, and its shapes. SDL draws only rectangles, so
//! every rounded shape, lamp and icon is rasterized here once, in Rust,
//! into a white texture tinted when drawn, and cached with the text.
//! Sizes are the kit's points, times the painter's scale.

use crate::{
    overlay::{Painter, Rect},
    text::Face,
};
use pace_brand as brand;

/// A kit color as the renderer takes it.
pub const fn rgba(c: brand::Rgba) -> [u8; 4] {
    c.rgba()
}

/// The kit's dark theme, with the ink accent: the window over the remote
/// screen always uses it.
pub mod color {
    use super::rgba;
    use pace_brand::{Accent, DARK};
    const INK: pace_brand::AccentColors = Accent::Ink.colors(true);
    pub const SURFACE: [u8; 4] = rgba(DARK.surface);
    /// The bar: the surface, opaque as every bar is, so the picture under
    /// it never shows through (brand/README.md, "Session Bar").
    pub const BAR: [u8; 4] = rgba(DARK.surface);
    pub const HOVER: [u8; 4] = rgba(DARK.row_hover);
    /// What floats over the picture (a notice): the popover's ground.
    pub const POPOVER: [u8; 4] = rgba(DARK.popover);
    pub const BORDER: [u8; 4] = rgba(DARK.border);
    pub const BORDER_STRONG: [u8; 4] = rgba(DARK.border_strong);
    pub const TEXT: [u8; 4] = rgba(DARK.text);
    pub const MUTED: [u8; 4] = rgba(DARK.text_muted);
    pub const LIVE: [u8; 4] = rgba(DARK.live);
    pub const WARNING: [u8; 4] = rgba(DARK.warning);
    /// The soft tint behind a warning's banner.
    pub const WARNING_SOFT: [u8; 4] = rgba(DARK.warning_soft);
    pub const DANGER: [u8; 4] = rgba(DARK.danger);
    pub const BACKDROP: [u8; 4] = rgba(DARK.backdrop);
    pub const ACCENT: [u8; 4] = rgba(INK.accent);
    pub const ON_ACCENT: [u8; 4] = rgba(INK.on_accent);
    pub const ACCENT_SOFT: [u8; 4] = rgba(INK.accent_soft);
    pub const ACCENT_TEXT: [u8; 4] = rgba(INK.accent_text);
    /// The tooltip, inverted: the text color behind background-colored
    /// words.
    pub const TIP: [u8; 4] = rgba(DARK.text);
    pub const TIP_TEXT: [u8; 4] = rgba(DARK.background);
}

/// The kit's type styles the window uses: size and line height in points
/// (the size is the em's, as on every platform), and face.
#[derive(Clone, Copy)]
pub struct Style {
    pub size: f32,
    pub line: f32,
    pub face: Face,
}

pub const HEADING: Style = Style {
    size: brand::text::HEADING.size,
    line: brand::text::HEADING.line,
    face: Face::SemiBold,
};
pub const BODY: Style = Style {
    size: brand::text::BODY.size,
    line: brand::text::BODY.line,
    face: Face::Regular,
};
pub const LABEL: Style = Style {
    size: brand::text::LABEL.size,
    line: brand::text::LABEL.line,
    face: Face::Medium,
};
/// A button's words: Label in SemiBold.
pub const STRONG: Style = Style {
    face: Face::SemiBold,
    ..LABEL
};
pub const SMALL: Style = Style {
    size: brand::text::SMALL.size,
    line: brand::text::SMALL.line,
    face: Face::Regular,
};
pub const STATUS: Style = Style {
    size: brand::text::STATUS.size,
    line: brand::text::STATUS.line,
    face: Face::Medium,
};
pub const CODE: Style = Style {
    size: brand::text::CODE.size,
    line: brand::text::CODE.line,
    face: Face::Mono,
};
pub const KEY: Style = Style {
    size: 12.0,
    line: 16.0,
    face: Face::Medium,
};

/// The icons the window draws, on the kit's 20-unit grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    FullScreen,
    ExitFullScreen,
    Keyboard,
    Sound,
    SoundOff,
    Controller,
    Statistics,
    More,
    Leave,
    /// Two screens of different sizes on their stands: the host's
    /// monitors. One screen alone is the Computer glyph, so this is two.
    Monitors,
    /// The quiet check: the item that is chosen.
    Check,
    /// Guests: two links of a chain.
    Link,
    /// The picture turned down, or not kept up with: a dial, its needle
    /// low (brand/README.md, "Picture State").
    Gauge,
    /// What the picture favors: two sliders, as the app's and the phones'.
    Picture,
    /// Put away: a notice's close mark.
    Close,
    /// Two sheets, one over the other: copies something.
    Copy,
}

/// A coverage mask: `f` gives each pixel's coverage, 0 to 1, from its
/// center.
fn mask(w: usize, h: usize, f: impl Fn(f32, f32) -> f32) -> (usize, usize, Vec<u8>) {
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let a = f(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0);
            rgba.extend_from_slice(&[255, 255, 255, (a * 255.0).round() as u8]);
        }
    }
    (w, h, rgba)
}

/// Signed distance to a rounded box centered at the origin, with a circle
/// at each corner: an icon's strokes.
fn rounded_box(x: f32, y: f32, half_w: f32, half_h: f32, r: f32) -> f32 {
    let qx = x.abs() - (half_w - r);
    let qy = y.abs() - (half_h - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - r
}

/// Distance to a segment.
fn segment(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (vx, vy) = (b.0 - a.0, b.1 - a.1);
    let len = vx * vx + vy * vy;
    let t = if len == 0.0 {
        0.0
    } else {
        (((px - a.0) * vx + (py - a.1) * vy) / len).clamp(0.0, 1.0)
    };
    ((px - a.0 - t * vx).powi(2) + (py - a.1 - t * vy).powi(2)).sqrt()
}

/// One stroke or fill of an icon, in grid units.
enum Mark {
    Line(&'static [(f32, f32)]),
    Closed(&'static [(f32, f32)]),
    Box(f32, f32, f32, f32, f32),
    Dot(f32, f32, f32),
    Arc(f32, f32, f32, f32, f32),
}

fn marks(icon: Icon) -> &'static [Mark] {
    use Mark::*;
    match icon {
        Icon::FullScreen => &[
            Line(&[(3.0, 7.5), (3.0, 3.0), (7.5, 3.0)]),
            Line(&[(12.5, 3.0), (17.0, 3.0), (17.0, 7.5)]),
            Line(&[(17.0, 12.5), (17.0, 17.0), (12.5, 17.0)]),
            Line(&[(7.5, 17.0), (3.0, 17.0), (3.0, 12.5)]),
        ],
        Icon::ExitFullScreen => &[
            Line(&[(3.0, 7.5), (7.5, 7.5), (7.5, 3.0)]),
            Line(&[(12.5, 3.0), (12.5, 7.5), (17.0, 7.5)]),
            Line(&[(17.0, 12.5), (12.5, 12.5), (12.5, 17.0)]),
            Line(&[(7.5, 17.0), (7.5, 12.5), (3.0, 12.5)]),
        ],
        Icon::Keyboard => &[
            Box(2.0, 5.0, 18.0, 15.0, 2.0),
            Dot(5.5, 8.5, 0.8),
            Dot(8.5, 8.5, 0.8),
            Dot(11.5, 8.5, 0.8),
            Dot(14.5, 8.5, 0.8),
            Line(&[(6.5, 12.0), (13.5, 12.0)]),
        ],
        Icon::Sound => &[
            Closed(&[
                (3.0, 8.0),
                (6.0, 8.0),
                (10.0, 4.5),
                (10.0, 15.5),
                (6.0, 12.0),
                (3.0, 12.0),
            ]),
            Arc(10.0, 10.0, 3.5, -45.0, 45.0),
            Arc(10.0, 10.0, 6.5, -45.0, 45.0),
        ],
        Icon::SoundOff => &[
            Closed(&[
                (3.0, 8.0),
                (6.0, 8.0),
                (10.0, 4.5),
                (10.0, 15.5),
                (6.0, 12.0),
                (3.0, 12.0),
            ]),
            Line(&[(13.0, 7.5), (18.0, 12.5)]),
            Line(&[(18.0, 7.5), (13.0, 12.5)]),
        ],
        Icon::Link => &[
            Box(2.5, 7.0, 11.0, 13.0, 3.0),
            Box(9.0, 7.0, 17.5, 13.0, 3.0),
        ],
        Icon::Controller => &[
            Box(2.0, 6.0, 18.0, 15.0, 4.5),
            Line(&[(6.5, 8.75), (6.5, 12.25)]),
            Line(&[(4.75, 10.5), (8.25, 10.5)]),
            Dot(13.0, 9.5, 0.9),
            Dot(15.0, 11.5, 0.9),
        ],
        // A pulse line: the Meter beside it is the bars.
        Icon::Statistics => &[Line(&[
            (2.0, 10.5),
            (6.0, 10.5),
            (8.0, 5.0),
            (11.5, 15.5),
            (13.5, 10.5),
            (18.0, 10.5),
        ])],
        Icon::More => &[
            Dot(5.0, 10.0, 1.3),
            Dot(10.0, 10.0, 1.3),
            Dot(15.0, 10.0, 1.3),
        ],
        Icon::Leave => &[
            Line(&[
                (8.0, 3.5),
                (4.5, 3.5),
                (3.5, 4.5),
                (3.5, 15.5),
                (4.5, 16.5),
                (8.0, 16.5),
            ]),
            Line(&[(8.0, 10.0), (17.0, 10.0)]),
            Line(&[(13.5, 6.5), (17.0, 10.0), (13.5, 13.5)]),
        ],
        // Both screens wider than tall, on one desk line: a small
        // screen on its own stem read as a wineglass at 16 pixels.
        Icon::Monitors => &[
            Box(1.5, 3.5, 11.5, 11.0, 1.5),
            Box(13.0, 6.5, 18.5, 11.0, 1.25),
            Line(&[(6.5, 11.0), (6.5, 15.5)]),
            Line(&[(15.75, 11.0), (15.75, 15.5)]),
            Line(&[(2.5, 15.5), (17.5, 15.5)]),
        ],
        Icon::Check => &[Line(&[(4.5, 10.5), (8.0, 14.0), (15.5, 6.0)])],
        Icon::Close => &[
            Line(&[(5.0, 5.0), (15.0, 15.0)]),
            Line(&[(15.0, 5.0), (5.0, 15.0)]),
        ],
        Icon::Copy => &[
            Box(7.0, 7.0, 16.5, 16.5, 2.0),
            Line(&[
                (4.0, 12.5),
                (3.5, 12.5),
                (3.5, 3.5),
                (12.5, 3.5),
                (12.5, 4.0),
            ]),
        ],
        // Two sliders, each line broken by its ring.
        Icon::Picture => &[
            Line(&[(3.0, 6.5), (9.0, 6.5)]),
            Line(&[(13.0, 6.5), (17.0, 6.5)]),
            Line(&[(3.0, 13.5), (6.0, 13.5)]),
            Line(&[(10.0, 13.5), (17.0, 13.5)]),
            Arc(11.0, 6.5, 2.0, 0.0, 360.0),
            Arc(8.0, 13.5, 2.0, 0.0, 360.0),
        ],
        // A dial's upper half on its base line, the needle low, toward
        // the left.
        Icon::Gauge => &[
            Arc(10.0, 14.0, 7.5, 180.0, 360.0),
            Line(&[(2.5, 14.0), (17.5, 14.0)]),
            Line(&[(10.0, 14.0), (6.0, 10.5)]),
        ],
    }
}

/// An icon's coverage at a point, in grid units, with a stroke of `half`
/// (half its width) in grid units too.
fn icon_cover(icon: Icon, x: f32, y: f32, half: f32, aa: f32) -> f32 {
    let mut d = f32::INFINITY;
    let mut fill = 0.0f32;
    let polyline = |pts: &[(f32, f32)], closed: bool| {
        let mut best = f32::INFINITY;
        for w in pts.windows(2) {
            best = best.min(segment(x, y, w[0], w[1]));
        }
        if closed && pts.len() > 2 {
            best = best.min(segment(x, y, pts[pts.len() - 1], pts[0]));
        }
        best
    };
    for m in marks(icon) {
        match m {
            Mark::Line(pts) => d = d.min(polyline(pts, false)),
            Mark::Closed(pts) => d = d.min(polyline(pts, true)),
            Mark::Box(x0, y0, x1, y1, r) => {
                let s = rounded_box(
                    x - (x0 + x1) / 2.0,
                    y - (y0 + y1) / 2.0,
                    (x1 - x0) / 2.0,
                    (y1 - y0) / 2.0,
                    *r,
                );
                d = d.min(s.abs());
            }
            Mark::Dot(cx, cy, r) => {
                let s = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r;
                fill = fill.max(0.5 - s / aa);
            }
            Mark::Arc(cx, cy, r, from, to) => {
                let n = 12;
                let mut best = f32::INFINITY;
                let at = |i: usize| {
                    let a = (from + (to - from) * i as f32 / n as f32).to_radians();
                    (cx + r * a.cos(), cy + r * a.sin())
                };
                for i in 0..n {
                    best = best.min(segment(x, y, at(i), at(i + 1)));
                }
                d = d.min(best);
            }
        }
    }
    (0.5 - (d - half) / aa).max(fill)
}

impl Painter<'_> {
    fn shape(
        &mut self,
        key: &str,
        x: f32,
        y: f32,
        color: [u8; 4],
        draw: impl FnOnce() -> (usize, usize, Vec<u8>),
    ) {
        let renderer = self.renderer;
        let (color, y) = (self.faded(color), y + self.dy.round());
        if let Some(t) = self.cache.shape(renderer, key, draw) {
            t.draw(renderer, x, y, color);
        }
    }

    /// A rounded rectangle, filled.
    pub fn round_rect(&mut self, r: Rect, radius: f32, color: [u8; 4]) {
        let (w, h) = (r.w.round().max(1.0) as usize, r.h.round().max(1.0) as usize);
        let rad = radius.min(r.w / 2.0).min(r.h / 2.0);
        let unit = self.scale;
        let key = format!("rr {w} {h} {rad:.1} {unit:.2}");
        self.shape(&key, r.x.round(), r.y.round(), color, || {
            mask(w, h, |x, y| {
                0.5 - brand::corner::distance(
                    x - w as f32 / 2.0,
                    y - h as f32 / 2.0,
                    w as f32 / 2.0,
                    h as f32 / 2.0,
                    rad,
                    unit,
                )
            })
        });
    }

    /// A rounded rectangle's border, `t` thick, inside it.
    pub fn round_border(&mut self, r: Rect, radius: f32, t: f32, color: [u8; 4]) {
        let (w, h) = (r.w.round().max(1.0) as usize, r.h.round().max(1.0) as usize);
        let rad = radius.min(r.w / 2.0).min(r.h / 2.0);
        let unit = self.scale;
        let key = format!("rb {w} {h} {rad:.1} {t:.1} {unit:.2}");
        self.shape(&key, r.x.round(), r.y.round(), color, || {
            mask(w, h, |x, y| {
                let d = brand::corner::distance(
                    x - w as f32 / 2.0,
                    y - h as f32 / 2.0,
                    w as f32 / 2.0,
                    h as f32 / 2.0,
                    rad,
                    unit,
                );
                // Inside the edge, `t` deep.
                (0.5 - d).min(0.5 + d + t)
            })
        });
    }

    /// A filled circle centered at `cx`, `cy`.
    pub fn circle(&mut self, cx: f32, cy: f32, radius: f32, color: [u8; 4]) {
        let side = (radius * 2.0).ceil() as usize + 2;
        let key = format!("c {side} {radius:.2}");
        let x = (cx - side as f32 / 2.0).round();
        let y = (cy - side as f32 / 2.0).round();
        self.shape(&key, x, y, color, || {
            let c = side as f32 / 2.0;
            mask(side, side, |x, y| {
                0.5 - (((x - c).powi(2) + (y - c).powi(2)).sqrt() - radius)
            })
        });
    }

    /// An icon, `side` pixels square, with its top left at `x`, `y`.
    pub fn icon(&mut self, icon: Icon, x: f32, y: f32, side: f32, color: [u8; 4]) {
        let n = side.round().max(4.0) as usize;
        let key = format!("i {icon:?} {n}");
        self.shape(&key, x.round(), y.round(), color, || {
            let unit = n as f32 / 20.0;
            let half = brand::size::ICON_STROKE * unit.max(0.8) / 2.0 / unit;
            mask(n, n, |px, py| {
                icon_cover(icon, px / unit, py / unit, half, 1.0 / unit)
            })
        });
    }

    /// Text in a kit style; returns its width.
    pub fn say(&mut self, text: &str, style: Style, x: f32, y: f32, color: [u8; 4]) -> f32 {
        let px = self.px(style.size);
        let renderer = self.renderer;
        let width = self.font.width_in(style.face, text, px);
        // `y` is the top of the line's box: the glyphs sit in its middle,
        // as every platform sets a line, so the caps of the kit's face are
        // on the box's middle line.
        let leading = (self.line_of(style) - self.font.glyph_height(style.face, px)) / 2.0;
        let (color, y) = (self.faded(color), (y + leading).round() + self.dy);
        if let Some(t) = self.cache.get_in(renderer, self.font, style.face, text, px) {
            t.draw(renderer, x, y, color);
        }
        width
    }

    /// `text` in lines no wider than `max` output pixels, in `style`.
    pub fn wrap(&self, text: &str, style: Style, max: f32) -> Vec<String> {
        self.font
            .wrap_in(style.face, text, self.px(style.size), max)
    }

    pub fn width_of(&self, text: &str, style: Style) -> f32 {
        self.font.width_in(style.face, text, self.px(style.size))
    }

    /// The height a line of `style` takes.
    pub fn line_of(&self, style: Style) -> f32 {
        self.px(style.line)
    }

    /// The kit's spinner, `side` square (18 points), centered at `cx`,
    /// `cy`: the track in the border color and an arc going round once a
    /// second (once in three with reduced motion), in 24 cached steps. The
    /// one thing that loops.
    pub fn spinner(&mut self, cx: f32, cy: f32, side: f32, color: [u8; 4]) {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        const STEPS: u32 = 24;
        let t = START
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_secs_f64();
        let step = (pace_viewer::motion::spinner_turns(t) * STEPS as f32) as u32 % STEPS;
        let n = side.round().max(4.0) as usize;
        let half = self.px(brand::size::ICON_STROKE).max(1.0) / 2.0;
        let r = n as f32 / 2.0 - half;
        let (x, y) = ((cx - n as f32 / 2.0).round(), (cy - n as f32 / 2.0).round());
        let ring = move |from: f32, len: f32| {
            let c = n as f32 / 2.0;
            mask(n, n, move |px, py| {
                let (dx, dy) = (px - c, py - c);
                let d = ((dx * dx + dy * dy).sqrt() - r).abs();
                let mut a = dy.atan2(dx) - from;
                a = a.rem_euclid(std::f32::consts::TAU);
                if a > len {
                    return 0.0;
                }
                0.5 - (d - half)
            })
        };
        self.shape(
            &format!("spin-track {n}"),
            x,
            y,
            color::BORDER_STRONG,
            || ring(0.0, std::f32::consts::TAU),
        );
        let from = step as f32 / STEPS as f32 * std::f32::consts::TAU;
        self.shape(&format!("spin {n} {step}"), x, y, color, || ring(from, 1.7));
    }

    /// A lamp: the 8-point dot.
    pub fn lamp(&mut self, cx: f32, cy: f32, color: [u8; 4]) {
        let r = self.px(brand::size::LAMP) / 2.0;
        self.circle(cx, cy, r, color);
    }

    /// Key caps from `x`, centered on `cy`; inverted inside a tooltip.
    /// Returns their width.
    pub fn keys(&mut self, keys: &[&str], x: f32, cy: f32, inverted: bool) -> f32 {
        let h = self.px(brand::size::KEY_CAP);
        let pad = self.px(brand::space::S1);
        let gap = self.px(brand::space::S1);
        let edge = self.px(1.0).max(1.0);
        // Inside a tooltip the face is the tooltip's own color.
        let (face, line, fg) = if inverted {
            (
                color::TIP,
                [
                    color::TIP_TEXT[0],
                    color::TIP_TEXT[1],
                    color::TIP_TEXT[2],
                    90,
                ],
                color::TIP_TEXT,
            )
        } else {
            (color::SURFACE, color::BORDER_STRONG, color::TEXT)
        };
        let mut at = x;
        for (i, k) in keys.iter().enumerate() {
            if i > 0 {
                at += gap;
            }
            let w = (self.width_of(k, KEY) + pad * 2.0).max(h);
            let r = Rect {
                x: at,
                y: cy - h / 2.0,
                w,
                h,
            };
            let radius = self.px(brand::radius::KEY);
            // One outline, 1 point at the top and sides and 2 at the
            // bottom: the edge color under the face, the face set 2 up.
            self.round_rect(r, radius, line);
            self.round_rect(
                Rect {
                    x: r.x + edge,
                    y: r.y + edge,
                    w: r.w - edge * 2.0,
                    h: r.h - edge * 3.0,
                },
                (radius - edge).max(1.0),
                face,
            );
            let tw = self.width_of(k, KEY);
            let th = self.line_of(KEY);
            self.say(k, KEY, r.x + (w - tw) / 2.0, cy - th / 2.0 - edge / 2.0, fg);
            at += w;
        }
        at - x
    }

    /// How wide `keys` are as caps.
    pub fn keys_width(&self, keys: &[&str]) -> f32 {
        if keys.is_empty() {
            return 0.0;
        }
        let h = self.px(brand::size::KEY_CAP);
        let pad = self.px(brand::space::S1);
        keys.iter()
            .map(|k| (self.width_of(k, KEY) + pad * 2.0).max(h))
            .sum::<f32>()
            + self.px(brand::space::S1) * (keys.len() - 1) as f32
    }

    /// The Meter: four bars, 4 to 16 tall, `lit` of them lit: the text
    /// color at three and four (the lamp beside it is the one green),
    /// amber at two, red at one. Returns its width.
    pub fn meter(&mut self, lit: u8, x: f32, bottom: f32) -> f32 {
        let on = match lit {
            4 | 3 => color::TEXT,
            2 => color::WARNING,
            _ => color::DANGER,
        };
        let w = self.px(2.0).max(1.0);
        let gap = self.px(brand::space::S0_5).max(1.0);
        for i in 0..4u8 {
            let h = self.px(brand::space::S1 * (i + 1) as f32);
            self.round_rect(
                Rect {
                    x: x + i as f32 * (w + gap),
                    y: bottom - h,
                    w,
                    h,
                },
                w / 2.0,
                if i < lit { on } else { color::BORDER_STRONG },
            );
        }
        4.0 * w + 3.0 * gap
    }

    /// A tooltip under (or over) `anchor`: its name and key caps,
    /// inverted.
    pub fn tooltip(&mut self, anchor: Rect, name: &str, keys: &[&str], output: (f32, f32)) {
        let pad_x = self.px(brand::space::S2);
        let pad_y = self.px(brand::space::S1);
        let gap = self.px(brand::space::S2);
        let words = self.width_of(name, STATUS);
        let caps_w = self.keys_width(keys);
        let inner_h = self.line_of(STATUS).max(if keys.is_empty() {
            0.0
        } else {
            self.px(brand::size::KEY_CAP)
        });
        let w = pad_x * 2.0 + words + if keys.is_empty() { 0.0 } else { gap + caps_w };
        let h = pad_y * 2.0 + inner_h;
        let below = anchor.y + anchor.h + gap;
        let y = if below + h <= output.1 {
            below
        } else {
            anchor.y - gap - h
        };
        let x = (anchor.x + anchor.w / 2.0 - w / 2.0).clamp(gap, (output.0 - gap - w).max(gap));
        let r = Rect { x, y, w, h };
        self.round_rect(r, self.px(brand::radius::CONTROL), color::TIP);
        let cy = y + h / 2.0;
        self.say(
            name,
            STATUS,
            x + pad_x,
            cy - self.line_of(STATUS) / 2.0,
            color::TIP_TEXT,
        );
        if !keys.is_empty() {
            self.keys(keys, x + pad_x + words + gap, cy, true);
        }
    }

    /// A floating surface: the kit's dark theme has no shadow, only the
    /// strong border.
    pub fn float(&mut self, r: Rect, radius: f32, fill: [u8; 4]) {
        self.round_rect(r, radius, fill);
        self.round_border(r, radius, self.px(1.0).max(1.0), color::BORDER_STRONG);
    }
}

/// A button in the kit's style, for the not-live panel and the banner.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    /// No fill until the pointer is on it.
    Quiet,
}

impl Painter<'_> {
    /// How wide a button is, with room for what it says while busy.
    pub fn button_width(&self, label: &str, busy: Option<&str>) -> f32 {
        let pad = self.px(brand::space::S4);
        let busy_w = busy.map_or(0.0, |b| {
            self.width_of(b, STRONG) + self.px(brand::size::ICON + brand::space::S2)
        });
        self.width_of(label, STRONG).max(busy_w) + pad * 2.0
    }

    /// Draws a button; returns its rectangle. `focused` shows the ring.
    /// `busy` is what it says while it works, beside a spinner, and while
    /// it does it takes no press (the caller ignores it).
    #[allow(clippy::too_many_arguments)]
    pub fn button(
        &mut self,
        label: &str,
        kind: Kind,
        x: f32,
        y: f32,
        hover: bool,
        focused: bool,
        busy: Option<(&str, bool)>,
    ) -> Rect {
        let h = self.px(brand::COMFORTABLE.control);
        let pad = self.px(brand::space::S4);
        let w = self.button_width(label, busy.map(|(b, _)| b));
        let working = busy.is_some_and(|(_, on)| on);
        let hover = hover && !working;
        let r = Rect { x, y, w, h };
        let radius = self.px(brand::radius::CONTROL);
        match kind {
            Kind::Primary => {
                let accent = pace_brand::Accent::Ink.colors(true);
                let fill = if hover {
                    rgba(accent.accent_hover)
                } else {
                    color::ACCENT
                };
                self.round_rect(r, radius, fill);
            }
            Kind::Secondary => {
                self.round_rect(r, radius, if hover { color::HOVER } else { color::SURFACE });
                self.round_border(r, radius, self.px(1.0).max(1.0), color::BORDER_STRONG);
            }
            Kind::Quiet if hover => self.round_rect(r, radius, color::HOVER),
            Kind::Quiet => {}
        }
        let fg = if kind == Kind::Primary {
            color::ON_ACCENT
        } else {
            color::TEXT
        };
        let lh = self.line_of(STRONG);
        match busy {
            Some((saying, true)) => {
                let side = self.px(brand::size::ICON);
                self.spinner(x + pad + side / 2.0, y + h / 2.0, side, fg);
                let at = x + pad + side + self.px(brand::space::S2);
                self.say(saying, STRONG, at, y + (h - lh) / 2.0, fg);
            }
            _ => {
                self.say(label, STRONG, x + pad, y + (h - lh) / 2.0, fg);
            }
        }
        if focused {
            self.focus_ring(r, radius);
        }
        r
    }

    /// How tall the small Copy button is.
    pub fn copy_height(&self) -> f32 {
        self.px(brand::size::CONTROL_INLINE)
    }

    /// The small Copy button the apps have (Quiet, the Copy icon and
    /// `name`), its words starting at `x`: while `copied` it reads Copied,
    /// with a check. Returns its rectangle.
    pub fn copy_button(
        &mut self,
        name: &str,
        x: f32,
        y: f32,
        copied: bool,
        hover: bool,
        focused: bool,
    ) -> Rect {
        let words = pace_client::for_ai_words();
        let label = if copied { &words.copied } else { name };
        let (pad, gap) = (self.px(brand::space::S2), self.px(brand::space::S2));
        let side = self.px(brand::size::ICON * 0.875);
        let h = self.copy_height();
        let r = Rect {
            x: x - pad,
            y,
            w: pad * 2.0 + side + gap + self.width_of(label, LABEL),
            h,
        };
        let radius = self.px(brand::radius::CONTROL);
        if hover {
            self.round_rect(r, radius, color::HOVER);
        }
        let icon = if copied { Icon::Check } else { Icon::Copy };
        self.icon(icon, x, y + (h - side) / 2.0, side, color::TEXT);
        let lh = self.line_of(LABEL);
        self.say(
            label,
            LABEL,
            x + side + gap,
            y + (h - lh) / 2.0,
            color::TEXT,
        );
        if focused {
            self.focus_ring(r, radius);
        }
        r
    }

    /// The focus ring: 2 points, 2 away, in the accent.
    pub fn focus_ring(&mut self, r: Rect, radius: f32) {
        let off = self.px(brand::size::FOCUS_OFFSET);
        let t = self.px(brand::size::FOCUS_RING).max(1.0);
        let ring = Rect {
            x: r.x - off - t,
            y: r.y - off - t,
            w: r.w + 2.0 * (off + t),
            h: r.h + 2.0 * (off + t),
        };
        self.round_border(ring, radius + off + t, t, color::ACCENT);
    }
}
