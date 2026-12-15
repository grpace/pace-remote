//! YUV to packed RGB on the CPU, for presentation.
//!
//! SDL's renderer takes 4:2:0 YUV textures (NV12, I420) and converts them
//! on the GPU, but it has no 4:4:4 format, so a 4:4:4 picture that reaches
//! system memory is turned into BGRX here and uploaded as an RGB texture.
//! Where the picture stays on the GPU, the GPU converts it instead: a Mac's
//! shader, Linux's with this file's numbers ([`matrix`]), Windows' video
//! processor. The app, which draws every picture as one RGBA texture of
//! its own toolkit's, converts every layout here ([`to_rgba`]). This
//! path's cost shows in the decode stage.

use crate::decode::{ColorInfo, Layout, Picture};

/// Fixed point with 16 fractional bits.
const ONE: f64 = 65536.0;

/// The inverse of the encoder's RGB-to-YUV matrix, scaled for the range.
#[derive(Debug, Clone, Copy)]
struct Coeffs {
    y: i32,
    y_offset: i32,
    rv: i32,
    gu: i32,
    gv: i32,
    bu: i32,
}

impl Coeffs {
    fn new(color: ColorInfo) -> Self {
        let (kr, kb) = if color.bt709 {
            (0.2126, 0.0722)
        } else {
            (0.299, 0.114)
        };
        let kg = 1.0 - kr - kb;
        // Limited range: luma 16 to 235, chroma 16 to 240.
        let (ys, cs, y_offset) = if color.full_range {
            (1.0, 1.0, 0)
        } else {
            (255.0 / 219.0, 255.0 / 224.0, 16)
        };
        let fixed = |v: f64| (v * ONE).round() as i32;
        Self {
            y: fixed(ys),
            y_offset,
            rv: fixed(cs * 2.0 * (1.0 - kr)),
            gu: fixed(cs * 2.0 * (1.0 - kb) * kb / kg),
            gv: fixed(cs * 2.0 * (1.0 - kr) * kr / kg),
            bu: fixed(cs * 2.0 * (1.0 - kb)),
        }
    }
}

/// The conversion as a matrix for a GPU: rows taking (Y, U, V, 1), each
/// from 0 to 1, to R, G and B, each from 0 to 1. The same numbers as the
/// fixed-point ones below.
pub fn matrix(color: ColorInfo) -> [f32; 12] {
    let k = Coeffs::new(color);
    let f = |v: i32| v as f64 / ONE;
    let (y, bu, gu, gv, rv) = (f(k.y), f(k.bu), f(k.gu), f(k.gv), f(k.rv));
    let y0 = -y * k.y_offset as f64 / 255.0;
    let c0 = 128.0 / 255.0;
    [
        y,
        0.0,
        rv,
        y0 - rv * c0,
        y,
        -gu,
        -gv,
        y0 + (gu + gv) * c0,
        y,
        bu,
        0.0,
        y0 - bu * c0,
    ]
    .map(|v| v as f32)
}

/// Which byte of a pixel holds blue: 0 for BGRX, 2 for RGBA.
type Blue = usize;

#[inline(always)]
fn pixel<const B: Blue>(k: &Coeffs, y: u8, u: u8, v: u8, out: &mut [u8; 4]) {
    let half = 1 << 15;
    let y = (y as i32 - k.y_offset) * k.y + half;
    let (u, v) = (u as i32 - 128, v as i32 - 128);
    let clamp = |x: i32| (x >> 16).clamp(0, 255) as u8;
    out[B] = clamp(y + k.bu * u);
    out[1] = clamp(y - k.gu * u - k.gv * v);
    out[2 - B] = clamp(y + k.rv * v);
    out[3] = 255;
}

/// One row from separate U and V planes.
#[inline(always)]
fn row_planar<const B: Blue>(k: &Coeffs, y: &[u8], u: &[u8], v: &[u8], out: &mut [u8]) {
    let n = out.len() / 4;
    let (y, u, v) = (&y[..n], &u[..n], &v[..n]);
    for (i, px) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        pixel::<B>(k, y[i], u[i], v[i], px);
    }
}

/// A row of half-width color, each sample set down twice, so the row
/// loops above (which the compiler turns into wide instructions) do for
/// 4:2:0 as well. Separate U and V planes, or interleaved (`v` empty).
#[inline(always)]
fn widen(u: &[u8], v: &[u8], wide_u: &mut [u8], wide_v: &mut [u8]) {
    let n = wide_u.len();
    let half = n.div_ceil(2);
    let pairs = wide_u.chunks_mut(2).zip(wide_v.chunks_mut(2));
    if v.is_empty() {
        for ((to_u, to_v), from) in pairs.zip(u[..half * 2].as_chunks::<2>().0) {
            to_u.fill(from[0]);
            to_v.fill(from[1]);
        }
    } else {
        for (((to_u, to_v), from_u), from_v) in pairs.zip(&u[..half]).zip(&v[..half]) {
            to_u.fill(*from_u);
            to_v.fill(*from_v);
        }
    }
}

