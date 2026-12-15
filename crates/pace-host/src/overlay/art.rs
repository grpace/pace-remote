//! What an agent's mark looks like, drawn on the CPU into premultiplied
//! RGBA: the same pixels on every system, at any scale. Sizes are in
//! points, multiplied by `px` (pixels per point) as they are drawn.
//!
//! - **The outline** is the lamp's light (brand/README.md, "The Connected
//!   Mark"): a 2-point line of signal 400 with a darker signal 600 edge
//!   outside it, so it reads on white and on black, and its light falling
//!   softly inward. It is drawn in four strips along the edges, so the
//!   windows that carry it cover nothing in the middle.
//! - **The pointer** is a ring of the same green around the spot the agent
//!   last pointed at (the computer's own pointer is there too, above it),
//!   with the agent's name in a small dark pill beside it. A click sends a
//!   second ring out from it once.
//! - **The chip** is a dark pill: the lamp, "<Agent> is using this
//!   computer", and Stop.

use pace_brand::{Rgba, graphite, signal};
use tiny_skia::{
    Color, FillRule, LineCap, Paint, Path, PathBuilder, Pixmap, Rect, Stroke, Transform,
};

/// How far the outline's light reaches in, with its line: the strips'
/// thickness, in points.
pub const OUTLINE_REACH: f32 = 14.0;
const LINE: f32 = 2.0;
const EDGE: f32 = 1.0;
/// The ring's radius, and how far a click's ring goes.
const RING: f32 = 11.0;
const CLICK_RING: f32 = 24.0;
/// The name pill beside the pointer: where it starts, from the spot.
const NAME_AT: f32 = 16.0;
const NAME_HEIGHT: f32 = 22.0;
const NAME_PAD: f32 = 8.0;
const NAME_SIZE: f32 = 13.0;
/// The chip.
pub const CHIP_HEIGHT: f32 = 40.0;
const CHIP_PAD: f32 = 6.0;
const CHIP_TEXT: f32 = 14.0;
const LAMP: f32 = 8.0;
const BUTTON_HEIGHT: f32 = 28.0;
const BUTTON_PAD: f32 = 12.0;
const BUTTON_TEXT: f32 = 13.0;
/// What the pointer's piece reaches around the spot on each side.
pub const POINTER_REACH: f32 = CLICK_RING + 2.0;

fn color(c: Rgba) -> Color {
    Color::from_rgba8(c.0, c.1, c.2, c.3)
}

fn paint(c: Rgba) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color(c));
    p.anti_alias = true;
    p
}

/// A rounded rectangle; `r` 0 for square corners.
fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    if r <= 0.0 {
        return Some(PathBuilder::from_rect(Rect::from_xywh(x, y, w, h)?));
    }
    // A quarter circle's control points, as a cubic.
    let k = r * 0.552_284_8;
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(x + w - r, y);
    p.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    p.line_to(x + w, y + h - r);
    p.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    p.line_to(x + r, y + h);
    p.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    p.close();
    p.finish()
}

/// The kit's face, as the mark sets its words: Host Grotesk Medium, for
/// labels and statuses.
pub struct Faces {
    medium: ab_glyph::FontRef<'static>,
}

#[derive(Clone, Copy)]
pub enum Weight {
    Medium,
}

impl Faces {
    pub fn new() -> Option<Self> {
        Some(Self {
            medium: ab_glyph::FontRef::try_from_slice(pace_brand::fonts::SANS_MEDIUM).ok()?,
        })
    }

    fn face(&self, weight: Weight) -> &ab_glyph::FontRef<'static> {
        match weight {
            Weight::Medium => &self.medium,
        }
    }

    /// How wide `text` is at `size` pixels.
    pub fn width(&self, text: &str, size: f32, weight: Weight) -> f32 {
        use ab_glyph::{Font, ScaleFont};
        let font = self.face(weight).as_scaled(size);
        let mut width = 0.0;
        let mut last = None;
        for c in text.chars() {
            let id = font.glyph_id(c);
            if let Some(last) = last {
                width += font.kern(last, id);
            }
            width += font.h_advance(id);
            last = Some(id);
        }
        width
    }

    /// Draws `text` at `size` pixels with its capitals centered on `mid`,
    /// starting at `x`.
    fn draw(
        &self,
        pixmap: &mut Pixmap,
        text: &str,
        (x, mid): (f32, f32),
        size: f32,
        weight: Weight,
        ink: Rgba,
    ) {
        use ab_glyph::{Font, ScaleFont, point};
        let face = self.face(weight);
        let font = face.as_scaled(size);
        // The kit's face centers its capitals in its em (brand/README.md,
        // "Notice and Banner"): the em's middle is the line's.
        let baseline = mid + (font.ascent() + font.descent()) / 2.0;
        let (w, h) = (pixmap.width() as i32, pixmap.height() as i32);
        let data = pixmap.data_mut();
        let mut pen = x;
        let mut last = None;
        for c in text.chars() {
            let id = font.glyph_id(c);
            if let Some(last) = last {
                pen += font.kern(last, id);
            }
            let glyph = id.with_scale_and_position(size, point(pen, baseline));
            pen += font.h_advance(id);
            last = Some(id);
            let Some(outlined) = face.outline_glyph(glyph) else {
                continue;
            };
            let bounds = outlined.px_bounds();
            outlined.draw(|gx, gy, coverage| {
                let px = bounds.min.x as i32 + gx as i32;
                let py = bounds.min.y as i32 + gy as i32;
                if px < 0 || py < 0 || px >= w || py >= h {
                    return;
                }
                let a = coverage.clamp(0.0, 1.0) * f32::from(ink.3) / 255.0;
                let i = (py * w + px) as usize * 4;
                // Source over, premultiplied.
                for (c, v) in [ink.0, ink.1, ink.2].into_iter().enumerate() {
                    let dst = f32::from(data[i + c]);
                    data[i + c] = (f32::from(v) * a + dst * (1.0 - a)).round() as u8;
                }
                let dst = f32::from(data[i + 3]);
                data[i + 3] = (255.0 * a + dst * (1.0 - a)).round() as u8;
            });
        }
    }
}

