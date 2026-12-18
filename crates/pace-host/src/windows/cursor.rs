//! The pointer's shape on Windows. As on Linux, the screen grab leaves the
//! pointer out and the viewer draws it locally, so it never waits for video.
//!
//! Windows has no notification for a cursor change that reaches other
//! processes, so the watcher polls the global cursor handle, which is
//! cheap, and reads the image only when the handle changes.

use super::convert::{color_cursor, monochrome_cursor};
use crate::platform::{PointerWatcher, Screen};
use anyhow::{Context, bail};
use pace_protocol::control::{Control, MAX_CURSOR_SIDE};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use windows::Win32::{
    Foundation::POINT,
    Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC,
    },
    UI::WindowsAndMessaging::{
        CURSOR_SHOWING, CURSORINFO, CopyIcon, DestroyIcon, GetCursorInfo, GetIconInfo, HICON,
        ICONINFO,
    },
};

/// How the pointer's image was drawn, for the test command's report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorKind {
    Hidden,
    Monochrome,
    /// Color with an alpha channel.
    Alpha,
    /// Color with a transparency mask instead of alpha.
    MaskedColor,
}

/// The pointer's image and where it is.
pub struct CursorImage {
    pub kind: CursorKind,
    /// A `Control::Cursor`.
    pub message: Control,
    pub position: (i32, i32),
}

pub struct CursorWatcher {
    /// The cursor handle last read, and whether it was showing.
    last: Option<(usize, bool)>,
}

/// How often the watcher checks the cursor handle.
const POLL: Duration = Duration::from_millis(16);

/// The cursor handle now, whether it is showing, and the pointer position.
fn cursor_info() -> anyhow::Result<CURSORINFO> {
    let mut info = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: an initialized CURSORINFO with its size set, as required.
    unsafe { GetCursorInfo(&mut info) }.context("Windows would not say what the pointer is")?;
    Ok(info)
}

/// A GDI bitmap's pixels as 32-bit BGRA rows, top-down. Monochrome
/// bitmaps come back black (0) and white (0xFFFFFF).
fn bitmap_pixels(dc: HDC, bitmap: HBITMAP) -> anyhow::Result<(usize, usize, Vec<u8>)> {
    let mut bm = BITMAP::default();
    // SAFETY: `bm` is a BITMAP and its size is what is passed.
    let got = unsafe {
        GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&mut bm as *mut BITMAP).cast()),
        )
    };
    if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
        bail!("the cursor's bitmap is unreadable");
    }
    let (w, h) = (bm.bmWidth as usize, bm.bmHeight as usize);
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; w * h * 4];
    // SAFETY: the buffer holds `h` rows of `w` 32-bit pixels, the format
    // `info` asks for; the bitmap is not selected into any context.
    let rows = unsafe {
        GetDIBits(
            dc,
            bitmap,
            0,
            h as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    if rows != h as i32 {
        bail!("cannot read the cursor's bitmap");
    }
    Ok((w, h, pixels))
}

/// An icon's image as straight RGBA.
struct IconPixels {
    kind: CursorKind,
    width: usize,
    height: usize,
    hot: (u32, u32),
    rgba: Vec<u8>,
}

/// Reads an icon's image. The icon must be one this process owns.
fn icon_image(icon: HICON) -> anyhow::Result<IconPixels> {
    let mut info = ICONINFO::default();
    // SAFETY: a valid icon handle and an out-structure; the bitmaps it
    // returns are ours to delete, done below.
    unsafe { GetIconInfo(icon, &mut info) }.context("cannot read the cursor's image")?;
    // SAFETY: a memory context compatible with the screen, deleted below.
    let dc = unsafe { CreateCompatibleDC(None) };
    let result = (|| {
        let (mw, mh, mask) = bitmap_pixels(dc, info.hbmMask)?;
        let bits = |pixels: &[u8]| -> Vec<bool> {
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| p[0] | p[1] | p[2] != 0)
                .collect()
        };
        let hot = (info.xHotspot, info.yHotspot);
        if info.hbmColor.is_invalid() {
            // The mask is twice the cursor's height: AND above, XOR below.
            let h = mh / 2;
            let mask = bits(&mask);
            let (and, xor) = mask.split_at(mw * h);
            return Ok(IconPixels {
                kind: CursorKind::Monochrome,
                width: mw,
                height: h,
                hot,
                rgba: monochrome_cursor(and, &xor[..mw * h], mw, h),
            });
        }
        let (w, h, color) = bitmap_pixels(dc, info.hbmColor)?;
        let mut and = bits(&mask);
        and.resize(w * h, true);
        let kind = if color.as_chunks::<4>().0.iter().any(|p| p[3] != 0) {
            CursorKind::Alpha
        } else {
            CursorKind::MaskedColor
        };
        Ok(IconPixels {
            kind,
            width: w,
            height: h,
            hot,
            rgba: color_cursor(&color, &and, w, h),
        })
    })();
    // SAFETY: created above (or by GetIconInfo) and released once.
    unsafe {
        let _ = DeleteDC(dc);
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(info.hbmMask.into());
        }
        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(info.hbmColor.into());
        }
    }
    result
}

