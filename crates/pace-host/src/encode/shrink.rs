//! Scaling the picture down before it is encoded, when the encoder makes a
//! smaller picture than the capture hands it (`EncoderConfig::source`).
//!
//! Every scaler uses the same box filter: picture pixel `k` across is the
//! average of source pixels `k * S / N` up to `(k + 1) * S / N` (integer
//! division, `S` source pixels to `N` picture pixels), and the same down.
//! The boxes tile the source, so text keeps its weight at any ratio and a
//! changed rectangle of the source maps to a changed rectangle of the
//! picture (`span`). GPU encoders run it there (a CUDA kernel for NVENC on
//! Linux, a shader on Windows; VA-API's video processor uses its own
//! filter); `Shrink` runs it on the CPU, for OpenH264 and for a GPU
//! encoder whose own scaler would not start.

use super::Rect;
use anyhow::ensure;

/// The picture pixels, `start..end` along one side of `out`, whose boxes
/// reach into source pixels `a..b` of `size`. `out` is at most `size`.
pub fn span(a: u32, b: u32, size: u32, out: u32) -> (u32, u32) {
    let (size, n) = (size.max(1) as u64, out as u64);
    // Box k ends at floor((k + 1) * size / n), which is past `a` from
    // k = ceil((a + 1) * n / size) - 1 on; it starts before `b` up to
    // k = ceil(b * n / size) - 1.
    let start = ((a as u64 + 1) * n).div_ceil(size).saturating_sub(1);
    let end = (b as u64 * n).div_ceil(size).min(n);
    (start as u32, end.max(start) as u32)
}

/// `rect` of a `source`-sized picture, as the rectangle of the `out`-sized
/// picture it changes.
pub fn scaled_rect(rect: Rect, source: (u32, u32), out: (u32, u32)) -> Rect {
    let (x0, x1) = span(rect.x, rect.x + rect.width, source.0, out.0);
    let (y0, y1) = span(rect.y, rect.y + rect.height, source.1, out.1);
    Rect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    }
}

/// The box filter on the CPU: keeps the source (a box can reach past the
/// rectangle that changed) and the scaled picture, and scales only what
/// changed. Nothing is allocated after `new`.
pub struct Shrink {
    source: (u32, u32),
    out: (u32, u32),
    /// The source as last handed over, BGRX, `source.0 * 4` bytes a row.
    mirror: Vec<u8>,
    /// The scaled picture, BGRX, `out.0 * 4` bytes a row.
    frame: Vec<u8>,
    /// For each picture column (row), the source columns (rows) its box
    /// covers, start and end.
    xs: Vec<(u32, u32)>,
    ys: Vec<(u32, u32)>,
    /// Each picture column's box sum while a row is added up, one set a
    /// thread.
    sums: Vec<Vec<[u32; 4]>>,
    /// One over each picture column's box width.
    inv: Vec<f32>,
}

impl Shrink {
    /// Scales a `source`-sized picture down to `out` (no larger, even
    /// sides). A larger `out` is refused: its boxes would share source
    /// rows, which the bands that scale in parallel do not allow for.
    pub fn new(source: (u32, u32), out: (u32, u32)) -> anyhow::Result<Self> {
        ensure!(
            out.0 > 0 && out.1 > 0 && out.0 <= source.0 && out.1 <= source.1,
            "a {}x{} picture cannot be scaled to {}x{}: only down",
            source.0,
            source.1,
            out.0,
            out.1
        );
        let boxes = |size: u32, n: u32| -> Vec<(u32, u32)> {
            (0..n as u64)
                .map(|k| {
                    let (size, n) = (size as u64, n as u64);
                    let start = (k * size / n) as u32;
                    (start, ((((k + 1) * size) / n) as u32).max(start + 1))
                })
                .collect()
        };
        let xs = boxes(source.0, out.0);
        Ok(Self {
            source,
            out,
            inv: xs.iter().map(|&(a, b)| 1.0 / (b - a) as f32).collect(),
            mirror: vec![0; source.0 as usize * source.1 as usize * 4],
            frame: vec![0; out.0 as usize * out.1 as usize * 4],
            xs,
            ys: boxes(source.1, out.1),
            sums: vec![vec![[0; 4]; out.0 as usize]; THREADS],
        })
    }

