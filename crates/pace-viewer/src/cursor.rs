//! The remote pointer's image, as the host sent it in host pixels, at the
//! size the stream is shown at.

use pace_client::CursorImage;

/// Resizes a straight-alpha RGBA image by `scale`, and moves the hot spot
/// with it. The pointer must look the size the remote desktop draws it:
/// when the stream is shown at half size, a full-size pointer is twice too
/// big, and aiming with it feels wrong.
pub fn scale_cursor(image: &CursorImage, scale: f32) -> CursorImage {
    let (w, h) = (image.width as usize, image.height as usize);
    let scale = scale.clamp(0.25, 4.0);
    let new_w = ((w as f32 * scale).round() as usize).clamp(1, 256);
    let new_h = ((h as f32 * scale).round() as usize).clamp(1, 256);
    let mut rgba = vec![0u8; new_w * new_h * 4];
    for y in 0..new_h {
        // Sample at pixel centers, between the two nearest source rows.
        let sy = ((y as f32 + 0.5) * h as f32 / new_h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
        let (y0, fy) = (sy.floor() as usize, sy.fract());
        let y1 = (y0 + 1).min(h - 1);
        for x in 0..new_w {
            let sx = ((x as f32 + 0.5) * w as f32 / new_w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
            let (x0, fx) = (sx.floor() as usize, sx.fract());
            let x1 = (x0 + 1).min(w - 1);
            // Blend with color weighted by alpha, so transparent pixels,
            // whatever color they hold, do not darken the edge.
            let mut acc = [0f32; 4];
            for (sx_i, sy_i, weight) in [
                (x0, y0, (1.0 - fx) * (1.0 - fy)),
                (x1, y0, fx * (1.0 - fy)),
                (x0, y1, (1.0 - fx) * fy),
                (x1, y1, fx * fy),
            ] {
                let p = &image.rgba[(sy_i * w + sx_i) * 4..][..4];
                let alpha = p[3] as f32 * weight;
                acc[0] += p[0] as f32 * alpha;
                acc[1] += p[1] as f32 * alpha;
                acc[2] += p[2] as f32 * alpha;
                acc[3] += alpha;
            }
            let out = &mut rgba[(y * new_w + x) * 4..][..4];
            if acc[3] > 0.0 {
                out[0] = (acc[0] / acc[3]).round() as u8;
                out[1] = (acc[1] / acc[3]).round() as u8;
                out[2] = (acc[2] / acc[3]).round() as u8;
                out[3] = acc[3].round().min(255.0) as u8;
            }
        }
    }
    let hot = |v: u16, old: usize, new: usize| {
        ((v as f32 * new as f32 / old as f32).round() as usize).min(new - 1) as u16
    };
    CursorImage {
        width: new_w as u16,
        height: new_h as u16,
        hot_x: hot(image.hot_x, w, new_w),
        hot_y: hot(image.hot_y, h, new_h),
        rgba,
    }
}

/// `image` resized by `scale`, or a copy of it when that is about 1.
pub fn sized_cursor(image: &CursorImage, scale: f32) -> CursorImage {
    if (scale - 1.0).abs() < 0.05 {
        image.clone()
    } else {
        scale_cursor(image, scale)
    }
}
