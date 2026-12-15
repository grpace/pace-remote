//! What every desktop session is made of, whichever window shows it: the
//! decoder (FFmpeg, on a GPU where one decodes), the thread that feeds it
//! from the session (`pace_client`), the session's events for an
//! interface thread, sound, game controllers, and the system's word on a
//! metered connection.
//!
//! Two programs draw with it: `pace-viewer`, the window of one computer
//! (the app's Pop Out), with its own presenter that leaves pictures on the
//! GPU; and `pace-remote`, the app, which shows several computers in its
//! own window.

// A lock is taken as a panic left it (`pace_network::lock`), so one bug
// on a thread does not panic every thread after it; what may fail says so.
#![cfg_attr(not(test), deny(clippy::unwrap_used))]

pub mod audio;
pub mod convert;
pub mod cursor;
pub mod decode;
pub mod drag;
pub mod events;
pub mod gamepad;
#[cfg(target_os = "macos")]
pub mod mac_touch;
pub mod meter;
pub mod metered;
pub mod motion;
pub mod openh264;
pub mod pipeline;
pub mod scale;
pub mod touch_pad_view;
pub mod touch_prefs;

/// SDL, for a program that reads controllers with [`gamepad`].
pub use sdl3;

/// Ends the process, for the viewer and the app alike. While a thread may
/// still decode on a GPU, or open or close a decoder there (a decoder that
/// took longer to close than the program waits for it), it ends without
/// running the exit handlers: the GPU driver's own tear its context down
/// under that thread, and the process crashes on its way out (in a harness
/// of NVIDIA's NVDEC and Vulkan Video, about 3 exits in 4 with a decode in
/// flight). On Windows it ends without the libraries' detach routines,
/// which would run after that thread was stopped wherever it stood in the
/// driver. The system takes back what the decoder held either way.
pub fn end(code: i32) -> ! {
    if decode::gpu_busy() {
        use std::io::Write as _;
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        // SAFETY: ends the process at once; nothing runs after it.
        #[cfg(unix)]
        unsafe {
            libc::_exit(code)
        };
        // SAFETY: this process's own pseudo-handle; ends it at once, without
        // the libraries' detach routines.
        #[cfg(windows)]
        let _ = unsafe {
            windows::Win32::System::Threading::TerminateProcess(
                windows::Win32::System::Threading::GetCurrentProcess(),
                code as u32,
            )
        };
    }
    std::process::exit(code)
}
