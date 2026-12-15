//! Kept shells: shells the host keeps running when the connection that
//! opened them goes away, so the person can come back to them, from the
//! same device or another of their fleet's, with what the screen showed.
//!
//! A client asks for one with the SSH subsystem request
//! `kept-shell@pace-remote <verb> [name]` (after a `pty-req` for the verbs
//! that attach), which plain `ssh host` never sends: OpenSSH's shells are
//! unchanged. The verbs:
//!
//! - `new NAME`: start a kept shell called NAME and attach to it.
//! - `attach NAME`: attach to the kept shell NAME, getting its screen back.
//! - `open NAME`: attach to NAME, starting it if there is none.
//! - `list`: the host's kept shells, as JSON, then exit status 0.
//! - `end NAME`: end the kept shell NAME.
//! - `rename NAME NEW`: call the kept shell NAME by NEW from now on.
//!
//! Who may: a device the host's current roster admits as a viewing device,
//! in the fleet the shell was opened in, checked at every request as at
//! login ([`may_use`]). A kept shell ends when the device that opened it
//! is removed from the fleet, or the host leaves that fleet
//! ([`still_owned`]), when no device has been attached for 72
//! hours, and when SSH is turned off. It does not end when
//! the host stops: it is held by a process of its own beside the host
//! ([`crate::hold`]), so an update, a restart of the host's service or a
//! crash leaves it, and what runs in it, as it was. It ends when the
//! computer restarts or its user signs out.
//!
//! Two devices may be attached at once. Both see it and both may type; the
//! shell takes the size of the one that most recently attached, resized or
//! typed (tmux's "latest"), since that is the screen the person is at. A
//! device whose size is not the one in use is told, and by whom
//! ([`Note::Size`]), so it can say why its lines wrap where they do.
//!
//! An attached device hears such notes on SSH extended data of type
//! [`NOTE_STREAM`], one JSON [`Note`] to a message, apart from what the
//! shell prints, so nothing the shell prints can pass for one.
//!
//! A request that fails sends no data: a line `kept-shell: <why>` on the
//! error stream and an exit status from [`code`].

#[cfg(feature = "server")]
pub(crate) mod host;

use pace_network::{Fingerprint, fleet::Roster};
use serde::{Deserialize, Serialize};

/// The subsystem a kept-shell request names, before its verb.
pub const SUBSYSTEM: &str = "kept-shell@pace-remote";

/// How many kept shells a host keeps at most.
pub const DEFAULT_MAX: usize = 10;
/// How long a kept shell no device is attached to lives, in hours.
pub const DEFAULT_HOURS: u64 = 72;

/// The exit statuses of a request that failed.
pub mod code {
    /// The request was not understood (no such verb, a bad name).
    pub const USAGE: u32 = 2;
    /// This device may not use kept shells here ([`super::may_use`]).
    pub const REFUSED: u32 = 3;
    /// No kept shell has that name: it ended, or the computer restarted.
    pub const GONE: u32 = 4;
    /// The host keeps as many kept shells as it may (10).
    pub const FULL: u32 = 5;
    /// A kept shell of that name is already running.
    pub const TAKEN: u32 = 6;
    /// The verb needs a terminal (a `pty-req` first; `ssh -t`).
    pub const NO_TERMINAL: u32 = 7;
    /// The host could not start the shell.
    pub const FAILED: u32 = 8;
}

/// The SSH extended data type a host's notes to an attached device come
/// on ([`Note`]). Type 1 is the error stream.
pub const NOTE_STREAM: u32 = 2;

/// What a host tells a device attached to a kept shell, beside what the
/// shell prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Note {
    /// The shell's size now, and the device whose it is when that is not
    /// this one's (`None`: this device's own size is in use).
    Size {
        /// The roster name of the device whose size is in use.
        by: Option<String>,
        /// Columns of text.
        cols: u16,
        /// Rows of text.
        rows: u16,
    },
    /// The shell is called this from now on.
    Renamed {
        /// Its new name.
        name: String,
    },
}

