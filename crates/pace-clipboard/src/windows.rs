//! The Windows clipboard. Text travels as `CF_UNICODETEXT`, with line ends
//! turned to `\n` on the way out and back to `\r\n` on the way in; images
//! as the registered "PNG" format, which browsers and Office use, and also
//! as a bitmap (`CF_DIB`), the only image format Paint and many other
//! programs paste. A bitmap offered alone, as Print Screen does, goes to
//! the viewer as a PNG.
//!
//! Windows has a change notice (`AddClipboardFormatListener`), but it
//! needs a window procedure; the clipboard's sequence number, read every
//! poll, says the same thing for the cost of one call. Content is put on
//! the clipboard in full, so it stays after this program exits.
//!
//! A claim ([`Promised`]) uses Windows' delayed rendering: the formats go
//! on the clipboard with no data, and Windows sends this thread's window
//! `WM_RENDERFORMAT` when a program pastes one. The program waits inside
//! `GetClipboardData` meanwhile, for about 30 seconds at most, so a fetch
//! that takes longer ends that paste and its content is kept for the next.
//! A claim is marked as not for clipboard monitors and history, which
//! would otherwise fetch every large copy the moment it is made.

use crate::{Board, Promised};
use anyhow::{Context, anyhow};
use pace_protocol::bitmap::{dib_to_png, png_to_dib};
use pace_protocol::share::{Clip, ClipKind};
use std::{
    cell::{Cell, RefCell},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
                IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
                SetClipboardData,
            },
            LibraryLoader::GetModuleHandleW,
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{CF_DIB, CF_UNICODETEXT},
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HWND_MESSAGE, MSG,
            PM_REMOVE, PeekMessageW, RegisterClassExW, WINDOW_EX_STYLE, WINDOW_STYLE,
            WM_DESTROYCLIPBOARD, WM_RENDERALLFORMATS, WM_RENDERFORMAT, WNDCLASSEXW,
        },
    },
    core::{PCWSTR, w},
};

/// How often the sequence number is read while waiting.
const POLL: Duration = Duration::from_millis(50);

/// How long a paste is held waiting for a claim's content: under the
/// roughly 30 seconds after which Windows gives up on the owner anyway.
const RENDER_LIMIT: Duration = Duration::from_secs(25);

thread_local! {
    /// The claim this thread's window holds, for its window procedure.
    static CLAIM: RefCell<Option<Claimed>> = const { RefCell::new(None) };
    /// The sequence number of this thread's own last change: rendering a
    /// claim moves it too, and that is not another program's copy.
    static OURS: Cell<u32> = const { Cell::new(0) };
}

struct Claimed {
    promised: Arc<Promised>,
    png: u32,
}

/// The window procedure: serves what a claim promised.
unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_RENDERFORMAT => {
            render(wparam.0 as u32);
            LRESULT(0)
        }
        // This program is ending while it holds a claim: what it promised
        // cannot come, and the formats go with it.
        WM_RENDERALLFORMATS => LRESULT(0),
        WM_DESTROYCLIPBOARD => {
            CLAIM.with(|c| *c.borrow_mut() = None);
            LRESULT(0)
        }
        // SAFETY: the arguments are the ones this procedure was given.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// A program pastes `format` of the claim: fetches it (on a thread of its
/// own, so the wait has a limit) and puts it on the clipboard, which
/// Windows has open for the program asking.
fn render(format: u32) {
    let Some((promised, png)) =
        CLAIM.with(|c| c.borrow().as_ref().map(|c| (c.promised.clone(), c.png)))
    else {
        return;
    };
    let text = format == u32::from(CF_UNICODETEXT.0);
    let kind = if text { ClipKind::Text } else { ClipKind::Png };
    let (tx, done) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("clipboard-fetch".into())
        .spawn(move || {
            let _ = tx.send(promised.get(kind));
        });
    if spawned.is_err() {
        return;
    }
    let Ok(Ok(bytes)) = done.recv_timeout(RENDER_LIMIT) else {
        return;
    };
    let data = if text {
        Some(utf16_bytes(&String::from_utf8_lossy(&bytes)))
    } else if format == png {
        Some(bytes.to_vec())
    } else {
        png_to_dib(&bytes)
    };
    if let Some(data) = data
        && let Err(e) = put(format, &data)
    {
        tracing::debug!("could not hand over a claimed copy: {e:#}");
    }
    // SAFETY: no arguments.
    OURS.with(|o| o.set(unsafe { GetClipboardSequenceNumber() }));
}

