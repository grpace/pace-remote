//! What a terminal or a Files tab says when it is not live, in the same
//! words on every app: the desktop's drawer and the phone's screens show
//! these titles and sentences as they are.

use crate::client::Refused;
use crate::files::FileError;

/// Why a session is not live, and how to say it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ending {
    /// A title: a sentence in sentence case ("SSH is off on studio"),
    /// or a state in Title Case ("Couldn't Open studio").
    pub title: String,
    /// What happened and what the person can do.
    pub detail: String,
    /// Failed (a red lamp) rather than ended by the shell or the person.
    pub failed: bool,
    /// When, as the clock reads ("14:02:31").
    pub at: String,
    /// Nothing listened on the SSH port. SSH is off there, or its host
    /// is not running: an app tells which from its last check of that
    /// computer.
    pub port_closed: bool,
    /// The kept shell is gone (it ended, or the computer restarted or its
    /// user signed out): the way on is a new shell, not reconnecting to
    /// this one.
    pub gone: bool,
    /// The computer was taken out of the fleet, or was never in it (a tab
    /// kept from another fleet): nothing here can reach it until it is
    /// added, so the tab offers Close, not a try that can't work.
    pub removed: bool,
}

impl Ending {
    /// The button a tab offers for it: Close for a computer nothing here
    /// can reach, Reconnect Now while it is `reconnecting`, a new shell
    /// for one that is gone, else Reconnect.
    pub fn action(&self, reconnecting: bool) -> &'static str {
        if self.removed {
            "Close"
        } else if reconnecting {
            "Reconnect Now"
        } else if self.gone {
            "Start a New Shell"
        } else {
            "Reconnect"
        }
    }

    /// Since when, and what happened: the line under its title.
    pub fn since(&self) -> String {
        format!("Since {}. {}", self.at, self.detail)
    }
}

/// How Find is doing for `query`: the match shown of how many (`more`
/// when there were more than it counted), or none.
pub fn find_count(query: &str, at: usize, count: usize, more: bool) -> String {
    match (query.is_empty(), count) {
        (true, _) => String::new(),
        (false, 0) => "No Matches".into(),
        _ => format!("{at} of {count}{}", if more { "+" } else { "" }),
    }
}

/// The time now, as the kit's 24-hour clock shows it.
pub fn now() -> String {
    clock(std::time::SystemTime::now())
}

/// `at`, as the kit's 24-hour clock shows it ("14:02:31").
pub fn clock(at: std::time::SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(at)
        .format("%H:%M:%S")
        .to_string()
}

/// An [`Ending`] with this title and detail, at the time now. `failed`
/// says it ended on an error, not on purpose.
pub fn ending(title: impl Into<String>, detail: impl Into<String>, failed: bool) -> Ending {
    Ending {
        title: title.into(),
        detail: detail.into(),
        failed,
        at: now(),
        port_closed: false,
        gone: false,
        removed: false,
    }
}

/// `name` is no computer of this fleet (a tab kept from another fleet):
/// nothing here reaches it, so the tab offers Close. The same words on
/// every device.
pub fn not_in_fleet(name: &str) -> Ending {
    Ending {
        removed: true,
        ..ending(
            format!("Can't Open {name}"),
            format!(
                "Your fleet has no computer called {name}. Add it to your fleet to open its \
                 terminal and files here."
            ),
            true,
        )
    }
}

/// SSH is off on `name`, and how to turn it on.
pub fn ssh_off(name: &str) -> Ending {
    Ending {
        port_closed: true,
        ..ending(
            format!("SSH is off on {name}"),
            format!(
                "Nothing answers on {name}'s SSH port. Turn SSH on there: run \
                 `pace share set ssh on` on {name}."
            ),
            true,
        )
    }
}

/// `name`'s SSH port refused the connection, told apart by what the
/// computer last said it serves (`said`): `Some(None)` when it said SSH is
/// off, `Some(Some(port))` when it said SSH is on, `None` when it hasn't
/// said. Only the first is "SSH is off": a port that refuses a computer
/// that said SSH is on is a restart or a firewall, not a setting.
pub fn port_refused(name: &str, said: Option<Option<u16>>) -> Ending {
    let (title, detail) = match said {
        Some(None) => return ssh_off(name),
        Some(Some(_)) => (
            format!("{name}'s SSH port turned this device away"),
            format!(
                "{name} said SSH is on, but its port refused the connection just now. Sharing \
                 there may be restarting, or a firewall blocks the port. Try again in a moment."
            ),
        ),
        None => (
            format!("{name}'s SSH port turned this device away"),
            format!(
                "Nothing took the connection on {name}'s SSH port. SSH may be off there (run \
                 `pace share set ssh on` on {name}), or a firewall blocks the port."
            ),
        ),
    };
    Ending {
        port_closed: true,
        ..ending(title, detail, true)
    }
}