/// How many kept shells a host keeps, and for how long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// At most this many at once.
    pub max: usize,
    /// An unattached shell ends after this many hours.
    pub hours: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max: DEFAULT_MAX,
            hours: DEFAULT_HOURS,
        }
    }
}

/// A request, from the subsystem's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verb {
    /// `new NAME`: start a shell called that and attach to it. Refused when
    /// there is one already.
    New(String),
    /// `attach NAME`: attach to the shell called that.
    Attach(String),
    /// `open NAME`: attach to the shell called that, starting it when there
    /// is none.
    Open(String),
    /// `list`: every kept shell, as a [`ListReply`].
    List,
    /// `end NAME`: end the shell called that and what runs in it.
    End(String),
    /// `rename NAME NEW`.
    Rename(String, String),
}

/// The request a subsystem name makes: `None` when it is not a kept-shell
/// request at all.
pub fn parse(subsystem: &str) -> Option<Result<Verb, String>> {
    let rest = subsystem.strip_prefix(SUBSYSTEM)?;
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let words: Vec<&str> = rest.split_whitespace().collect();
    let named = |make: fn(String) -> Verb, name: Option<&&str>| match name {
        Some(n) if valid_name(n) => Ok(make((*n).to_owned())),
        Some(n) => Err(format!(
            "{n:?} isn't a kept shell's name: use 1 to 64 letters, digits, '.', '-' or '_'"
        )),
        None => Err("name the kept shell".to_owned()),
    };
    Some(match (words.first().copied(), words.len()) {
        (Some("list"), 1) => Ok(Verb::List),
        (Some("new"), 2) => named(Verb::New, words.get(1)),
        (Some("attach"), 2) => named(Verb::Attach, words.get(1)),
        (Some("open"), 2) => named(Verb::Open, words.get(1)),
        (Some("end"), 2) => named(Verb::End, words.get(1)),
        (Some("rename"), 3) if valid_name(words[1]) && valid_name(words[2]) => {
            Ok(Verb::Rename(words[1].to_owned(), words[2].to_owned()))
        }
        (Some("rename"), 3) => {
            Err("a kept shell's name is 1 to 64 letters, digits, '.', '-' or '_'".to_owned())
        }
        _ => Err(format!(
            "ask for `{SUBSYSTEM} new|attach|open|end NAME`, `{SUBSYSTEM} rename NAME NEW` or \
             `{SUBSYSTEM} list`"
        )),
    })
}

/// Whether a host takes `name` for a kept shell: 1 to 64 ASCII letters,
/// digits, `.`, `-` and `_`.
pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// A name a person typed for a kept shell, made into one the host takes:
/// spaces become `-`, anything else not allowed is dropped, and it is cut
/// to 64 bytes. `None` when nothing is left.
pub fn tidy_name(typed: &str) -> Option<String> {
    let mut name = String::with_capacity(typed.len());
    for c in typed.trim().chars() {
        match c {
            c if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') => name.push(c),
            c if c.is_whitespace() && !name.ends_with('-') => name.push('-'),
            _ => {}
        }
    }
    name.truncate(64);
    let name = name.trim_matches('-');
    valid_name(name).then(|| name.to_owned())
}