impl CursorWatcher {
    pub fn open() -> anyhow::Result<Self> {
        super::prepare_process();
        cursor_info()?;
        Ok(Self { last: None })
    }

    /// The pointer's image now. A hidden pointer is a single clear pixel,
    /// so the viewer hides its own too. `None` if it has no usable image
    /// (larger than the wire allows, or gone before it could be read).
    pub fn image(&self) -> anyhow::Result<Option<CursorImage>> {
        let info = cursor_info()?;
        let position = (info.ptScreenPos.x, info.ptScreenPos.y);
        let showing = info.flags.0 & CURSOR_SHOWING.0 != 0;
        if !showing || info.hCursor.is_invalid() {
            return Ok(Some(CursorImage {
                kind: CursorKind::Hidden,
                message: Control::Cursor {
                    width: 1,
                    height: 1,
                    hot_x: 0,
                    hot_y: 0,
                    rgba: vec![0; 4],
                },
                position,
            }));
        }
        // Work on a copy: the program that owns the cursor may destroy the
        // original at any moment.
        // SAFETY: a cursor handle Windows just returned; the copy is ours.
        let Ok(icon) = (unsafe { CopyIcon(info.hCursor.into()) }) else {
            return Ok(None);
        };
        let read = icon_image(icon);
        // SAFETY: the copy made above, destroyed once.
        let _ = unsafe { DestroyIcon(icon) };
        let IconPixels {
            kind,
            width: w,
            height: h,
            hot: (hx, hy),
            rgba,
        } = match read {
            Ok(pixels) => pixels,
            Err(e) => {
                tracing::debug!("{e:#}");
                return Ok(None);
            }
        };
        if w == 0 || h == 0 || w > MAX_CURSOR_SIDE as usize || h > MAX_CURSOR_SIDE as usize {
            return Ok(None);
        }
        let (w, h) = (w as u16, h as u16);
        Ok(Some(CursorImage {
            kind,
            message: Control::Cursor {
                width: w,
                height: h,
                hot_x: (hx.min(w as u32 - 1)) as u16,
                hot_y: (hy.min(h as u32 - 1)) as u16,
                rgba,
            },
            position,
        }))
    }

    /// The pointer as it looks now, as the message the viewer takes.
    pub fn current(&self) -> anyhow::Result<Option<Control>> {
        Ok(self.image()?.map(|i| i.message))
    }

    /// Whether the pointer's shape changed since the last call (true the
    /// first time).
    pub fn changed(&mut self) -> anyhow::Result<bool> {
        let info = cursor_info()?;
        let now = (
            info.hCursor.0 as usize,
            info.flags.0 & CURSOR_SHOWING.0 != 0,
        );
        Ok(self.last.replace(now) != Some(now))
    }
}

