//! Who does what, as whom, on which desktop, when the host is a Windows
//! service (docs/architecture.md, "Windows: the Service and Its
//! Helpers"; docs/security.md, "Windows: What Runs as Whom").
//!
//! Every decision is a plain function here, free of Windows calls, so the
//! table of them is tested on every platform. The service asks these
//! before it starts a helper or passes anything to one.

use serde::{Deserialize, Serialize};

/// The desktop that has the keyboard in the console session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Desktop {
    /// The user's own desktop, `Default`.
    Default,
    /// `Winlogon`: the sign-in screen, the lock screen, or a UAC prompt.
    /// Any desktop that is not the user's counts as this one.
    Secure,
}

/// What the computer's own screen is showing, as far as the rules care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Console {
    /// Nobody is signed in: the sign-in screen.
    SignIn,
    /// Someone is signed in and the session is locked.
    Locked,
    /// Someone is signed in, the session is unlocked, and the secure
    /// desktop has the keyboard: a UAC prompt, or Ctrl+Alt+Del's screen.
    Prompt,
    /// The signed-in user's desktop.
    Desktop,
    /// Not known just now (no console session, or nothing has looked
    /// lately). Treated as the most restrictive case.
    Unknown,
}

impl Console {
    /// Puts together what Windows says: whether the console session has a
    /// user, whether it is locked, and which desktop a helper last saw
    /// with the keyboard. Anything missing errs toward the secure side.
    pub fn of(signed_in: bool, locked: Option<bool>, desktop: Option<Desktop>) -> Self {
        match (signed_in, locked, desktop) {
            (false, _, _) => Self::SignIn,
            (true, Some(true), _) => Self::Locked,
            (true, _, Some(Desktop::Secure)) => Self::Prompt,
            (true, Some(false), Some(Desktop::Default)) => Self::Desktop,
            (true, _, _) => Self::Unknown,
        }
    }

    /// What a viewer is told the screen shows (`Control::Showing`), or
    /// `None` while it is not known.
    pub fn for_viewer(self) -> Option<pace_protocol::control::HostScreen> {
        use pace_protocol::control::HostScreen;
        match self {
            Self::SignIn => Some(HostScreen::SignIn),
            Self::Locked => Some(HostScreen::Locked),
            Self::Prompt => Some(HostScreen::Prompt),
            Self::Desktop => Some(HostScreen::Desktop),
            Self::Unknown => None,
        }
    }

    /// In words, for a sentence that starts "this computer is showing".
    pub fn words(self) -> &'static str {
        match self {
            Self::SignIn => "its sign-in screen",
            Self::Locked => "its lock screen",
            Self::Prompt => "a Windows permission prompt",
            Self::Desktop => "its desktop",
            Self::Unknown => "a screen Windows has not named yet",
        }
    }
}

/// Whether a guest's events may be injected on `desktop`, the one that
/// has the keyboard as the input helper is about to inject them: only on
/// the user's own. The secure desktop (the sign-in screen, the lock
/// screen, a UAC prompt) and a desktop nobody could name get nothing of
/// a guest's, whatever the picture's gate said a moment before.
pub fn guest_may_inject(desktop: Option<Desktop>) -> bool {
    desktop == Some(Desktop::Default)
}

/// A helper's job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    Capture,
    Input,
    Pointer,
    Clipboard,
    Sound,
    Files,
    Ssh,
    Focus,
    /// The connected sign (`crate::sign`).
    Sign,
    /// What is being dragged on the person's desktop (`crate::drag`).
    Drag,
    /// Waking the display and holding it awake (`crate::awake`).
    Awake,
}

impl Job {
    /// The helper's name on its command line.
    pub fn name(self) -> &'static str {
        match self {
            Self::Capture => "capture",
            Self::Input => "input",
            Self::Pointer => "pointer",
            Self::Clipboard => "clipboard",
            Self::Sound => "sound",
            Self::Files => "files",
            Self::Drag => "drag",
            Self::Awake => "awake",
            Self::Ssh => "ssh",
            Self::Focus => "focus",
            Self::Sign => "sign",
        }
    }
}

/// Whose token a helper is started with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    /// SYSTEM, in the console session: the only identity Windows lets
    /// read and type into the secure desktop.
    System,
    /// The user signed in at the console, unelevated. There is no such
    /// helper while nobody is signed in.
    User,
}

/// Whose token the helper for `job` gets: SYSTEM only where Windows
/// leaves no other way, a person's viewer seeing and using every desktop
/// (and that desktop's display woken for it).
/// Everything that touches the user's own things (clipboard, sound,
/// files, shells) is the user's.
pub fn helper_identity(job: Job) -> Who {
    match job {
        // Awake: a screen saver that asks for the password runs on a desktop
        // of its own, and the lock screen is on the secure one.
        Job::Capture | Job::Input | Job::Pointer | Job::Awake => Who::System,
        Job::Clipboard
        | Job::Sound
        | Job::Files
        | Job::Ssh
        | Job::Focus
        | Job::Sign
        | Job::Drag => Who::User,
    }
}

/// Whether the clipboard is shared right now: only on the user's desktop.
/// At the sign-in screen there is no clipboard to share; at the lock
/// screen and a UAC prompt, what a viewer copies must not land in the
/// session behind them, and nothing of that session goes out.
pub fn clipboard_shared(console: Console) -> bool {
    console == Console::Desktop
}

/// Whether work that runs as the signed-in user (a shell, SFTP, a kept
/// shell, a dropped file) can run, and the sentence the
/// caller is told if not. It needs a user, not an unlocked screen: SSH
/// into a locked computer works as it always has.
pub fn user_work(console: Console, what: &str) -> Result<(), String> {
    match console {
        Console::SignIn => Err(nobody_signed_in(what)),
        _ => Ok(()),
    }
}

