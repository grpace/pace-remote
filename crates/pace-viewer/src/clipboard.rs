//! This machine's clipboard, through SDL, on the window's thread: read
//! when SDL says it changed, and written with what the host copied.
//!
//! Text goes through SDL's text calls, which every platform maps to its
//! own text format; a PNG image is offered as `image/png`, with the text
//! beside it when there is both. Content the host gave is recognized by
//! its digest when SDL reports it back, so it is never offered back.
//!
//! On Windows SDL maps `image/png` to the clipboard's `PNG` format and
//! `image/bmp` to its bitmap (`CF_DIB`). Many programs copy only a bitmap
//! (Paint, Print Screen, .NET) and some paste only one, so there an image
//! is read from the bitmap when no PNG is there, and an image from the
//! host is put there as a bitmap (SDL there sets one image format only).
//!
//! On X11 a copy is read off the window's thread (`x11_clip`), since its
//! owner takes a good part of a second to hand over a large one and the
//! stream would stop for that long. Windows and macOS hand it over from
//! memory; a Wayland window can only be given it through SDL.
//!
//! A large copy from the host is claimed instead of carried (`pace_clipboard`):
//! a thread of its own holds this machine's clipboard for it, and it
//! crosses when something pastes, without the window waiting. SDL serves
//! a paste on the window's thread, so SDL never holds a claim. Where the
//! system offers no other way to hold the clipboard (a GNOME desktop on
//! Wayland), the copy is fetched at once, as a small one is.

use pace_clipboard::{Claimer, Owner};
use pace_protocol::share::Clip;
use sdl3::sys::everything as sys;
use std::{
    ffi::{CStr, CString, c_char, c_void},
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicPtr, Ordering},
    },
};

const PNG: &CStr = c"image/png";
#[cfg(windows)]
const BMP: &CStr = c"image/bmp";

/// Mime types the text is offered under next to an image: what SDL itself
/// uses for text on each platform.
const TEXT_TYPES: [&CStr; 5] = [
    c"text/plain;charset=utf-8",
    c"text/plain",
    c"UTF8_STRING",
    c"TEXT",
    c"STRING",
];

#[derive(Default)]
pub struct LocalClipboard {
    /// The digest of the content last put here from the host, or last
    /// offered to it: either way, not to be offered again.
    known: Option<u64>,
    /// The digest of the content last put here from the host, to clear it
    /// when the host's next copy does not come.
    from_host: Option<u64>,
    /// A read under way off this thread (X11).
    reading: Option<Reading>,
    /// Holds this machine's clipboard for what the host claimed on it.
    owner: Option<Arc<Owner>>,
    /// A change was reported while a claim was held: it may have been
    /// the claim's own, or a copy that just replaced it. Looked at again
    /// once the owner has heard.
    recheck: bool,
}

/// A read of the clipboard on a thread of its own.
struct Reading {
    done: std::sync::mpsc::Receiver<anyhow::Result<Clip>>,
    /// To learn what a session starts with, rather than a change to offer.
    baseline: bool,
    /// The clipboard changed again meanwhile: what this read brings may be
    /// older, so it is read once more.
    again: bool,
}

/// What a finished read of the clipboard brought.
pub enum Read {
    /// Nothing to do: no read ended, or it brought nothing new.
    Nothing,
    /// A new copy to offer.
    Copied(Clip),
    /// A new copy, and the window no longer has the focus: it is read
    /// again when the focus comes back.
    Unfocused,
}

impl LocalClipboard {
    /// The clipboard's content after SDL reported a change, when it is new
    /// to the host: neither what the host just gave, nor what was offered
    /// last, nor what it held when the session started. A copy that holds
    /// nothing within the limits comes back empty with why
    /// (`Clip::withheld`), to be said. On X11 the answer comes later, from
    /// [`Self::poll`].
    pub fn changed(&mut self) -> Option<Clip> {
        // Reading it would fetch what the host copied, to offer it back.
        if self.holds_claim() {
            self.recheck = true;
            return None;
        }
        if off_thread() {
            self.read_off_thread(false);
            return None;
        }
        let started = std::time::Instant::now();
        let clip = read().within_limits();
        tracing::debug!("read the clipboard in {} ms", started.elapsed().as_millis());
        self.judge(clip)
    }

    /// Whether `clip` is new to the host.
    fn judge(&mut self, clip: Clip) -> Option<Clip> {
        if clip.is_empty() {
            return clip.withheld.is_some().then_some(clip);
        }
        let digest = clip.digest();
        if self.known == Some(digest) {
            return None;
        }
        self.known = Some(digest);
        Some(clip)
    }

