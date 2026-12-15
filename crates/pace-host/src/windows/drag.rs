//! What is being dragged on a Windows desktop.
//!
//! Windows has no call that says what a drag holds. But a drag tells the
//! window under the pointer, through OLE's drop targets: so a look puts a
//! nearly invisible window of a few pixels under the pointer, which is told
//! of the drag like any window would be, takes its list of files
//! (`CF_HDROP`), refuses the drop and goes away. A drag of something that
//! is not files (text, a virtual file from an archive) gives no list.
//!
//! The drag may run elevated, and then Windows does not let this window
//! hear of it: nothing is found, and nothing goes wrong.

use crate::drag::Look;
use anyhow::Context;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, POINTL, WPARAM},
        System::{
            Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL},
            LibraryLoader::GetModuleHandleW,
            Ole::{
                CF_HDROP, DROPEFFECT, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
                OleInitialize, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
            },
            SystemServices::MODIFIERKEYS_FLAGS,
        },
        UI::{
            Input::KeyboardAndMouse::{
                INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput,
            },
            Shell::{DragQueryFileW, HDROP},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
                HWND_TOPMOST, LWA_ALPHA, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW,
                QS_ALLINPUT, RegisterClassExW, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_SHOWWINDOW,
                SetLayeredWindowAttributes, SetWindowPos, TranslateMessage, WNDCLASSEXW,
                WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
    core::{PCWSTR, Ref, implement, w},
};

/// How long a look waits for the drag to reach the window.
const LOOK_FOR: Duration = Duration::from_millis(600);

/// The window's size, centered on the pointer.
const SIDE: i32 = 17;

/// What the window was told.
type Found = Arc<Mutex<Option<Vec<PathBuf>>>>;

#[implement(IDropTarget)]
struct Target(Found);

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        if let Some(data) = data.as_ref() {
            *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(dropped_files(data));
        }
        // SAFETY: OLE passes a writable effect.
        unsafe { *effect = DROPEFFECT_NONE };
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        _at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        // SAFETY: OLE passes a writable effect.
        unsafe { *effect = DROPEFFECT_NONE };
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn Drop(
        &self,
        _data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        // SAFETY: OLE passes a writable effect.
        unsafe { *effect = DROPEFFECT_NONE };
        Ok(())
    }
}

