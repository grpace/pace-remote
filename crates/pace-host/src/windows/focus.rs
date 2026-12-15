//! Focus hints on Windows, from UI Automation's focus events; the caret,
//! which UI Automation does not follow, from the foreground thread's GUI
//! info while a text field has the focus.

use crate::{
    focus::Focused,
    platform::{FocusWatcher, Screen},
};
use anyhow::Context;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::ClientToScreen,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::{
            Accessibility::{
                CUIAutomation, IUIAutomation, IUIAutomationElement,
                IUIAutomationFocusChangedEventHandler, IUIAutomationFocusChangedEventHandler_Impl,
                IUIAutomationValuePattern, UIA_ComboBoxControlTypeId, UIA_DocumentControlTypeId,
                UIA_EditControlTypeId, UIA_ValuePatternId,
            },
            WindowsAndMessaging::{
                GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
            },
        },
    },
    core::implement,
};
use windows_core::Ref;

/// How often the caret is read while a text field has the focus.
const CARET: Duration = Duration::from_millis(250);

/// What a focus event found, before it has a field number.
struct Element {
    editable: bool,
    password: bool,
    rect: Option<[i32; 4]>,
    /// The element's runtime ID, which tells one element from another.
    id: Vec<i32>,
}

#[implement(IUIAutomationFocusChangedEventHandler)]
struct Handler {
    tx: mpsc::Sender<Element>,
}

impl IUIAutomationFocusChangedEventHandler_Impl for Handler_Impl {
    fn HandleFocusChangedEvent(
        &self,
        sender: Ref<'_, IUIAutomationElement>,
    ) -> windows_core::Result<()> {
        if let Some(element) = sender.as_ref() {
            let _ = self.tx.send(read(element));
        }
        Ok(())
    }
}

/// Whether the element's value pattern says it can be written.
fn writable(element: &IUIAutomationElement) -> Option<bool> {
    // SAFETY: plain COM calls on a live element.
    unsafe {
        let value: IUIAutomationValuePattern =
            element.GetCurrentPatternAs(UIA_ValuePatternId).ok()?;
        Some(!value.CurrentIsReadOnly().ok()?.as_bool())
    }
}

fn read(element: &IUIAutomationElement) -> Element {
    // SAFETY: plain COM calls on a live element; each failure reads as
    // "not known".
    unsafe {
        let kind = element.CurrentControlType().unwrap_or_default();
        let class = element
            .CurrentClassName()
            .map(|n| n.to_string())
            .unwrap_or_default();
        let editable = if class == "TermControl" || class == "ConsoleWindowClass" {
            // Windows Terminal and the console take typing, and report no
            // value to write.
            true
        } else if kind == UIA_EditControlTypeId {
            writable(element).unwrap_or(true)
        } else if kind == UIA_DocumentControlTypeId || kind == UIA_ComboBoxControlTypeId {
            // A web page is a document too: only one that says it can be
            // written counts.
            writable(element).unwrap_or(false)
        } else {
            false
        };
        let password = element.CurrentIsPassword().is_ok_and(|p| p.as_bool());
        let rect = element.CurrentBoundingRectangle().ok().and_then(|r| {
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            (w > 0 && h > 0).then_some([r.left, r.top, w, h])
        });
        let id = element
            .GetRuntimeId()
            .ok()
            .map(|array| {
                let ids = safe_array_ints(array);
                let _ = windows::Win32::System::Ole::SafeArrayDestroy(array);
                ids
            })
            .unwrap_or_default();
        Element {
            editable,
            password,
            rect,
            id,
        }
    }
}

/// The integers of a one-dimensional `SAFEARRAY`.
///
/// # Safety
/// `array` is a live array of `i32`.
unsafe fn safe_array_ints(array: *mut windows::Win32::System::Com::SAFEARRAY) -> Vec<i32> {
    use windows::Win32::System::Ole::{
        SafeArrayAccessData, SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayUnaccessData,
    };
    // SAFETY: the caller vouches for the array; the data pointer is read
    // only between access and unaccess, for the bounds the array states.
    unsafe {
        let (Ok(low), Ok(high)) = (SafeArrayGetLBound(array, 1), SafeArrayGetUBound(array, 1))
        else {
            return Vec::new();
        };
        let mut data = std::ptr::null_mut();
        if SafeArrayAccessData(array, &mut data).is_err() {
            return Vec::new();
        }
        let count = (high - low + 1).max(0) as usize;
        let out = std::slice::from_raw_parts(data as *const i32, count).to_vec();
        let _ = SafeArrayUnaccessData(array);
        out
    }
}

/// The caret of the foreground window's thread, in screen pixels.
fn caret() -> Option<[i32; 4]> {
    // SAFETY: plain queries; `info` is sized, and every handle comes from
    // the call before it.
    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() {
            return None;
        }
        let thread = GetWindowThreadProcessId(window, None);
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetGUIThreadInfo(thread, &mut info).ok()?;
        if info.hwndCaret.is_invalid() {
            return None;
        }
        let RECT {
            left,
            top,
            right,
            bottom,
        } = info.rcCaret;
        let mut corner = POINT { x: left, y: top };
        ClientToScreen(info.hwndCaret, &mut corner).ok().ok()?;
        (bottom > top).then_some([corner.x, corner.y, (right - left).max(1), bottom - top])
    }
}

pub struct WinFocus;

impl FocusWatcher for WinFocus {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        Ok(Self)
    }

    fn watch(self, stop: &AtomicBool, mut send: impl FnMut(Focused) -> bool) -> anyhow::Result<()> {
        // SAFETY: this thread's COM, undone below.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .context("cannot start COM")?;
        let watched = (|| {
            // SAFETY: a plain COM activation.
            let automation: IUIAutomation =
                unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
                    .context("UI Automation is not available")?;
            let (tx, rx) = mpsc::channel();
            let handler: IUIAutomationFocusChangedEventHandler = Handler { tx: tx.clone() }.into();
            // SAFETY: the handler is a live COM object, removed below.
            unsafe { automation.AddFocusChangedEventHandler(None, &handler) }
                .context("cannot listen for focus changes")?;
            // Where the focus is now: the first event comes only when it
            // moves.
            // SAFETY: a plain COM call.
            if let Ok(element) = unsafe { automation.GetFocusedElement() } {
                let _ = tx.send(read(&element));
            }
            let mut id = Vec::new();
            let mut field = 0u32;
            let mut now: Option<Focused> = None;
            while !stop.load(Ordering::Relaxed) {
                let next = match rx.recv_timeout(CARET) {
                    Ok(element) => {
                        if element.id != id || element.id.is_empty() {
                            id = element.id;
                            field = field.wrapping_add(1);
                        }
                        Some(Focused {
                            editable: element.editable,
                            password: element.password,
                            field,
                            rect: element.editable.then(|| caret().or(element.rect)).flatten(),
                        })
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => now
                        .as_ref()
                        .filter(|f| f.editable)
                        .and_then(|f| caret().filter(|c| f.rect != Some(*c)).map(|c| (f, c)))
                        .map(|(f, c)| Focused {
                            rect: Some(c),
                            ..f.clone()
                        }),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                if let Some(next) = next
                    && now.as_ref() != Some(&next)
                {
                    if !send(next.clone()) {
                        break;
                    }
                    now = Some(next);
                }
            }
            // SAFETY: the handler added above.
            let _ = unsafe { automation.RemoveFocusChangedEventHandler(&handler) };
            anyhow::Ok(())
        })();
        // SAFETY: balances the `CoInitializeEx` above.
        unsafe { CoUninitialize() };
        watched
    }
}
