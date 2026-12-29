//! Waking and holding a Windows computer's display ([`super`]).
//!
//! `SetThreadExecutionState` holds it, on the thread that asked and for as
//! long as that thread's process lives. It resets the idle timer but does
//! not light a display that is already off: a mouse motion does, a pixel
//! and back in one batch. A running screen saver does not take so small a
//! motion for a person, and is closed the way Windows documents: its
//! windows are asked to close. One that asks for the password runs on a
//! desktop of its own, and Windows shows the lock screen as it closes.

use super::{RENEW, Woken, wait_until_lit};
use crate::{
    display::join,
    platform::Screen,
    windows::{desktop, remote},
};
use std::{
    sync::{
        Once,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM},
        System::{
            Power::{
                DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, ES_CONTINUOUS, ES_DISPLAY_REQUIRED,
                POWERBROADCAST_SETTING, PowerSettingRegisterNotification, SetThreadExecutionState,
            },
            StationsAndDesktops::{
                CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_ENUMERATE, DESKTOP_READOBJECTS,
                DESKTOP_WRITEOBJECTS, EnumDesktopWindows, OpenDesktopW,
            },
            SystemServices::GUID_CONSOLE_DISPLAY_STATE,
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput,
            },
            WindowsAndMessaging::{
                DEVICE_NOTIFY_CALLBACK, EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
                PBT_POWERSETTINGCHANGE, PostMessageW, SPI_GETSCREENSAVERRUNNING,
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW, WM_CLOSE,
            },
        },
    },
    core::{BOOL, PWSTR, w},
};

pub enum Display {
    /// The desktop this process is on.
    Desktop { held: bool },
    /// The service, in session 0: a helper in the console's session, which
    /// is started again when the console moves to another.
    Service(Option<remote::RemoteAwake>),
}

impl Display {
    pub fn new(screen: &Screen) -> Self {
        if remote::in_service() {
            Self::Service(None)
        } else {
            Self::here(screen)
        }
    }

    pub fn here(_: &Screen) -> Self {
        watch_power();
        Self::Desktop { held: false }
    }

    pub fn wake(&mut self, _opening: bool) -> Woken {
        match self {
            Self::Desktop { .. } => wake(),
            Self::Service(helper) => ask(helper, true),
        }
    }

    pub fn hold(&mut self) {
        if let Self::Desktop { held } = self
            && !*held
        {
            // SAFETY: takes flags only; the request is this thread's, which
            // lives as long as this value does.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED) };
            *held = true;
        }
    }

    pub fn renew(&mut self) {
        if let Self::Service(helper) = self {
            ask(helper, false);
        }
    }

    pub fn renews_every(&self) -> Duration {
        RENEW
    }

    pub fn describe(&self) -> String {
        watch_power();
        format!(
            "the display is {}, {}{}",
            match DISPLAY.load(Ordering::Relaxed) {
                OFF => "off",
                ON => "on",
                DIMMED => "dimmed",
                _ => "in a state Windows has not said",
            },
            if saver_running() {
                "a screen saver is running"
            } else {
                "no screen saver is running"
            },
            if join::read_windows().locked {
                ", and it is locked"
            } else {
                ""
            }
        )
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        if let Self::Desktop { held: true } = self {
            // SAFETY: takes flags only; ends this thread's request.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        }
    }
}

fn ask(helper: &mut Option<remote::RemoteAwake>, wake: bool) -> Woken {
    // Twice: the one there is may be in a session that has left the
    // console.
    for _ in 0..2 {
        if helper.is_none() {
            match remote::RemoteAwake::open() {
                Ok(opened) => *helper = Some(opened),
                Err(e) => {
                    tracing::debug!("the display is left as it is: {e:#}");
                    return Woken::default();
                }
            }
        }
        match helper.as_mut().and_then(|helper| helper.ask(wake)) {
            Some(woken) => return woken,
            None => *helper = None,
        }
    }
    Woken::default()
}

const OFF: u32 = 0;
const ON: u32 = 1;
const DIMMED: u32 = 2;
const UNSAID: u32 = u32::MAX;

/// The console's display, as Windows last said (`GUID_CONSOLE_DISPLAY_STATE`).
static DISPLAY: AtomicU32 = AtomicU32::new(UNSAID);

unsafe extern "system" fn power_changed(
    _: *const core::ffi::c_void,
    kind: u32,
    setting: *const core::ffi::c_void,
) -> u32 {
    if kind == PBT_POWERSETTINGCHANGE && !setting.is_null() {
        // SAFETY: for this kind Windows passes a POWERBROADCAST_SETTING,
        // valid for the call, whose data is at least the four bytes read
        // here for the one setting registered.
        unsafe {
            let setting = setting.cast::<POWERBROADCAST_SETTING>();
            if (*setting).PowerSetting == GUID_CONSOLE_DISPLAY_STATE && (*setting).DataLength >= 4 {
                let state = (&raw const (*setting).Data).cast::<u32>().read_unaligned();
                DISPLAY.store(state, Ordering::Relaxed);
            }
        }
    }
    0
}

/// Has Windows say how the display stands, now and whenever it changes,
/// for the life of the process.
fn watch_power() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let subscriber: &'static mut _ = Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(power_changed),
            Context: std::ptr::null_mut(),
        }));
        let mut handle = std::ptr::null_mut();
        // SAFETY: the parameters live for good, as does the function they
        // name, and the handle is a local the call writes. It is never
        // unregistered: the process watches until it ends.
        let asked = unsafe {
            PowerSettingRegisterNotification(
                &GUID_CONSOLE_DISPLAY_STATE,
                DEVICE_NOTIFY_CALLBACK,
                HANDLE((&raw mut *subscriber).cast()),
                &mut handle,
            )
        };
        if asked.is_err() {
            tracing::debug!("Windows will not say whether the display is on: {asked:?}");
            return;
        }
        // It says how things are at once, on a thread of its own.
        let by = Instant::now() + Duration::from_millis(500);
        while DISPLAY.load(Ordering::Relaxed) == UNSAID && Instant::now() < by {
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}