    /// Takes `rect` of the source as changed (`pixels` holds its rows of
    /// packed BGRX, `stride` bytes apart) and returns the part of the
    /// scaled picture that changed, with its pixels.
    pub fn put(
        &mut self,
        pixels: &[u8],
        stride: usize,
        rect: Rect,
    ) -> anyhow::Result<Option<crate::platform::Grab<'_>>> {
        ensure!(
            rect.width > 0
                && rect.height > 0
                && rect.x + rect.width <= self.source.0
                && rect.y + rect.height <= self.source.1,
            "upload rectangle {}x{} at {},{} is outside the frame",
            rect.width,
            rect.height,
            rect.x,
            rect.y
        );
        let len = rect.width as usize * 4;
        let needed = stride * (rect.height as usize - 1) + len;
        ensure!(
            pixels.len() >= needed && stride >= len,
            "{} bytes is too few for a {}x{} upload",
            pixels.len(),
            rect.width,
            rect.height
        );
        let r = scaled_rect(rect, self.source, self.out);
        if r.width == 0 || r.height == 0 {
            return Ok(None);
        }
        self.scale(r, pixels, stride, rect);
        let fstride = self.out.0 as usize * 4;
        let start = r.y as usize * fstride + r.x as usize * 4;
        let end = (r.y + r.height - 1) as usize * fstride + (r.x + r.width) as usize * 4;
        Ok(Some(crate::platform::Grab {
            rect: r,
            pixels: &self.frame[start..end],
            stride: fstride,
        }))
    }

    /// Copies `rect` (`pixels`, `stride` bytes a row) into the mirror and
    /// draws picture rectangle `r` from it. A large change (a whole screen
    /// of video) is cut into bands of picture rows drawn on several
    /// threads; each band's source rows and picture rows are its own.
    fn scale(&mut self, r: Rect, pixels: &[u8], stride: usize, rect: Rect) {
        let mstride = self.source.0 as usize * 4;
        let fstride = self.out.0 as usize * 4;
        let span = r.x as usize..(r.x + r.width) as usize;
        let parts = if r.width as u64 * r.height as u64 >= PARALLEL_FROM {
            self.sums.len().min(r.height as usize)
        } else {
            1
        };
        let ys = &self.ys;
        // Picture rows of each band, and the source rows their boxes read.
        let row = |k: usize| r.y + (r.height as u64 * k as u64 / parts as u64) as u32;
        let first_source = ys[r.y as usize].0 as usize;
        let mut mirror = &mut self.mirror[first_source * mstride..];
        let mut frame = &mut self.frame[r.y as usize * fstride..];
        let mut bands: [Option<Band>; THREADS] = Default::default();
        for (k, (band, sums)) in bands.iter_mut().zip(&mut self.sums).take(parts).enumerate() {
            let (top, bottom) = (row(k), row(k + 1));
            let source_rows = (ys[bottom as usize - 1].1 - ys[top as usize].0) as usize;
            let (m, rest) = std::mem::take(&mut mirror).split_at_mut(source_rows * mstride);
            let (f, after) =
                std::mem::take(&mut frame).split_at_mut((bottom - top) as usize * fstride);
            (mirror, frame) = (rest, after);
            *band = Some(Band {
                rows: top..bottom,
                mirror: m,
                frame: f,
                sums: &mut sums[..span.len()],
            });
        }
        let job = Job {
            ys,
            xs: &self.xs[span.clone()],
            inv: &self.inv[span.clone()],
            span,
            mstride,
            fstride,
            pixels,
            stride,
            rect,
        };
        let [first, rest @ ..] = &mut bands;
        std::thread::scope(|scope| {
            for band in rest.iter_mut().filter_map(Option::take) {
                let job = &job;
                scope.spawn(move || job.draw(band));
            }
            if let Some(band) = first.take() {
                job.draw(band);
            }
        });
    }
}

/// Changes of at least this many picture pixels are drawn on `THREADS`
/// threads: a whole screen, not a line of typing.
const PARALLEL_FROM: u64 = 512 * 512;
const THREADS: usize = 4;

/// Picture rows to draw, with the mirror's rows their boxes read and the
/// picture's rows, each starting at the band's first.
struct Band<'a> {
    rows: std::ops::Range<u32>,
    mirror: &'a mut [u8],
    frame: &'a mut [u8],
    sums: &'a mut [[u32; 4]],
}

/// What every band of one change shares.
struct Job<'a> {
    ys: &'a [(u32, u32)],
    xs: &'a [(u32, u32)],
    inv: &'a [f32],
    span: std::ops::Range<usize>,
    mstride: usize,
    fstride: usize,
    pixels: &'a [u8],
    stride: usize,
    rect: Rect,
}

