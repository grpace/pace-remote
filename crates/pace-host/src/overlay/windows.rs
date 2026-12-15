//! The agent's mark on Windows: each piece a layered, topmost tool window
//! drawn with per-pixel alpha (`UpdateLayeredWindow`), left out of every
//! capture with `WDA_EXCLUDEFROMCAPTURE` (Desktop Duplication, Windows
//! Graphics Capture and GDI alike honor it). Every piece but the chip is
//! also `WS_EX_TRANSPARENT`, so clicks go through it; none takes the
//! focus.
//!
//! Units are physical pixels of the virtual desktop, as the host's are:
//! the process is per-monitor DPI aware, and each monitor's scale sizes
//! the mark on it.

use super::{Backend, Heard, Kind, Located, Rect, Slot};
use pace_protocol::monitor::Monitor;
use std::{cell::RefCell, collections::HashMap};
use tiny_skia::Pixmap;
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM},
        Graphics::Gdi::{
            AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
            CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
            MONITOR_DEFAULTTONEAREST, MonitorFromPoint, ReleaseDC, SelectObject,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HWND_TOPMOST,
                MA_NOACTIVATE, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE,
                SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowDisplayAffinity, SetWindowPos,
                ShowWindow, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow,
                WDA_EXCLUDEFROMCAPTURE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
                WM_MOUSEMOVE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
                WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    },
    core::{PCWSTR, w},
};

const CLASS: PCWSTR = w!("PaceRemoteAgentMark");
/// Sent once the pointer leaves a window that asked (`TrackMouseEvent`).
const WM_MOUSELEAVE: u32 = 0x02A3;

/// What a window heard, by its handle, for `heard` to name by slot.
enum Raw {
    Move { x: i32, y: i32, down: bool },
    Down { x: i32, y: i32 },
    Up { x: i32, y: i32 },
    Leave,
}

thread_local! {
    /// The windows live on this thread, and so does what they hear.
    static HEARD: RefCell<Vec<(isize, Raw)>> = const { RefCell::new(Vec::new()) };
    static TRACKING: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
}

fn point(l: LPARAM) -> (i32, i32) {
    let v = l.0 as u32;
    (
        i32::from(v as u16 as i16),
        i32::from((v >> 16) as u16 as i16),
    )
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let key = hwnd.0 as isize;
    let raw = match msg {
        // Pressing the chip never takes the focus from what had it.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            let tracked = TRACKING.with(|t| t.borrow().contains(&key));
            if !tracked {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: a filled-in structure for a window of this thread.
                if unsafe { TrackMouseEvent(&mut track) }.is_ok() {
                    TRACKING.with(|t| t.borrow_mut().push(key));
                }
            }
            let (x, y) = point(l);
            Some(Raw::Move {
                x,
                y,
                down: w.0 & 0x0001 != 0,
            })
        }
        WM_LBUTTONDOWN => {
            let (x, y) = point(l);
            Some(Raw::Down { x, y })
        }
        WM_LBUTTONUP => {
            let (x, y) = point(l);
            Some(Raw::Up { x, y })
        }
        WM_MOUSELEAVE => {
            TRACKING.with(|t| t.borrow_mut().retain(|k| *k != key));
            Some(Raw::Leave)
        }
        _ => None,
    };
    if let Some(raw) = raw {
        HEARD.with(|h| h.borrow_mut().push((key, raw)));
        return LRESULT(0);
    }
    // SAFETY: the arguments Windows passed in, passed on.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

/// The mark's windows.
pub struct Marks {
    windows: HashMap<Slot, (HWND, bool)>,
}

impl Marks {
    pub fn open() -> anyhow::Result<Self> {
        crate::windows::prepare_process();
        // SAFETY: the class names a procedure of this module and a static
        // name; registering it twice fails harmlessly.
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance.into(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassW(&class);
        }
        tracing::info!("agent marks in layered windows, left out of every capture");
        Ok(Self {
            windows: HashMap::new(),
        })
    }