/// Whether a person gave this shell its name: a tab's own (`tab-1a2b3c`)
/// says nothing, so the tab goes on being called by its computer.
pub fn is_given_name(name: &str) -> bool {
    !(name.len() == 10
        && name.starts_with("tab-")
        && name[4..].bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Why a caller may not use a kept shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The session was not opened with a device key the roster lists:
    /// kept shells are for the fleet's own devices.
    NotADevice,
    /// The host is in no fleet.
    NoFleet,
    /// The roster removed the caller's key.
    Removed,
    /// The roster does not list the caller as a viewing device.
    NotListed,
    /// The shell was opened in another fleet than the host's current one.
    OtherFleet,
    /// The roster removed this host itself: a computer the fleet took out
    /// serves nothing, whoever asks.
    HostRemoved,
}

/// Whether `caller` may start, attach to, list or end a kept shell on a
/// host whose fleet is `fleet` (its id and current roster). `shell_fleet`
/// is the fleet the shell was opened in, for one that exists. The same
/// rule as logging in: a viewing device the current roster lists and has
/// not removed, on a host (`own`, its key) the roster still lists, read
/// again at every request. A login is refused on a removed host already;
/// this is for a request on a login that was open when the host learned
/// of its removal, in the seconds before that login is ended.
pub fn may_use(
    fleet: Option<(&str, &Roster)>,
    shell_fleet: Option<&str>,
    caller: Option<&Fingerprint>,
    own: Option<&Fingerprint>,
) -> Result<(), Refusal> {
    let caller = caller.ok_or(Refusal::NotADevice)?;
    let (id, roster) = fleet.ok_or(Refusal::NoFleet)?;
    if own.is_some_and(|own| !roster.trusts_host(own)) {
        return Err(Refusal::HostRemoved);
    }
    if roster.is_removed(caller) {
        return Err(Refusal::Removed);
    }
    if !roster.admits_viewer(caller) {
        return Err(Refusal::NotListed);
    }
    if shell_fleet.is_some_and(|f| f != id) {
        return Err(Refusal::OtherFleet);
    }
    Ok(())
}

/// Whether a kept shell opened by `owner` in `shell_fleet` may go on
/// running, or why it must end.
pub fn still_owned(
    fleet: Option<(&str, &Roster)>,
    shell_fleet: &str,
    owner: &Fingerprint,
    own: &Fingerprint,
) -> Result<(), &'static str> {
    match fleet {
        None => Err("this computer left its fleet"),
        Some((id, _)) if id != shell_fleet => Err("this computer joined another fleet"),
        // This computer taken out of the fleet: it shares nothing, so a
        // shell it was keeping ends with everything else it served.
        Some((_, roster)) if !roster.trusts_host(own) => {
            Err("the computer was removed from its fleet")
        }
        Some((_, roster)) if !roster.admits_viewer(owner) => {
            Err("the device that opened it was removed from the fleet")
        }
        Some(_) => Ok(()),
    }
}

/// One kept shell, as `list` reports it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Listed {
    /// Its name, as [`Verb::Attach`] takes it.
    pub name: String,
    /// The roster name of the device that opened it.
    pub opened_by: String,
    /// When, in Unix seconds.
    pub opened: u64,
    /// How many devices are attached now.
    pub attached: usize,
    /// Since when no device has been attached, in Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detached: Option<u64>,
    /// When it ends if no device attaches first, in Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<u64>,
    /// The program in the terminal's foreground, where the system says:
    /// its command line (`make -j8 test`) on Linux and macOS, its
    /// program's name (`ping.exe`) on Windows. Absent while the shell is
    /// at its prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<String>,
    /// The line the person entered at the shell's prompt that started
    /// what runs now, as the screen showed it (`while true; do make;
    /// sleep 60; done`, where `running` would say only `sleep 60`).
    /// Absent at the prompt, and when the line could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    /// The shell's current folder, where the system or the shell says:
    /// what the app's Files Here opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Its width now, in columns.
    pub cols: u16,
    /// Its height now, in rows.
    pub rows: u16,
}

impl Listed {
    /// What the shell is running, in the words a person knows it by: the
    /// line they entered, or else the program's own command line. `None`
    /// at its prompt.
    pub fn runs(&self) -> Option<&str> {
        self.running.as_ref()?;
        self.job.as_deref().or(self.running.as_deref())
    }

    /// The shell in a line, for a list a person decides from: its name,
    /// the device that opened it, and what it runs.
    pub fn described(&self) -> String {
        match self.runs() {
            Some(runs) => format!(
                "{}, opened from {}, running `{runs}`",
                self.name, self.opened_by
            ),
            None => format!(
                "{}, opened from {}, at its prompt",
                self.name, self.opened_by
            ),
        }
    }
}