fn saver_running() -> bool {
    let mut running = BOOL(0);
    // SAFETY: this query writes one BOOL, the local passed.
    let asked = unsafe {
        SystemParametersInfoW(
            SPI_GETSCREENSAVERRUNNING,
            0,
            Some((&raw mut running).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    asked.is_ok() && running.as_bool()
}

/// Whether Windows still shows the desktop it gave a screen saver, which it
/// leaves a moment after the saver has ended.
fn on_savers_desktop() -> bool {
    matches!(
        desktop::input_desktop(),
        desktop::InputDesktop::Secure(name) if name.eq_ignore_ascii_case("Screen-saver")
    )
}

fn wake() -> Woken {
    let dark = || DISPLAY.load(Ordering::Relaxed) == OFF;
    let saver = saver_running();
    if !dark() && !saver {
        return Woken::default();
    }
    let idle = join::read_windows().idle;
    join::waking(idle);
    if saver {
        end_saver();
        // Windows goes back to the person's desktop, or to the lock screen,
        // before a motion has anywhere to go.
        let by = Instant::now() + Duration::from_secs(1);
        while saver_running() && Instant::now() < by {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    if dark() {
        light();
    }
    wait_until_lit(|| dark() || saver_running() || on_savers_desktop());
    Woken {
        was_asleep: true,
        idle,
    }
}

/// Lights a display that is off: a mouse motion of a pixel and back.
fn light() {
    // Input goes to the desktop that has the keyboard: the lock screen's,
    // for the service's helper. Never a screen saver's: a thread on it
    // keeps it on the screen after the saver has gone.
    desktop::follow();
    // SAFETY: takes flags only.
    unsafe { SetThreadExecutionState(ES_DISPLAY_REQUIRED) };
    let motion = |dx| INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dwFlags: MOUSEEVENTF_MOVE,
                ..Default::default()
            },
        },
    };
    let motions = [motion(1), motion(-1)];
    // SAFETY: two whole INPUTs, and the size of one.
    if unsafe { SendInput(&motions, size_of::<INPUT>() as i32) } != 2 {
        tracing::debug!("Windows did not take the motion that wakes the display");
    }
}

/// Asks the running screen saver's windows to close: on the desktop of its
/// own that Windows gives one that asks for the password, or on the
/// person's.
fn end_saver() {
    // SAFETY: a static name; the handle is closed below. The callback has
    // the signature both calls declare and uses nothing of the caller's.
    unsafe {
        match OpenDesktopW(
            w!("Screen-saver"),
            DESKTOP_CONTROL_FLAGS(0),
            false,
            DESKTOP_READOBJECTS.0 | DESKTOP_WRITEOBJECTS.0 | DESKTOP_ENUMERATE.0,
        ) {
            Ok(own) => {
                let _ = EnumDesktopWindows(Some(own), Some(close_saver), LPARAM(0));
                let _ = CloseDesktop(own);
            }
            Err(_) => {
                let _ = EnumWindows(Some(close_saver), LPARAM(0));
            }
        }
    }
}

unsafe extern "system" fn close_saver(window: HWND, _: LPARAM) -> BOOL {
    // SAFETY: a window handle Windows just listed; one that is gone since
    // makes each call fail.
    unsafe {
        if IsWindowVisible(window).as_bool() && is_saver(window) {
            let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    true.into()
}

/// Whether the window belongs to a screen saver: every one is a program
/// whose file ends in `.scr`. Nothing else is ever asked to close.
fn is_saver(window: HWND) -> bool {
    let mut process = 0;
    let mut name = [0u16; 1024];
    let mut len = name.len() as u32;
    // SAFETY: out-pointers to locals, the buffer with its length; the
    // process handle is closed before returning.
    let read = unsafe {
        GetWindowThreadProcessId(window, Some(&mut process));
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) else {
            return false;
        };
        let read = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(name.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(handle);
        read
    };
    read.is_ok()
        && String::from_utf16_lossy(&name[..len as usize])
            .to_ascii_lowercase()
            .ends_with(".scr")
}
