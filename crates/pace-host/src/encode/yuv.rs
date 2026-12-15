//! BGRX to I420 in system memory, for encoders that take YUV from the CPU.
//!
//! BT.709 matrix, limited range (luma 16 to 235, chroma 16 to 240), which
//! is what the stream's color tags declare and what the NVENC path
//! produces, so the viewer shows the same colors from either encoder.
//!
//! The picture persists between frames and only the uploaded rectangle is
//! converted. A chroma sample covers a 2x2 block of pixels, so a rectangle
//! with an odd edge shares blocks with pixels it does not cover. Those
//! pixels are read from a retained BGRX copy of the frame, which makes the
//! result exactly what converting the whole screen would give. The copy
//! costs memory (4 bytes a pixel) and one row copy per uploaded row, done
//! a row pair at a time so the conversion reads it straight from cache.
//! Keeping only the planes instead would need each neighbor's color back
//! from its luma and a shared chroma sample, which is lossy.

use super::Rect;

// Fixed point, 16 fractional bits. Luma: 219/255 of Kr, Kg, Kb (0.2126,
// 0.7152, 0.0722). The three sum to 219/255 exactly, so white is 235.
const YR: i32 = 11966;
const YG: i32 = 40254;
const YB: i32 = 4064;
const Y_OFFSET: i32 = (16 << 16) + (1 << 15);
// Chroma: 224/255 of the BT.709 color-difference weights. Each row sums to
// zero, so every gray has neutral chroma.
const UR: i32 = -6596;
const UG: i32 = -22189;
const UB: i32 = 28785;
const VR: i32 = 28784;
const VG: i32 = -26145;
const VB: i32 = -2639;
// Chroma is taken from the sum of four pixels: two more fractional bits.
const C_OFFSET: i32 = (128 << 18) + (1 << 17);

/// An I420 picture and the BGRX it was converted from.
pub struct I420Frame {
    width: usize,
    height: usize,
    bgrx: Vec<u8>,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    convert: Converter,
}

/// Converts one pair of rows: `top` and `bottom` are BGRX, 8 bytes per
/// chroma sample; the luma slices hold two samples per chroma sample.
type Converter = fn(&[u8], &[u8], &mut [u8], &mut [u8], &mut [u8], &mut [u8]);

impl I420Frame {
    /// A black picture. Both sides must be even, as 4:2:0 needs.
    pub fn new(width: u32, height: u32) -> anyhow::Result<Self> {
        anyhow::ensure!(
            width > 0 && height > 0 && width.is_multiple_of(2) && height.is_multiple_of(2),
            "a {width}x{height} picture cannot be 4:2:0: both sides must be even"
        );
        let (w, h) = (width as usize, height as usize);
        let bgrx = vec![0u8; w * h * 4];
        Ok(Self {
            width: w,
            height: h,
            y: vec![16; w * h],
            u: vec![128; w * h / 4],
            v: vec![128; w * h / 4],
            bgrx,
            convert: best_converter(),
        })
    }

    pub fn planes(&self) -> (&[u8], &[u8], &[u8]) {
        (&self.y, &self.u, &self.v)
    }

    pub fn luma_stride(&self) -> usize {
        self.width
    }

    pub fn chroma_stride(&self) -> usize {
        self.width / 2
    }

