//! The connected sign's shared parts, for the two programs that can show
//! it: `pace-host sign` and the desktop app's tray icon.
//!
//! - [`mark`]: the icon, the brand's p, whose counter lights while someone
//!   is connected.
//! - [`link`]: how the app's icon carries the sign while the app runs, so
//!   a computer shows one icon. The host's own sign takes over the moment
//!   the app stops answering.
//! - The sign's words, so both menus say the same thing.
//! - [`opened`]: the link a Mac hands the app it opens with one.

pub mod link;
pub mod mark;
pub mod opened;
#[cfg(windows)]
mod promote;

#[cfg(windows)]
pub use promote::promote_icon;

use serde::{Deserialize, Serialize};

/// One line of the sign: what Disconnect names, and what the person reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub id: String,
    /// "Laptop (Screen)", "Laptop (3 Terminals)"; for a guest, the whole
    /// line: "Guest: Sam · Controller", "Guest Sam Is Asking".
    pub label: String,
    /// What the menu offers for this line in place of Disconnect: a
    /// guest's Let In and Turn Away, its Keyboard and Mouse, Remove. Empty
    /// for one of the owner's devices.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Choice>,
    /// What this device did to the computer's screens, for whoever is at
    /// it: "Laptop added a screen". Empty for nothing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// What Disconnect names for this line: the device alone, unless it
    /// has several sessions here. Empty means `label`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ends: String,
}

/// Something a line's menu offers: what to say back when it is chosen,
/// and its words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub id: String,
    pub label: String,
}

/// One row of the sign's menu, the same in every program that draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// Words alone: the heading, a guest's line.
    Words(String),
    /// Something to choose: `id` is what the sign says back.
    Item {
        id: String,
        label: String,
    },
    Separator,
}

/// The sign's menu for `lines`: the heading, Disconnect for each of the
/// owner's devices, each guest's line with its own choices under it, and
/// Disconnect Everyone when there is more than one line.
pub fn rows(lines: &[Line]) -> Vec<Row> {
    let mut rows = vec![Row::Words(HEADING.to_owned()), Row::Separator];
    let (own, guests): (Vec<&Line>, Vec<&Line>) =
        lines.iter().partition(|line| line.choices.is_empty());
    for line in &own {
        if !line.note.is_empty() {
            rows.push(Row::Words(line.note.clone()));
        }
        rows.push(Row::Item {
            id: line.id.clone(),
            label: disconnect_item(if line.ends.is_empty() {
                &line.label
            } else {
                &line.ends
            }),
        });
    }
    for line in guests {
        if rows.last() != Some(&Row::Separator) {
            rows.push(Row::Separator);
        }
        rows.push(Row::Words(line.label.clone()));
        for choice in &line.choices {
            rows.push(Row::Item {
                id: choice.id.clone(),
                label: choice.label.clone(),
            });
        }
    }
    if lines.len() > 1 {
        rows.push(Row::Separator);
        rows.push(Row::Item {
            id: EVERYONE.to_owned(),
            label: EVERYONE_ITEM.to_owned(),
        });
    }
    rows
}

/// The id that means everyone on the sign.
pub const EVERYONE: &str = "*";

/// What a menu item's id starts with when it is a Disconnect.
pub const END_PREFIX: &str = "end:";

// Every word the sign says. What names something or is pressed is Title
// Case (CONTRIBUTING.md).
pub const HEADING: &str = "Connected to This Computer";
pub const EVERYONE_ITEM: &str = "Disconnect Everyone";

pub fn disconnect_item(label: &str) -> String {
    format!("Disconnect {label}")
}

/// How a device's added screen sits on this computer's desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Added {
    Beside,
    /// The main screen: `moves` is what went to it, in this system's words
    /// ("taskbar and new windows").
    Main {
        moves: &'static str,
    },
}

/// What a device did to the computer's screens, for the person at it.
pub fn screens_note(name: &str, added: Option<Added>, blanked: bool) -> String {
    let blanked = if blanked {
        format!(" {name} blanked your monitors.")
    } else {
        String::new()
    };
    match added {
        Some(Added::Beside) => {
            format!("{name} added a screen beside yours. Your windows stayed put.{blanked}")
        }
        Some(Added::Main { moves }) => {
            format!("{name} added a screen only {name} can see. Your {moves} moved there.{blanked}")
        }
        None => blanked.trim_start().to_owned(),
    }
}

/// What a device's card says on this computer's own app while that device
/// has its screen open (its host's `viewers`): the same news the sign and
/// Windows' notification give the person at the computer.
pub const VIEWING_HERE: &str = "Viewing This Computer";

/// The icon's tooltip while someone is connected.
pub fn tooltip<'a>(labels: impl IntoIterator<Item = &'a str>) -> String {
    let labels: Vec<&str> = labels.into_iter().collect();
    format!("{HEADING}: {}", labels.join(", "))
}
