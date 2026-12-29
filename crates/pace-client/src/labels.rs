//! The fixed words of a session's screens, decided once: the Session Bar's
//! buttons and menu rows, the Files browser, a terminal and Running
//! Terminals. Every app (the desktop app and viewer from Rust, the phones
//! and tablets through UniFFI) draws these and writes none of its own, so
//! a label reads the same on every platform (brand/README.md, "Voice",
//! "Words We Use"). What a session says at a moment is `said`'s.

use crate::{FileKind, KeptShell, KeptShells, RemoteEntry, TransferClash};
use pace_protocol::text::{count, sentence_start};

/// A record of one screen's words and the function that makes it, one
/// line a word: `words!(Record, make(arg: Type) { field: "Label", … })`.
/// A word may be `format!`ed from the arguments.
macro_rules! words {
    ($(#[$doc:meta])* $record:ident, $make:ident($($arg:ident: $ty:ty),*) {
        $($field:ident: $value:expr,)*
    }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
        pub struct $record {
            $(pub $field: String,)*
        }

        $(#[$doc])*
        #[uniffi::export]
        pub fn $make($($arg: $ty),*) -> $record {
            $record { $($field: $value.into(),)* }
        }
    };
}

words!(
    /// The Session Bar's words, for the session with `host`. A name under a
    /// button is short (Keyboard); the name a screen reader or a tooltip
    /// says is whole (Show Keyboard).
    SessionWords, session_words(host: String) {
        keyboard: "Keyboard",
        show_keyboard: "Show Keyboard",
        hide_keyboard: "Hide Keyboard",
        trackpad: "Trackpad",
        controller: "Controller",
        touch_controller: "Touch Controller",
        mouse: "Mouse",
        lock_mouse: "Lock the Mouse",
        guest: "Guest",
        send: "Send",
        send_to: format!("Send to {host}"),
        send_files: "Send Files…",
        send_photos: "Send Photos…",
        terminal: "Terminal",
        terminal_and_files: format!("Terminal and Files on {host}"),
        open_terminal: "Open Terminal",
        browse_files: "Browse Files",
        mute: "Mute",
        unmute: "Unmute",
        monitors: "Monitors",
        next_monitor: "Next Monitor",
        display: "Display",
        guests: "Guests",
        here_now: "Here Now",
        invite_guest: "Invite a Guest…",
        disconnect_others: "Disconnect Others",
        picture: "Picture",
        // Over the presets where the open bar lists them.
        picture_heading: format!("{host}'s Picture"),
        picture_hint: format!("Kept for {host} on this device."),
        edit_layout: "Edit Controller Layout",
        edit_layout_hint: "Move and size each control.",
        controllers: "Controllers",
        statistics: "Statistics",
        // Statistics' line stays over the picture with the bar away.
        keep_statistics: "Keep in View",
        more: "More",
        reconnect: "Reconnect",
        disconnect: "Disconnect",
        disconnect_host: format!("Disconnect {host}"),
        pop_out: "Pop Out",
        capture_keys: "Capture Keys",
        ctrl_alt_del: "Send Ctrl+Alt+Del",
        share_clipboard: "Share the Clipboard",
        use_microphone: "Use My Microphone",
        // Why a row that needs the session does nothing now.
        not_connected: "It isn't connected.",
        fold: "Fold the Session Bar",
        // Under the bar while a metered link softens the picture.
        metered: "Saving data on a metered connection, so the picture may be softer.",
    }
);

words!(
    /// The Files browser's words, for the files of `host`. A row that opens
    /// a dialog ends in an ellipsis; the dialog's title and button do not.
    FilesWords, files_words(host: String) {
        title: format!("Files on {host}"),
        opening: format!("Opening {host}'s files…"),
        reading: "Reading the folder…",
        problem: "Couldn't Do That",
        add: "Add",
        upload_files: "Upload Files…",
        upload_photos: "Upload Photos…",
        new_folder: "New Folder…",
        new_folder_title: "New Folder",
        make_folder: "Make Folder",
        name: "Name",
        more_folder: "More for This Folder",
        show_hidden: "Show Hidden Files",
        refresh: "Refresh",
        copy_path: "Copy Path",
        open_terminal: "Open Terminal",
        open_terminal_here: "Open Terminal Here",
        quick_look: "Quick Look",
        download: "Download",
        share: "Share…",
        rename: "Rename…",
        rename_title: "Rename",
        delete: "Delete",
        delete_detail: format!("It's deleted from {host} and can't be restored."),
        too_large: "Too large to preview. Download it from its menu instead.",
        transfers: "Transfers",
        clear_finished: "Clear Finished",
        fold_transfers: "Fold Transfers",
        unfold_transfers: "Unfold Transfers",
        replace: "Replace",
        keep_both: "Keep Both",
        skip: "Skip",
    }
);

words!(
    /// A terminal's words, for a terminal on `host`: its Find bar, its
    /// menu, its banners and renaming its shell.
    TerminalWords, terminal_words(host: String) {
        find: "Find",
        previous_match: "Previous Match",
        next_match: "Next Match",
        close_find: "Close Find",
        use_this_size: "Use This Size",
        copy: "Copy",
        paste: "Paste",
        select_all: "Select All",
        cant_open: format!("Can't Open {host}"),
        no_shell_to_rename: "This tab has no shell to rename.",
        rename: "Rename…",
        rename_shell: "Rename This Shell",
        rename_hint: "Letters, digits, '.', '-' and '_'. Every device attached to it follows the new name.",
        name: "Name",
        rename_button: "Rename",
        rename_failed: "Couldn't Rename the Shell",
        // Why a terminal attaches again without being asked.
        was_away: "Pace Remote was in the background.",
        network_back: "The network is back.",
        network_changed: "The network changed.",
    }
);

/// The Session Bar's words that name no computer, as the desktop app's
/// and the viewer's bars draw them each frame: made once.
pub fn bar_words() -> &'static SessionWords {
    static WORDS: std::sync::OnceLock<SessionWords> = std::sync::OnceLock::new();
    WORDS.get_or_init(|| session_words(String::new()))
}

