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

/// Calls `wake` whenever the app is opened again while it runs (from the
/// Finder, Launchpad, Spotlight or the Dock), is handed a link ([`take`])
/// or becomes the active app (a notification clicked): a Mac's way of
/// asking a running app for its window. Call once, on the main thread, after the app has finished
/// launching. Nothing elsewhere, where a second launch is a second
/// process.
pub fn on_reopen(wake: extern "C" fn()) {
    #[cfg(target_os = "macos")]
    // SAFETY: a function pointer that lives for the program, on the main
    // thread.
    unsafe {
        pace_reopen_listen(wake);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = wake;
}

/// Whether the app shows in the Dock (and the app switcher), or only in
/// the menu bar: what a Mac app does whose window closed while it keeps
/// running there. Shown again, it is brought to the front. On the main
/// thread. Nothing elsewhere.
pub fn dock(shown: bool) {
    #[cfg(target_os = "macos")]
    // SAFETY: a call with a plain argument, on the main thread.
    unsafe {
        pace_dock_shown(shown);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = shown;
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn pace_reopen_listen(wake: extern "C" fn());
    fn pace_dock_shown(regular: bool);
    fn pace_link_listen();
    fn pace_link_take(buf: *mut std::ffi::c_char, cap: usize) -> usize;
}