/// The files a drag's data holds.
fn dropped_files(data: &IDataObject) -> Vec<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    // SAFETY: a valid format; what comes back is released once below, and
    // its handle is read only before that.
    unsafe {
        let Ok(mut medium) = data.GetData(&format) else {
            return Vec::new();
        };
        let drop = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        let mut paths = Vec::new();
        for i in 0..count {
            let len = DragQueryFileW(drop, i, None) as usize;
            let mut name = vec![0u16; len + 1];
            let got = DragQueryFileW(drop, i, Some(&mut name)) as usize;
            paths.push(PathBuf::from(std::ffi::OsString::from_wide(&name[..got])));
        }
        ReleaseStgMedium(&mut medium);
        paths
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the arguments are the ones this procedure was given.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// The window and the thread that keeps it.
pub struct Catcher {
    looks: mpsc::Sender<mpsc::Sender<Look>>,
}

impl Catcher {
    pub fn start() -> anyhow::Result<Self> {
        let (looks, queue) = mpsc::channel();
        let (ready_tx, ready) = mpsc::channel();
        std::thread::Builder::new()
            .name("drag-catcher".into())
            .spawn(move || {
                let found = Found::default();
                let window = match open(found.clone()) {
                    Ok(window) => {
                        let _ = ready_tx.send(Ok(()));
                        window
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                run(window, &found, &queue);
                // SAFETY: the window this thread made.
                unsafe {
                    let _ = RevokeDragDrop(window);
                    let _ = DestroyWindow(window);
                }
            })
            .context("cannot start the drag's thread")?;
        ready.recv().context("the drag's thread stopped")??;
        Ok(Self { looks })
    }

    pub fn look(&self) -> Look {
        let (tx, answer) = mpsc::channel();
        if self.looks.send(tx).is_err() {
            return Look::Nothing;
        }
        answer
            .recv_timeout(LOOK_FOR + Duration::from_secs(1))
            .unwrap_or(Look::Nothing)
    }
}

/// Makes the hidden window and registers it as a drop target.
fn open(found: Found) -> anyhow::Result<HWND> {
    const CLASS: PCWSTR = w!("PaceRemoteDragCatcher");
    // SAFETY: OLE is started on this thread, which keeps it; the class's
    // procedure lives as long as the program; registering twice fails
    // harmlessly.
    unsafe {
        OleInitialize(None).context("cannot start OLE")?;
        let instance = GetModuleHandleW(None).context("no module handle")?;
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            ..Default::default()
        });
        let window = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS,
            w!("Pace Remote drag"),
            WS_POPUP,
            0,
            0,
            SIDE,
            SIDE,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .context("cannot make the drag's window")?;
        // Nearly invisible, and not fully: Windows passes the pointer
        // through a window of alpha 0.
        SetLayeredWindowAttributes(window, COLORREF(0), 1, LWA_ALPHA)
            .context("cannot make the drag's window transparent")?;
        let target: IDropTarget = Target(found).into();
        RegisterDragDrop(window, &target).context("cannot register the drop target")?;
        Ok(window)
    }
}

fn pump() {
    let mut msg = MSG::default();
    // SAFETY: a valid MSG to fill; messages for this thread's windows,
    // and OLE's calls into the drop target, are handled here.
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Moves the pointer by `dx`, so OLE looks at what is under it again.
fn nudge(dx: i32) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy: 0,
                dwFlags: MOUSEEVENTF_MOVE,
                ..Default::default()
            },
        },
    };
    // SAFETY: one valid input of the size stated.
    unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
}

fn run(window: HWND, found: &Found, looks: &mpsc::Receiver<mpsc::Sender<Look>>) {
    loop {
        pump();
        match looks.try_recv() {
            Ok(answer) => {
                let _ = answer.send(catch(window, found));
                continue;
            }
            Err(mpsc::TryRecvError::Disconnected) => return,
            Err(mpsc::TryRecvError::Empty) => {}
        }
        // SAFETY: no handles; wakes on any message or after the timeout.
        unsafe { MsgWaitForMultipleObjects(None, false, 25, QS_ALLINPUT) };
    }
}

/// Puts the window under the pointer until the drag reports to it.
fn catch(window: HWND, found: &Found) -> Look {
    *found.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let mut at = POINT::default();
    // SAFETY: a valid point to fill.
    if unsafe { GetCursorPos(&mut at) }.is_err() {
        return Look::Nothing;
    }
    // SAFETY: the window this thread made.
    let shown = unsafe {
        SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            at.x - SIDE / 2,
            at.y - SIDE / 2,
            SIDE,
            SIDE,
            SWP_SHOWWINDOW | SWP_NOACTIVATE,
        )
    };
    if shown.is_err() {
        return Look::Nothing;
    }
    let deadline = Instant::now() + LOOK_FOR;
    let mut step = 1;
    let files = loop {
        // OLE looks at what is under the pointer when it moves.
        nudge(step);
        step = -step;
        let until = Instant::now() + Duration::from_millis(40);
        while Instant::now() < until {
            pump();
            std::thread::sleep(Duration::from_millis(4));
        }
        if let Some(files) = found.lock().unwrap_or_else(|e| e.into_inner()).take() {
            break files;
        }
        if Instant::now() >= deadline {
            break Vec::new();
        }
    };
    if step < 0 {
        nudge(-1); // back where it was
    }
    // SAFETY: the window this thread made.
    let _ = unsafe { SetWindowPos(window, None, 0, 0, 0, 0, SWP_HIDEWINDOW | SWP_NOACTIVATE) };
    pump();
    if files.is_empty() {
        Look::Nothing
    } else {
        Look::Files(files)
    }
}