/// The menu row that deletes what is `shown` (one name, or several): it
/// names what goes, and asks first.
#[uniffi::export]
pub fn delete_row(shown: Vec<String>) -> String {
    format!("{}…", delete_named(&shown))
}

/// The question before deleting what is `shown`.
#[uniffi::export]
pub fn delete_question(shown: Vec<String>) -> String {
    format!("{}?", delete_named(&shown))
}

fn delete_named(shown: &[String]) -> String {
    match shown {
        [one] => format!("Delete {one}"),
        all => format!("Delete {} Items", all.len()),
    }
}

/// The question a name already there asks, on a phone or a tablet: a
/// title and its sentence. `home` is the computer's home folder, which
/// the place is said from.
#[uniffi::export]
pub fn clash_words(clash: TransferClash, home: Option<String>) -> Vec<String> {
    let place = crate::remote_files::shown_folder(clash.place, home);
    vec![
        format!("{} Is Already There", clash.name),
        match clash.count {
            1 => format!("Something called {} is already in {place}.", clash.name),
            n => format!("{n} names are already in {place}. The choice holds for each of them."),
        },
    ]
}

/// The Transfers strip's line beside its title: how many are moving.
#[uniffi::export]
pub fn transfers_summary(moving: u32) -> String {
    match moving {
        0 => "All Done".into(),
        n => format!("{n} Moving"),
    }
}

/// What a folder's list says when it shows nothing: a heading and the
/// next step. `filtered` while a filter hides the rest, `any` when the
/// folder holds hidden files only; `phone` for a phone's or a tablet's
/// way to add (Add, Upload Files…), not a window's (a drop).
#[uniffi::export]
pub fn folder_empty(filtered: bool, any: bool, phone: bool) -> Vec<String> {
    let (title, next) = match (filtered, any) {
        (true, _) => (
            "Nothing has that name",
            "Change the filter, or clear it to see everything here.",
        ),
        (false, false) if phone => (
            "This folder is empty",
            "Add › Upload Files… puts files here.",
        ),
        (false, false) => (
            "This folder is empty",
            "Upload Files… puts files here, or drop them on the list.",
        ),
        (false, true) => (
            "Only hidden files are here",
            "Show Hidden Files shows them.",
        ),
    };
    vec![title.into(), next.into()]
}

/// What a folder's list says under its names when some are missing:
/// cut short by the list's limit, or names no folder here can hold.
pub(crate) fn folder_note(truncated: bool, dropped: u32) -> Option<String> {
    if truncated {
        Some(
            "This folder holds more than a list can show. Open it in a terminal to see the rest."
                .into(),
        )
    } else if dropped > 0 {
        Some(format!(
            "{} no folder here can hold {} left out.",
            count(dropped as usize, "name"),
            if dropped == 1 { "was" } else { "were" }
        ))
    } else {
        None
    }
}

/// A row's line under a name: its size or what it is, and when it
/// changed, on the 24-hour clock ("Dec 7, 08:29"; a year before this one
/// by its date).
pub(crate) fn entry_details(e: &RemoteEntry) -> String {
    let mut parts = Vec::new();
    match e.kind {
        FileKind::File => parts.push(crate::size_words(e.size)),
        FileKind::Link => parts.push("Link".into()),
        FileKind::Other => parts.push("Device, socket or pipe".into()),
        FileKind::Folder => {}
    }
    if let Some(at) = e.modified.and_then(local) {
        let this_year =
            at.format("%Y").to_string() == chrono::Local::now().format("%Y").to_string();
        parts.push(
            at.format(if this_year {
                "%b %-d, %H:%M"
            } else {
                "%Y-%m-%d"
            })
            .to_string(),
        );
    }
    parts.join(" \u{b7} ")
}