    /// A session starts: what the clipboard holds now was copied before it
    /// and is never offered to this host.
    pub fn session_started(&mut self) {
        if self.holds_claim() {
            return;
        }
        if off_thread() {
            self.read_off_thread(true);
            return;
        }
        let clip = read().within_limits();
        self.known = (!clip.is_empty()).then(|| clip.digest());
    }

    /// Starts a read on a thread of its own. One is running already: this
    /// change is read once it ends.
    fn read_off_thread(&mut self, baseline: bool) {
        if let Some(reading) = &mut self.reading {
            reading.again |= !baseline;
            return;
        }
        let (tx, done) = std::sync::mpsc::channel();
        #[cfg(target_os = "linux")]
        let spawned = std::thread::Builder::new()
            .name("clipboard-read".into())
            .spawn(move || {
                let _ = tx.send(crate::x11_clip::read());
            });
        #[cfg(not(target_os = "linux"))]
        let spawned: std::io::Result<()> = {
            drop(tx);
            Ok(())
        };
        if spawned.is_ok() {
            self.reading = Some(Reading {
                done,
                baseline,
                again: false,
            });
        }
    }

    /// What a read off this thread brought, once one has ended. `focused`
    /// is whether the window has the focus now: a copy is offered only
    /// then. Call it every turn of the window's loop.
    pub fn poll(&mut self, focused: bool) -> Read {
        use std::sync::mpsc::TryRecvError;
        if self.recheck && !self.holds_claim() {
            self.recheck = false;
            if !focused {
                return Read::Unfocused;
            }
            if let Some(clip) = self.changed() {
                return Read::Copied(clip);
            }
        }
        let Some(reading) = &self.reading else {
            return Read::Nothing;
        };
        let result = match reading.done.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return Read::Nothing,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("the read stopped")),
        };
        let Some(Reading {
            baseline, again, ..
        }) = self.reading.take()
        else {
            return Read::Nothing;
        };
        if again {
            self.read_off_thread(false);
            return Read::Nothing;
        }
        // Asked here when it could not be asked from there.
        let clip = result.unwrap_or_else(|e| {
            tracing::debug!("read the clipboard through SDL: {e:#}");
            read().within_limits()
        });
        if baseline {
            self.known = (!clip.is_empty()).then(|| clip.digest());
            return Read::Nothing;
        }
        if !focused {
            return Read::Unfocused;
        }
        self.judge(clip).map_or(Read::Nothing, Read::Copied)
    }

    /// Puts what the host copied on this machine's clipboard.
    pub fn apply(&mut self, clip: Clip) {
        self.known = Some(clip.digest());
        self.from_host = self.known;
        if let Err(e) = write(clip) {
            tracing::warn!("cannot set this machine's clipboard: {e}");
        }
    }
}

impl LocalClipboard {
    /// Clears this machine's clipboard if it still holds what the host
    /// gave last, never anything copied here since. Returns whether it did.
    pub fn clear_from_host(&mut self) -> bool {
        if let Some(released) = self.release_claim() {
            return released;
        }
        let Some(given) = self.from_host else {
            return false;
        };
        let now = read().within_limits();
        if now.is_empty() || now.digest() != given {
            return false;
        }
        // SAFETY: SDL's clipboard call on the main thread, which this is.
        let cleared = unsafe { sys::SDL_ClearClipboardData() };
        if cleared {
            self.from_host = None;
        }
        cleared
    }
}

impl LocalClipboard {
    /// Starts the thread that can hold this machine's clipboard for a
    /// claim, when this system allows one off the window's thread, and
    /// returns it for the session to claim through.
    pub fn claimer(&mut self) -> Option<Arc<dyn Claimer>> {
        if self.owner.is_none() {
            self.owner = start_owner().map(Arc::new);
        }
        self.owner.clone().map(|o| o as Arc<dyn Claimer>)
    }

    fn holds_claim(&self) -> bool {
        self.owner.as_ref().is_some_and(|o| o.holds())
    }

    /// Lets go of a claim the clipboard still holds. `None` when it holds
    /// none: there is then nothing to say about one.
    fn release_claim(&mut self) -> Option<bool> {
        let owner = self.owner.as_ref().filter(|o| o.holds())?;
        owner.drop_claim();
        Some(true)
    }
}