/// Why the host would not open a shell or its files, in words.
pub fn refused(name: &str, e: Refused) -> Ending {
    match e {
        // The host's words say what to do when it knows (an unlisted
        // device); a removed one is only told so.
        Refused::Device(why) if why.contains("pace add") => ending(
            format!("{name} doesn't admit this device"),
            sentence(&short_keys(&why)),
            true,
        ),
        Refused::Device(why) => ending(
            format!("{name} doesn't admit this device"),
            format!(
                "{} An admin device can add it again: Join a Fleet on this device, then Add there with its code.",
                sentence(&short_keys(&why))
            ),
            true,
        ),
        Refused::Caller(why) => ending(
            format!("{name} turned this connection away"),
            sentence(&why),
            true,
        ),
        Refused::HostKey(why) => ending(
            format!("{name} showed a key your fleet doesn't know"),
            format!(
                "{} Something other than {name} may be answering at its address. Nothing was \
                 sent to it.",
                sentence(&why)
            ),
            true,
        ),
        Refused::Failed(why) => ending(format!("Couldn't Open {name}"), sentence(&why), true),
    }
}

/// Why the host turned a kept-shell request down (its exit status, from
/// [`crate::kept::code`], and its words).
pub fn kept_refused(member: &str, code: u32, said: Option<String>) -> Ending {
    let said = sentence(&short_keys(&said.unwrap_or_default()));
    match code {
        crate::kept::code::GONE => Ending {
            gone: true,
            ..ending(format!("The shell on {member} is gone"), said, false)
        },
        crate::kept::code::FULL => ending(format!("{member} keeps no more shells"), said, true),
        crate::kept::code::REFUSED => {
            ending(format!("{member} doesn't admit this device"), said, true)
        }
        _ => ending(format!("Couldn't Open {member}"), said, true),
    }
}

/// A message with each full key fingerprint (`sha256:` and 64 hex digits)
/// cut to its first and last four, which is how the apps show them.
pub fn short_keys(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("sha256:") {
        let (head, tail) = rest.split_at(at + "sha256:".len());
        out.push_str(head);
        let hex = tail.chars().take_while(|c| c.is_ascii_hexdigit()).count();
        if hex == 64 {
            out.push_str(&format!("{}…{}", &tail[..4], &tail[60..64]));
            rest = &tail[64..];
        } else {
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

/// A message from below as a sentence: a name at its start keeps its case.
pub use pace_protocol::text::sentence;

/// A file request that failed, in words: a title saying what could not be
/// done, and what happened and what to do.
pub fn file_error(e: &FileError, doing: &str, member: &str) -> (String, String) {
    let title = format!("Couldn't {doing}");
    let detail = match e {
        FileError::NotFound(_) => format!(
            "It isn't on {member} anymore: something moved or deleted it. Refresh to see the \
             folder as it is now."
        ),
        FileError::Denied(_) => format!(
            "{member} refused: the account Pace Remote's host runs as there may not do this. \
             Change the permissions there, or use a folder that account owns."
        ),
        FileError::Full(_) => {
            format!("The disk on {member} is full. Free some space there, then try again.")
        }
        FileError::Quota(_) => format!(
            "Your account's disk quota on {member} is used up. Free some space there, then try \
             again."
        ),
        FileError::Exists(_) => {
            "Something of that name is already there. Choose another name.".into()
        }
        FileError::NotEmpty(_) => {
            format!("The folder still holds something on {member}. Refresh, then try again.")
        }
        FileError::Unsupported(_) => format!("{member} doesn't do this."),
        FileError::Changed(said) => format!(
            "It changed on {member} while it was read ({said}). Try again once nothing is \
             writing to it."
        ),
        FileError::ChangedHere(said) => format!(
            "It changed on this device while it was sent ({said}). Try again once nothing is \
             writing to it."
        ),
        FileError::Lost(_) => format!(
            "The connection to {member} dropped. It reconnects by itself; try again once it \
             is back."
        ),
        FileError::Canceled => "It was stopped.".into(),
        FileError::Local(said) if said.to_lowercase().contains("no space left") => {
            "This device's disk is full. Free some space here, then try again.".into()
        }
        FileError::Local(said) => format!("On this device: {}", sentence(said)),
        FileError::Failed(said) => sentence(said),
    };
    (title, detail)
}

/// A size in words: "812 B", "64 KB", "1.2 GB".
pub fn size_words(n: u64) -> String {
    const UNITS: [&str; 6] = ["KB", "MB", "GB", "TB", "PB", "EB"];
    if n < 1000 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1000.0;
    let mut unit = 0;
    while v >= 999.95 && unit < UNITS.len() - 1 {
        v /= 1000.0;
        unit += 1;
    }
    if v >= 100.0 {
        format!("{v:.0} {}", UNITS[unit])
    } else {
        // A round size reads as one: 64 KB, not 64.0 KB.
        let one = format!("{v:.1}");
        format!("{} {}", one.strip_suffix(".0").unwrap_or(&one), UNITS[unit])
    }
}
