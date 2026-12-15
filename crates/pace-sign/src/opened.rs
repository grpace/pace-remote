//! A link the app was opened with, where the system hands it over as an
//! event rather than as an argument: a Mac, which sends a clicked
//! `paceremote://` link to the app as an Apple event. Everywhere else the
//! link is an argument (`pace-remote LINK`), and this takes nothing.

/// Starts taking links. Call once, on the main thread, before the app's
/// event loop runs: the link the app was launched with arrives as it
/// starts.
pub fn listen() {
    #[cfg(target_os = "macos")]
    // SAFETY: a call with no arguments, on the main thread.
    unsafe {
        pace_link_listen();
    }
}

/// The link taken since this was last asked, if there was one. Cheap:
/// ask each time the app draws.
pub fn take() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let mut buf = [0u8; 2048];
        // SAFETY: `buf` is writable for the length given, and the shim
        // writes no more than that.
        let n = unsafe { pace_link_take(buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 {
            return String::from_utf8(buf[..n.min(buf.len())].to_vec()).ok();
        }
    }
    None
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn pace_link_listen();
    fn pace_link_take(buf: *mut std::ffi::c_char, cap: usize) -> usize;
}