/// The thread that holds a claim, on this window's system.
fn start_owner() -> Option<Owner> {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: SDL's video call on the main thread, which this is; the
        // returned string is SDL's own, read at once.
        let driver = unsafe {
            let name = sys::SDL_GetCurrentVideoDriver();
            (!name.is_null()).then(|| CStr::from_ptr(name).to_string_lossy().into_owned())
        };
        match driver.as_deref() {
            Some("x11") => Owner::start(|| pace_clipboard::x11::X11Clipboard::connect(None)),
            Some("wayland") => Owner::start(pace_clipboard::wlr::WlrClipboard::connect),
            _ => None,
        }
    }
    #[cfg(windows)]
    {
        Owner::start(pace_clipboard::windows::WinClipboard::open)
    }
    #[cfg(target_os = "macos")]
    {
        Owner::start(pace_clipboard::mac::ClaimBoard::open)
    }
}

/// The most this machine's clipboard holds of one kind put there from the
/// host. SDL serves a paste on X11 in a single request, which an X server
/// takes up to 16 MiB of (its BIG-REQUESTS maximum, by default), less the
/// request's own header: more fails there and stalls the window for
/// seconds. Wayland, Windows and macOS take what the protocol carries.
pub fn most_held() -> usize {
    // SAFETY: SDL's video call on the main thread, which this is; the
    // returned string is SDL's own, read at once.
    let driver = unsafe {
        let name = sys::SDL_GetCurrentVideoDriver();
        (!name.is_null()).then(|| CStr::from_ptr(name).to_bytes() == b"x11")
    };
    if driver == Some(true) {
        (16 << 20) - (64 << 10)
    } else {
        pace_protocol::share::MAX_CLIPBOARD as usize
    }
}

/// Whether this window's clipboard is read off its thread: on an X11
/// window, whose display a second connection can ask.
fn off_thread() -> bool {
    // SAFETY: SDL's video call on the main thread, which this is; the
    // returned string is SDL's own, read at once.
    cfg!(target_os = "linux")
        && unsafe {
            let name = sys::SDL_GetCurrentVideoDriver();
            !name.is_null() && CStr::from_ptr(name).to_bytes() == b"x11"
        }
}

/// Whether this program's window has the keyboard focus: the user is
/// working in it, not in another program.
pub fn window_focused() -> bool {
    // SAFETY: SDL's video calls on the main thread, which this is; the
    // pointer is only compared with null.
    unsafe { !sys::SDL_GetKeyboardFocus().is_null() }
}

fn read() -> Clip {
    let mut clip = Clip::default();
    // SAFETY: SDL's clipboard calls on the main thread, which this is (the
    // window's); each returned buffer is SDL-allocated, copied, then freed
    // once.
    unsafe {
        if sys::SDL_HasClipboardText() {
            let text = sys::SDL_GetClipboardText();
            if !text.is_null() {
                clip.text = Some(CStr::from_ptr(text).to_string_lossy().into_owned());
                sys::SDL_free(text as *mut c_void);
            }
        }
        if sys::SDL_HasClipboardData(PNG.as_ptr()) {
            let mut size = 0usize;
            let data = sys::SDL_GetClipboardData(PNG.as_ptr(), &mut size);
            if !data.is_null() {
                clip.png = Some(std::slice::from_raw_parts(data as *const u8, size).to_vec());
                sys::SDL_free(data);
            }
        }
        #[cfg(windows)]
        if clip.png.is_none() && sys::SDL_HasClipboardData(BMP.as_ptr()) {
            let mut size = 0usize;
            let data = sys::SDL_GetClipboardData(BMP.as_ptr(), &mut size);
            if !data.is_null() {
                let bmp = std::slice::from_raw_parts(data as *const u8, size);
                // A BMP file: the bitmap after its 14-byte file header.
                if let Some(dib) = bmp.strip_prefix(b"BM").and_then(|_| bmp.get(14..)) {
                    clip.png = pace_protocol::bitmap::dib_to_png(dib);
                    if clip.png.is_none() {
                        clip.withheld = pace_protocol::bitmap::dib_refusal(dib);
                    }
                }
                sys::SDL_free(data);
            }
        }
    }
    clip
}

/// Puts this text on this device's clipboard: something copied in the
/// window itself. On the main thread, as all of SDL's clipboard is.
pub fn copy_here(text: &str) {
    if let Err(e) = write(Clip {
        text: Some(text.to_owned()),
        ..Clip::default()
    }) {
        tracing::warn!("couldn't copy: {e}");
    }
}