/// One strip of the outline around a region `region` pixels in size, the
/// strip's own corner `at` within it. `square` for a region that is a
/// whole monitor, whose corners are the screen's.
pub fn outline_strip(
    region: (f32, f32),
    at: (f32, f32),
    size: (u32, u32),
    px: f32,
    square: bool,
) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(size.0.max(1), size.1.max(1))?;
    let t = Transform::from_translate(-at.0, -at.1);
    let (w, h) = region;
    let radius = if square { 0.0 } else { 8.0 * px };
    // The light, falling inward from the line: thin rings of fading green.
    let reach = (OUTLINE_REACH - LINE - EDGE) * px;
    let steps = (reach / px.max(1.0)).ceil().max(1.0) as usize;
    for i in 0..steps {
        let d = (EDGE + LINE) * px + reach * (i as f32 + 0.5) / steps as f32;
        let f = 1.0 - (i as f32 + 0.5) / steps as f32;
        let alpha = 0.22 * f * f;
        let Some(ring) = rounded(d, d, w - 2.0 * d, h - 2.0 * d, (radius - d).max(0.0)) else {
            continue;
        };
        let stroke = Stroke {
            width: reach / steps as f32 + 0.5,
            ..Stroke::default()
        };
        pixmap.stroke_path(&ring, &paint(signal::S400.alpha(alpha)), &stroke, t, None);
    }
    // The darker edge, outside, so the line reads on a light screen.
    if let Some(edge) = rounded(
        EDGE * px / 2.0,
        EDGE * px / 2.0,
        w - EDGE * px,
        h - EDGE * px,
        radius,
    ) {
        let stroke = Stroke {
            width: EDGE * px,
            ..Stroke::default()
        };
        pixmap.stroke_path(&edge, &paint(signal::S600), &stroke, t, None);
    }
    let d = EDGE * px + LINE * px / 2.0;
    if let Some(line) = rounded(d, d, w - 2.0 * d, h - 2.0 * d, (radius - d).max(0.0)) {
        let stroke = Stroke {
            width: LINE * px,
            ..Stroke::default()
        };
        pixmap.stroke_path(&line, &paint(signal::S400), &stroke, t, None);
    }
    Some(pixmap)
}

/// The pointer's piece: its size in points, and where the spot is in it.
pub fn pointer_size(faces: &Faces, name: &str) -> ((f32, f32), (f32, f32)) {
    let label = faces.width(name, NAME_SIZE, Weight::Medium) + 2.0 * NAME_PAD;
    let w = POINTER_REACH + NAME_AT + label + 2.0;
    let h = POINTER_REACH + NAME_AT + NAME_HEIGHT + 2.0;
    ((w, h), (POINTER_REACH, POINTER_REACH))
}

