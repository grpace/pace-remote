//! Who is shown what, and who may do what, when the host is a system
//! service on Linux or macOS (docs/security.md, "Linux and macOS: What
//! Runs as Whom").
//!
//! Every decision is a plain function of facts the service reads from the
//! system itself: whose session the computer's own screen belongs to (the
//! login manager's record, which only root changes), whether that session
//! says it is locked, and whether the owner's helper is there. One table
//! of tests covers them, on every platform.

use pace_protocol::control::HostScreen;

/// The kind of session the computer's own screen is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// A person's desktop.
    User,
    /// The display manager's login screen. (A Mac has no such session:
    /// its login window is the screen while nobody's session has it.)
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Greeter,
    /// A lock screen that is a session of its own.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    LockScreen,
    /// A kind of session these rules have no word for. It is nobody's
    /// login screen: its own account's at most.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Other,
}

/// The account numbers that are people's: the ones `useradd` gives out
/// (`/etc/login.defs`), and the range systemd keeps for the home folders
/// it manages itself. A display manager's own account is never one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct People {
    pub first: u32,
    pub last: u32,
}

impl Default for People {
    fn default() -> Self {
        Self {
            first: 1000,
            last: 60000,
        }
    }
}

impl People {
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn has(self, uid: u32) -> bool {
        (self.first..=self.last).contains(&uid) || (60001..=60513).contains(&uid)
    }
}

impl Class {
    /// Reads the login manager's own word for a session's class, with
    /// the account the session runs as.
    ///
    /// Only the exact words are taken, and anything else is `Other`: a
    /// class added to the login manager one day must not be shown and
    /// typed at as a login screen because nobody here had heard of it.
    /// And a login screen is the display manager's, which runs as an
    /// account of its own: a session that calls itself one and runs as a
    /// person's account is that person's session, whatever it calls
    /// itself, since a password typed there would be typed into that
    /// person's hands.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn named(word: &str, uid: u32, people: People) -> Self {
        match word {
            "greeter" if !people.has(uid) => Self::Greeter,
            "lock-screen" => Self::LockScreen,
            "user" | "user-early" | "user-light" | "user-early-light" | "user-incomplete" => {
                Self::User
            }
            _ => Self::Other,
        }
    }
}

/// Whether the computer's own screen may be read and typed at, given
/// the session that has it (`None` when none does) and the account the
/// service was installed for: a screen that is nobody's, a login screen,
/// or a session of that account's. Never another account's.
///
/// One rule, asked by the root keeper before it hands a picture out and
/// after it has read one, and by the service before every key it types.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn seat_is_ours(held: Option<(u32, Class)>, owner: u32) -> Result<(), &'static str> {
    match held {
        None | Some((_, Class::Greeter)) => Ok(()),
        Some((uid, _)) if uid == owner => Ok(()),
        Some(_) => Err("another account's session has this computer's screen"),
    }
}

/// The session the computer's own screen is showing, as the login manager
/// records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    pub uid: u32,
    pub class: Class,
    /// Whether the session says its screen is locked. A desktop sets this
    /// about itself, so it is that account's word: it can hide or show
    /// only that account's own desktop.
    pub locked: bool,
}

/// What the computer's own screen is showing, as far as the rules care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Console {
    /// Nobody's desktop: the login screen, or no session at all (a text
    /// console, the moment between two sessions).
    SignIn,
    /// The owner's session, locked.
    Locked,
    /// The owner's desktop.
    Desktop,
    /// Another account's session, locked or not. Whether it is locked is
    /// that account's own word, and a screen made to look like a login
    /// screen there would be shown and typed at as one: it is neither
    /// shown nor typed at.
    Others,
    /// The login manager could not be asked. Treated as the most
    /// restrictive case.
    Unknown,
}

impl Console {
    /// Puts together what the login manager says. `session` is `None`
    /// when no session has the screen; `asked` is false when the login
    /// manager could not be asked at all.
    pub fn of(asked: bool, session: Option<Session>, owner: u32) -> Self {
        match (asked, session) {
            (false, _) => Self::Unknown,
            (true, None) => Self::SignIn,
            (true, Some(s)) => match (s.class, s.uid == owner, s.locked) {
                (Class::Greeter, _, _) => Self::SignIn,
                (Class::LockScreen, true, _) => Self::Locked,
                (Class::User, true, true) => Self::Locked,
                (Class::User, true, false) => Self::Desktop,
                // The owner's own, of a kind with no name here: shown as
                // theirs, and treated as locked, which shares the least.
                (Class::Other, true, _) => Self::Locked,
                (Class::LockScreen | Class::User | Class::Other, false, _) => Self::Others,
            },
        }
    }

