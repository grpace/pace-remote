//! Text for the viewer's own words: status, errors and the session bar.
//! The brand kit's fonts (`pace_brand::fonts`: Host Grotesk and Martian Mono,
//! SIL Open Font License 1.1), read by `skrifa` (the fontations project's
//! font reader, which egui uses too) and filled in by `ab_glyph_rasterizer`,
//! both in Rust, so no system font library is needed on any platform. A
//! string becomes a texture once and is drawn from there as often as
//! needed; so does each of the kit's shapes (`kit.rs`).

use ab_glyph_rasterizer::{Point, Rasterizer, point};
use sdl3::sys::everything as sys;
use skrifa::{
    FontRef, GlyphId, MetadataProvider as _,
    instance::{LocationRef, Size},
    metrics::{GlyphMetrics, Metrics},
    outline::{DrawSettings, OutlineGlyphCollection, OutlinePen},
};

/// Which of the kit's faces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    /// Host Grotesk Regular: sentences.
    Regular,
    /// Host Grotesk Medium: labels, buttons, the word beside a lamp.
    Medium,
    /// Host Grotesk SemiBold: a heading.
    SemiBold,
    /// Martian Mono: numbers that change, codes.
    Mono,
}

/// One face, read once. Everything is kept in the font's own units; a
/// size in pixels is the em's, as every other platform sizes text.
struct Typeface {
    font: FontRef<'static>,
    glyphs: GlyphMetrics<'static>,
    outlines: OutlineGlyphCollection<'static>,
    /// Above and below the baseline (descent is negative), and the gap
    /// between lines, in font units.
    ascent: f32,
    descent: f32,
    units_per_em: f32,
}

impl Typeface {
    fn new(data: &'static [u8]) -> Self {
        let font = FontRef::new(data).expect("the kit's fonts are valid TrueType files");
        let Metrics {
            ascent,
            descent,
            units_per_em,
            ..
        } = font.metrics(Size::unscaled(), LocationRef::default());
        Self {
            glyphs: font.glyph_metrics(Size::unscaled(), LocationRef::default()),
            outlines: font.outline_glyphs(),
            font,
            ascent,
            descent,
            units_per_em: f32::from(units_per_em),
        }
    }

    /// Pixels per font unit at `px`.
    fn scale(&self, px: f32) -> f32 {
        px / self.units_per_em
    }

    fn glyph(&self, c: char) -> GlyphId {
        self.font.charmap().map(c).unwrap_or(GlyphId::NOTDEF)
    }

    fn advance(&self, id: GlyphId) -> f32 {
        self.glyphs.advance_width(id).unwrap_or(0.0)
    }

    /// The glyph's outline in font units, y up, closed contours; empty for
    /// a space.
    fn outline(&self, id: GlyphId) -> Vec<Curve> {
        let mut pen = Pen::default();
        if let Some(glyph) = self.outlines.get(id) {
            let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
            if glyph.draw(settings, &mut pen).is_err() {
                return Vec::new();
            }
        }
        pen.curves
    }
}

enum Curve {
    Line(Point, Point),
    Quad(Point, Point, Point),
    Cubic(Point, Point, Point, Point),
}

/// Collects an outline as curves, closing each contour with a line back to
/// its start where it does not end there.
#[derive(Default)]
struct Pen {
    curves: Vec<Curve>,
    start: Point,
    last: Point,
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = point(x, y);
        self.last = self.start;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let to = point(x, y);
        self.curves.push(Curve::Line(self.last, to));
        self.last = to;
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let to = point(x, y);
        self.curves
            .push(Curve::Quad(self.last, point(cx0, cy0), to));
        self.last = to;
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let to = point(x, y);
        self.curves.push(Curve::Cubic(
            self.last,
            point(cx0, cy0),
            point(cx1, cy1),
            to,
        ));
        self.last = to;
    }
    fn close(&mut self) {
        if self.last != self.start {
            self.curves.push(Curve::Line(self.last, self.start));
        }
        self.last = self.start;
    }
}

pub struct Font {
    regular: Typeface,
    medium: Typeface,
    semibold: Typeface,
    mono: Typeface,
}

impl Font {
    pub fn new() -> Self {
        use pace_brand::fonts::*;
        Self {
            regular: Typeface::new(SANS_REGULAR),
            medium: Typeface::new(SANS_MEDIUM),
            semibold: Typeface::new(SANS_SEMIBOLD),
            mono: Typeface::new(MARTIAN_MONO_NARROW_REGULAR),
        }
    }

    fn face(&self, face: Face) -> &Typeface {
        match face {
            Face::Regular => &self.regular,
            Face::Medium => &self.medium,
            Face::SemiBold => &self.semibold,
            Face::Mono => &self.mono,
        }
    }