/// The pointer: the ring at the spot, the agent's name beside it, and
/// `click` (0 to 1) of a click's ring on its way out. `fade` is its
/// opacity.
pub fn pointer(
    faces: &Faces,
    name: &str,
    px: f32,
    click: Option<f32>,
    fade: f32,
) -> Option<Pixmap> {
    let ((w, h), (cx, cy)) = pointer_size(faces, name);
    let mut pixmap = Pixmap::new((w * px).ceil() as u32, (h * px).ceil() as u32)?;
    let (cx, cy) = (cx * px, cy * px);
    let ring = |pixmap: &mut Pixmap, r: f32, width: f32, ink: Rgba| {
        if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
            let stroke = Stroke {
                width,
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint(ink), &stroke, Transform::identity(), None);
        }
    };
    if let Some(t) = click {
        // Out from the ring and gone, once, on the kit's one curve.
        let eased = 1.0 - (1.0 - t).powi(3);
        let r = (RING + (CLICK_RING - RING) * eased) * px;
        ring(
            &mut pixmap,
            r,
            2.0 * px,
            signal::S400.alpha(0.9 * (1.0 - eased) * fade),
        );
    }
    ring(
        &mut pixmap,
        RING * px,
        4.5 * px,
        graphite::G950.alpha(0.45 * fade),
    );
    ring(&mut pixmap, RING * px, 2.5 * px, signal::S400.alpha(fade));
    // The name, in a dark pill down and to the right.
    let label = faces.width(name, NAME_SIZE * px, Weight::Medium);
    let (x, y) = (cx + NAME_AT * px, cy + NAME_AT * px);
    let (pw, ph) = (label + 2.0 * NAME_PAD * px, NAME_HEIGHT * px);
    if let Some(pill) = rounded(x, y, pw, ph, ph / 2.0) {
        pixmap.fill_path(
            &pill,
            &paint(graphite::G900.alpha(0.92 * fade)),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        let stroke = Stroke {
            width: px,
            ..Stroke::default()
        };
        pixmap.stroke_path(
            &pill,
            &paint(graphite::G700.alpha(fade)),
            &stroke,
            Transform::identity(),
            None,
        );
    }
    faces.draw(
        &mut pixmap,
        name,
        (x + NAME_PAD * px, y + ph / 2.0),
        NAME_SIZE * px,
        Weight::Medium,
        graphite::G50.alpha(fade),
    );
    Some(pixmap)
}

/// The chip's size in points, and its Stop button's place in it.
pub fn chip_size(faces: &Faces, words: &str, stop: &str) -> ((f32, f32), [f32; 4]) {
    let text = faces.width(words, CHIP_TEXT, Weight::Medium);
    let button = faces.width(stop, BUTTON_TEXT, Weight::Medium) + 2.0 * BUTTON_PAD;
    // The lamp 16 in from the end, 8 to the words, 16 to the button.
    let w = 16.0 + LAMP + 8.0 + text + 16.0 + button + CHIP_PAD;
    let bx = w - CHIP_PAD - button;
    let by = (CHIP_HEIGHT - BUTTON_HEIGHT) / 2.0;
    ((w, CHIP_HEIGHT), [bx, by, bx + button, by + BUTTON_HEIGHT])
}

/// The chip: the lamp, its words and Stop, `hover` or `pressed`.
pub fn chip(
    faces: &Faces,
    words: &str,
    stop: &str,
    px: f32,
    hover: bool,
    pressed: bool,
) -> Option<Pixmap> {
    let ((w, h), button) = chip_size(faces, words, stop);
    let mut pixmap = Pixmap::new((w * px).ceil() as u32, (h * px).ceil() as u32)?;
    let id = Transform::identity();
    let line = Stroke {
        width: px,
        ..Stroke::default()
    };
    let half = px / 2.0;
    // A floating thing in the dark theme: the surface with the strong
    // border (brand/README.md, "Shape and Space").
    if let Some(pill) = rounded(half, half, w * px - px, h * px - px, (h * px - px) / 2.0) {
        pixmap.fill_path(
            &pill,
            &paint(graphite::G900.alpha(0.96)),
            FillRule::Winding,
            id,
            None,
        );
        pixmap.stroke_path(&pill, &paint(graphite::G700), &line, id, None);
    }
    if let Some(lamp) =
        PathBuilder::from_circle((16.0 + LAMP / 2.0) * px, h * px / 2.0, LAMP / 2.0 * px)
    {
        pixmap.fill_path(&lamp, &paint(signal::S400), FillRule::Winding, id, None);
    }
    faces.draw(
        &mut pixmap,
        words,
        ((16.0 + LAMP + 8.0) * px, h * px / 2.0),
        CHIP_TEXT * px,
        Weight::Medium,
        graphite::G50,
    );
    let [x0, y0, x1, y1] = button.map(|v| v * px);
    let fill = if pressed {
        graphite::G600
    } else if hover {
        graphite::G700
    } else {
        graphite::G800
    };
    if let Some(b) = rounded(
        x0 + half,
        y0 + half,
        x1 - x0 - px,
        y1 - y0 - px,
        (y1 - y0 - px) / 2.0,
    ) {
        pixmap.fill_path(&b, &paint(fill), FillRule::Winding, id, None);
        pixmap.stroke_path(&b, &paint(graphite::G600), &line, id, None);
    }
    faces.draw(
        &mut pixmap,
        stop,
        (x0 + BUTTON_PAD * px, (y0 + y1) / 2.0),
        BUTTON_TEXT * px,
        Weight::Medium,
        graphite::G50,
    );
    Some(pixmap)
}
