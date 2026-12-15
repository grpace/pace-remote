//! The desktop app's word to a viewer it started: with
//! `PACE_VIEW_FOCUS_PIPE=1`, a line `focus` on standard input asks the
//! window to come to the front, and a line `close` asks it to end the
//! session as closing the window does, which a signal cannot do on
//! Windows. Anything else on the pipe is ignored, and without the variable
//! standard input is not read at all.

use std::sync::{
    Once,
    atomic::{AtomicBool, Ordering},
};

static ASKED: AtomicBool = AtomicBool::new(false);
static CLOSE: AtomicBool = AtomicBool::new(false);
static START: Once = Once::new();

/// Whether the app asked for focus since the last call.
pub fn asked() -> bool {
    listen();
    ASKED.swap(false, Ordering::Relaxed)
}

/// Whether the app asked this viewer to close.
pub fn close_asked() -> bool {
    listen();
    CLOSE.load(Ordering::Relaxed)
}

fn listen() {
    START.call_once(|| {
        if std::env::var_os("PACE_VIEW_FOCUS_PIPE").is_some_and(|v| v == "1") {
            std::thread::spawn(|| {
                let mut line = String::new();
                let stdin = std::io::stdin();
                while stdin.read_line(&mut line).is_ok_and(|n| n > 0) {
                    match line.trim() {
                        "focus" => ASKED.store(true, Ordering::Relaxed),
                        "close" => CLOSE.store(true, Ordering::Relaxed),
                        _ => {}
                    }
                    crate::wake::wake();
                    line.clear();
                }
            });
        }
    });
}