    /// Whether a person's viewer is shown the screen and may type on it,
    /// and what it is told the screen is; or the sentence it is told
    /// instead.
    ///
    /// The login screen and the owner's own session, locked or not, and
    /// nothing else: never another account's session. A viewer is one of
    /// the owner's devices, and the service was installed for the owner's
    /// desktop, not for whoever else uses the computer; and a password
    /// typed at another account's screen would be typed into that
    /// account's hands.
    pub fn for_viewer(self) -> Result<HostScreen, String> {
        match self {
            Self::SignIn => Ok(HostScreen::SignIn),
            Self::Locked => Ok(HostScreen::Locked),
            Self::Desktop => Ok(HostScreen::Desktop),
            Self::Others => Err(
                "another account is using this computer's screen, and Pace Remote shows \
                 only the sign-in screen and the desktop of the account it was installed \
                 for. It shows the screen again once that account signs out or switches to \
                 the sign-in screen; shells and files work meanwhile"
                    .to_owned(),
            ),
            Self::Unknown => Err(
                "this computer's login manager cannot be asked whose screen this is, so the \
                 screen is not shown. `pace doctor` on it says what is wrong"
                    .to_owned(),
            ),
        }
    }

    /// In words, for a sentence that starts "this computer is showing".
    pub fn words(self) -> &'static str {
        match self {
            Self::SignIn => "its sign-in screen",
            Self::Locked => "its lock screen",
            Self::Desktop => "its desktop",
            Self::Others => "another account's session",
            Self::Unknown => "a screen the login manager has not named",
        }
    }
}

/// Whether the clipboard is shared right now: only on the owner's own
/// desktop. At the login screen there is none to share; at a lock screen,
/// what a viewer copies must not land in the session behind it, and
/// nothing of that session goes out.
pub fn clipboard_shared(console: Console) -> bool {
    console == Console::Desktop
}

/// Whether work that runs as the owner (a shell, a file) can run, and the sentence the caller is told if not. It needs
/// the owner's helper, not a signed-in screen: the helper runs for the
/// owner from the moment the computer starts, so a shell into a computer
/// nobody has signed in to works, as it does with the system's own SSH.
pub fn owner_work(helper: bool, what: &str) -> Result<(), String> {
    if helper {
        Ok(())
    } else {
        // On Linux the helper starts with the computer; on a Mac, when
        // its owner logs in.
        let when = if cfg!(target_os = "macos") {
            "It starts when this Mac's owner logs in: log in first, at the Mac or through a \
             viewer, then try again"
        } else {
            "It starts with the computer; `pace share` there says why it has \
             not"
        };
        Err(format!(
            "this computer's owner's helper is not running, so there is no {what}: it would \
             have to run as the system service, which Pace Remote never does. {when}"
        ))
    }
}