    /// Copies `rect` into the picture and converts what it touched.
    /// `pixels` holds the rectangle's rows of packed BGRX, `stride` bytes
    /// apart.
    pub fn upload(&mut self, pixels: &[u8], stride: usize, rect: Rect) -> anyhow::Result<()> {
        let (x, y) = (rect.x as usize, rect.y as usize);
        let (w, h) = (rect.width as usize, rect.height as usize);
        anyhow::ensure!(w > 0 && h > 0, "empty upload");
        anyhow::ensure!(
            x + w <= self.width && y + h <= self.height,
            "upload rectangle {w}x{h} at {x},{y} is outside the {}x{} frame",
            self.width,
            self.height
        );
        anyhow::ensure!(
            stride >= w * 4 && pixels.len() >= stride * (h - 1) + w * 4,
            "{} bytes is too few for a {w}x{h} upload",
            pixels.len()
        );

        // The rectangle grown to whole 2x2 blocks. Frame sides are even,
        // so it stays inside the frame.
        let (x0, x1) = (x & !1, (x + w + 1) & !1);
        let (y0, y1) = (y & !1, (y + h + 1) & !1);
        let row = self.width * 4;
        let cw = self.width / 2;
        for py in (y0..y1).step_by(2) {
            for r in py..py + 2 {
                if (y..y + h).contains(&r) {
                    let src = &pixels[(r - y) * stride..][..w * 4];
                    self.bgrx[r * row + x * 4..][..w * 4].copy_from_slice(src);
                }
            }
            let (top, bottom) = self.bgrx[py * row..(py + 2) * row].split_at(row);
            let (ytop, ybottom) =
                self.y[py * self.width..(py + 2) * self.width].split_at_mut(self.width);
            let c = (py / 2) * cw;
            (self.convert)(
                &top[x0 * 4..x1 * 4],
                &bottom[x0 * 4..x1 * 4],
                &mut ytop[x0..x1],
                &mut ybottom[x0..x1],
                &mut self.u[c + x0 / 2..c + x1 / 2],
                &mut self.v[c + x0 / 2..c + x1 / 2],
            );
        }
        Ok(())
    }
}

/// Converts a row of BGRX pixels to packed 4:4:4 as VA-API's AYUV lays it
/// out in memory: V, U, Y, A for each pixel (FFmpeg's VUYA, Microsoft's
/// AYUV), with the same matrix and range as the I420 above, a chroma
/// sample for every pixel. `dst` is four bytes a pixel, as `src` is.
#[cfg(target_os = "linux")]
pub fn bgrx_to_ayuv(src: &[u8], dst: &mut [u8]) {
    // One pixel's chroma: two fewer fractional bits than four pixels'.
    const OFFSET: i32 = (128 << 16) + (1 << 15);
    for (p, out) in src
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
    {
        let word = u32::from_le_bytes(*p);
        let (b, g, r) = (
            (word & 0xFF) as i32,
            ((word >> 8) & 0xFF) as i32,
            ((word >> 16) & 0xFF) as i32,
        );
        let u = ((UR * r + UG * g + UB * b + OFFSET) >> 16) as u8;
        let v = ((VR * r + VG * g + VB * b + OFFSET) >> 16) as u8;
        *out = [v, u, luma(word), 255];
    }
}

#[inline(always)]
fn luma(p: u32) -> u8 {
    let (b, g, r) = (p & 0xFF, (p >> 8) & 0xFF, (p >> 16) & 0xFF);
    ((YR * r as i32 + YG * g as i32 + YB * b as i32 + Y_OFFSET) >> 16) as u8
}

/// Sums each channel over a 2x2 block: `top` and `bottom` are two
/// horizontally adjacent pixels each, as little-endian u64 (B G R X B G R
/// X). Returns (blue, green, red), each at most 1020.
#[inline(always)]
fn block_sums(top: u64, bottom: u64) -> (i32, i32, i32) {
    // 16-bit lanes hold one channel of one pixel, with room to add four.
    const EVEN: u64 = 0x00FF_00FF_00FF_00FF;
    let blue_red = (top & EVEN) + (bottom & EVEN);
    let green = ((top >> 8) & EVEN) + ((bottom >> 8) & EVEN);
    // Fold the right pixel's lanes onto the left's.
    let blue_red = (blue_red & 0xFFFF_FFFF) + (blue_red >> 32);
    let green = (green & 0xFFFF_FFFF) + (green >> 32);
    (
        (blue_red & 0xFFFF) as i32,
        (green & 0xFFFF) as i32,
        (blue_red >> 16) as i32,
    )
}