fn write(clip: Clip) -> Result<(), String> {
    let Some(png) = clip.png else {
        let Some(text) = clip.text else {
            return Ok(());
        };
        // Text with a NUL in it is cut there, as any C clipboard would.
        let text = CString::new(text).unwrap_or_else(|e| {
            let end = e.nul_position();
            CString::new(&e.into_vec()[..end]).expect("no NUL before the first")
        });
        // SAFETY: a valid C string; main thread.
        return if unsafe { sys::SDL_SetClipboardText(text.as_ptr()) } {
            Ok(())
        } else {
            Err(sdl_error())
        };
    };
    let held = Box::new(Held {
        text: clip.text,
        #[cfg(windows)]
        bmp: pace_protocol::bitmap::png_to_dib(&png).map(|dib| {
            // A BMP file's header before the bitmap: "BM", the file's size,
            // two reserved words, and where the pixels start (the bitmap
            // that `png_to_dib` makes has no palette).
            let mut bmp = b"BM".to_vec();
            bmp.extend_from_slice(&(14 + dib.len() as u32).to_le_bytes());
            bmp.extend_from_slice(&[0; 4]);
            bmp.extend_from_slice(&(14u32 + 40).to_le_bytes());
            bmp.extend_from_slice(&dib);
            bmp
        }),
        png,
    });
    let mut types: Vec<*const c_char> = Vec::new();
    if held.text.is_some() {
        types.extend(TEXT_TYPES.iter().map(|t| t.as_ptr()));
    }
    // SDL on Windows puts only the first image type it is given on the
    // clipboard: the bitmap, which every program that pastes an image
    // takes, where few take Windows' "PNG" format. Its alpha is laid on
    // white.
    #[cfg(windows)]
    if held.bmp.is_some() {
        types.push(BMP.as_ptr());
    }
    types.push(PNG.as_ptr());
    let userdata = Box::into_raw(held) as *mut c_void;
    GIVEN.store(userdata, Ordering::SeqCst);
    // SAFETY: SDL copies the mime type list; `userdata` is a `Held` that
    // `provide` reads and `release` frees, once, when SDL is done with it.
    let ok = unsafe {
        sys::SDL_SetClipboardData(
            Some(provide),
            Some(release),
            userdata,
            types.as_ptr(),
            types.len(),
        )
    };
    if ok {
        return Ok(());
    }
    let error = sdl_error();
    // A failed set may leave the `Held` with SDL (the system refused it
    // after SDL kept it) or may already have released it. Clearing makes
    // SDL release whatever it still holds, so `release` runs exactly once.
    // SAFETY: SDL's clipboard call on the main thread, which this is.
    unsafe { sys::SDL_ClearClipboardData() };
    // Only when SDL refused before keeping it (no video at all) is it
    // still ours, and `release` has not run.
    if GIVEN
        .compare_exchange(userdata, null_mut(), Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        // SAFETY: from `Box::into_raw` above, and SDL never released it.
        drop(unsafe { Box::from_raw(userdata as *mut Held) });
    }
    Err(error)
}

/// The `Held` last handed to SDL, until SDL releases it: how `write` tells
/// whether a failed set left it with SDL.
static GIVEN: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

/// Content handed to SDL to serve to programs that paste.
struct Held {
    text: Option<String>,
    png: Vec<u8>,
    /// The image as a BMP file, for programs that paste only bitmaps.
    #[cfg(windows)]
    bmp: Option<Vec<u8>>,
}

unsafe extern "C" fn provide(
    userdata: *mut c_void,
    mime_type: *const c_char,
    size: *mut usize,
) -> *const c_void {
    // SAFETY: SDL passes back the `Held` it was given, alive until
    // `release`; `mime_type` is null or a C string; `size` is writable.
    unsafe {
        let held = &*(userdata as *const Held);
        *size = 0;
        if mime_type.is_null() {
            return std::ptr::null();
        }
        let mime = CStr::from_ptr(mime_type);
        #[cfg(windows)]
        if mime == BMP
            && let Some(bmp) = &held.bmp
        {
            *size = bmp.len();
            return bmp.as_ptr() as *const c_void;
        }
        if mime == PNG {
            *size = held.png.len();
            held.png.as_ptr() as *const c_void
        } else if let Some(text) = held.text.as_ref().filter(|_| TEXT_TYPES.contains(&mime)) {
            *size = text.len();
            text.as_ptr() as *const c_void
        } else {
            std::ptr::null()
        }
    }
}

unsafe extern "C" fn release(userdata: *mut c_void) {
    let _ = GIVEN.compare_exchange(userdata, null_mut(), Ordering::SeqCst, Ordering::SeqCst);
    // SAFETY: SDL calls this once, with the pointer from `Box::into_raw`,
    // and `write` frees it itself only when SDL never kept it.
    drop(unsafe { Box::from_raw(userdata as *mut Held) });
}

fn sdl_error() -> String {
    // SAFETY: SDL returns a valid, possibly empty, C string.
    unsafe { CStr::from_ptr(sys::SDL_GetError()) }
        .to_string_lossy()
        .into_owned()
}