/// Puts `format` on the open clipboard with no data, to be rendered when a
/// program asks. Windows answers that with a null handle, which the
/// binding reports as an error whatever happened, so whether it took is
/// asked afterwards.
///
/// # Safety
/// The clipboard must be open, with this thread's window as its owner.
unsafe fn promise(format: u32) -> anyhow::Result<()> {
    // SAFETY: per the contract; a null handle asks for delayed rendering.
    unsafe {
        let _ = SetClipboardData(format, None);
        IsClipboardFormatAvailable(format).context("cannot claim the clipboard")
    }
}

/// Text as the clipboard holds it: UTF-16 with `\r\n` line ends and a NUL.
fn utf16_bytes(text: &str) -> Vec<u8> {
    let mut units: Vec<u16> = text.replace('\n', "\r\n").encode_utf16().collect();
    units.push(0);
    units.iter().flat_map(|u| u.to_le_bytes()).collect()
}

pub struct WinClipboard {
    /// A message-only window that owns what this program puts on the
    /// clipboard: `SetClipboardData` needs an owner.
    window: HWND,
    png: u32,
    /// The sequence number last seen.
    seen: u32,
}

impl WinClipboard {
    /// Opens the clipboard, on the thread that will hold it.
    pub fn open() -> anyhow::Result<Self> {
        const CLASS: PCWSTR = w!("PaceRemoteClipboard");
        // SAFETY: a class of this program's, with a procedure that lives
        // as long as the program; registering it twice fails harmlessly.
        // The window is message-only, with no parameters.
        let window = unsafe {
            let instance = GetModuleHandleW(None).context("no module handle")?;
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_proc),
                hInstance: instance.into(),
                lpszClassName: CLASS,
                ..Default::default()
            });
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                w!("Pace Remote clipboard"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance.into()),
                None,
            )
        }
        .context("cannot create the clipboard's window")?;
        // SAFETY: a constant, NUL-terminated name.
        let png = unsafe { RegisterClipboardFormatW(w!("PNG")) };
        // SAFETY: no arguments.
        let seen = unsafe { GetClipboardSequenceNumber() };
        Ok(Self { window, png, seen })
    }
}

impl Board for WinClipboard {
    fn wait_for_change(&mut self, timeout: Duration) -> anyhow::Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            self.pump();
            // SAFETY: no arguments.
            let now = unsafe { GetClipboardSequenceNumber() };
            if now != self.seen {
                self.seen = now;
                if now != OURS.with(Cell::get) {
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
        let _open = Open::new(self.window)?;
        let mut clip = Clip::default();
        // SAFETY: the clipboard is open; each handle is locked, copied out
        // within its reported size, and unlocked before the next call.
        unsafe {
            if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_ok()
                && let Ok(handle) = GetClipboardData(CF_UNICODETEXT.0 as u32)
                && let Some(bytes) = copy_out(handle)
            {
                let units: Vec<u16> = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| u16::from_le_bytes(*b))
                    .take_while(|&u| u != 0)
                    .collect();
                clip.text = Some(String::from_utf16_lossy(&units).replace("\r\n", "\n"));
            }
            if IsClipboardFormatAvailable(self.png).is_ok()
                && let Ok(handle) = GetClipboardData(self.png)
            {
                clip.png = copy_out(handle);
            }
            if clip.png.is_none()
                && IsClipboardFormatAvailable(CF_DIB.0 as u32).is_ok()
                && let Ok(handle) = GetClipboardData(CF_DIB.0 as u32)
                && let Some(dib) = copy_out(handle)
            {
                clip.png = dib_to_png(&dib);
                if clip.png.is_none() {
                    clip.withheld = pace_protocol::bitmap::dib_refusal(&dib);
                }
            }
        }
        Ok(clip.within_limits())
    }

    fn set(&mut self, clip: Clip) -> anyhow::Result<()> {
        let open = Open::new(self.window)?;
        // SAFETY: the clipboard is open with this window as its owner.
        unsafe { EmptyClipboard() }.context("cannot empty the clipboard")?;
        if let Some(text) = &clip.text {
            put(CF_UNICODETEXT.0 as u32, &utf16_bytes(text))?;
        }
        if let Some(png) = &clip.png {
            put(self.png, png)?;
            if let Some(dib) = png_to_dib(png) {
                put(CF_DIB.0 as u32, &dib)?;
            }
        }
        drop(open);
        self.mark_ours();
        Ok(())
    }

