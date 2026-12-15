//! Every key to a screen's tab, while Capture Keys is on and the tab has
//! the keyboard: the shortcuts this computer's desktop would otherwise take
//! for itself (Alt+Tab, the Super keys).
//!
//! - **X11**: a keyboard grab on the app's own connection.
//! - **Wayland**: the keyboard-shortcuts-inhibit protocol, where the
//!   compositor has it.
//! - **Windows**: a low-level keyboard hook that takes those chords and
//!   hands them to the session.
//! - **macOS**: an event tap that does the same, which the system allows
//!   only with the Accessibility permission. Without it, the tab keeps the
//!   keys the app is sent, and says so.

use crate::input::Taps;
use std::sync::Arc;
use winit::window::Window;

/// Holds the keyboard for the app's window.
#[derive(Default)]
pub struct KeyGrab {
    on: bool,
    /// Said once per time it was asked for and could not be had.
    told: bool,
    imp: imp::Grab,
}

impl KeyGrab {
    /// Takes the keyboard, or lets go. Returns words for the person when
    /// the keys cannot be had.
    pub fn set(&mut self, window: &Arc<Window>, taps: &Arc<Taps>, on: bool) -> Option<String> {
        if on == self.on {
            // A grab refused a moment ago (another program held the
            // keyboard) is tried again.
            if on && !self.imp.holding() {
                let _ = self.imp.take(window, taps);
            }
            return None;
        }
        self.on = on;
        if !on {
            self.imp.release();
            self.told = false;
            return None;
        }
        match self.imp.take(window, taps) {
            Ok(()) => None,
            Err(why) if !self.told => {
                self.told = true;
                tracing::info!("the keyboard cannot be captured: {why}");
                Some(why)
            }
            Err(_) => None,
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    use std::time::{Duration, Instant};
    use wayland_client::{
        Connection, Dispatch, EventQueue, Proxy, QueueHandle,
        protocol::{wl_registry, wl_seat::WlSeat, wl_surface::WlSurface},
    };
    use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::{
        zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1 as Manager,
        zwp_keyboard_shortcuts_inhibitor_v1::{self, ZwpKeyboardShortcutsInhibitorV1 as Inhibitor},
    };
    use x11_dl::xlib::{self, Xlib};

    /// How often a refused keyboard grab is tried again.
    const RETRY: Duration = Duration::from_millis(500);

    #[derive(Default)]
    pub struct Grab {
        x11: Option<X11>,
        wayland: Option<Wayland>,
    }

    struct X11 {
        lib: Xlib,
        display: *mut xlib::Display,
        window: xlib::Window,
        held: bool,
        tried: Option<Instant>,
    }

    struct Wayland {
        connection: Connection,
        queue: EventQueue<Bound>,
        bound: Bound,
        surface: WlSurface,
        inhibitor: Option<Inhibitor>,
    }

    #[derive(Default)]
    struct Bound {
        manager: Option<Manager>,
        seat: Option<WlSeat>,
    }

    impl Grab {
        pub fn holding(&self) -> bool {
            self.x11.as_ref().is_none_or(|x| x.held)
        }

        pub fn take(&mut self, window: &Arc<Window>, _taps: &Arc<Taps>) -> Result<(), String> {
            let display = window.display_handle().map_err(|e| e.to_string())?;
            let handle = window.window_handle().map_err(|e| e.to_string())?;
            match (display.as_raw(), handle.as_raw()) {
                (RawDisplayHandle::Xlib(d), RawWindowHandle::Xlib(w)) => {
                    let Some(display) = d.display else {
                        return Err("no X display".to_owned());
                    };
                    let x11 = match self.x11.take() {
                        Some(x11) => x11,
                        None => X11 {
                            lib: Xlib::open().map_err(|e| e.to_string())?,
                            display: display.as_ptr().cast(),
                            window: w.window,
                            held: false,
                            tried: None,
                        },
                    };
                    self.x11.insert(x11).grab()
                }
                (RawDisplayHandle::Wayland(d), RawWindowHandle::Wayland(w)) => {
                    let wayland = match self.wayland.take() {
                        Some(wayland) => wayland,
                        None => Wayland::open(d.display.as_ptr(), w.surface.as_ptr())?,
                    };
                    self.wayland.insert(wayland).inhibit()
                }
                _ => Err("this display has no way to capture the keyboard".to_owned()),
            }
        }

        pub fn release(&mut self) {
            if let Some(x) = &mut self.x11 {
                x.ungrab();
            }
            if let Some(w) = &mut self.wayland {
                w.allow();
            }
        }
    }

    impl X11 {
        fn grab(&mut self) -> Result<(), String> {
            if self.held || self.tried.is_some_and(|t| t.elapsed() < RETRY) {
                return Ok(());
            }
            self.tried = Some(Instant::now());
            // SAFETY: `display` and `window` are winit's, alive as long as
            // the window this was asked for; called on the event loop's
            // thread, the one winit uses the connection on. Events go on
            // to winit (`owner_events`).
            let status = unsafe {
                let status = (self.lib.XGrabKeyboard)(
                    self.display,
                    self.window,
                    xlib::True,
                    xlib::GrabModeAsync,
                    xlib::GrabModeAsync,
                    xlib::CurrentTime,
                );
                (self.lib.XFlush)(self.display);
                status
            };
            if status == xlib::GrabSuccess {
                self.held = true;
                Ok(())
            } else {
                Err(
                    "Another program is holding the keyboard, so Alt+Tab stays on this \
                     computer for now."
                        .to_owned(),
                )
            }
        }

        fn ungrab(&mut self) {
            self.tried = None;
            if std::mem::take(&mut self.held) {
                // SAFETY: as in `grab`.
                unsafe {
                    (self.lib.XUngrabKeyboard)(self.display, xlib::CurrentTime);
                    (self.lib.XFlush)(self.display);
                }
            }
        }
    }

    impl Wayland {
        fn open(
            display: *mut std::ffi::c_void,
            surface: *mut std::ffi::c_void,
        ) -> Result<Self, String> {
            // SAFETY: the display is winit's live connection, which
            // outlives the window; a foreign display is never closed from
            // this side.
            let backend =
                unsafe { wayland_backend::client::Backend::from_foreign_display(display.cast()) };
            let connection = Connection::from_backend(backend);
            // SAFETY: the surface is the app window's, alive on this same
            // connection for as long as the window.
            let id = unsafe {
                wayland_backend::client::ObjectId::from_ptr(WlSurface::interface(), surface.cast())
            }
            .map_err(|e| e.to_string())?;
            let surface = WlSurface::from_id(&connection, id).map_err(|e| e.to_string())?;
            let mut queue = connection.new_event_queue::<Bound>();
            let _registry = connection.display().get_registry(&queue.handle(), ());
            let mut bound = Bound::default();
            queue.roundtrip(&mut bound).map_err(|e| e.to_string())?;
            if bound.manager.is_none() || bound.seat.is_none() {
                return Err(
                    "This desktop keeps its own shortcuts. Pop Out, in full screen, sends every \
                            key it can."
                        .to_owned(),
                );
            }
            Ok(Self {
                connection,
                queue,
                bound,
                surface,
                inhibitor: None,
            })
        }

        fn inhibit(&mut self) -> Result<(), String> {
            if self.inhibitor.is_none()
                && let (Some(manager), Some(seat)) = (&self.bound.manager, &self.bound.seat)
            {
                self.inhibitor =
                    Some(manager.inhibit_shortcuts(&self.surface, seat, &self.queue.handle(), ()));
            }
            let _ = self.queue.dispatch_pending(&mut self.bound);
            self.connection.flush().map_err(|e| e.to_string())
        }

        fn allow(&mut self) {
            if let Some(inhibitor) = self.inhibitor.take() {
                inhibitor.destroy();
                let _ = self.connection.flush();
            }
        }
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for Bound {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            {
                if interface == Manager::interface().name {
                    state.manager = Some(registry.bind(name, 1, qh, ()));
                } else if interface == WlSeat::interface().name && state.seat.is_none() {
                    state.seat = Some(registry.bind(name, version.min(5), qh, ()));
                }
            }
        }
    }

    impl Dispatch<Manager, ()> for Bound {
        fn event(
            _: &mut Self,
            _: &Manager,
            _: <Manager as Proxy>::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<WlSeat, ()> for Bound {
        fn event(
            _: &mut Self,
            _: &WlSeat,
            _: <WlSeat as Proxy>::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<Inhibitor, ()> for Bound {
        fn event(
            _: &mut Self,
            _: &Inhibitor,
            _: zwp_keyboard_shortcuts_inhibitor_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use pace_network::lock::Locked;
    use std::sync::Mutex;
    use windows_sys::Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{
                GetCurrentThread, GetCurrentThreadId, SetThreadPriority,
                THREAD_PRIORITY_TIME_CRITICAL,
            },
        },
        UI::{
            Input::{
                KeyboardAndMouse::{
                    GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_F4, VK_LWIN, VK_RWIN, VK_SPACE,
                    VK_TAB,
                },
                RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices,
            },
            WindowsAndMessaging::{
                CallNextHookEx, GetForegroundWindow, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT,
                LLKHF_ALTDOWN, LLKHF_INJECTED, LLKHF_UP, MSG, PM_NOREMOVE, PeekMessageW,
                PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
                WM_QUIT,
            },
        },
    };
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    /// What the hook needs. A hook has no argument of its own, so it lives
    /// here; it is only ever called on the hook's own thread.
    struct Hooked {
        taps: Arc<Taps>,
        window: isize,
        /// Capture Keys is on and the tab has the keyboard.
        on: bool,
        /// Keys taken while down, so their release is taken too.
        taken: [bool; 256],
    }

    static HOOKED: Mutex<Option<Hooked>> = Mutex::new(None);

    /// The thread the hook runs on. Windows calls a low-level hook on the
    /// thread that set it, and passes the key on, and in the end drops the
    /// hook, when that thread does not answer in time: the window's thread
    /// is busy drawing, so the hook has a message loop of its own. It stays
    /// set from the first capture until the app closes, passing every key
    /// on while nothing is captured, because the focus comes and goes.
    struct HookThread {
        id: u32,
        thread: std::thread::JoinHandle<()>,
    }

    #[derive(Default)]
    pub struct Grab {
        hook: Option<HookThread>,
    }

    /// The key's HID usage, when this chord is one the system would take.
    fn wanted(vk: u16, alt: bool, ctrl: bool) -> Option<u16> {
        match vk {
            VK_LWIN => Some(0xE3),
            VK_RWIN => Some(0xE7),
            VK_TAB if alt => Some(0x2B),
            VK_ESCAPE if alt || ctrl => Some(0x29),
            VK_SPACE if alt => Some(0x2C),
            VK_F4 if alt => Some(0x3D),
            _ => None,
        }
    }

    /// The usage of a key taken while down, for its release.
    fn usage(vk: u16) -> Option<u16> {
        match vk {
            VK_LWIN => Some(0xE3),
            VK_RWIN => Some(0xE7),
            VK_TAB => Some(0x2B),
            VK_ESCAPE => Some(0x29),
            VK_SPACE => Some(0x2C),
            VK_F4 => Some(0x3D),
            _ => None,
        }
    }

    unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            // SAFETY: for `WH_KEYBOARD_LL`, `lparam` points to a
            // `KBDLLHOOKSTRUCT` for the length of this call.
            let key = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
            if key.flags & LLKHF_INJECTED == 0 && take(key) {
                return 1;
            }
        }
        // SAFETY: passes the same arguments on, as a hook must.
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
    }

    fn take(key: &KBDLLHOOKSTRUCT) -> bool {
        let mut hooked = HOOKED.locked();
        let Some(h) = hooked.as_mut() else {
            return false;
        };
        // SAFETY: takes and returns plain values.
        if !h.on || unsafe { GetForegroundWindow() } as isize != h.window {
            return false;
        }
        let vk = key.vkCode as u16;
        let up = key.flags & LLKHF_UP != 0;
        let alt = key.flags & LLKHF_ALTDOWN != 0;
        // SAFETY: takes and returns plain values.
        let ctrl = unsafe { GetAsyncKeyState(VK_CONTROL as i32) } < 0;
        let was = h.taken.get(vk as usize).copied().unwrap_or(false);
        let usage = if up || was {
            if !was {
                return false;
            }
            usage(vk)
        } else {
            wanted(vk, alt, ctrl)
        };
        let Some(usage) = usage else {
            return false;
        };
        if let Some(slot) = h.taken.get_mut(vk as usize) {
            *slot = !up;
        }
        let taps = h.taps.clone();
        drop(hooked);
        taps.system_key(usage, !up);
        true
    }

    impl Grab {
        pub fn holding(&self) -> bool {
            HOOKED.locked().as_ref().is_some_and(|h| h.on)
        }

        pub fn take(&mut self, window: &Arc<Window>, taps: &Arc<Taps>) -> Result<(), String> {
            if self.hook.is_some() {
                if let Some(h) = HOOKED.locked().as_mut() {
                    h.on = true;
                }
                return Ok(());
            }
            let handle = window.window_handle().map_err(|e| e.to_string())?;
            let RawWindowHandle::Win32(w) = handle.as_raw() else {
                return Err("no window to hold the keyboard for".to_owned());
            };
            stop_raw_keyboard();
            *HOOKED.locked() = Some(Hooked {
                taps: taps.clone(),
                window: w.hwnd.get(),
                on: true,
                taken: [false; 256],
            });
            let (ready, started) = std::sync::mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("key-hook".into())
                .spawn(move || hook_thread(ready))
                .map_err(|e| e.to_string())?;
            match started.recv() {
                Ok(Ok(id)) => {
                    self.hook = Some(HookThread { id, thread });
                    Ok(())
                }
                Ok(Err(e)) => {
                    let _ = thread.join();
                    *HOOKED.locked() = None;
                    Err(format!(
                        "Windows refused the keyboard hook ({e}), so Alt+Tab stays on this \
                         computer."
                    ))
                }
                Err(_) => {
                    *HOOKED.locked() = None;
                    Err(
                        "The keyboard hook didn't start, so Alt+Tab stays on this computer."
                            .to_owned(),
                    )
                }
            }
        }

        /// Passes every key on again. The hook stays.
        pub fn release(&mut self) {
            if let Some(h) = HOOKED.locked().as_mut() {
                h.on = false;
                h.taken = [false; 256];
            }
        }
    }

    /// winit registers the keyboard for raw input on every window, and
    /// with that registration in place Windows did not call this process's
    /// low-level hook for keys while its window had the focus, so Alt+Tab
    /// and the Windows key went to the desktop. Nothing here reads the raw
    /// keyboard (keys come as window messages); the raw mouse, which a
    /// locked mouse moves by, stays.
    fn stop_raw_keyboard() {
        const GENERIC_DESKTOP: u16 = 0x01;
        const KEYBOARD: u16 = 0x06;
        let device = RAWINPUTDEVICE {
            usUsagePage: GENERIC_DESKTOP,
            usUsage: KEYBOARD,
            dwFlags: RIDEV_REMOVE,
            hwndTarget: std::ptr::null_mut(),
        };
        // SAFETY: one valid entry, with its size; a removal names no window.
        let done = unsafe {
            RegisterRawInputDevices(&device, 1, std::mem::size_of::<RAWINPUTDEVICE>() as u32)
        };
        if done == 0 {
            tracing::warn!(
                "the raw keyboard could not be turned off: {}",
                std::io::Error::last_os_error()
            );
        }
    }

    /// Sets the hook, says so, and pumps its messages until told to quit.
    fn hook_thread(ready: std::sync::mpsc::Sender<Result<u32, std::io::Error>>) {
        // SAFETY: an all-zero `MSG` is valid; the calls take it by pointer
        // for their length. `hook` lives for the whole program.
        unsafe {
            // Windows gives a hook a few hundred milliseconds, then passes
            // the key on without it: this thread runs ahead of the drawing.
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            let mut msg: MSG = std::mem::zeroed();
            // Makes this thread's message queue, so a quit sent as soon as
            // it is ready is not lost.
            PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
            let handle = SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(hook),
                GetModuleHandleW(std::ptr::null()),
                0,
            );
            if handle.is_null() {
                let _ = ready.send(Err(std::io::Error::last_os_error()));
                return;
            }
            let _ = ready.send(Ok(GetCurrentThreadId()));
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}
            UnhookWindowsHookEx(handle);
        }
    }

    impl Drop for Grab {
        fn drop(&mut self) {
            if let Some(hook) = self.hook.take() {
                // SAFETY: takes plain values; the thread made its queue
                // before it said it was ready.
                unsafe { PostThreadMessageW(hook.id, WM_QUIT, 0, 0) };
                let _ = hook.thread.join();
            }
            *HOOKED.locked() = None;
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use pace_network::lock::Locked;
    use std::{ffi::c_void, sync::Mutex};

    const SESSION_TAP: u32 = 1;
    const HEAD_INSERT: u32 = 0;
    const DEFAULT_TAP: u32 = 0;
    const KEY_DOWN: u32 = 10;
    const KEY_UP: u32 = 11;
    const TAP_DISABLED_TIMEOUT: u32 = 0xFFFF_FFFE;
    const TAP_DISABLED_INPUT: u32 = 0xFFFF_FFFF;
    const KEYCODE_FIELD: u32 = 9;
    const FLAG_CONTROL: u64 = 1 << 18;
    const FLAG_COMMAND: u64 = 1 << 20;

    type Callback = unsafe extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn CGEventTapCreate(
            tap: u32,
            place: u32,
            options: u32,
            mask: u64,
            callback: Callback,
            user: *mut c_void,
        ) -> *mut c_void;
        fn CGEventTapEnable(tap: *mut c_void, enable: bool);
        fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
        fn CGEventGetFlags(event: *mut c_void) -> u64;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFRunLoopCommonModes: *const c_void;
        fn CFMachPortCreateRunLoopSource(
            allocator: *const c_void,
            port: *mut c_void,
            order: isize,
        ) -> *mut c_void;
        fn CFMachPortInvalidate(port: *mut c_void);
        fn CFRunLoopGetMain() -> *mut c_void;
        fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
        fn CFRunLoopRemoveSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
        fn CFRelease(object: *const c_void);
    }

    /// What the tap's callback needs; it runs on the main thread.
    struct Tapped {
        taps: Arc<Taps>,
        tap: usize,
        /// Keys taken while down, so their release is taken too.
        taken: [bool; 128],
    }

    static TAPPED: Mutex<Option<Tapped>> = Mutex::new(None);

    #[derive(Default)]
    pub struct Grab {
        tap: Option<(usize, usize)>,
    }

    /// The key's HID usage, for the chords macOS keeps for itself.
    fn usage(code: u16) -> Option<u16> {
        Some(match code {
            48 => 0x2B, // Tab
            49 => 0x2C, // Space
            50 => 0x35, // the key above Tab
            53 => 0x29, // Escape
            123 => 0x50,
            124 => 0x4F,
            125 => 0x51,
            126 => 0x52,
            _ => return None,
        })
    }

    fn wanted(code: u16, flags: u64) -> bool {
        let (command, control) = (flags & FLAG_COMMAND != 0, flags & FLAG_CONTROL != 0);
        match code {
            48 | 50 | 53 => command,
            49 => command || control,
            123..=126 => control,
            _ => false,
        }
    }

    unsafe extern "C" fn callback(
        _proxy: *mut c_void,
        kind: u32,
        event: *mut c_void,
        _user: *mut c_void,
    ) -> *mut c_void {
        if kind == TAP_DISABLED_TIMEOUT || kind == TAP_DISABLED_INPUT {
            if let Some(t) = TAPPED.locked().as_ref() {
                // SAFETY: the tap is alive while it is in `TAPPED`.
                unsafe { CGEventTapEnable(t.tap as *mut c_void, true) };
            }
            return event;
        }
        if kind != KEY_DOWN && kind != KEY_UP {
            return event;
        }
        // SAFETY: `event` is the event this callback was handed.
        let (code, flags) = unsafe {
            (
                CGEventGetIntegerValueField(event, KEYCODE_FIELD) as u16,
                CGEventGetFlags(event),
            )
        };
        let mut tapped = TAPPED.locked();
        let Some(t) = tapped.as_mut() else {
            return event;
        };
        let was = t.taken.get(code as usize).copied().unwrap_or(false);
        let down = kind == KEY_DOWN;
        if !(was || (down && wanted(code, flags))) {
            return event;
        }
        let Some(usage) = usage(code) else {
            return event;
        };
        if let Some(slot) = t.taken.get_mut(code as usize) {
            *slot = down;
        }
        let taps = t.taps.clone();
        drop(tapped);
        taps.system_key(usage, down);
        std::ptr::null_mut()
    }

    impl Grab {
        pub fn holding(&self) -> bool {
            self.tap.is_some()
        }

        pub fn take(&mut self, _window: &Arc<Window>, taps: &Arc<Taps>) -> Result<(), String> {
            if self.tap.is_some() {
                return Ok(());
            }
            let mask = (1u64 << KEY_DOWN) | (1u64 << KEY_UP);
            // SAFETY: `callback` lives for the whole program and takes no
            // user pointer.
            let tap = unsafe {
                CGEventTapCreate(
                    SESSION_TAP,
                    HEAD_INSERT,
                    DEFAULT_TAP,
                    mask,
                    callback,
                    std::ptr::null_mut(),
                )
            };
            if tap.is_null() {
                return Err("Cmd+Tab stays on this Mac: allow Pace Remote under System \
                            Settings, Privacy & Security, Accessibility, then turn Capture \
                            Keys on again."
                    .to_owned());
            }
            *TAPPED.locked() = Some(Tapped {
                taps: taps.clone(),
                tap: tap as usize,
                taken: [false; 128],
            });
            // SAFETY: `tap` is the live port just made; the main run loop
            // is the event loop's, and the source is removed in `release`.
            let source = unsafe {
                let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
                CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
                CGEventTapEnable(tap, true);
                source
            };
            self.tap = Some((tap as usize, source as usize));
            Ok(())
        }

        pub fn release(&mut self) {
            *TAPPED.locked() = None;
            if let Some((tap, source)) = self.tap.take() {
                let (tap, source) = (tap as *mut c_void, source as *mut c_void);
                // SAFETY: the port and source made in `take`, each released
                // once here.
                unsafe {
                    CGEventTapEnable(tap, false);
                    CFRunLoopRemoveSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
                    CFMachPortInvalidate(tap);
                    CFRelease(source);
                    CFRelease(tap);
                }
            }
        }
    }

    impl Drop for Grab {
        fn drop(&mut self) {
            self.release();
        }
    }
}
