//! What is being dragged on a Mac: AppKit's drag pasteboard, whose change
//! count moves when a drag starts. It is looked at every tenth of a second
//! while a session is open, so a look can tell a drag begun during the
//! viewer's press from what an earlier drag left there.
//!
//! `PACE_DRAG_PASTEBOARD`, honored only under `PACE_STANDIN_ONLY`, names a
//! pasteboard to watch instead, so a test never reads a real drag.

use crate::drag::Look;
use std::{
    ffi::{CStr, CString, c_char},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn pace_drag_count(name: *const c_char) -> i64;
    fn pace_drag_files(name: *const c_char) -> *mut c_char;
    fn pace_pb_free(buffer: *mut u8);
}

fn test_board() -> Option<CString> {
    std::env::var_os("PACE_STANDIN_ONLY")?;
    CString::new(std::env::var("PACE_DRAG_PASTEBOARD").ok()?).ok()
}

fn count(board: Option<&CString>) -> i64 {
    // SAFETY: null or a C string that outlives the call.
    unsafe { pace_drag_count(board.map_or(std::ptr::null(), |b| b.as_ptr())) }
}

pub struct PasteWatch {
    board: Option<CString>,
    /// When the pasteboard's change count last moved.
    moved: Arc<Mutex<Option<Instant>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for PasteWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl PasteWatch {
    pub fn start() -> Self {
        let board = test_board();
        let moved: Arc<Mutex<Option<Instant>>> = Arc::default();
        let stop: Arc<AtomicBool> = Arc::default();
        {
            let (board, moved, stop) = (board.clone(), moved.clone(), stop.clone());
            let _ = std::thread::Builder::new()
                .name("drag-watch".into())
                .spawn(move || {
                    let mut seen = count(board.as_ref());
                    while !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(100));
                        let now = count(board.as_ref());
                        if now != seen {
                            seen = now;
                            *moved.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                        }
                    }
                });
        }
        Self { board, moved, stop }
    }

    pub fn look(&self, held: Duration) -> Look {
        // Give the watch one more turn: the drag may have just started.
        std::thread::sleep(Duration::from_millis(120));
        let moved = *self.moved.lock().unwrap_or_else(|e| e.into_inner());
        if !moved.is_some_and(|at| at.elapsed() <= held + Duration::from_millis(120)) {
            return Look::Nothing;
        }
        // SAFETY: null or a C string that outlives the call; what comes
        // back is the shim's malloc'd C string, copied and freed once.
        let paths = unsafe {
            let list =
                pace_drag_files(self.board.as_ref().map_or(std::ptr::null(), |b| b.as_ptr()));
            if list.is_null() {
                return Look::Nothing;
            }
            let text = CStr::from_ptr(list).to_string_lossy().into_owned();
            pace_pb_free(list.cast());
            text
        };
        let files: Vec<PathBuf> = paths.lines().map(PathBuf::from).collect();
        if files.is_empty() {
            Look::Nothing
        } else {
            Look::Files(files)
        }
    }
}
