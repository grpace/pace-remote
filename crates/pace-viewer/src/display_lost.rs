//! The X server going away under the window: its connection killed
//! (`xdotool windowkill`), the server stopped, a remote display dropped.
//!
//! Xlib's answer is to call `exit()` from inside whatever call noticed, on
//! the main thread. Exit handlers then tear down the GPU driver while the
//! decode thread is still using it, which ended 18 of 20 such exits in a
//! segfault. So the viewer takes that answer over: it tells the host
//! goodbye, waits for the decoder to close on its own thread, and leaves
//! without running exit handlers. Xlib does not survive a lost connection,
//! so the process cannot go on either way.

use pace_client::Session;
use pace_network::lock::Locked;
use pace_viewer::pipeline::Control;
use std::{
    ffi::{c_int, c_void},
    io::Write,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

/// What there is to close when the display goes.
static OPEN: Mutex<Option<(Weak<Session>, Arc<Control>)>> = Mutex::new(None);

/// Called by Xlib, on the thread that found the connection dead. Never
/// returns: Xlib would call `exit()` if it did.
unsafe extern "C" fn lost(_display: *mut c_void) -> c_int {
    let _ = writeln!(
        std::io::stderr(),
        "The monitor this window was on went away, so the session ended."
    );
    // `try_lock`: this can interrupt anything on this thread, and a stuck
    // goodbye must not keep a dead window's process alive.
    if let Ok(mut open) = OPEN.try_lock()
        && let Some((session, control)) = open.take()
    {
        if let Some(session) = session.upgrade() {
            session.close();
        }
        control.wait_ended(Duration::from_secs(2));
    }
    // SAFETY: ends the process without running exit handlers, which is
    // the point; nothing after this runs.
    unsafe { libc::_exit(1) }
}

/// From here on, a lost X connection ends `session` in order. Where there
/// is no Xlib (a Wayland-only system) nothing can be lost this way.
pub fn watch(session: &Arc<Session>, control: &Arc<Control>) {
    *OPEN.locked() = Some((Arc::downgrade(session), control.clone()));
    type Handler = unsafe extern "C" fn(*mut c_void) -> c_int;
    type SetHandler = unsafe extern "C" fn(Option<Handler>) -> Option<Handler>;
    // SAFETY: dlopen and dlsym take NUL-terminated names. The handle is
    // kept open for the life of the process, since Xlib will call `lost`,
    // and the symbol has the signature Xlib's header declares for it.
    unsafe {
        let lib = libc::dlopen(c"libX11.so.6".as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD);
        let lib = if lib.is_null() {
            libc::dlopen(c"libX11.so.6".as_ptr(), libc::RTLD_NOW)
        } else {
            lib
        };
        if lib.is_null() {
            return;
        }
        let set = libc::dlsym(lib, c"XSetIOErrorHandler".as_ptr());
        if !set.is_null() {
            std::mem::transmute::<*mut c_void, SetHandler>(set)(Some(lost));
        }
    }
}