    /// Calls `each` with every glyph of `text` and where its pen position
    /// starts, and returns the line's width, all in pixels at `px`. The
    /// kit's fonts carry no `kern` table (their spacing is in GPOS, which
    /// takes a shaper), so glyphs simply follow their advances.
    fn walk(&self, face: Face, text: &str, px: f32, mut each: impl FnMut(GlyphId, f32)) -> f32 {
        let typeface = self.face(face);
        let scale = typeface.scale(px);
        let mut x = 0.0;
        for c in text.chars() {
            let id = typeface.glyph(c);
            each(id, x);
            x += typeface.advance(id) * scale;
        }
        x
    }

    pub fn width_in(&self, face: Face, text: &str, px: f32) -> f32 {
        self.walk(face, text, px, |_, _| {})
    }

    /// How tall a face's glyphs run at `px`, from its ascender to its
    /// descender: what a line's box centers.
    pub fn glyph_height(&self, face: Face, px: f32) -> f32 {
        let face = self.face(face);
        (face.ascent - face.descent) * face.scale(px)
    }

    /// Breaks `text` into lines no wider than `max` pixels, at spaces. A
    /// single word wider than that gets a line of its own.
    pub fn wrap_in(&self, face: Face, text: &str, px: f32, max: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let mut line = String::new();
            for word in paragraph.split(' ').filter(|w| !w.is_empty()) {
                let candidate = if line.is_empty() {
                    word.to_owned()
                } else {
                    format!("{line} {word}")
                };
                if line.is_empty() || self.width_in(face, &candidate, px) <= max {
                    line = candidate;
                } else {
                    lines.push(std::mem::replace(&mut line, word.to_owned()));
                }
            }
            lines.push(line);
        }
        lines
    }

    /// One line as straight-alpha RGBA: white, with the glyphs' coverage
    /// in alpha, so a texture made from it takes any color as a tint.
    fn rasterize(&self, face: Face, text: &str, px: f32) -> (usize, usize, Vec<u8>) {
        let typeface = self.face(face);
        let scale = typeface.scale(px);
        let ascent = typeface.ascent * scale;
        let width = self.width_in(face, text, px).ceil() as usize + 2;
        let height = (ascent - typeface.descent * scale).ceil() as usize + 1;
        let mut rgba = [255u8, 255, 255, 0].repeat(width * height);
        self.walk(face, text, px, |id, x| {
            let curves = typeface.outline(id);
            if curves.is_empty() {
                return; // a space
            }
            // The glyph's pixels: its outline at this size, flipped to
            // y down, with the pen at (1 + x, ascent) from the top left.
            let origin = point(1.0 + x, ascent);
            let place = |p: &Point| point(origin.x + p.x * scale, origin.y - p.y * scale);
            let (mut min, mut max) = (point(f32::MAX, f32::MAX), point(f32::MIN, f32::MIN));
            for curve in &curves {
                let points: &[Point] = match curve {
                    Curve::Line(a, b) => &[*a, *b],
                    Curve::Quad(a, b, c) => &[*a, *b, *c],
                    Curve::Cubic(a, b, c, d) => &[*a, *b, *c, *d],
                };
                for p in points.iter().map(place) {
                    min = point(min.x.min(p.x), min.y.min(p.y));
                    max = point(max.x.max(p.x), max.y.max(p.y));
                }
            }
            let (left, top) = (min.x.floor(), min.y.floor());
            let w = (max.x.ceil() - left) as usize;
            let h = (max.y.ceil() - top) as usize;
            if w == 0 || h == 0 {
                return;
            }
            let at = |p: &Point| {
                let p = place(p);
                point(p.x - left, p.y - top)
            };
            let mut raster = Rasterizer::new(w, h);
            for curve in &curves {
                match curve {
                    Curve::Line(a, b) => raster.draw_line(at(a), at(b)),
                    Curve::Quad(a, b, c) => raster.draw_quad(at(a), at(b), at(c)),
                    Curve::Cubic(a, b, c, d) => raster.draw_cubic(at(a), at(b), at(c), at(d)),
                }
            }
            raster.for_each_pixel_2d(|gx, gy, coverage| {
                let x = left as i64 + gx as i64;
                let y = top as i64 + gy as i64;
                if (0..width as i64).contains(&x) && (0..height as i64).contains(&y) {
                    let alpha = &mut rgba[(y as usize * width + x as usize) * 4 + 3];
                    *alpha = (*alpha).max((coverage.clamp(0.0, 1.0) * 255.0).round() as u8);
                }
            });
        });
        (width, height, rgba)
    }
}

/// A line of text in a texture. White; tinted when drawn.
pub struct TextTexture {
    raw: *mut sys::SDL_Texture,
    pub width: f32,
    pub height: f32,
}

impl TextTexture {
    pub fn new(
        renderer: *mut sys::SDL_Renderer,
        font: &Font,
        face: Face,
        text: &str,
        px: f32,
    ) -> Option<Self> {
        let (width, height, rgba) = font.rasterize(face, text, px);
        Self::from_rgba(renderer, width, height, &rgba)
    }