impl Job<'_> {
    /// Each picture row of the band: the source rows of its boxes copied
    /// in (so they are read from cache next), then each box summed and
    /// divided (`band`).
    fn draw(&self, b: Band) {
        let (mstride, fstride, rect) = (self.mstride, self.fstride, self.rect);
        let first = self.ys[b.rows.start as usize].0;
        let len = rect.width as usize * 4;
        for oy in b.rows.clone() {
            let (sy0, sy1) = self.ys[oy as usize];
            for y in sy0.max(rect.y)..sy1.min(rect.y + rect.height) {
                let at = (y - first) as usize * mstride + rect.x as usize * 4;
                b.mirror[at..at + len]
                    .copy_from_slice(&self.pixels[(y - rect.y) as usize * self.stride..][..len]);
            }
            let rows =
                &b.mirror[(sy0 - first) as usize * mstride..(sy1 - first) as usize * mstride];
            let line = &mut b.frame[(oy - b.rows.start) as usize * fstride..][..fstride];
            let out = line[self.span.start * 4..self.span.end * 4]
                .as_chunks_mut::<4>()
                .0;
            let per_row = 1.0 / (sy1 - sy0) as f32;
            #[cfg(target_arch = "x86_64")]
            // SAFETY: SSE2 is part of every x86-64 CPU.
            unsafe {
                band_sse2(rows, mstride, self.xs, self.inv, b.sums, out, per_row)
            };
            #[cfg(not(target_arch = "x86_64"))]
            band(rows, mstride, self.xs, self.inv, b.sums, out, per_row);
        }
    }
}

/// One picture row: `rows` are the source rows of its boxes, `mstride`
/// bytes apart; `xs` the boxes' columns and `inv` one over their widths.
/// `sums` holds a box's sum while it is added up.
#[cfg(not(target_arch = "x86_64"))]
fn band(
    rows: &[u8],
    mstride: usize,
    xs: &[(u32, u32)],
    inv: &[f32],
    sums: &mut [[u32; 4]],
    out: &mut [[u8; 4]],
    per_row: f32,
) {
    for (y, row) in rows.chunks_exact(mstride).enumerate() {
        for (s, &(a, b)) in sums.iter_mut().zip(xs) {
            if y == 0 {
                *s = [0; 4];
            }
            for p in row[a as usize * 4..b as usize * 4].as_chunks::<4>().0 {
                for c in 0..3 {
                    s[c] += p[c] as u32;
                }
            }
        }
    }
    for ((o, s), &w) in out.iter_mut().zip(sums.iter()).zip(inv) {
        let k = w * per_row;
        let avg = |v: u32| (v as f32 * k).round_ties_even() as u8;
        *o = [avg(s[0]), avg(s[1]), avg(s[2]), 255];
    }
}

/// `band`, four channels at once: one add a source pixel, and one multiply
/// a picture pixel (rounding halves to even, as the portable one does).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
fn band_sse2(
    rows: &[u8],
    mstride: usize,
    xs: &[(u32, u32)],
    inv: &[f32],
    sums: &mut [[u32; 4]],
    out: &mut [[u8; 4]],
    per_row: f32,
) {
    use std::arch::x86_64::*;
    let zero = _mm_setzero_si128();
    let load = |s: &[u32; 4]| _mm_set_epi32(s[3] as i32, s[2] as i32, s[1] as i32, s[0] as i32);
    for (y, row) in rows.chunks_exact(mstride).enumerate() {
        for (s, &(a, b)) in sums.iter_mut().zip(xs) {
            let mut v = if y == 0 { zero } else { load(s) };
            for p in row[a as usize * 4..b as usize * 4].as_chunks::<4>().0 {
                let px = _mm_cvtsi32_si128(i32::from_le_bytes(*p));
                v = _mm_add_epi32(v, _mm_unpacklo_epi16(_mm_unpacklo_epi8(px, zero), zero));
            }
            *s = [
                _mm_cvtsi128_si32(v) as u32,
                _mm_cvtsi128_si32(_mm_srli_si128::<4>(v)) as u32,
                _mm_cvtsi128_si32(_mm_srli_si128::<8>(v)) as u32,
                0,
            ];
        }
    }
    let alpha = _mm_set1_epi32(0xff00_0000u32 as i32);
    for ((o, s), &w) in out.iter_mut().zip(sums.iter()).zip(inv) {
        let k = _mm_set1_ps(w * per_row);
        let v = _mm_cvtps_epi32(_mm_mul_ps(_mm_cvtepi32_ps(load(s)), k));
        let p = _mm_packus_epi16(_mm_packs_epi32(v, v), v);
        *o = (_mm_cvtsi128_si32(_mm_or_si128(p, alpha)) as u32).to_le_bytes();
    }
}