    fn claim(&mut self, promised: Arc<Promised>) -> anyhow::Result<()> {
        let open = Open::new(self.window)?;
        // SAFETY: the clipboard is open with this window as its owner; a
        // null handle says the format will be rendered on request.
        unsafe {
            EmptyClipboard().context("cannot empty the clipboard")?;
            if promised.has(ClipKind::Text) {
                promise(CF_UNICODETEXT.0 as u32)?;
            }
            if promised.has(ClipKind::Png) {
                promise(self.png)?;
                promise(CF_DIB.0 as u32)?;
            }
            // Asks monitors and the clipboard's history to leave it alone,
            // or they would fetch every large copy the moment it is made.
            let monitors =
                RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
            put(monitors, &[0])?;
            let history = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
            put(history, &0u32.to_le_bytes())?;
        }
        CLAIM.with(|c| {
            *c.borrow_mut() = Some(Claimed {
                promised,
                png: self.png,
            });
        });
        drop(open);
        self.mark_ours();
        Ok(())
    }

    fn holds(&self, promised: &Arc<Promised>) -> bool {
        CLAIM.with(|c| {
            c.borrow()
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(&c.promised, promised))
        })
    }

    fn release(&mut self, promised: &Arc<Promised>) -> anyhow::Result<()> {
        if self.holds(promised) {
            let open = Open::new(self.window)?;
            // SAFETY: the clipboard is open with this window as its owner.
            unsafe { EmptyClipboard() }.context("cannot empty the clipboard")?;
            drop(open);
            CLAIM.with(|c| *c.borrow_mut() = None);
            self.mark_ours();
        }
        Ok(())
    }
}

impl Drop for WinClipboard {
    fn drop(&mut self) {
        // SAFETY: the window this struct created, on the thread that made it.
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

impl WinClipboard {
    /// This program's own change: not to be reported as another's.
    fn mark_ours(&mut self) {
        // SAFETY: no arguments.
        let now = unsafe { GetClipboardSequenceNumber() };
        OURS.with(|o| o.set(now));
        self.seen = now;
    }

    /// Handles messages for the window, which must not pile up.
    fn pump(&self) {
        let mut msg = MSG::default();
        // SAFETY: a valid MSG to fill; messages for this thread's windows.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
    }
}

/// The clipboard, open; closed when dropped. Another program may hold it
/// for a moment, so opening is tried a few times.
struct Open;

impl Open {
    fn new(window: HWND) -> anyhow::Result<Self> {
        let mut last = None;
        for _ in 0..10 {
            // SAFETY: a window this thread owns.
            match unsafe { OpenClipboard(Some(window)) } {
                Ok(()) => return Ok(Self),
                Err(e) => last = Some(e),
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(anyhow!(
            "another program holds the clipboard: {}",
            last.map(|e| e.to_string()).unwrap_or_default()
        ))
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: this program opened the clipboard.
        let _ = unsafe { CloseClipboard() };
    }
}

/// Copies a clipboard handle's memory out. `None` if it cannot be locked.
///
/// # Safety
/// The clipboard must be open and `handle` one of its current data handles.
unsafe fn copy_out(handle: HANDLE) -> Option<Vec<u8>> {
    let global = HGLOBAL(handle.0);
    // SAFETY: per the contract, `global` is live clipboard memory; it is
    // read only within `GlobalSize` bytes while locked.
    unsafe {
        let size = GlobalSize(global);
        let ptr = GlobalLock(global);
        if ptr.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(ptr as *const u8, size).to_vec();
        let _ = GlobalUnlock(global);
        Some(bytes)
    }
}

/// Puts `bytes` on the open clipboard as `format`. The clipboard owns the
/// memory once it is set.
fn put(format: u32, bytes: &[u8]) -> anyhow::Result<()> {
    // SAFETY: fresh movable memory of the right size, filled while locked,
    // handed to the open clipboard, and freed only if the clipboard refused
    // it.
    unsafe {
        let global = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))
            .context("out of memory for the clipboard")?;
        let ptr = GlobalLock(global);
        if ptr.is_null() {
            let _ = GlobalFree(Some(global));
            anyhow::bail!("cannot lock clipboard memory");
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        let _ = GlobalUnlock(global);
        if let Err(e) = SetClipboardData(format, Some(HANDLE(global.0))) {
            let _ = GlobalFree(Some(global));
            return Err(anyhow!("cannot set the clipboard: {e}"));
        }
    }
    Ok(())
}
