//! The Windows host's arithmetic, kept apart from the Windows calls so it
//! is unit-tested on every platform: rectangles, pointer coordinates,
//! cursor pixels and the BMP files the test commands save.

use crate::platform::{DesktopArea, Rect};
use std::{
    io::{self, Write},
    net::IpAddr,
};

/// The smallest rectangle holding every `(left, top, right, bottom)` box,
/// clipped to a `width` by `height` screen. `None` when nothing is left.
pub fn bounding_box(
    boxes: impl IntoIterator<Item = (i32, i32, i32, i32)>,
    width: u32,
    height: u32,
) -> Option<Rect> {
    let (w, h) = (width as i32, height as i32);
    let mut found: Option<(i32, i32, i32, i32)> = None;
    for (l, t, r, b) in boxes {
        let (l, t, r, b) = (l.clamp(0, w), t.clamp(0, h), r.clamp(0, w), b.clamp(0, h));
        if r <= l || b <= t {
            continue;
        }
        found = Some(match found {
            None => (l, t, r, b),
            Some((fl, ft, fr, fb)) => (fl.min(l), ft.min(t), fr.max(r), fb.max(b)),
        });
    }
    found.map(|(l, t, r, b)| Rect {
        x: l as u32,
        y: t as u32,
        width: (r - l) as u32,
        height: (b - t) as u32,
    })
}

/// `SendInput`'s absolute coordinates (0 to 65535 across the whole virtual
/// desktop) for a desktop pixel. Aims at the middle of the pixel, so the
/// pointer lands on it whichever way Windows rounds.
pub fn desktop_to_absolute(px: i32, py: i32, desktop: DesktopArea) -> (i32, i32) {
    let norm = |p: i32, origin: i32, size: u32| {
        let offset = (p - origin).clamp(0, size.max(1) as i32 - 1) as i64;
        ((offset * 65536 + 32768) / size.max(1) as i64).min(65535) as i32
    };
    (
        norm(px, desktop.left, desktop.width),
        norm(py, desktop.top, desktop.height),
    )
}

/// One pixel of a cursor before it is flattened to RGBA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CursorPixel {
    Clear,
    /// Straight RGBA.
    Color([u8; 4]),
    /// Inverts the screen under it, which a picture drawn on top cannot
    /// do. Drawn black with a white outline so it shows on any background.
    Invert,
}

fn flatten(pixels: &[CursorPixel], width: usize, height: usize) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(pixels.len() * 4);
    let inverted = |x: isize, y: isize| {
        x >= 0
            && y >= 0
            && (x as usize) < width
            && (y as usize) < height
            && pixels[y as usize * width + x as usize] == CursorPixel::Invert
    };
    for y in 0..height {
        for x in 0..width {
            rgba.extend_from_slice(&match pixels[y * width + x] {
                CursorPixel::Color(c) => c,
                CursorPixel::Invert => [0, 0, 0, 255],
                CursorPixel::Clear => {
                    let (x, y) = (x as isize, y as isize);
                    let edge = (-1..=1).any(|dy| (-1..=1).any(|dx| inverted(x + dx, y + dy)));
                    if edge {
                        [255, 255, 255, 255]
                    } else {
                        [0, 0, 0, 0]
                    }
                }
            });
        }
    }
    rgba
}

/// A monochrome cursor to straight RGBA. `and` and `xor` hold one entry
/// per pixel: the screen is ANDed with the first, then XORed with the
/// second, so (0, 0) is black, (0, 1) white, (1, 0) clear and (1, 1)
/// inverts the screen.
pub fn monochrome_cursor(and: &[bool], xor: &[bool], width: usize, height: usize) -> Vec<u8> {
    let pixels: Vec<CursorPixel> = (0..width * height)
        .map(|i| match (and[i], xor[i]) {
            (false, false) => CursorPixel::Color([0, 0, 0, 255]),
            (false, true) => CursorPixel::Color([255, 255, 255, 255]),
            (true, false) => CursorPixel::Clear,
            (true, true) => CursorPixel::Invert,
        })
        .collect();
    flatten(&pixels, width, height)
}

/// A color cursor (32-bit BGRA rows, `width * 4` bytes apart) to straight
/// RGBA. With an alpha channel, alpha decides. Without one (every alpha
/// byte zero), the AND mask does: set means the screen shows through,
/// XORed with the color, which is clear for black and an inversion
/// otherwise.
pub fn color_cursor(bgra: &[u8], and: &[bool], width: usize, height: usize) -> Vec<u8> {
    let has_alpha = bgra.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
    let pixels: Vec<CursorPixel> = bgra
        .as_chunks::<4>()
        .0
        .iter()
        .take(width * height)
        .enumerate()
        .map(|(i, p)| {
            let [b, g, r, a] = [p[0], p[1], p[2], p[3]];
            if has_alpha {
                if a == 0 {
                    CursorPixel::Clear
                } else {
                    CursorPixel::Color([r, g, b, a])
                }
            } else if !and[i] {
                CursorPixel::Color([r, g, b, 255])
            } else if (r, g, b) == (0, 0, 0) {
                CursorPixel::Clear
            } else {
                CursorPixel::Invert
            }
        })
        .collect();
    flatten(&pixels, width, height)
}

