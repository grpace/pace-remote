//! What the session is doing, for the desktop app that started the viewer.
//! With `PACE_VIEW_REPORT=1` the viewer writes one line to standard
//! output each time the session's state changes, so the app's words about
//! it are the session's own, not a guess from whether the process lives:
//!
//! ```text
//! asking WORDS           connecting: the computer's owner is being asked
//!                        to allow screen sharing
//! live                   a picture shows and input reaches the host
//! no-picture             connected, but the host sends no picture
//! waiting                connected, and nothing heard for a while
//! reconnecting REASON    the link dropped; the viewer is trying again
//! meter BARS DELAY_MS    the Meter as the bar shows it, while live
//! ended REASON           the host or the link ended it; the window says why
//! taken-over NAME        another of the person's devices (its roster name)
//!                        disconnected this one
//! full NAMES             never connected: as many devices (NAMES) have the
//!                        screen open as can; the app offers Disconnect
//!                        Others
//! failed REASON          it never connected; the viewer exits now
//! docked                 Back to Pace Remote was chosen: the viewer exits,
//!                        and the app shows the computer in its own window
//! guests                 Guests… was chosen: the app shows Invite a Guest
//!                        for this computer; the session goes on
//! ```
//!
//! Until the first line the session is connecting. A viewer that exits
//! without `ended` or `failed` was closed: by its window, by the app's
//! Disconnect, or by its window going away from outside. Without the
//! variable nothing is written. Lines go out on a thread of their own, so
//! a slow reader never holds up the window.

use std::sync::{OnceLock, mpsc};

static SENDER: OnceLock<Option<std::sync::Mutex<mpsc::Sender<String>>>> = OnceLock::new();

fn sender() -> Option<&'static std::sync::Mutex<mpsc::Sender<String>>> {
    SENDER
        .get_or_init(|| {
            if !std::env::var_os("PACE_VIEW_REPORT").is_some_and(|v| v == "1") {
                return None;
            }
            let (tx, rx) = mpsc::channel::<String>();
            std::thread::Builder::new()
                .name("report".into())
                .spawn(move || {
                    use std::io::Write;
                    let mut out = std::io::stdout().lock();
                    for line in rx {
                        // The app may be gone; the session goes on.
                        if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
                            break;
                        }
                    }
                })
                .ok()?;
            Some(std::sync::Mutex::new(tx))
        })
        .as_ref()
}

/// Whether an app is watching: it shows a failure to connect itself, so
/// the viewer opens no window to say it.
pub fn watched() -> bool {
    sender().is_some()
}

/// Sends one line: a state and its words, on one line.
pub fn say(state: &str, words: &str) {
    if let Some(tx) = sender() {
        let words = words.replace(['\n', '\r'], " ");
        let line = if words.is_empty() {
            state.to_owned()
        } else {
            format!("{state} {words}")
        };
        let _ = tx.lock().map(|tx| tx.send(line));
    }
}

/// Sends a last line and waits a moment for it to go out, before the
/// process exits.
pub fn last(state: &str, words: &str) {
    say(state, words);
    if sender().is_some() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// The state the window last reported, so a line goes out only when it
/// changes.
#[derive(Default)]
pub struct Reported {
    state: &'static str,
    words: String,
    meter: Option<(u8, u32)>,
    meter_at: Option<std::time::Instant>,
}

impl Reported {
    /// Reports `state` (with `words`) if it differs from the last.
    /// Called once a pass of the window's loop: it allocates nothing
    /// unless the state changed.
    pub fn state(&mut self, state: &'static str, words: &str) {
        if self.state != state || self.words != words {
            self.state = state;
            words.clone_into(&mut self.words);
            self.meter = None;
            say(state, words);
        }
    }

    /// Reports the Meter while live, when it moved, at most once a
    /// second.
    pub fn meter(&mut self, bars: u8, delay_ms: f32) {
        let now = (bars, delay_ms.round().max(0.0) as u32);
        let due = self
            .meter_at
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1));
        if due && self.meter != Some(now) {
            self.meter = Some(now);
            self.meter_at = Some(std::time::Instant::now());
            say("meter", &format!("{} {}", now.0, now.1));
        }
    }
}