    /// A texture from straight-alpha RGBA pixels: white with coverage in
    /// alpha, so it takes any color as a tint. For the kit's shapes.
    pub fn from_rgba(
        renderer: *mut sys::SDL_Renderer,
        width: usize,
        height: usize,
        rgba: &[u8],
    ) -> Option<Self> {
        if width == 0 || height == 0 || rgba.len() != width * height * 4 {
            return None;
        }
        // SAFETY: `renderer` is the live renderer, which outlives every
        // texture made from it (the caller drops these first). `rgba` holds
        // width x height pixels of 4 bytes, matching the pitch given.
        let raw = unsafe {
            let raw = sys::SDL_CreateTexture(
                renderer,
                sys::SDL_PIXELFORMAT_RGBA32,
                sys::SDL_TEXTUREACCESS_STATIC,
                width as i32,
                height as i32,
            );
            if raw.is_null() {
                return None;
            }
            sys::SDL_UpdateTexture(
                raw,
                std::ptr::null(),
                rgba.as_ptr().cast(),
                (width * 4) as i32,
            );
            sys::SDL_SetTextureBlendMode(raw, sys::SDL_BLENDMODE_BLEND);
            raw
        };
        Some(Self {
            raw,
            width: width as f32,
            height: height as f32,
        })
    }

    /// Draws the text with its top left corner at `x`, `y`, in `color`.
    pub fn draw(&self, renderer: *mut sys::SDL_Renderer, x: f32, y: f32, color: [u8; 4]) {
        let dst = sys::SDL_FRect {
            x: x.round(),
            y: y.round(),
            w: self.width,
            h: self.height,
        };
        // SAFETY: the texture belongs to `renderer`, and both are live.
        unsafe {
            sys::SDL_SetTextureColorMod(self.raw, color[0], color[1], color[2]);
            sys::SDL_SetTextureAlphaMod(self.raw, color[3]);
            sys::SDL_RenderTexture(renderer, self.raw, std::ptr::null(), &dst);
        }
    }
}

impl TextTexture {
    /// Draws the texture as it is (no tint) into `dst`, scaled to fit: for
    /// a picture that is not text, such as the host's pointer.
    pub fn draw_into(&self, renderer: *mut sys::SDL_Renderer, dst: &sys::SDL_FRect) {
        // SAFETY: the texture belongs to `renderer`, and both are live.
        unsafe {
            sys::SDL_SetTextureColorMod(self.raw, 255, 255, 255);
            sys::SDL_SetTextureAlphaMod(self.raw, 255);
            sys::SDL_RenderTexture(renderer, self.raw, std::ptr::null(), dst);
        }
    }
}

impl Drop for TextTexture {
    fn drop(&mut self) {
        // SAFETY: a texture this struct owns, destroyed only here, before
        // the renderer.
        unsafe { sys::SDL_DestroyTexture(self.raw) }
    }
}

/// Text textures by content and size. Each draw marks what it used; what
/// a draw did not use is freed after it, so a changing label never piles
/// up textures and a hidden overlay holds none.
#[derive(Default)]
pub struct TextCache {
    entries: Vec<Entry>,
    /// The kit's shapes, by a key that names the shape and its size.
    shapes: Vec<Entry>,
}

struct Entry {
    text: String,
    px: u32,
    face: Option<Face>,
    used: bool,
    texture: TextTexture,
}

impl TextCache {
    pub fn get_in(
        &mut self,
        renderer: *mut sys::SDL_Renderer,
        font: &Font,
        face: Face,
        text: &str,
        px: f32,
    ) -> Option<&TextTexture> {
        let key = (px * 4.0).round() as u32;
        let found = self
            .entries
            .iter()
            .position(|e| e.px == key && e.face == Some(face) && e.text == text);
        let index = match found {
            Some(i) => i,
            None => {
                let texture = TextTexture::new(renderer, font, face, text, px)?;
                self.entries.push(Entry {
                    text: text.to_owned(),
                    px: key,
                    face: Some(face),
                    used: false,
                    texture,
                });
                self.entries.len() - 1
            }
        };
        let entry = &mut self.entries[index];
        entry.used = true;
        Some(&entry.texture)
    }

    /// A shape's texture by its key, drawn by `draw` (width, height and
    /// RGBA) the first time.
    pub fn shape(
        &mut self,
        renderer: *mut sys::SDL_Renderer,
        key: &str,
        draw: impl FnOnce() -> (usize, usize, Vec<u8>),
    ) -> Option<&TextTexture> {
        let index = match self.shapes.iter().position(|e| e.text == key) {
            Some(i) => i,
            None => {
                let (w, h, rgba) = draw();
                let texture = TextTexture::from_rgba(renderer, w, h, &rgba)?;
                self.shapes.push(Entry {
                    text: key.to_owned(),
                    px: 0,
                    face: None,
                    used: false,
                    texture,
                });
                self.shapes.len() - 1
            }
        };
        let entry = &mut self.shapes[index];
        entry.used = true;
        Some(&entry.texture)
    }

    /// Frees what the last draw did not use, and starts the next count.
    pub fn sweep(&mut self) {
        for list in [&mut self.entries, &mut self.shapes] {
            list.retain(|e| e.used);
            for e in list.iter_mut() {
                e.used = false;
            }
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.shapes.clear();
    }
}
