//! Whether guests get the screen just now: the gate every picture reads
//! before it sends a guest a frame or injects a guest's event.
//!
//! A host started with the computer (the system service on Linux,
//! Windows and macOS) can be looking at the sign-in screen, the lock
//! screen or a permission prompt, of which a guest gets no picture and
//! no input. Each picture's gate is one flag, `true` while guests get
//! nothing ("blind"), and it fails closed:
//!
//! - it starts closed on such a host, and opens only when the screen is
//!   said to be the desktop (`Picture::pointer_said`);
//! - a screen the host cannot name closes it ([`close`]), as does the
//!   word that the secure desktop has the keyboard, from wherever it
//!   comes (on Windows each helper says so in its answers), at once and
//!   not at the pointer watcher's next look;
//! - the watcher, after a close, says the screen again even when it has
//!   not changed ([`closes`]), which is the only way the gate opens.
//!
//! A host in a person's own session sees only that session's desktop,
//! so its gates start open and nothing closes them.

use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

/// Every open picture's gate.
static GATES: Mutex<Vec<Weak<AtomicBool>>> = Mutex::new(Vec::new());

/// How many times [`close`] closed a gate that was open.
static CLOSES: AtomicU64 = AtomicU64::new(0);

/// A gate for a new picture: closed on a host that is told which screen
/// the computer shows, until it is told the desktop.
pub fn new() -> Arc<AtomicBool> {
    let gate = Arc::new(AtomicBool::new(crate::platform::screen_told()));
    let mut gates = GATES.lock().unwrap_or_else(|e| e.into_inner());
    gates.retain(|g| g.strong_count() > 0);
    gates.push(Arc::downgrade(&gate));
    gate
}

/// The computer may not be showing its desktop (the screen cannot be
/// named, or the secure desktop has the keyboard): every picture's guests
/// get nothing until a pointer watcher says the desktop again.
pub fn close() {
    let gates = GATES.lock().unwrap_or_else(|e| e.into_inner());
    let mut closed = false;
    for gate in gates.iter().filter_map(Weak::upgrade) {
        closed |= !gate.swap(true, Ordering::Relaxed);
    }
    if closed {
        CLOSES.fetch_add(1, Ordering::Relaxed);
        tracing::debug!("the screen may not be the desktop: guests get nothing until it is");
    }
}

/// A count that moves each time [`close`] closes an open gate. A pointer
/// watcher keeps the count it saw when it last said the screen, and says
/// it again when the count has moved, so a closed gate opens once the
/// desktop is known again.
pub fn closes() -> u64 {
    CLOSES.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A close shuts every open picture's gate, and moves the count the
    /// pointer watchers read only when it shut one, so a watcher says the
    /// screen again after a close and is not made to repeat itself while
    /// the gate stays shut.
    #[test]
    fn a_close_shuts_every_gate_and_is_counted_once() {
        // This process is not a system service: a gate starts open.
        let (a, b) = (new(), new());
        assert!(!a.load(Ordering::Relaxed) && !b.load(Ordering::Relaxed));
        let before = closes();
        close();
        assert!(a.load(Ordering::Relaxed) && b.load(Ordering::Relaxed));
        assert_eq!(closes(), before + 1);
        close();
        assert_eq!(closes(), before + 1);
        // Only the desktop's word opens one; a gate of a picture that is
        // gone is let go of.
        a.store(false, Ordering::Relaxed);
        drop(b);
        close();
        assert!(a.load(Ordering::Relaxed));
        assert_eq!(closes(), before + 2);
    }
}
