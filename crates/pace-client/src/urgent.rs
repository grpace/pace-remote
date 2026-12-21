//! The threads a frame passes on a phone or tablet, ahead of everything
//! else the device does: the session's (which takes the packets in) and
//! the one that hands frames to the decoder.
//!
//! Each works for a fraction of a millisecond a frame and then sleeps, which
//! is what a phone's scheduler takes for background work: left alone, it is
//! put on a slow core and woken late, and the picture waits for it. On a
//! desktop this does nothing.

/// Puts the calling thread among those the system runs for what a person is
/// looking at now.
pub(crate) fn this_thread() {
    #[cfg(target_os = "ios")]
    // SAFETY: changes only the calling thread, and takes no pointers.
    let result = unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0)
    };
    #[cfg(target_os = "android")]
    // `THREAD_PRIORITY_URGENT_DISPLAY`, which an app may give its own
    // threads: 0 here is the calling thread, not the process. One made by
    // the app's main thread may have its higher one already.
    // SAFETY: these read and change only the calling thread, and take no
    // pointers.
    let result = unsafe {
        const URGENT_DISPLAY: libc::c_int = -8;
        if libc::getpriority(libc::PRIO_PROCESS, 0) <= URGENT_DISPLAY {
            0
        } else {
            libc::setpriority(libc::PRIO_PROCESS, 0, URGENT_DISPLAY)
        }
    };
    #[cfg(any(target_os = "ios", target_os = "android"))]
    if result != 0 {
        tracing::debug!("the system kept this thread's priority as it was ({result})");
    }
}