    fn window(&self, clickable: bool) -> anyhow::Result<HWND> {
        let mut style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        if !clickable {
            style |= WS_EX_TRANSPARENT;
        }
        // SAFETY: a registered class and a static title; the window
        // belongs to this thread, which pumps its messages (`heard`).
        let hwnd = unsafe {
            CreateWindowExW(
                style,
                CLASS,
                w!("Pace Remote Agent Mark"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )?
        };
        // Never in a picture of the screen: no device is sent it.
        // SAFETY: a window this thread just made.
        if let Err(e) = unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) } {
            tracing::warn!(
                "Windows won't leave the agent's mark out of the picture (it needs Windows 10 \
                 version 2004 or later): {e}"
            );
        }
        Ok(hwnd)
    }

    fn draw(hwnd: HWND, rect: Rect, pixels: &Pixmap) -> anyhow::Result<()> {
        let (w, h) = (pixels.width() as i32, pixels.height() as i32);
        // SAFETY: a top-down 32-bit DIB of the piece's size, filled from
        // the pixmap (premultiplied, as UpdateLayeredWindow wants) and
        // freed with its DC before returning.
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let out = std::slice::from_raw_parts_mut(bits.cast::<u8>(), (w * h * 4) as usize);
            for (o, p) in out
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(pixels.data().as_chunks::<4>().0)
            {
                *o = [p[2], p[1], p[0], p[3]];
            }
            let old = SelectObject(dc, bitmap.into());
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let at = POINT {
                x: rect.x,
                y: rect.y,
            };
            let size = SIZE { cx: w, cy: h };
            let from = POINT { x: 0, y: 0 };
            let done = UpdateLayeredWindow(
                hwnd,
                Some(screen),
                Some(&at),
                Some(&size),
                Some(dc),
                Some(&from),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            done?;
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
        Ok(())
    }
}

impl Backend for Marks {
    fn locate(&mut self, monitor: &Monitor) -> Option<Located> {
        let middle = POINT {
            x: monitor.x + monitor.width as i32 / 2,
            y: monitor.y + monitor.height as i32 / 2,
        };
        // SAFETY: plain calls with values; the DPI is written into locals.
        let dpi = unsafe {
            let handle = MonitorFromPoint(middle, MONITOR_DEFAULTTONEAREST);
            let (mut x, mut y) = (96u32, 96u32);
            match GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut x, &mut y) {
                Ok(()) => x,
                Err(_) => 96,
            }
        };
        Some(Located {
            screen: 0,
            x: f64::from(monitor.x),
            y: f64::from(monitor.y),
            w: f64::from(monitor.width),
            h: f64::from(monitor.height),
            art: (f64::from(dpi) / 96.0).max(1.0),
            buffer: 1.0,
        })
    }

    fn put(
        &mut self,
        slot: Slot,
        _located: &Located,
        rect: Rect,
        pixels: &Pixmap,
        clickable: bool,
    ) {
        let hwnd = match self.windows.get(&slot) {
            Some(&(hwnd, was)) if was == clickable => hwnd,
            _ => {
                self.remove(slot);
                match self.window(clickable) {
                    Ok(hwnd) => {
                        self.windows.insert(slot, (hwnd, clickable));
                        hwnd
                    }
                    Err(e) => {
                        tracing::debug!("cannot make a window for the agent's mark: {e}");
                        return;
                    }
                }
            }
        };
        if let Err(e) = Self::draw(hwnd, rect, pixels) {
            tracing::debug!("cannot draw a piece of the agent's mark: {e:#}");
        }
    }

    fn remove(&mut self, slot: Slot) {
        if let Some((hwnd, _)) = self.windows.remove(&slot) {
            // SAFETY: a window this thread made, destroyed once.
            let _ = unsafe { DestroyWindow(hwnd) };
        }
    }

    fn heard(&mut self) -> Vec<Heard> {
        // This thread's messages: the windows' procedure fills `HEARD`.
        // SAFETY: the usual message loop, without waiting.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let raw = HEARD.with(|h| std::mem::take(&mut *h.borrow_mut()));
        let mut out = Vec::new();
        for (key, raw) in raw {
            let Some(slot) = self
                .windows
                .iter()
                .find(|(s, (hwnd, _))| hwnd.0 as isize == key && s.kind == Kind::Chip)
                .map(|(s, _)| *s)
            else {
                continue;
            };
            out.push(match raw {
                Raw::Move { x, y, down } => Heard::Pointer {
                    slot,
                    x: f64::from(x),
                    y: f64::from(y),
                    down,
                },
                Raw::Down { x, y } => Heard::Pointer {
                    slot,
                    x: f64::from(x),
                    y: f64::from(y),
                    down: true,
                },
                Raw::Up { x, y } => Heard::Release {
                    slot,
                    x: f64::from(x),
                    y: f64::from(y),
                },
                Raw::Leave => Heard::Left { slot },
            });
        }
        out
    }
}

impl Drop for Marks {
    fn drop(&mut self) {
        let slots: Vec<Slot> = self.windows.keys().copied().collect();
        for slot in slots {
            self.remove(slot);
        }
    }
}