/// The smallest rectangle where two equally sized BGRX images differ, for
/// capture methods that cannot say what changed.
pub fn changed_box(before: &[u8], after: &[u8], width: u32, height: u32) -> Option<Rect> {
    let row = width as usize * 4;
    let rows = |y: usize| (&before[y * row..][..row], &after[y * row..][..row]);
    let top = (0..height as usize).find(|&y| {
        let (a, b) = rows(y);
        a != b
    })?;
    let bottom = (top..height as usize)
        .rev()
        .find(|&y| {
            let (a, b) = rows(y);
            a != b
        })
        .unwrap_or(top);
    let (mut left, mut right) = (width as usize, 0);
    for y in top..=bottom {
        let (a, b) = rows(y);
        if a == b {
            continue;
        }
        let first = (0..width as usize)
            .find(|&x| a[x * 4..x * 4 + 4] != b[x * 4..x * 4 + 4])
            .unwrap_or(0);
        let last = (0..width as usize)
            .rev()
            .find(|&x| a[x * 4..x * 4 + 4] != b[x * 4..x * 4 + 4])
            .unwrap_or(0);
        left = left.min(first);
        right = right.max(last);
    }
    Some(Rect {
        x: left as u32,
        y: top as u32,
        width: (right - left + 1) as u32,
        height: (bottom - top + 1) as u32,
    })
}

/// Writes a top-down 32-bit BMP. `pixels` are BGRX or BGRA rows `stride`
/// bytes apart; with `alpha` the fourth byte is kept as transparency.
pub fn write_bmp(
    out: &mut impl Write,
    width: u32,
    height: u32,
    pixels: &[u8],
    stride: usize,
    alpha: bool,
) -> io::Result<()> {
    // A BITMAPV4HEADER, so the alpha channel is declared, not guessed.
    const HEADER: u32 = 14 + 108;
    let size = width * height * 4;
    let mut head = Vec::with_capacity(HEADER as usize);
    head.extend_from_slice(b"BM");
    head.extend_from_slice(&(HEADER + size).to_le_bytes());
    head.extend_from_slice(&[0; 4]);
    head.extend_from_slice(&HEADER.to_le_bytes());
    head.extend_from_slice(&108u32.to_le_bytes());
    head.extend_from_slice(&(width as i32).to_le_bytes());
    head.extend_from_slice(&(-(height as i32)).to_le_bytes()); // top-down
    head.extend_from_slice(&1u16.to_le_bytes());
    head.extend_from_slice(&32u16.to_le_bytes());
    head.extend_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS
    head.extend_from_slice(&size.to_le_bytes());
    head.extend_from_slice(&2835i32.to_le_bytes()); // 72 dpi
    head.extend_from_slice(&2835i32.to_le_bytes());
    head.extend_from_slice(&[0; 8]); // palette
    for mask in [
        0x00FF_0000u32,
        0x0000_FF00,
        0x0000_00FF,
        if alpha { 0xFF00_0000 } else { 0 },
    ] {
        head.extend_from_slice(&mask.to_le_bytes());
    }
    head.extend_from_slice(b"BGRs"); // LCS_sRGB, little-endian
    head.extend_from_slice(&[0; 36 + 12]); // endpoints and gamma
    out.write_all(&head)?;
    for y in 0..height as usize {
        out.write_all(&pixels[y * stride..][..width as usize * 4])?;
    }
    Ok(())
}

/// Straight RGBA to the BGRA rows `write_bmp` takes.
pub fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[2], p[1], p[0], p[3]])
        .collect()
}

/// Whether a firewall rule's remote addresses, as Windows reports them, are
/// within the tailnet's ranges and nothing else. Windows rewrites an IPv4
/// prefix length as a mask (`100.64.0.0/10` reads back as
/// `100.64.0.0/255.192.0.0`).
pub fn tailnet_only(remote: &str) -> bool {
    const TAILNET: [&str; 3] = [
        "100.64.0.0/10",
        "100.64.0.0/255.192.0.0",
        "fd7a:115c:a1e0::/48",
    ];
    let mut any = false;
    for part in remote.split(',').map(str::trim) {
        if !TAILNET.iter().any(|t| t.eq_ignore_ascii_case(part)) {
            return false;
        }
        any = true;
    }
    any
}

