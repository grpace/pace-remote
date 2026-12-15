//! Ctrl, Alt and Shift held back from the host while nothing else is held,
//! so a viewer's own shortcuts (Ctrl+Alt+Shift and a key or a click) reach
//! the computer not at all.
//!
//! A shortcut is known only at its last key, by which time its modifiers
//! would have gone down on the computer, and their release after it: the
//! window there saw Ctrl, Alt and Shift pressed and let go, which some take
//! as a command of their own (a lone Alt opens a menu). So a press of Ctrl,
//! Alt or Shift waits here while only those are held. Any other key, a
//! click, the wheel or typed text sends what waited first, in the order it
//! was pressed, and goes on; a modifier let go alone is pressed and let go
//! on the computer; and a shortcut drops what waited, release included
//! ([`HeldBack::chord_taken`]).
//!
//! While the mouse is locked to the picture (motion arrives as relative
//! moves, as a game takes it) nothing waits: a game reads Ctrl or Shift
//! held alone, at once.

use pace_protocol::input::InputEvent;
use std::time::{Duration, Instant};

/// How long after the last relative move the mouse counts as locked.
const LOCKED: Duration = Duration::from_secs(2);

/// Left and right Ctrl, Shift and Alt, as HID usages.
fn waits(usage: u16) -> bool {
    matches!(usage, 0xE0 | 0xE1 | 0xE2 | 0xE4 | 0xE5 | 0xE6)
}

#[derive(Debug, Default)]
pub(crate) struct HeldBack {
    /// Pressed, and not sent yet.
    waiting: Vec<u16>,
    /// Taken by a shortcut: their release is not sent either.
    swallowed: Vec<u16>,
    /// Other keys sent down and not yet up.
    others: Vec<u16>,
    /// Ctrl, Alt and Shift held, sent or not.
    modifiers: Vec<u16>,
    /// When the mouse last moved relatively.
    relative: Option<Instant>,
}

impl HeldBack {
    /// One event on its way to the host: `send` is called with each that
    /// goes now, in order.
    pub(crate) fn pass(
        &mut self,
        event: InputEvent,
        now: Instant,
        mut send: impl FnMut(InputEvent),
    ) {
        // A new press of a key a shortcut took: its release was missed
        // (the window lost the keyboard first), and this one's is sent.
        if let InputEvent::Key { usage, down: true } = event {
            self.swallowed.retain(|&k| k != usage);
        }
        match event {
            InputEvent::Key { usage, down: true } if waits(usage) => {
                if !self.modifiers.contains(&usage) {
                    self.modifiers.push(usage);
                }
                if self.waiting.contains(&usage) {
                    return;
                }
                let locked = self.relative.is_some_and(|t| now - t < LOCKED);
                if self.others.is_empty() && !locked {
                    self.waiting.push(usage);
                    return;
                }
                self.flush(&mut send);
                send(event);
            }
            InputEvent::Key { usage, down: true } => {
                self.flush(&mut send);
                if !self.others.contains(&usage) {
                    self.others.push(usage);
                }
                send(event);
            }
            InputEvent::Key { usage, down: false } => {
                self.modifiers.retain(|&k| k != usage);
                if let Some(i) = self.swallowed.iter().position(|&k| k == usage) {
                    self.swallowed.swap_remove(i);
                    return;
                }
                if self.waiting.contains(&usage) {
                    self.flush(&mut send);
                }
                self.others.retain(|&k| k != usage);
                send(event);
            }
            InputEvent::Button { .. } | InputEvent::Wheel { .. } | InputEvent::Text(_) => {
                self.flush(&mut send);
                send(event);
            }
            InputEvent::PointerRel { dx, dy } if (dx, dy) != (0, 0) => {
                self.relative = Some(now);
                self.flush(&mut send);
                send(event);
            }
            other => send(other),
        }
    }

    fn flush(&mut self, send: &mut impl FnMut(InputEvent)) {
        for usage in self.waiting.drain(..) {
            send(InputEvent::Key { usage, down: true });
        }
    }

    /// A shortcut of this device's took the keys held: what waited never
    /// reaches the host, and neither does its release, nor `key`'s (the
    /// shortcut's own key, when it went through here).
    pub(crate) fn chord_taken(&mut self, key: Option<u16>) {
        self.swallowed.append(&mut self.waiting);
        if let Some(key) = key
            && !self.swallowed.contains(&key)
        {
            self.swallowed.push(key);
        }
    }

    /// Whether Ctrl, Alt and Shift are all held: the start of every
    /// shortcut of the viewers'.
    pub(crate) fn chord_held(&self) -> bool {
        let any = |keys: [u16; 2]| self.modifiers.iter().any(|k| keys.contains(k));
        any([0xE0, 0xE4]) && any([0xE2, 0xE6]) && any([0xE1, 0xE5])
    }
}