/// Whether a caller with `uid` is the owner's helper, or the service: the
/// only two the other is willing to hear. The kernel names the caller.
pub fn is_peer(uid: u32, expected: u32) -> bool {
    uid == expected
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: u32 = 1000;
    const OTHER: u32 = 1001;
    const GREETER: u32 = 42;

    fn session(uid: u32, class: Class, locked: bool) -> Option<Session> {
        Some(Session { uid, class, locked })
    }

    /// Every screen the computer can show, and what a viewer gets there.
    #[test]
    fn who_sees_and_does_what_on_each_screen() {
        // (the session, the console, what a viewer is told, clipboard).
        let table = [
            (None, Console::SignIn, Some(HostScreen::SignIn), false),
            (
                session(GREETER, Class::Greeter, false),
                Console::SignIn,
                Some(HostScreen::SignIn),
                false,
            ),
            (
                session(OWNER, Class::User, false),
                Console::Desktop,
                Some(HostScreen::Desktop),
                true,
            ),
            (
                session(OWNER, Class::User, true),
                Console::Locked,
                Some(HostScreen::Locked),
                false,
            ),
            (
                session(OWNER, Class::LockScreen, false),
                Console::Locked,
                Some(HostScreen::Locked),
                false,
            ),
            // Another account's session is shown to no one, whatever it
            // says about its lock: that is its own word.
            (
                session(OTHER, Class::User, true),
                Console::Others,
                None,
                false,
            ),
            (
                session(OTHER, Class::User, false),
                Console::Others,
                None,
                false,
            ),
            (
                session(OTHER, Class::LockScreen, true),
                Console::Others,
                None,
                false,
            ),
            // A greeter is a login screen whoever's number it runs as
            // (`Class::named` calls no person's session one).
            (
                session(OWNER, Class::Greeter, false),
                Console::SignIn,
                Some(HostScreen::SignIn),
                false,
            ),
        ];
        for (seat, console, viewer, clipboard) in table {
            let got = Console::of(true, seat, OWNER);
            assert_eq!(got, console, "{seat:?}");
            assert_eq!(got.for_viewer().ok(), viewer, "{seat:?}");
            assert_eq!(clipboard_shared(got), clipboard, "{seat:?}");
        }
    }

    /// What the login manager calls a session, and whose account it runs
    /// as, decide whether it is a login screen. A word nobody here knows,
    /// and a "login screen" that runs as a person's account, are not: for
    /// another account they are shown to no one and nothing is typed
    /// there, by the service and by the keeper alike.
    #[test]
    fn only_a_display_managers_own_session_is_a_login_screen() {
        let people = People::default();
        let table = [
            ("greeter", GREETER, Class::Greeter),
            // GDM's greeter accounts, above every person's number.
            ("greeter", 60578, Class::Greeter),
            ("greeter", OTHER, Class::Other),
            ("greeter", OWNER, Class::Other),
            // An account systemd keeps the home folder of is a person's.
            ("greeter", 60100, Class::Other),
            ("user", OTHER, Class::User),
            ("user-early", OWNER, Class::User),
            ("lock-screen", OTHER, Class::LockScreen),
            ("background", OTHER, Class::Other),
            ("manager", OTHER, Class::Other),
            ("Greeter", GREETER, Class::Other),
            ("greeter-2", GREETER, Class::Other),
            ("", GREETER, Class::Other),
            ("something-new", GREETER, Class::Other),
        ];
        for (word, uid, class) in table {
            assert_eq!(Class::named(word, uid, people), class, "{word} as {uid}");
        }
        // What follows from it, for a session that is not the owner's.
        for word in ["greeter", "background", "something-new", ""] {
            let class = Class::named(word, OTHER, people);
            let console = Console::of(true, session(OTHER, class, false), OWNER);
            assert_eq!(console, Console::Others, "{word}");
            assert!(console.for_viewer().is_err(), "{word}");
            assert!(seat_is_ours(Some((OTHER, class)), OWNER).is_err(), "{word}");
        }
        // The owner's own session is the owner's whatever it is called,
        // and shares the least while it has no name here.
        let class = Class::named("something-new", OWNER, people);
        assert_eq!(
            Console::of(true, session(OWNER, class, false), OWNER),
            Console::Locked
        );
        assert!(seat_is_ours(Some((OWNER, class)), OWNER).is_ok());
        // And the three screens that are read and typed at.
        assert!(seat_is_ours(None, OWNER).is_ok());
        assert!(seat_is_ours(Some((GREETER, Class::Greeter)), OWNER).is_ok());
        assert!(seat_is_ours(Some((OTHER, Class::User)), OWNER).is_err());
        assert!(seat_is_ours(Some((OTHER, Class::LockScreen)), OWNER).is_err());
    }

    /// When the login manager cannot be asked, nothing is shown and
    /// nothing is shared, whatever the screen holds.
    #[test]
    fn a_seat_that_cannot_be_read_shows_nothing() {
        for seat in [None, session(OWNER, Class::User, false)] {
            let console = Console::of(false, seat, OWNER);
            assert_eq!(console, Console::Unknown);
            assert!(console.for_viewer().is_err());
            assert!(!clipboard_shared(console));
        }
    }

    /// The owner's things need the owner's helper and nothing else: not a
    /// screen, and never the service itself.
    #[test]
    fn the_owners_work_runs_only_in_the_owners_helper() {
        assert!(owner_work(true, "shell").is_ok());
        let refused = owner_work(false, "shell").unwrap_err();
        assert!(refused.contains("never does"), "{refused}");
        assert!(is_peer(OWNER, OWNER));
        assert!(!is_peer(OTHER, OWNER));
        assert!(!is_peer(0, OWNER));
    }
}
