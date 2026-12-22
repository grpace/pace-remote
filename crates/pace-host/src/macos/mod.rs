//! The macOS host's platform pieces: screen capture with ScreenCaptureKit
//! (`capture`), input with CGEvent (`input`), the pointer's shape from
//! AppKit (`cursor`), the clipboard (`clipboard`, AppKit's pasteboard) and
//! what the Mac plays (`audio`, ScreenCaptureKit's system audio) and game
//! controllers (`gamepad`, IOKit's virtual HID devices), which a
//! session uses through the traits in `crate::platform`; the privacy
//! permissions they need, which `doctor` reports; and the microphone an
//! administrator adds for viewers (`microphone_driver`, an audio server
//! plug-in).
//!
//! The Objective-C parts are in `shim/macos.m`, the microphone's two C
//! parts beside it. `keycode` holds the key table, free of system calls.

pub mod audio;
pub mod capture;
pub mod clipboard;
pub mod cursor;
pub mod drag;
pub mod firewall;
pub mod focus;
pub mod gamepad;
pub mod grants;
pub mod hid_keyboard;
pub mod input;
pub mod keycode;
pub mod microphone_driver;

/// A failure of this Mac (the capture stopped, the window server would not
/// answer), as opposed to the network.
#[derive(Debug)]
pub struct LocalFailure(pub String);

impl std::fmt::Display for LocalFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LocalFailure {}

/// Where System Settings shows the Screen Recording switch.
pub const SCREEN_RECORDING_PANE: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";
/// Where System Settings shows the Accessibility switch.
pub const ACCESSIBILITY_PANE: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

pub use system::*;

unsafe extern "C" {
    fn pace_mac_ask_permission(which: std::ffi::c_int);
    fn pace_events_start();
    fn pace_events_pump(seconds: f64);
}

/// Runs `work` on a thread of its own while this thread, the process's
/// main one, runs the system's events, and returns what `work` returns.
///
/// A process hears of displays that appear only through those events:
/// without them, CoreGraphics lists a display made after the first with
/// no mode and no place on the desktop, so a screen made for a viewer a
/// second time (a device turned on its side, the next session) never
/// shows up. Every command that makes one, or reads a screen made for one,
/// runs this way. The events are an application's with no Dock icon,
/// menu bar or window.
pub fn with_display_events<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> anyhow::Result<T> {
    // SAFETY: plain query.
    if unsafe { libc::pthread_main_np() } != 1 {
        return Ok(work());
    }
    let (done_tx, done) = std::sync::mpsc::channel();
    let worker = std::thread::Builder::new()
        .name("main".into())
        .spawn(move || {
            let out = work();
            let _ = done_tx.send(());
            out
        })?;
    // SAFETY: called on the main thread, as checked above.
    unsafe { pace_events_start() };
    while let Err(std::sync::mpsc::TryRecvError::Empty) = done.try_recv() {
        // SAFETY: on the main thread, as checked above.
        unsafe { pace_events_pump(0.1) };
    }
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("the host's main work panicked"))
}

/// The name macOS gives this program in its prompts and in System
/// Settings' lists: the app's, "Pace Remote", when it runs from inside the
/// app bundle (macOS asks for the bundle), and its own otherwise.
pub fn listed_as() -> &'static str {
    static NAME: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        let bundled = std::env::current_exe()
            .ok()
            .and_then(|exe| pace_update::bundle::of_program(&exe.canonicalize().unwrap_or(exe)))
            .is_some();
        if bundled { "Pace Remote" } else { "pace-host" }
    })
}

