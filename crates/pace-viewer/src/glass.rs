//! When each picture reached this screen, as the system says (a Mac, for
//! `--stats-json`): the compositor reports the moment it put a drawable on
//! the display, or that it never did because a newer one replaced it
//! within the same refresh. Elsewhere nothing is noted.

/// Starts noting, for the renderer that draws into `layer` (SDL's
/// `CAMetalLayer`). Whether it could.
#[cfg(target_os = "macos")]
pub fn watch(layer: *mut std::ffi::c_void) -> bool {
    // SAFETY: the caller passes the live renderer's own layer, which
    // outlives the window.
    unsafe { ffi::pace_mtl_glass_watch(layer) == 1 }
}

/// The next frame drawn carries the picture captured at `captured_us`
/// (this machine's clock); 0 takes the tag back.
pub fn tag(captured_us: u64) {
    #[cfg(target_os = "macos")]
    // SAFETY: a plain store.
    unsafe {
        ffi::pace_mtl_glass_tag(captured_us)
    };
    #[cfg(not(target_os = "macos"))]
    let _ = captured_us;
}

/// What was noted since the last call: each tagged picture's capture time
/// and when it reached the screen, `None` for one that never did.
pub fn take(out: &mut Vec<(u64, Option<u64>)>) {
    out.clear();
    #[cfg(target_os = "macos")]
    {
        let mut tags = [0u64; 64];
        let mut at = [0i64; 64];
        loop {
            // SAFETY: both arrays hold 64 entries.
            let n = unsafe { ffi::pace_mtl_glass_take(tags.as_mut_ptr(), at.as_mut_ptr(), 64) };
            out.extend((0..n).map(|i| (tags[i], (at[i] > 0).then_some(at[i] as u64))));
            if n < 64 {
                break;
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod ffi {
    unsafe extern "C" {
        pub fn pace_mtl_glass_watch(layer: *mut std::ffi::c_void) -> std::ffi::c_int;
        pub fn pace_mtl_glass_tag(tag: u64);
        pub fn pace_mtl_glass_take(tags: *mut u64, at: *mut i64, max: usize) -> usize;
    }
}
