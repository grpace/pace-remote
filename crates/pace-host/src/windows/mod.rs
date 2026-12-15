//! The Windows host's platform pieces: screen capture (`capture`), input
//! injection (`input`), the pointer's shape (`cursor`), the clipboard
//! (`clipboard`), sound (`audio`) and game controllers (`gamepad`), which a session uses through the
//! traits in `crate::platform`; the Windows Firewall rule
//! (`firewall`) and the session and desktop this program runs in
//! (`desktop`), which the commands and `doctor` use; and test commands that
//! exercise each piece on its own (`cli`).
//!
//! When the host is a service, the session reaches all of these through
//! helpers in the console session: `winservice` is the service,
//! `console` starts a helper, `helper` is the helper's side, `remote` the
//! service's, `wire` what they say to each other, `sas` Ctrl+Alt+Del,
//! and `policy` who does what as whom.
//!
//! `convert`, `scancode`, `policy` and `wire` hold the arithmetic, the
//! tables, the decisions and the framing, free of Windows calls, so they
//! build and are tested on every platform.

pub mod convert;
#[cfg(windows)]
pub mod drag;
pub mod policy;
pub mod scancode;
pub mod wire;

#[cfg(windows)]
pub mod audio;
#[cfg(windows)]
pub mod capture;
#[cfg(windows)]
pub mod cli;
#[cfg(windows)]
pub mod console;
#[cfg(windows)]
pub mod cursor;
#[cfg(windows)]
pub mod desktop;
#[cfg(windows)]
pub mod display_driver;
#[cfg(windows)]
pub mod ds4;
#[cfg(windows)]
pub mod firewall;
#[cfg(windows)]
pub mod focus;
#[cfg(windows)]
pub mod gamepad;
#[cfg(windows)]
pub mod helper;
#[cfg(windows)]
pub mod input;
#[cfg(windows)]
pub mod nofollow;
#[cfg(windows)]
pub mod remote;
#[cfg(windows)]
pub mod remote_ssh;
#[cfg(windows)]
pub mod sas;
#[cfg(windows)]
pub mod ssh_helper;
#[cfg(windows)]
pub mod vigem;
#[cfg(windows)]
pub mod winservice;

/// Process-wide settings capture, input and the cursor depend on. Called
/// by each of their constructors; only the first call does anything.
#[cfg(windows)]
pub fn prepare_process() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
        };
        // Without this, Windows scales coordinates and screen sizes for a
        // process it assumes cannot handle high DPI, and Desktop
        // Duplication's newer call refuses to run. It fails harmlessly if
        // the executable's manifest already set it.
        // SAFETY: a documented constant; no pointers involved.
        if let Err(e) =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }
        {
            tracing::debug!("DPI awareness not changed: {e}");
        }
    });
}