// Written so the compiler vectorizes it: pixels read as whole words, so
// channels come out with shifts and masks instead of byte shuffles; luma
// and chroma in separate passes, each a plain loop over equal lanes; no
// indexing that needs a bounds check; arithmetic in 32 bits. The two rows
// are a few kilobytes, so the second pass reads them from cache.
#[inline(always)]
fn convert_rows(
    top: &[u8],
    bottom: &[u8],
    y_top: &mut [u8],
    y_bottom: &mut [u8],
    u: &mut [u8],
    v: &mut [u8],
) {
    for (row, luma_row) in [(top, y_top), (bottom, y_bottom)] {
        for (p, y) in row.as_chunks::<4>().0.iter().zip(luma_row.iter_mut()) {
            *y = luma(u32::from_le_bytes(*p));
        }
    }
    let pairs = top.as_chunks::<8>().0.iter().zip(bottom.as_chunks::<8>().0);
    for ((t, b), (cu, cv)) in pairs.zip(u.iter_mut().zip(v.iter_mut())) {
        let (blue, green, red) = block_sums(u64::from_le_bytes(*t), u64::from_le_bytes(*b));
        *cu = ((UR * red + UG * green + UB * blue + C_OFFSET) >> 18) as u8;
        *cv = ((VR * red + VG * green + VB * blue + C_OFFSET) >> 18) as u8;
    }
}

fn convert_rows_portable(
    top: &[u8],
    bottom: &[u8],
    y_top: &mut [u8],
    y_bottom: &mut [u8],
    u: &mut [u8],
    v: &mut [u8],
) {
    convert_rows(top, bottom, y_top, y_bottom, u, v);
}

/// The same loop, compiled for AVX2.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn convert_rows_avx2(
    top: &[u8],
    bottom: &[u8],
    y_top: &mut [u8],
    y_bottom: &mut [u8],
    u: &mut [u8],
    v: &mut [u8],
) {
    convert_rows(top, bottom, y_top, y_bottom, u, v);
}

