//! The Windows clipboard's bitmap (`CF_DIB`) beside PNG, the one image
//! kind carried between machines: a Windows host and a Windows viewer both
//! meet programs that copy or paste only bitmaps (Paint, Print Screen, .NET).

use crate::share::{image_refusal, png_refusal};
use std::io;

/// A PNG as a `CF_DIB`: a `BITMAPINFOHEADER` and 32-bit bottom-up BGR
/// pixels. Programs that paste only bitmaps (Paint, older ones) read this;
/// a bitmap has no alpha they all honor, so partly clear pixels are laid
/// on white.
pub fn png_to_dib(png: &[u8]) -> Option<Vec<u8>> {
    // The size rule every clipboard image is held to, from the header
    // alone, before anything is decoded: a small PNG can stand for a huge
    // image.
    if png_refusal(png).is_some() {
        return None;
    }
    let mut decoder = png::Decoder::new(io::Cursor::new(png));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let (w, h) = (reader.info().width, reader.info().height);
    if image_refusal(w, h).is_some() {
        return None;
    }
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let channels = info.color_type.samples();
    let mut dib = Vec::with_capacity(40 + w as usize * h as usize * 4);
    for v in [40u32, w, h] {
        dib.extend_from_slice(&v.to_le_bytes());
    }
    dib.extend_from_slice(&1u16.to_le_bytes()); // planes
    dib.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
    dib.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    // The pixels' size, which BI_RGB lets a writer leave 0, but SDL on
    // Windows copies exactly this many bytes of a BMP's pixels.
    dib.extend_from_slice(&(w * h * 4).to_le_bytes());
    dib.extend_from_slice(&[0; 16]); // resolution, palette
    for row in buf.chunks(info.line_size).take(h as usize).rev() {
        for px in row.chunks(channels).take(w as usize) {
            let (r, g, b, a) = match px {
                [l] => (*l, *l, *l, 255),
                [l, a] => (*l, *l, *l, *a),
                [r, g, b] => (*r, *g, *b, 255),
                [r, g, b, a, ..] => (*r, *g, *b, *a),
                _ => return None,
            };
            let over_white = |c: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32)) / 255) as u8;
            dib.extend_from_slice(&[over_white(b), over_white(g), over_white(r), 0]);
        }
    }
    Some(dib)
}

/// What a `CF_DIB` was left out for when `dib_to_png` leaves it out by
/// the pixels its header declares, so a copy is never dropped without a
/// word.
pub fn dib_refusal(dib: &[u8]) -> Option<crate::share::NotCarried> {
    let at = |i: usize| Some(i32::from_le_bytes(dib.get(i..i + 4)?.try_into().ok()?));
    let (width, height) = (at(4)?.unsigned_abs(), at(8)?.unsigned_abs());
    image_refusal(width, height).map(|_| crate::share::NotCarried::TooManyPixels { width, height })
}

/// A `CF_DIB` (24- or 32-bit, uncompressed or with the usual bit fields)
/// as a PNG, for the viewer. A screenshot taken with Print Screen is on the
/// clipboard only this way. The fourth byte of 32-bit pixels is not taken
/// as alpha: most programs leave it zero.
pub fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    let u32_at = |at: usize| Some(u32::from_le_bytes(dib.get(at..at + 4)?.try_into().ok()?));
    let header = u32_at(0)? as usize;
    let width = u32_at(4)? as i32;
    let height = u32_at(8)? as i32;
    let bits = u16::from_le_bytes(dib.get(14..16)?.try_into().ok()?);
    let compression = u32_at(16)?;
    let colors_used = u32_at(32)? as usize;
    let (w, h) = (width.unsigned_abs(), height.unsigned_abs());
    if header < 40 || image_refusal(w, h).is_some() {
        return None;
    }
    // BI_RGB, or BI_BITFIELDS with the masks after a plain header.
    let masks = match (compression, bits) {
        (0, 24 | 32) => 0,
        (3, 32) if header == 40 => 12,
        (3, 32) => 0,
        _ => return None,
    };
    let start = header + masks + colors_used * 4;
    let stride = (w as usize * bits as usize).div_ceil(32) * 4;
    let pixels = dib.get(start..start + stride * h as usize)?;
    let step = bits as usize / 8;
    let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
    for y in 0..h as usize {
        // Bottom-up unless the height is negative.
        let row = if height > 0 { h as usize - 1 - y } else { y };
        for px in pixels[row * stride..][..w as usize * step].chunks(step) {
            rgb.extend_from_slice(&[px[2], px[1], px[0]]);
        }
    }
    let mut out = vec![];
    let mut encoder = png::Encoder::new(&mut out, w, h);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder.write_header().ok()?.write_image_data(&rgb).ok()?;
    Some(out)
}
