//! Waking and holding a Mac's display ([`super`]).
//!
//! Power assertions do both, from any process of any account, the system
//! service's daemon included, and macOS drops them with the process:
//! declaring that a person is here lights the display, and an assertion
//! against the display's idle sleep holds it, which holds the screen saver
//! off too. A running screen saver ends at a pointer motion of a point and
//! back, which only a program in the person's session may post: the
//! owner's helper, for the service. On a locked Mac nothing is posted.

use super::{RENEW, Woken, wait_until_lit};
use crate::{
    display::join,
    macos::{accessibility_allowed, capture::stand_in, screen_locked},
    platform::Screen,
    system::{self, remote::RemoteAwake},
};

unsafe extern "C" {
    fn pace_awake_declare(id: *mut u32);
    fn pace_awake_hold() -> u32;
    fn pace_awake_release(id: u32);
    fn pace_awake_display_asleep() -> std::ffi::c_int;
    fn pace_awake_saver_running() -> std::ffi::c_int;
    fn pace_awake_nudge();
}

fn dark() -> bool {
    // SAFETY: no arguments; reads the main display's state.
    unsafe { pace_awake_display_asleep() != 0 }
}

fn saver() -> bool {
    // SAFETY: no arguments; reads the list of running programs.
    unsafe { pace_awake_saver_running() != 0 }
}

pub struct Display {
    /// The assertions, by the number macOS gave each; 0 for none.
    declared: u32,
    held: u32,
    /// The system service's daemon, in no person's session: the owner's
    /// helper ends the screen saver for it.
    service: bool,
    helper: Option<RemoteAwake>,
    /// A stand-in's test picture has no display.
    nothing: bool,
}

impl Display {
    pub fn new(screen: &Screen) -> Self {
        let mut display = Self::here(screen);
        display.service = system::in_service();
        display
    }

    pub fn here(_: &Screen) -> Self {
        Self {
            declared: 0,
            held: 0,
            service: false,
            helper: None,
            nothing: stand_in(),
        }
    }

    pub fn wake(&mut self, _opening: bool) -> Woken {
        if self.nothing {
            return Woken::default();
        }
        if self.service {
            // The daemon has no window server to ask how the display is:
            // declared either way, which changes nothing on one that is lit.
            self.declare();
            if self.helper.is_none() && system::remote::helper_connected() {
                self.helper = RemoteAwake::open().ok();
            }
            let answer = self.helper.as_mut().map(|helper| helper.ask(true));
            if let Some(None) = answer {
                self.helper = None;
            }
            return answer.flatten().unwrap_or_default();
        }
        let was_dark = dark();
        let ends_saver = saver() && !screen_locked();
        if !was_dark && !ends_saver {
            return Woken::default();
        }
        let idle = join::read_mac().idle;
        join::waking(idle);
        self.declare();
        if ends_saver && accessibility_allowed() {
            // SAFETY: no arguments; posts two pointer motions.
            unsafe { pace_awake_nudge() };
        }
        wait_until_lit(|| dark() || (saver() && !screen_locked()));
        Woken {
            was_asleep: true,
            idle,
        }
    }

    fn declare(&mut self) {
        // SAFETY: the number is this value's own, which the call updates.
        unsafe { pace_awake_declare(&mut self.declared) };
    }

    pub fn hold(&mut self) {
        if self.held == 0 && !self.nothing {
            // SAFETY: no arguments; returns the assertion's number, or 0.
            self.held = unsafe { pace_awake_hold() };
        }
    }

    pub fn renew(&mut self) {}

    pub fn renews_every(&self) -> std::time::Duration {
        RENEW
    }

    pub fn describe(&self) -> String {
        format!(
            "the display is {}, {}{}",
            if dark() { "asleep" } else { "on" },
            if saver() {
                "a screen saver is running"
            } else {
                "no screen saver is running"
            },
            if screen_locked() {
                ", and it is locked"
            } else {
                ""
            }
        )
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        for id in [self.declared, self.held] {
            if id != 0 {
                // SAFETY: an assertion this value made, released once.
                unsafe { pace_awake_release(id) };
            }
        }
    }
}