fn best_converter() -> Converter {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        return |t, b, yt, yb, u, v| {
            // SAFETY: AVX2 was detected on this CPU just above.
            unsafe { convert_rows_avx2(t, b, yt, yb, u, v) }
        };
    }
    convert_rows_portable
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BT.709 limited range, in floating point, rounded.
    fn reference(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
        let (r, g, b) = (r as f64, g as f64, b as f64);
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        (
            16.0 + 219.0 * luma / 255.0,
            128.0 + 224.0 * (b - luma) / 1.8556 / 255.0,
            128.0 + 224.0 * (r - luma) / 1.5748 / 255.0,
        )
    }

    fn solid(width: u32, height: u32, bgrx: [u8; 4]) -> Vec<u8> {
        bgrx.repeat((width * height) as usize)
    }

    fn close(got: u8, want: f64) -> bool {
        (got as f64 - want).abs() <= 1.0
    }

    #[test]
    fn known_colors_convert_within_one_code_value() {
        let colors = [
            ("white", 255, 255, 255, (235, 128, 128)),
            ("black", 0, 0, 0, (16, 128, 128)),
            ("mid gray", 128, 128, 128, (126, 128, 128)),
            ("red", 255, 0, 0, (63, 102, 240)),
            ("green", 0, 255, 0, (173, 42, 26)),
            ("blue", 0, 0, 255, (32, 240, 118)),
        ];
        for converter in [convert_rows_portable as Converter, best_converter()] {
            for (name, r, g, b, (y, u, v)) in colors {
                let mut frame = I420Frame::new(4, 2).unwrap();
                frame.convert = converter;
                let rect = Rect {
                    x: 0,
                    y: 0,
                    width: 4,
                    height: 2,
                };
                frame.upload(&solid(4, 2, [b, g, r, 0]), 16, rect).unwrap();
                let (yp, up, vp) = frame.planes();
                let want = reference(r, g, b);
                assert!(
                    close(yp[0], want.0) && close(up[0], want.1) && close(vp[0], want.2),
                    "{name}: got {} {} {}, want {want:?}",
                    yp[0],
                    up[0],
                    vp[0]
                );
                // The exact values standard tables give for these colors.
                assert_eq!((yp[0], up[0], vp[0]), (y, u, v), "{name}");
                assert!(yp.iter().all(|&s| s == y) && up.iter().all(|&s| s == u));
            }
        }
    }

    /// A tiny deterministic generator, so failures reproduce.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32
        }
        fn below(&mut self, n: u32) -> u32 {
            self.next() % n
        }
    }

    /// Converts the whole of `screen` (BGRX, `width` wide) the slow way.
    fn convert_all(screen: &[u8], width: usize, height: usize) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
        let px = |x: usize, y: usize| {
            let p = &screen[(y * width + x) * 4..][..4];
            (p[2], p[1], p[0])
        };
        let mut luma = vec![];
        for y in 0..height {
            for x in 0..width {
                let (r, g, b) = px(x, y);
                luma.push(reference(r, g, b).0);
            }
        }
        let (mut u, mut v) = (vec![], vec![]);
        for cy in 0..height / 2 {
            for cx in 0..width / 2 {
                let mut sum = [0.0; 3];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (r, g, b) = px(cx * 2 + dx, cy * 2 + dy);
                    sum[0] += r as f64 / 4.0;
                    sum[1] += g as f64 / 4.0;
                    sum[2] += b as f64 / 4.0;
                }
                let luma = 0.2126 * sum[0] + 0.7152 * sum[1] + 0.0722 * sum[2];
                u.push(128.0 + 224.0 * (sum[2] - luma) / 1.8556 / 255.0);
                v.push(128.0 + 224.0 * (sum[0] - luma) / 1.5748 / 255.0);
            }
        }
        (luma, u, v)
    }

    #[test]
    fn odd_rectangles_match_converting_the_whole_screen() {
        const W: u32 = 38;
        const H: u32 = 22;
        let mut rng = Lcg(7);
        let mut frame = I420Frame::new(W, H).unwrap();
        let mut screen = vec![0u8; (W * H * 4) as usize];
        for step in 0..400 {
            // Odd positions and sizes on purpose, including single pixels
            // and the frame's last row and column.
            let x = rng.below(W);
            let y = rng.below(H);
            let rect = Rect {
                x,
                y,
                width: 1 + rng.below(W - x),
                height: 1 + rng.below(H - y),
            };
            // Each upload is packed with its own stride, plus some slack,
            // as a grab of the rectangle would be.
            let stride = rect.width as usize * 4 + 4 * rng.below(3) as usize;
            let mut pixels = vec![0u8; stride * rect.height as usize];
            for row in 0..rect.height as usize {
                for col in 0..rect.width as usize {
                    let color = [rng.next() as u8, rng.next() as u8, rng.next() as u8, 0];
                    pixels[row * stride + col * 4..][..4].copy_from_slice(&color);
                    let at = ((rect.y as usize + row) * W as usize + rect.x as usize + col) * 4;
                    screen[at..at + 4].copy_from_slice(&color);
                }
            }
            frame.upload(&pixels, stride, rect).unwrap();

            let (y_want, u_want, v_want) = convert_all(&screen, W as usize, H as usize);
            let (yp, up, vp) = frame.planes();
            for (i, (&got, &want)) in yp.iter().zip(&y_want).enumerate() {
                assert!(
                    close(got, want),
                    "step {step} {rect:?}: luma {i} {got} vs {want}"
                );
            }
            for (i, (&got, &want)) in up.iter().zip(&u_want).enumerate() {
                assert!(
                    close(got, want),
                    "step {step} {rect:?}: U {i} {got} vs {want}"
                );
            }
            for (i, (&got, &want)) in vp.iter().zip(&v_want).enumerate() {
                assert!(
                    close(got, want),
                    "step {step} {rect:?}: V {i} {got} vs {want}"
                );
            }
        }
    }

    #[test]
    fn bad_uploads_are_refused() {
        let mut frame = I420Frame::new(64, 64).unwrap();
        let pixels = vec![0u8; 64 * 64 * 4];
        let outside = Rect {
            x: 32,
            y: 0,
            width: 64,
            height: 64,
        };
        assert!(frame.upload(&pixels, 64 * 4, outside).is_err());
        let all = Rect {
            x: 0,
            y: 0,
            width: 64,
            height: 64,
        };
        assert!(frame.upload(&pixels[..16], 64 * 4, all).is_err());
        assert!(I420Frame::new(63, 64).is_err());
    }
}