/// One row of packed V, U, Y and an unused byte.
#[inline(always)]
fn row_packed<const B: Blue>(k: &Coeffs, vuyx: &[u8], out: &mut [u8]) {
    let n = out.len() / 4;
    let vuyx = &vuyx[..n * 4];
    for (px, s) in out
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(vuyx.as_chunks::<4>().0)
    {
        pixel::<B>(k, s[2], s[1], s[0], px);
    }
}

/// One row from interleaved U and V.
#[inline(always)]
fn row_interleaved<const B: Blue>(k: &Coeffs, y: &[u8], uv: &[u8], out: &mut [u8]) {
    let n = out.len() / 4;
    let (y, uv) = (&y[..n], &uv[..n * 2]);
    for (i, px) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        pixel::<B>(k, y[i], uv[2 * i], uv[2 * i + 1], px);
    }
}

fn convert_portable<const B: Blue>(k: &Coeffs, p: &Picture<'_>, out: &mut [u8]) {
    convert_rows::<B>(k, p, out);
}

/// The same loops, compiled for AVX2.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn convert_avx2<const B: Blue>(k: &Coeffs, p: &Picture<'_>, out: &mut [u8]) {
    convert_rows::<B>(k, p, out);
}

/// The widest picture whose color rows are widened on the stack.
const WIDE: usize = 8192;

#[inline(always)]
fn convert_rows<const B: Blue>(k: &Coeffs, p: &Picture<'_>, out: &mut [u8]) {
    let w = p.width;
    // A 4:2:0 picture has one row of color for two of brightness: it is
    // widened once and used for both.
    let half = matches!(p.layout, Layout::Nv12 | Layout::I420);
    let (mut stack_u, mut stack_v) = ([0u8; WIDE], [0u8; WIDE]);
    let (mut heap_u, mut heap_v) = (Vec::new(), Vec::new());
    let (wide_u, wide_v) = if !half {
        (&mut stack_u[..0], &mut stack_v[..0])
    } else if w <= WIDE {
        (&mut stack_u[..w], &mut stack_v[..w])
    } else {
        heap_u.resize(w, 0);
        heap_v.resize(w, 0);
        (&mut heap_u[..], &mut heap_v[..])
    };
    for (row, line) in out.chunks_exact_mut(w * 4).enumerate().take(p.height) {
        let y = &p.planes[0][row * p.strides[0]..];
        if half {
            if row % 2 == 0 {
                let from = row / 2;
                let v = match p.layout {
                    Layout::I420 => &p.planes[2][from * p.strides[2]..],
                    _ => &[],
                };
                widen(&p.planes[1][from * p.strides[1]..], v, wide_u, wide_v);
            }
            row_planar::<B>(k, y, wide_u, wide_v, line);
            continue;
        }
        match p.layout {
            Layout::Vuyx => row_packed::<B>(k, y, line),
            Layout::Nv24 => row_interleaved::<B>(k, y, &p.planes[1][row * p.strides[1]..], line),
            Layout::Nv12 | Layout::I420 => {}
            Layout::Yuv444 => row_planar::<B>(
                k,
                y,
                &p.planes[1][row * p.strides[1]..],
                &p.planes[2][row * p.strides[2]..],
                line,
            ),
        }
    }
}

fn convert<const B: Blue>(picture: &Picture<'_>, out: &mut [u8]) {
    let k = Coeffs::new(picture.color);
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 was detected on this CPU just above.
        unsafe { convert_avx2::<B>(&k, picture, out) };
        return;
    }
    convert_portable::<B>(&k, picture, out);
}

/// Converts a 4:4:4 picture (`Yuv444`, `Nv24` or `Vuyx`) into `out` as
/// tightly packed BGRX, 4 bytes a pixel.
pub fn yuv444_to_bgrx(picture: &Picture<'_>, out: &mut Vec<u8>) {
    debug_assert!(matches!(
        picture.layout,
        Layout::Yuv444 | Layout::Nv24 | Layout::Vuyx
    ));
    out.resize(picture.width * picture.height * 4, 0);
    convert::<0>(picture, out);
}

/// Converts a picture in system memory, whatever its layout, into `out`
/// as tightly packed RGBA with full alpha: `width * height * 4` bytes,
/// which `out` must hold.
pub fn to_rgba(picture: &Picture<'_>, out: &mut [u8]) {
    debug_assert!(picture.gpu.is_none());
    debug_assert!(out.len() >= picture.width * picture.height * 4);
    convert::<2>(picture, out);
}