/// The reply to `list`: one line of JSON.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ListReply {
    /// The kept shells of this account.
    pub shells: Vec<Listed>,
    /// At most this many at once (10).
    pub max: usize,
    /// Hours an unattached shell lives (72).
    pub hours: u64,
    /// Whether the shells are held apart from the host, and so outlive
    /// its restarts (an update, its service starting again). False where
    /// the host holds them itself, and from a host that does not say:
    /// then they end when it restarts.
    #[serde(default)]
    pub outlive_host: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use pace_network::{Identity, fleet::Role};

    fn device() -> Fingerprint {
        Identity::generate().unwrap().fingerprint()
    }

    /// Who may start, attach to, list and end kept shells: the fleet's
    /// viewing devices, as the current roster says at the time; never a
    /// removed device, a key the roster does not list, a session not
    /// opened with a device key, or anyone on a host with no fleet.
    #[test]
    fn only_the_fleets_devices_may_use_kept_shells() {
        let (laptop, desk, stranger, host) = (device(), device(), device(), device());
        let mut roster = Roster::new();
        roster
            .enroll("laptop", Role::Viewer, laptop, None, 0)
            .unwrap();
        roster.enroll("desk", Role::Viewer, desk, None, 0).unwrap();
        roster.enroll("studio", Role::Host, host, None, 0).unwrap();
        let fleet = Some(("f1", &roster));

        // The device that opened it, and another device of the fleet.
        assert_eq!(
            may_use(fleet, Some("f1"), Some(&laptop), Some(&host)),
            Ok(())
        );
        assert_eq!(may_use(fleet, Some("f1"), Some(&desk), Some(&host)), Ok(()));
        assert_eq!(may_use(fleet, None, Some(&desk), Some(&host)), Ok(()));
        // Not a viewing device of the fleet: a stranger's key, a host's
        // own key, a session with no device key.
        assert_eq!(
            may_use(fleet, Some("f1"), Some(&stranger), Some(&host)),
            Err(Refusal::NotListed)
        );
        assert_eq!(
            may_use(fleet, Some("f1"), Some(&host), Some(&host)),
            Err(Refusal::NotListed)
        );
        assert_eq!(
            may_use(fleet, Some("f1"), None, Some(&host)),
            Err(Refusal::NotADevice)
        );
        // A shell opened in a fleet the host has since left.
        assert_eq!(
            may_use(fleet, Some("f0"), Some(&laptop), Some(&host)),
            Err(Refusal::OtherFleet)
        );
        // No fleet: no one.
        assert_eq!(
            may_use(None, None, Some(&laptop), Some(&host)),
            Err(Refusal::NoFleet)
        );

        // Removed: refused, and the shells it opened end.
        assert_eq!(still_owned(fleet, "f1", &desk, &host), Ok(()));
        roster.remove("desk");
        let fleet = Some(("f1", &roster));
        assert_eq!(
            may_use(fleet, Some("f1"), Some(&desk), Some(&host)),
            Err(Refusal::Removed)
        );
        assert!(still_owned(fleet, "f1", &desk, &host).is_err());
        assert_eq!(
            may_use(fleet, Some("f1"), Some(&laptop), Some(&host)),
            Ok(())
        );
        // The host left the fleet, or joined another: every shell ends.
        assert!(still_owned(None, "f1", &laptop, &host).is_err());
        assert!(still_owned(Some(("f2", &roster)), "f1", &laptop, &host).is_err());
        assert_eq!(still_owned(fleet, "f1", &laptop, &host), Ok(()));
        // This computer itself removed: every shell it keeps ends, as
        // everything else it serves does.
        let mut gone = roster.clone();
        gone.remove("studio");
        assert!(still_owned(Some(("f1", &gone)), "f1", &laptop, &host).is_err());
        // And it answers no request about one, from a device the roster
        // still lists, on a login that was open when it was removed.
        assert_eq!(
            may_use(Some(("f1", &gone)), Some("f1"), Some(&laptop), Some(&host)),
            Err(Refusal::HostRemoved)
        );
    }
}