/// Asks for Screen Recording and Accessibility when this program lacks
/// them. macOS grants them per program: run from Terminal or a remote
/// shell they belong to that, but a host started by launchd is its own
/// program and is asked the first time it runs. Each build asks once for
/// each ([`grants`]): macOS raises its dialog again whenever a program
/// without the grant asks, and a supervisor restarts the host. macOS also
/// shows one of these dialogs at a time and drops a second asked for
/// meanwhile, so each start asks for the first still to be asked. Says in
/// the log what is missing, and keeps what the running host holds where
/// `pace doctor` reads it.
pub fn ask_for_permissions(data_dir: &std::path::Path) {
    use grants::Ask;
    // A stand-in screen reads nothing of this Mac and types nothing.
    if capture::stand_in() {
        return;
    }
    let (screen, input) = (screen_recording_allowed(), accessibility_allowed());
    let asking = if !screen && !grants::asked_before(data_dir, Ask::Screen) {
        Some(Ask::Screen)
    } else if !input && !grants::asked_before(data_dir, Ask::Accessibility) {
        Some(Ask::Accessibility)
    } else {
        None
    };
    if let Some(which) = asking {
        // SAFETY: takes a plain number; shows a system prompt at most.
        unsafe { pace_mac_ask_permission(which as std::ffi::c_int) };
        grants::note_asked(data_dir, which);
    }
    let said = |which| {
        if asking == Some(which) {
            "macOS has asked for it"
        } else if grants::asked_before(data_dir, which) {
            "macOS asked when this build first ran"
        } else {
            "macOS will ask the next time sharing starts"
        }
    };
    if !screen {
        // Opening a capture without it would raise the dialog again.
        capture::note_refused();
        tracing::warn!(
            "this program does not have the Screen Recording permission yet; {}. Turn on \
             {} in System Settings, Privacy & Security, Screen & System Audio Recording, then \
             restart sharing",
            said(Ask::Screen),
            listed_as()
        );
    }
    if !input {
        tracing::warn!(
            "this program does not have the Accessibility permission yet; {}. Turn on {} \
             in System Settings, Privacy & Security, Accessibility",
            said(Ask::Accessibility),
            listed_as()
        );
    }
    grants::keep(data_dir.to_path_buf());
}

/// Asks for Accessibility once for this build, if this program lacks it:
/// for the system service's helper, which types and reads the focus for
/// the service and is never started the way [`ask_for_permissions`]
/// expects. Without the ask macOS never lists the service's copy in
/// Accessibility, and the person has to add it by hand. Screen Recording
/// is asked by the first capture (`system::mac::ask_once`).
pub fn ask_accessibility_once(data_dir: &std::path::Path) {
    use grants::Ask;
    if accessibility_allowed() || grants::asked_before(data_dir, Ask::Accessibility) {
        return;
    }
    // SAFETY: takes a plain number; shows a system prompt at most.
    unsafe { pace_mac_ask_permission(Ask::Accessibility as std::ffi::c_int) };
    grants::note_asked(data_dir, Ask::Accessibility);
    tracing::warn!(
        "this program does not have the Accessibility permission; macOS has asked for it. Turn \
         on {} in System Settings, Privacy & Security, Accessibility: typing and the viewer's \
         keyboard hints need it",
        listed_as()
    );
}