/// Running Terminals' words, for the kept shells of `host`, or of every
/// computer with SSH (`None`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RunningWords {
    pub title: String,
    /// The menu row that opens it, and the one for every computer's.
    pub row: String,
    pub everywhere: String,
    /// What a running terminal is, under the title of every computer's.
    pub intro: String,
    pub empty_title: String,
    pub empty: String,
    /// One computer's, among several, with none.
    pub none: String,
    /// No computer has SSH on, so there is nothing to ask.
    pub no_computers: String,
    pub asking: String,
    pub open: String,
    pub show: String,
    pub end: String,
    pub end_terminal: String,
    pub done: String,
}

/// Running Terminals' words for `host`'s kept shells, or every computer's.
#[uniffi::export]
pub fn running_words(host: Option<String>) -> RunningWords {
    let s = |s: &str| s.to_owned();
    let name = host.clone().unwrap_or_else(|| "its computer".into());
    let title = host.as_ref().map_or_else(
        || s("Running Terminals"),
        |h| format!("Running Terminals on {h}"),
    );
    RunningWords {
        row: format!("{title}…"),
        everywhere: s("Running Terminals Everywhere…"),
        title,
        intro: s(
            "A terminal keeps running on its computer when its tab closes, the app quits or \
                  the connection drops. Open it again from any of your devices.",
        ),
        empty_title: s("No Running Terminals"),
        empty: format!(
            "A terminal opened from any of your devices keeps running on {name} until it ends, \
             through an update of {name} too, and shows here."
        ),
        none: s("None running."),
        no_computers: s("None of your computers has SSH turned on."),
        asking: host.map_or_else(|| s("Asking…"), |h| format!("Asking {h}…")),
        open: s("Open"),
        show: s("Show"),
        end: s("End…"),
        end_terminal: s("End Terminal"),
        done: s("Done"),
    }
}

/// A computer's kept shells, as Running Terminals lists them on every
/// app: `computer` as people named it, `shown` each device's name as
/// people named it.
pub fn kept_list(
    reply: pace_ssh::kept::ListReply,
    computer: &str,
    shown: impl Fn(&str) -> String,
) -> KeptShells {
    let limits = if reply.max > 0 {
        format!(
            "{computer} keeps up to {} running, each for {} with no device attached.",
            count(reply.max, "terminal"),
            count(reply.hours as usize, "hour")
        )
    } else {
        String::new()
    };
    KeptShells {
        shells: reply
            .shells
            .into_iter()
            .map(|k| kept_shell(k, computer, &shown))
            .collect(),
        max: reply.max as u32,
        hours: reply.hours,
        limits,
    }
}

fn kept_shell(
    k: pace_ssh::kept::Listed,
    computer: &str,
    shown: impl Fn(&str) -> String,
) -> KeptShell {
    let running = k.runs().map(str::to_owned);
    let title = kept_title(&k.name, k.opened);
    let mut detail = format!(
        "Opened from {} at {}.",
        shown(&k.opened_by),
        clock(k.opened)
    );
    match (k.attached, k.ends) {
        (0, Some(ends)) => detail += &format!(" Ends {} unless a device attaches.", clock(ends)),
        (0, None) => {}
        (1, _) => detail += " A device is attached.",
        (n, _) => detail += &format!(" {n} devices are attached."),
    }
    let doing = running
        .as_ref()
        .map_or_else(|| "at its prompt".to_owned(), |r| format!("running `{r}`"));
    KeptShell {
        end_title: format!("End {title} on {computer}?"),
        end_detail: format!(
            "It's {doing}. Whatever runs in it stops, on every device attached to it."
        ),
        doing: sentence_start(&doing),
        title,
        detail,
        name: k.name,
        opened_by: shown(&k.opened_by),
        opened: k.opened,
        attached: k.attached as u32,
        ends: k.ends,
        running,
        folder: k.cwd,
    }
}

/// A kept shell as a person calls it: the name it was given, or for one
/// a tab named itself (`tab-443f4a`), when it was opened ("Terminal From
/// 17:14").
pub fn kept_title(name: &str, opened: u64) -> String {
    if pace_ssh::kept::is_given_name(name) {
        return name.to_owned();
    }
    format!("Terminal From {}", clock(opened))
}

/// `at` on the 24-hour clock: the time alone today, else with its date
/// ("Nov 19, 14:02").
fn clock(at: u64) -> String {
    let Some(at) = local(at) else {
        return String::new();
    };
    let today = at.date_naive() == chrono::Local::now().date_naive();
    at.format(if today { "%H:%M" } else { "%b %-d, %H:%M" })
        .to_string()
}

/// The day of `at`: "Dec 7", or with its year before this one.
pub(crate) fn day(at: u64) -> String {
    let Some(at) = local(at) else {
        return String::new();
    };
    let year = |d: &chrono::DateTime<chrono::Local>| d.format("%Y").to_string();
    let this_year = year(&at) == year(&chrono::Local::now());
    at.format(if this_year { "%b %-d" } else { "%b %-d, %Y" })
        .to_string()
}

fn local(seconds: u64) -> Option<chrono::DateTime<chrono::Local>> {
    let at = chrono::DateTime::from_timestamp(seconds.min(i64::MAX as u64) as i64, 0)?;
    Some(at.with_timezone(&chrono::Local))
}