/// The sentence for work that needs a signed-in user when there is none.
pub fn nobody_signed_in(what: &str) -> String {
    format!(
        "nobody is signed in to this computer, so there is no {what}: it would have to \
         run as the system account, which Pace Remote never does. Sign in first, at the \
         computer or through a viewer, then try again"
    )
}

/// The sentence for work that runs as the account the service was
/// installed for, while another account is signed in at the console.
pub fn not_the_owner(what: &str) -> String {
    format!(
        "another account than the one Pace Remote was installed for is signed in to this \
         computer, so there is no {what}: it would run as that other account, and this \
         computer's key goes to no one else. Sign in as the account it was installed for, at \
         the computer or through a viewer, then try again"
    )
}

/// Tracks a viewer's Ctrl and Alt, and says when a Delete is the secure
/// attention sequence, which Windows takes only from `SendSAS`.
#[derive(Debug, Default)]
pub struct Attention {
    ctrl: [bool; 2],
    alt: [bool; 2],
}

impl Attention {
    /// Notes a key (USB HID usage). Returns true when this key is Delete
    /// (pressed or let go) with Ctrl and Alt held: the caller sends the
    /// secure attention sequence on the press and passes neither on.
    pub fn is_delete_of_sequence(&mut self, usage: u16, down: bool) -> bool {
        match usage {
            0xE0 => self.ctrl[0] = down,
            0xE4 => self.ctrl[1] = down,
            0xE2 => self.alt[0] = down,
            0xE6 => self.alt[1] = down,
            0x4C => return self.ctrl.contains(&true) && self.alt.contains(&true),
            _ => {}
        }
        false
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY_CONSOLE: [Console; 5] = [
        Console::SignIn,
        Console::Locked,
        Console::Prompt,
        Console::Desktop,
        Console::Unknown,
    ];

    /// The whole table: who reaches what, on which screen, as which user.
    #[test]
    fn who_is_admitted_to_what_on_which_desktop_as_which_user() {
        // Only a viewer's eyes and hands are ever SYSTEM, and what wakes
        // the display for them, which is told nothing but to do it.
        for job in [Job::Capture, Job::Input, Job::Pointer, Job::Awake] {
            assert_eq!(helper_identity(job), Who::System);
        }
        // Nothing that touches the user's own things is.
        for job in [
            Job::Clipboard,
            Job::Sound,
            Job::Files,
            Job::Ssh,
            Job::Focus,
            Job::Sign,
            Job::Drag,
        ] {
            assert_eq!(helper_identity(job), Who::User, "{job:?}");
        }
        // A guest's events: the user's own desktop, as the input helper
        // reads it when it injects, and nowhere else.
        assert!(guest_may_inject(Some(Desktop::Default)));
        assert!(!guest_may_inject(Some(Desktop::Secure)));
        assert!(!guest_may_inject(None));
        for console in EVERY_CONSOLE {
            let desktop = console == Console::Desktop;
            // The clipboard: the user's desktop and nowhere else.
            assert_eq!(clipboard_shared(console), desktop, "{console:?}");
            // Shells and files: whenever someone is signed in.
            assert_eq!(
                user_work(console, "shell").is_ok(),
                console != Console::SignIn,
                "{console:?}"
            );
        }
        // The refusals say what a person can do about them.
        let told = user_work(Console::SignIn, "shell").unwrap_err();
        assert!(told.contains("nobody is signed in") && told.contains("never"));
    }

    #[test]
    fn what_windows_says_becomes_the_most_careful_reading() {
        use Desktop::{Default, Secure};
        // No user: the sign-in screen, whatever else is said.
        for locked in [None, Some(false), Some(true)] {
            for desktop in [None, Some(Default), Some(Secure)] {
                assert_eq!(Console::of(false, locked, desktop), Console::SignIn);
            }
        }
        assert_eq!(
            Console::of(true, Some(true), Some(Default)),
            Console::Locked
        );
        assert_eq!(Console::of(true, Some(true), None), Console::Locked);
        assert_eq!(
            Console::of(true, Some(false), Some(Secure)),
            Console::Prompt
        );
        assert_eq!(Console::of(true, None, Some(Secure)), Console::Prompt);
        assert_eq!(
            Console::of(true, Some(false), Some(Default)),
            Console::Desktop
        );
        // Unlocked is not enough without knowing the desktop, and the
        // desktop is not enough without knowing it is unlocked.
        assert_eq!(Console::of(true, Some(false), None), Console::Unknown);
        assert_eq!(Console::of(true, None, Some(Default)), Console::Unknown);
    }

    #[test]
    fn ctrl_alt_delete_is_the_sequence_and_plain_delete_is_not() {
        let mut keys = Attention::default();
        assert!(!keys.is_delete_of_sequence(0x4C, true));
        assert!(!keys.is_delete_of_sequence(0xE0, true));
        assert!(!keys.is_delete_of_sequence(0x4C, true), "Ctrl+Delete");
        assert!(!keys.is_delete_of_sequence(0xE6, true));
        assert!(
            keys.is_delete_of_sequence(0x4C, true),
            "left Ctrl, right Alt"
        );
        assert!(keys.is_delete_of_sequence(0x4C, false));
        assert!(!keys.is_delete_of_sequence(0xE0, false));
        assert!(!keys.is_delete_of_sequence(0x4C, true), "Ctrl let go");
        keys.clear();
        assert!(!keys.is_delete_of_sequence(0x4C, true));
    }
}
