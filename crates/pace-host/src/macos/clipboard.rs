//! The Mac's clipboard: AppKit's general pasteboard. Text travels as UTF-8
//! strings; images as PNG, which a Mac program that copies only TIFF (as
//! many do) has converted on the way out, and which goes onto the
//! pasteboard as both PNG and TIFF on the way in.
//!
//! macOS has no notice for pasteboard changes; its change count, read
//! every poll, says the same thing for the cost of one call, as the
//! Windows host's sequence number does.
//!
//! Since macOS 15.4 a program that reads the general pasteboard without
//! the user pasting is asked about: the first read shows an alert, and
//! System Settings then lists the program under Privacy & Security, Paste
//! from Other Apps, as Ask, Always Allow or Always Deny. A host set to Ask
//! would put an alert on the Mac's screen at every copy, so it reads only
//! when allowed (or the first time, which is what makes it appear in that
//! list), and says what to change otherwise. Putting the viewer's content
//! on the pasteboard is never asked about.
//!
//! Every image is judged by the size its header declares
//! (`pace_protocol::share::image_refusal`, the rule every platform holds
//! to) before AppKit decodes it to change its format: a few kilobytes of
//! PNG or TIFF can stand for gigabytes of pixels.
//!
//! A claim is held by a small process of its own (`pace_clipboard::mac`), since
//! AppKit asks for promised data only on a program's main thread.

use crate::platform::{Screen, SystemClipboard};
use pace_clipboard::{Board, Promised, mac::Keeper};
use pace_protocol::share::{Clip, ClipKind, MAX_CLIPBOARD, NotCarried, image_refusal, png_refusal};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// How often the change count is read while waiting.
const POLL: Duration = Duration::from_millis(50);

/// Where System Settings lists the programs that read the pasteboard.
pub const PASTE_PANE: &str = "System Settings, Privacy & Security, Paste from Other Apps";

unsafe extern "C" {
    fn pace_pb_change_count() -> i64;
    fn pace_pb_access_behavior() -> i32;
    fn pace_pb_read(
        text: *mut *mut u8,
        text_len: *mut usize,
        png: *mut *mut u8,
        png_len: *mut usize,
        tiff: *mut *mut u8,
        tiff_len: *mut usize,
        max_png: usize,
        max_tiff: usize,
        over: *mut usize,
    );
    fn pace_pb_free(buffer: *mut u8);
    fn pace_image_size(data: *const u8, len: usize, width: *mut u32, height: *mut u32) -> i32;
    fn pace_image_convert(
        data: *const u8,
        len: usize,
        to_png: i32,
        out: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32;
    fn pace_pb_write(
        text: *const u8,
        text_len: usize,
        png: *const u8,
        png_len: usize,
        tiff: *const u8,
        tiff_len: usize,
    ) -> i64;
}

/// Takes a buffer the shim malloc'd, copies it out and frees it.
///
/// # Safety
/// `p` is null, or a buffer of `len` bytes from the shim, not yet freed.
unsafe fn take(p: *mut u8, len: usize) -> Option<Vec<u8>> {
    (!p.is_null()).then(|| {
        // SAFETY: per the contract, `p` holds `len` bytes; it is freed
        // once, after the copy.
        unsafe {
            let v = std::slice::from_raw_parts(p, len).to_vec();
            pace_pb_free(p);
            v
        }
    })
}

/// The image (PNG or TIFF) in another format, after checking the size its
/// header declares against the rule: `None`, with the reason logged, when
/// it is refused or AppKit cannot read it.
/// The pixel size an image's header declares, read without decoding it.
fn declared(image: &[u8]) -> Option<(u32, u32)> {
    let (mut w, mut h) = (0u32, 0u32);
    // SAFETY: `image` is valid for its length during the call, which only
    // reads its header; `w` and `h` are writable.
    (unsafe { pace_image_size(image.as_ptr(), image.len(), &mut w, &mut h) } != 0).then_some((w, h))
}

fn convert(image: &[u8], to_png: bool) -> Option<Vec<u8>> {
    let Some((w, h)) = declared(image) else {
        tracing::debug!("the clipboard holds an image macOS cannot read");
        return None;
    };
    if let Some(why) = image_refusal(w, h) {
        tracing::warn!("a clipboard image was left out: {why}");
        return None;
    }
    let (mut out, mut out_len) = (std::ptr::null_mut(), 0usize);
    // SAFETY: `image` is valid during the call; the out-pointers are
    // writable, and what the shim fills is taken once.
    unsafe {
        pace_image_convert(
            image.as_ptr(),
            image.len(),
            to_png as i32,
            &mut out,
            &mut out_len,
        );
        take(out, out_len)
    }
}

/// What macOS does when this program reads the pasteboard on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Not asked yet: the first read shows an alert.
    NotAsked,
    /// An alert at every read.
    Ask,
    Allowed,
    Denied,
}

/// What macOS does now when this program reads the pasteboard.
pub fn access() -> Access {
    // SAFETY: no arguments.
    match unsafe { pace_pb_access_behavior() } {
        0 => Access::NotAsked,
        1 => Access::Ask,
        3 => Access::Denied,
        _ => Access::Allowed,
    }
}