/// Whether a firewall rule's address list, as Windows reports it, holds
/// `ip`. Entries are `*`, single addresses, `address/prefix` or
/// `address/mask`, and `first-last` ranges; keywords such as `LocalSubnet`
/// are not resolved and count as not holding it.
pub fn address_list_has(list: &str, ip: IpAddr) -> bool {
    let list = list.trim();
    if list.is_empty() || list == "*" {
        return true;
    }
    list.split(',').map(str::trim).any(|entry| {
        if let Some((first, last)) = entry.split_once('-') {
            return match (first.parse::<IpAddr>(), last.parse::<IpAddr>()) {
                (Ok(a), Ok(b)) => (a..=b).contains(&ip),
                _ => false,
            };
        }
        let (base, bits) = match entry.split_once('/') {
            None => (entry, None),
            Some((base, mask)) => (base, Some(mask)),
        };
        let Ok(base) = base.parse::<IpAddr>() else {
            return false;
        };
        let to_bits = |a: IpAddr| match a {
            IpAddr::V4(v4) => (u32::from(v4) as u128, 32),
            IpAddr::V6(v6) => (u128::from(v6), 128),
        };
        let ((net, width), (addr, ip_width)) = (to_bits(base), to_bits(ip));
        if width != ip_width {
            return false;
        }
        let prefix = match bits {
            None => width,
            Some(bits) => match (bits.parse::<u32>(), bits.parse::<IpAddr>()) {
                (Ok(n), _) if n <= width => n,
                (_, Ok(mask)) if to_bits(mask).1 == width => to_bits(mask).0.count_ones(),
                _ => return false,
            },
        };
        let shift = width - prefix;
        prefix == 0 || (net >> shift) == (addr >> shift)
    })
}

/// Whether a firewall rule's local port list, as Windows reports it,
/// holds `port`: empty or `*` for any, or ports and `first-last` ranges.
pub fn port_list_has(list: &str, port: u16) -> bool {
    let list = list.trim();
    if list.is_empty() || list == "*" {
        return true;
    }
    list.split(',')
        .map(str::trim)
        .any(|entry| match entry.split_once('-') {
            Some((a, b)) => match (a.trim().parse::<u16>(), b.trim().parse::<u16>()) {
                (Ok(a), Ok(b)) => (a..=b).contains(&port),
                _ => false,
            },
            None => entry.parse() == Ok(port),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{desktop_to_pointer, pointer_to_desktop};

    const SCREEN: DesktopArea = DesktopArea {
        left: 0,
        top: 0,
        width: 1920,
        height: 1080,
    };

    #[test]
    fn pointer_reaches_both_edges_of_the_shared_screen() {
        assert_eq!(pointer_to_desktop(0, 0, SCREEN), (0, 0));
        assert_eq!(pointer_to_desktop(65535, 65535, SCREEN), (1919, 1079));
        assert_eq!(pointer_to_desktop(32768, 32768, SCREEN), (960, 540));
        let right_monitor = DesktopArea {
            left: -1280,
            top: -200,
            ..SCREEN
        };
        assert_eq!(
            pointer_to_desktop(65535, 0, right_monitor),
            (-1280 + 1919, -200)
        );
    }

    #[test]
    fn wire_positions_round_trip_through_every_pixel() {
        for (w, h) in [(1920, 1080), (2, 2), (1366, 768), (3841, 7)] {
            let screen = DesktopArea {
                left: -50,
                top: 20,
                width: w,
                height: h,
            };
            for px in 0..w as i32 {
                let py = px % h as i32;
                let (x, y) = desktop_to_pointer(px - 50, py + 20, screen);
                assert_eq!(pointer_to_desktop(x, y, screen), (px - 50, py + 20));
            }
        }
    }

    #[test]
    fn absolute_coordinates_land_on_the_intended_pixel() {
        // Windows maps an absolute coordinate n to pixel n * size / 65536
        // (rounded down), give or take one in the last place; both readings
        // must land on the pixel aimed at.
        let desktop = DesktopArea {
            left: -1280,
            top: 0,
            width: 1280 + 1920,
            height: 1080,
        };
        for px in [-1280, -1, 0, 1, 959, 1919] {
            let (n, _) = desktop_to_absolute(px, 0, desktop);
            assert!((0..=65535).contains(&n));
            for divisor in [65536, 65535] {
                let back = (n as i64 * desktop.width as i64 / divisor) as i32 + desktop.left;
                assert_eq!(back, px, "pixel {px}, divisor {divisor}");
            }
        }
        assert_eq!(desktop_to_absolute(-5000, 99_999, desktop).1, 65505);
    }

    #[test]
    fn only_tailnet_ranges_pass_as_tailnet_only() {
        assert!(tailnet_only("100.64.0.0/255.192.0.0,fd7a:115c:a1e0::/48"));
        assert!(tailnet_only("100.64.0.0/10"));
        assert!(tailnet_only("FD7A:115C:A1E0::/48"));
        assert!(!tailnet_only("*"));
        assert!(!tailnet_only(""));
        assert!(!tailnet_only("100.64.0.0/10,LocalSubnet"));
        assert!(!tailnet_only("100.64.0.0/255.0.0.0"));
    }
}