/// Stream pixels per screen pixel, set by the capture when it scales to
/// fit a viewer and read by the pointer watcher, so the pointer's image is
/// in the same pixels as the stream. 1 at full size.
static STREAM_SCALE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn set_stream_scale(scale: f64) {
    STREAM_SCALE.store(scale.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

pub fn stream_scale() -> f64 {
    match f64::from_bits(STREAM_SCALE.load(std::sync::atomic::Ordering::Relaxed)) {
        s if s > 0.0 && s.is_finite() => s,
        _ => 1.0,
    }
}

/// The display the capture shows, set by the capture and read by input and
/// the pointer watcher, so both work on the same display. 0 is the main
/// display.
static SHOWN_DISPLAY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn set_shown_display(id: u32) {
    SHOWN_DISPLAY.store(id, std::sync::atomic::Ordering::Relaxed);
}

pub fn shown_display_id() -> u32 {
    SHOWN_DISPLAY.load(std::sync::atomic::Ordering::Relaxed)
}

/// The display this host made for a viewer (`crate::display::mac`), and
/// the pixels behind each of its points. CoreGraphics tells a process that
/// runs no main run loop nothing of the modes of a display that appeared
/// after it started, so the scale of the one display that can appear that
/// way is kept by whoever made it. An ID of 0 means none.
static MADE_DISPLAY: std::sync::Mutex<(u32, f64)> = std::sync::Mutex::new((0, 1.0));

/// Notes the display made for a viewer and its scale; an ID of 0 forgets
/// it.
pub fn set_made_display(id: u32, scale: f64) {
    unsafe extern "C" {
        fn pace_sck_made_display(display_id: u32, scale: u32);
    }
    *MADE_DISPLAY.lock().unwrap_or_else(|e| e.into_inner()) = (id, scale);
    // SAFETY: stores two numbers the capture shim reads when it opens.
    unsafe { pace_sck_made_display(id, scale.round() as u32) };
}

/// The scale of the display made for a viewer, if `id` is it.
fn made_display_scale(id: u32) -> Option<f64> {
    let made = MADE_DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    (id != 0 && made.0 == id).then_some(made.1)
}

mod system {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct CGPoint {
        pub x: f64,
        pub y: f64,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct CGSize {
        pub width: f64,
        pub height: f64,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct CGRect {
        pub origin: CGPoint,
        pub size: CGSize,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
        fn CGDisplayBounds(display: u32) -> CGRect;
        fn CGDisplayCopyDisplayMode(display: u32) -> *mut c_void;
        fn CGDisplayModeGetPixelWidth(mode: *mut c_void) -> usize;
        fn CGDisplayModeGetPixelHeight(mode: *mut c_void) -> usize;
        fn CGDisplayModeRelease(mode: *mut c_void);
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGSessionCopyCurrentDictionary() -> *const c_void;
        fn CGDisplayIsBuiltin(display: u32) -> u32;
        fn CGDisplayVendorNumber(display: u32) -> u32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            text: *const std::ffi::c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFStringGetCString(
            string: *const c_void,
            buffer: *mut std::ffi::c_char,
            size: isize,
            encoding: u32,
        ) -> bool;
        fn CFBooleanGetValue(boolean: *const c_void) -> bool;
        fn CFRelease(object: *const c_void);
    }

    /// Whether the signed-in user's screen is locked. ScreenCaptureKit
    /// sees no display then, and posted input reaches only the lock screen.
    pub fn screen_locked() -> bool {
        // SAFETY: the session dictionary and the key are released after
        // use; the value is borrowed from the dictionary while it lives.
        unsafe {
            let session = CGSessionCopyCurrentDictionary();
            if session.is_null() {
                return false;
            }
            let key = CFStringCreateWithCString(
                std::ptr::null(),
                c"CGSSessionScreenIsLocked".as_ptr(),
                0x0800_0100, // kCFStringEncodingUTF8
            );
            let value = if key.is_null() {
                std::ptr::null()
            } else {
                CFDictionaryGetValue(session, key)
            };
            let locked = !value.is_null() && CFBooleanGetValue(value);
            if !key.is_null() {
                CFRelease(key);
            }
            CFRelease(session);
            locked
        }
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> u8;
        fn CGPreflightPostEventAccess() -> bool;
    }

    #[link(name = "SystemConfiguration", kind = "framework")]
    unsafe extern "C" {
        fn SCDynamicStoreCopyConsoleUser(
            store: *const c_void,
            uid: *mut u32,
            gid: *mut u32,
        ) -> *const c_void;
        fn SCError() -> i32;
    }

    /// The account whose session has the Mac's own screen, as the system's
    /// configuration store records it: `Ok(None)` at the login window,
    /// `Err` with the store's status when it could not be asked. Only root
    /// writes this record. (`/dev/console` is no substitute: on macOS 27 it
    /// stays root's with someone logged in.)
    pub fn console_user() -> Result<Option<u32>, i32> {
        const NO_KEY: i32 = 1004; // kSCStatusNoKey: nobody is logged in
        let (mut uid, mut gid) = (0u32, 0u32);
        // SAFETY: a null store makes the call use a session of its own, and
        // `uid` and `gid` are locals it writes. The name it returns is ours
        // to release, and is read into a buffer of the size passed, which
        // the call ends with a NUL when it succeeds.
        unsafe {
            let name = SCDynamicStoreCopyConsoleUser(std::ptr::null(), &mut uid, &mut gid);
            if name.is_null() {
                return match SCError() {
                    0 | NO_KEY => Ok(None),
                    status => Err(status),
                };
            }
            let mut text = [0 as std::ffi::c_char; 32];
            let read = CFStringGetCString(
                name,
                text.as_mut_ptr(),
                text.len() as isize,
                0x0800_0100, // kCFStringEncodingUTF8
            );
            CFRelease(name);
            let login_window =
                read && std::ffi::CStr::from_ptr(text.as_ptr()).to_bytes() == b"loginwindow";
            Ok((!login_window).then_some(uid))
        }
    }

    /// Whether this process may record the screen. macOS asks the program
    /// that started it (Terminal, or sshd for a remote shell) for this.
    pub fn screen_recording_allowed() -> bool {
        // SAFETY: no arguments; only reads this process's permission.
        unsafe { CGPreflightScreenCaptureAccess() }
    }

    /// Whether this process may post input events.
    pub fn accessibility_allowed() -> bool {
        // SAFETY: no arguments; only reads this process's permission.
        unsafe { AXIsProcessTrusted() != 0 }
    }

    /// Whether this process may post input events, by either of macOS's
    /// two answers: Accessibility, or the narrower right to post events,
    /// which is what a root agent at the login window holds without
    /// Accessibility (it is not anyone's to grant there).
    pub fn may_post_events() -> bool {
        // SAFETY: no arguments; each only reads this process's rights.
        accessibility_allowed() || unsafe { CGPreflightPostEventAccess() }
    }

    /// The place of the display the capture shows (the main display until
    /// another is chosen) in the global coordinate space, in points (the
    /// unit CGEvent and AppKit use), and how many pixels one point covers.
    pub fn shown_display() -> (CGRect, f64) {
        display_geometry(match super::shown_display_id() {
            // SAFETY: no arguments.
            0 => unsafe { CGMainDisplayID() },
            id => id,
        })
    }

    /// Where a display sits in the global coordinate space, in points, and
    /// how many pixels one point covers.
    pub fn display_geometry(id: u32) -> (CGRect, f64) {
        // SAFETY: plain queries; the mode is released after use.
        unsafe {
            let bounds = CGDisplayBounds(id);
            let mode = CGDisplayCopyDisplayMode(id);
            let scale = if mode.is_null() || bounds.size.width <= 0.0 {
                // No mode is told of a display this host made itself.
                super::made_display_scale(id).unwrap_or(1.0)
            } else {
                let pixels = CGDisplayModeGetPixelWidth(mode) as f64;
                pixels / bounds.size.width
            };
            if !mode.is_null() {
                CGDisplayModeRelease(mode);
            }
            (bounds, scale.max(1.0))
        }
    }

    unsafe extern "C" {
        fn pace_mac_display_name(id: u32, out: *mut std::ffi::c_char, len: usize) -> i32;
    }

    unsafe extern "C" {
        fn pace_mac_lid_closed() -> i32;
    }

    /// What CoreGraphics gives as the vendor of a display it knows nothing
    /// of (`kDisplayVendorIDUnknown`, "unkn"): the placeholder macOS makes
    /// for a Mac with no display connected has it.
    const VENDOR_UNKNOWN: u32 = 0x756e_6b6e;

    /// The vendor every display Pace Remote makes for a viewer carries
    /// (`pace_vd_create`, "PR").
    const VENDOR_MADE: u32 = 0x5052;

    /// Whether display `id` is one Pace Remote made for a viewer, by
    /// whichever of its processes: not one of the Mac's own.
    pub fn is_made_display(id: u32) -> bool {
        // SAFETY: a plain query; an unknown ID answers another vendor.
        unsafe { CGDisplayVendorNumber(id) == VENDOR_MADE }
    }

    /// Whether this Mac has no display of its own lit, leaving out
    /// `except` (the display made for a viewer): a MacBook with its lid
    /// closed and no monitor, or a Mac with no monitor at all. Such a Mac
    /// shows its desktop on the built-in panel nobody sees, or on a
    /// placeholder display macOS makes, and gives either up as soon as
    /// another display appears: a display made for a viewer then becomes
    /// its main and only one, and everything on the desktop moves to it.
    pub fn no_own_display(except: Option<u32>) -> bool {
        let mut ids = [0u32; 16];
        let mut count = 0u32;
        // SAFETY: the buffer holds 16 IDs and that is the limit passed.
        if unsafe { CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut count) } != 0 {
            return false;
        }
        // SAFETY: no arguments.
        let lid_closed = unsafe { pace_mac_lid_closed() } == 1;
        ids[..(count as usize).min(16)]
            .iter()
            .filter(|id| Some(**id) != except)
            .all(|&id| {
                // SAFETY: plain queries of a display ID just listed.
                let (built_in, vendor) =
                    unsafe { (CGDisplayIsBuiltin(id) != 0, CGDisplayVendorNumber(id)) };
                if built_in {
                    lid_closed
                } else {
                    vendor == VENDOR_UNKNOWN
                }
            })
    }

    /// The displays macOS shows now, main one first: each display's ID as
    /// its ID, its name as System Settings gives it, its size in pixels,
    /// and its place in pixels (`composite::place`), since macOS lays
    /// displays out in points and two displays of different scales share no
    /// pixel grid. Every display keeps its own pixels, and displays that
    /// touch in points touch in pixels, and never overlap.
    pub fn displays() -> Vec<crate::platform::Monitor> {
        let mut ids = [0u32; 16];
        let mut count = 0u32;
        // SAFETY: the buffer holds 16 IDs and that is the limit passed.
        if unsafe { CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut count) } != 0 {
            return Vec::new();
        }
        // SAFETY: no arguments.
        let main = unsafe { CGMainDisplayID() };
        let mut points = Vec::new();
        let mut out: Vec<crate::platform::Monitor> = ids[..(count as usize).min(16)]
            .iter()
            .map(|&id| {
                let (bounds, scale) = display_geometry(id);
                // SAFETY: plain queries; the mode is released after use.
                let pixels = unsafe {
                    let mode = CGDisplayCopyDisplayMode(id);
                    if mode.is_null() {
                        None
                    } else {
                        let size = (
                            CGDisplayModeGetPixelWidth(mode) as u32,
                            CGDisplayModeGetPixelHeight(mode) as u32,
                        );
                        CGDisplayModeRelease(mode);
                        Some(size)
                    }
                };
                let (width, height) = pixels.unwrap_or((
                    (bounds.size.width * scale).round() as u32,
                    (bounds.size.height * scale).round() as u32,
                ));
                // A display turned in System Settings keeps its mode's
                // pixels as the panel has them; its bounds, and the
                // picture ScreenCaptureKit takes of it, are turned.
                let (width, height) =
                    if (bounds.size.width < bounds.size.height) != (width < height) {
                        (height, width)
                    } else {
                        (width, height)
                    };
                let mut name = [0 as std::ffi::c_char; 128];
                // SAFETY: `name` is writable for its length.
                let named = unsafe { pace_mac_display_name(id, name.as_mut_ptr(), name.len()) };
                let name = if named != 0 {
                    // SAFETY: the shim NUL-terminates within the buffer.
                    unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) }
                        .to_string_lossy()
                        .into_owned()
                } else {
                    format!("Display {id}")
                };
                points.push(pace_protocol::monitor::Area {
                    x: bounds.origin.x.round() as i32,
                    y: bounds.origin.y.round() as i32,
                    width: bounds.size.width.round().max(1.0) as u32,
                    height: bounds.size.height.round().max(1.0) as u32,
                });
                crate::platform::Monitor {
                    id: id.to_string(),
                    name,
                    x: 0,
                    y: 0,
                    width,
                    height,
                    primary: id == main,
                    arranged: None,
                }
            })
            .collect();
        let pixels: Vec<(u32, u32)> = out.iter().map(|m| (m.width, m.height)).collect();
        let arranged = crate::composite::arranged(&points, &pixels);
        for ((m, a), arranged) in out
            .iter_mut()
            .zip(crate::composite::place(&points, &pixels))
            .zip(arranged)
        {
            (m.x, m.y, m.arranged) = (a.x, a.y, arranged);
        }
        out.sort_by_key(|m| !m.primary);
        out
    }
}

/// Whether macOS will carry this program's Screen Recording and
/// Accessibility grants over to a new build that replaces it. macOS keeps
/// each grant with the program's designated code requirement as it was
/// when the grant was given. An ad-hoc signature (what a build from
/// source, or an unsigned release, has) makes that requirement the
/// program's exact code hash, so any new build is a stranger and has to
/// be granted again, at the Mac. A signature from a certificate makes it
/// the signing identity, which a new build signed the same way still
/// meets. `None` when it cannot be told.
pub fn grants_survive_replacement() -> Option<bool> {
    let exe = std::env::current_exe().ok()?;
    let out = std::process::Command::new("codesign")
        .args(["-d", "-r-"])
        .arg(&exe)
        .output()
        .ok()?;
    // codesign prints the requirement on standard error or output,
    // depending on the version.
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let requirement = text.lines().find_map(|l| {
        l.split_once("designated =>")
            .map(|(_, r)| r.trim().to_owned())
    })?;
    Some(!requirement.starts_with("cdhash"))
}