pub struct MacClipboard {
    /// The change count last seen, and the one this program's own last
    /// write produced.
    seen: i64,
    ours: i64,
    /// Whether the first read was already let through to make macOS ask.
    asked: bool,
    /// Whether the refusal was logged, so it is said once.
    said: bool,
    /// The process that holds a claim, once one was made.
    keeper: Option<Keeper>,
}

impl SystemClipboard for MacClipboard {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        // SAFETY: no arguments.
        let seen = unsafe { pace_pb_change_count() };
        Ok(Self {
            seen,
            ours: -1,
            asked: false,
            said: false,
            keeper: None,
        })
    }
}

impl Board for MacClipboard {
    fn wait_for_change(&mut self, timeout: Duration) -> anyhow::Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            // SAFETY: no arguments.
            let now = unsafe { pace_pb_change_count() };
            if now != self.seen {
                self.seen = now;
                if now != self.ours {
                    return Ok(true);
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(false);
            }
            std::thread::sleep(left.min(POLL));
        }
    }

    fn read(&mut self) -> anyhow::Result<Clip> {
        match access() {
            Access::Allowed => {}
            Access::NotAsked if !self.asked => self.asked = true,
            refused => {
                if !std::mem::replace(&mut self.said, true) {
                    tracing::warn!(
                        "what is copied on this Mac is not sent to viewers: macOS {} pace-host \
                         reading the clipboard. Set pace-host to Always Allow in {PASTE_PANE}",
                        if refused == Access::Denied {
                            "denies"
                        } else {
                            "asks before each time"
                        }
                    );
                }
                return Ok(Clip::default());
            }
        }
        let (mut text, mut text_len) = (std::ptr::null_mut(), 0usize);
        let (mut png, mut png_len) = (std::ptr::null_mut(), 0usize);
        let (mut tiff, mut tiff_len) = (std::ptr::null_mut(), 0usize);
        let mut over = 0usize;
        // SAFETY: seven out-pointers to fill; each buffer the shim fills is
        // taken (copied out within its length and freed) exactly once.
        let (text, png, tiff) = unsafe {
            pace_pb_read(
                &mut text,
                &mut text_len,
                &mut png,
                &mut png_len,
                &mut tiff,
                &mut tiff_len,
                MAX_CLIPBOARD as usize,
                4 * MAX_CLIPBOARD as usize,
                &mut over,
            );
            (
                take(text, text_len),
                take(png, png_len),
                take(tiff, tiff_len),
            )
        };
        // An image over the limit was left out unread: said to the viewer.
        let mut withheld = (over > 0).then_some(NotCarried::TooLarge {
            kind: ClipKind::Png,
            size: over as u64,
        });
        // A TIFF copied alone goes as PNG, once its declared size passes.
        let png = png.or_else(|| {
            let tiff = tiff?;
            if let Some((width, height)) = declared(&tiff)
                && image_refusal(width, height).is_some()
            {
                withheld = Some(NotCarried::TooManyPixels { width, height });
                return None;
            }
            convert(&tiff, true)
        });
        if let Some(why) = png.as_deref().and_then(png_refusal) {
            tracing::warn!("a clipboard image was left out: {why}");
        }
        // The TIFF beside a PNG too large carried the image after all.
        if png.is_some() {
            withheld = None;
        }
        let clip = Clip {
            text: text.map(|b| String::from_utf8_lossy(&b).into_owned()),
            png,
            withheld,
        };
        Ok(clip.within_limits())
    }

    fn set(&mut self, clip: Clip) -> anyhow::Result<()> {
        // What a viewer sent passed the size rule when it was fetched;
        // judged again here, before AppKit decodes it, so no other path
        // can bring a picture past it.
        let clip = clip.within_limits();
        // An image goes as PNG and as TIFF, the type older Mac programs
        // paste.
        let tiff = clip.png.as_deref().and_then(|p| convert(p, false));
        let (tiff, tiff_len) = tiff
            .as_deref()
            .map_or((std::ptr::null(), 0), |t| (t.as_ptr(), t.len()));
        let (text, text_len) = clip
            .text
            .as_deref()
            .map_or((std::ptr::null(), 0), |t| (t.as_ptr(), t.len()));
        let (png, png_len) = clip
            .png
            .as_deref()
            .map_or((std::ptr::null(), 0), |p| (p.as_ptr(), p.len()));
        // SAFETY: each pointer is null or valid for its length during the
        // call (`clip` and `tiff` live past it); the shim copies them.
        let count = unsafe { pace_pb_write(text, text_len, png, png_len, tiff, tiff_len) };
        if count < 0 {
            anyhow::bail!("macOS would not take the viewer's clipboard");
        }
        self.ours = count;
        self.seen = count;
        Ok(())
    }

    fn claim(&mut self, promised: Arc<Promised>) -> anyhow::Result<()> {
        if self.keeper.is_none() {
            self.keeper = Some(Keeper::start()?);
        }
        let count = self.keeper.as_ref().expect("made above").claim(promised)?;
        self.ours = count;
        self.seen = count;
        Ok(())
    }

    fn holds(&self, promised: &Arc<Promised>) -> bool {
        self.keeper.as_ref().is_some_and(|k| k.holds(promised))
    }

    fn release(&mut self, promised: &Arc<Promised>) -> anyhow::Result<()> {
        match &self.keeper {
            Some(keeper) => keeper.release(promised),
            None => Ok(()),
        }
    }
}