impl PointerWatcher for CursorWatcher {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        CursorWatcher::open()
    }

    /// Calls `send` with the pointer's shape now and after every change,
    /// until `stop` is set or `send` returns false.
    fn watch(
        mut self,
        stop: &AtomicBool,
        mut send: impl FnMut(Control) -> bool,
    ) -> anyhow::Result<()> {
        let mut turn = 0u32;
        // Since when reading the cursor has failed. It fails for a moment
        // whenever the keyboard's desktop changes under the thread.
        let mut failing: Option<std::time::Instant> = None;
        while !stop.load(Ordering::Relaxed) {
            // The cursor is read from the thread's own desktop, so the
            // thread follows the keyboard's (a SYSTEM helper can; in the
            // user's session this changes nothing).
            if turn.is_multiple_of(16) && super::desktop::follow().switched {
                self.last = None;
            }
            turn = turn.wrapping_add(1);
            let read = self.changed().and_then(|changed| match changed {
                true => self.current(),
                false => Ok(None),
            });
            match read {
                Ok(Some(cursor)) => {
                    failing = None;
                    if !send(cursor) {
                        break;
                    }
                }
                Ok(None) => failing = None,
                Err(e) => {
                    if failing
                        .get_or_insert_with(std::time::Instant::now)
                        .elapsed()
                        > Duration::from_secs(5)
                    {
                        return Err(e);
                    }
                    if super::desktop::follow().switched {
                        self.last = None;
                    }
                }
            }
            std::thread::sleep(POLL);
        }
        Ok(())
    }
}

/// The pointer as a picture that carries it draws it (`draw_pointer`):
/// its image read again only when the cursor handle changes.
#[derive(Default)]
pub struct InPicture {
    handle: Option<(usize, bool)>,
    hot: (i32, i32),
    last: Option<crate::composite::Pointer>,
}

impl InPicture {
    /// What changed of the pointer since the last look, its top left
    /// corner in desktop pixels: `None` for nothing.
    pub fn look(&mut self) -> Option<Look<'_>> {
        let info = cursor_info().ok()?;
        let showing = info.flags.0 & CURSOR_SHOWING.0 != 0 && !info.hCursor.is_invalid();
        let handle = (info.hCursor.0 as usize, showing);
        let (x, y) = (info.ptScreenPos.x, info.ptScreenPos.y);
        if self.handle.replace(handle) != Some(handle) {
            self.last = None;
            if showing
                && let Ok(watcher) = CursorWatcher::open()
                && let Ok(Some(read)) = watcher.image()
                && let Control::Cursor {
                    width,
                    height,
                    hot_x,
                    hot_y,
                    rgba,
                } = read.message
            {
                let mut pixels = Vec::with_capacity(rgba.len());
                for p in rgba.as_chunks::<4>().0 {
                    let a = p[3] as u32;
                    let pre = |c: u8| ((c as u32 * a + 127) / 255) as u8;
                    pixels.extend_from_slice(&[pre(p[2]), pre(p[1]), pre(p[0]), p[3]]);
                }
                self.hot = (hot_x as i32, hot_y as i32);
                self.last = Some(crate::composite::Pointer {
                    x: x - self.hot.0,
                    y: y - self.hot.1,
                    width: width as u32,
                    height: height as u32,
                    pixels,
                });
            }
            return Some(match &self.last {
                Some(p) => Look::Shape(p),
                None => Look::Hidden,
            });
        }
        let p = self.last.as_mut()?;
        let at = (x - self.hot.0, y - self.hot.1);
        if (p.x, p.y) == at {
            return None;
        }
        (p.x, p.y) = at;
        Some(Look::Moved(at))
    }
}

impl InPicture {
    /// The pointer as last looked at, when it shows.
    pub fn last(&self) -> Option<&crate::composite::Pointer> {
        self.last.as_ref()
    }
}

/// What changed of the pointer ([`InPicture::look`]).
pub enum Look<'a> {
    /// A new image, at its place.
    Shape(&'a crate::composite::Pointer),
    /// The same image, its top left corner here now.
    Moved((i32, i32)),
    Hidden,
}

/// Where the pointer is, in desktop pixels.
pub fn pointer_position() -> anyhow::Result<(i32, i32)> {
    let mut p = POINT::default();
    // SAFETY: an out-pointer to a local.
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) }
        .context("Windows would not say where the pointer is")?;
    Ok((p.x, p.y))
}
