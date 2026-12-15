//! What a session says at each of its moments, decided once: every app
//! (the desktop app and viewer from Rust, the phones and tablets through
//! UniFFI) names the moment and draws the lines it is given, the first
//! what happened and any second what to do (brand/README.md, "Voice").
//! How long a notice stays is `kit::notice_ms`'s, from these words.
//!
//! What only one platform can say (why iPadOS won't lock the mouse, a
//! system permission prompt) is passed in, never written here.

use pace_protocol::text::{count, sentence, sentence_start};

/// Why files dropped on a screen, or sent to it, were not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FilesHeld {
    /// The session is not connected.
    NotConnected,
    /// The computer has not yet said whether it accepts files.
    NotSaid,
    /// The computer accepts no dropped files.
    Off,
}

/// A moment of a session that every app tells the person of. `host` is
/// the computer's name as the app shows it; `phone` says the app is a
/// phone's or a tablet's, whose way to a thing (Browse Files, Send Files)
/// is not the desktop's.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Moment {
    /// Mute was pressed with no sound to mute, and why there is none.
    NoSound { why: String },
    /// The sound was muted or turned back on (the desktop's shortcut).
    Muted { muted: bool },
    /// The computer takes this device's microphone now.
    MicrophoneOn { host: String },
    /// It stopped taking it: why, when the computer said.
    MicrophoneOff { why: Option<String> },
    /// The computer would take it, and this device's microphone did not
    /// open.
    MicrophoneWontOpen { problem: String },
    /// A paste or a copy with this device's clipboard sharing off.
    /// `device` is its word ("iPhone", "device"); `turn_on` says the
    /// notice offers Turn On beside it.
    ClipboardOffHere { device: String, turn_on: bool },
    /// Turn On was pressed on that notice.
    ClipboardOnHere,
    /// The person turned clipboard sharing on or off for this session.
    ClipboardForSession { on: bool },
    /// A paste with the computer's clipboard sharing off.
    ClipboardOffThere { host: String },
    /// The computer's clipboard sharing changed during the session.
    ClipboardThere { host: String, on: bool },
    /// What was copied here (`what`: "the image") is too large to go, as
    /// `why` says.
    CopyTooLarge {
        host: String,
        what: String,
        why: String,
        phone: bool,
    },
    /// What was copied on the computer did not come here; `cleared` when
    /// its older copy was taken off this device's clipboard.
    HostCopyMissed {
        host: String,
        what: String,
        why: String,
        cleared: bool,
        phone: bool,
    },
    /// A paste waited for the other side's copy and did not get it:
    /// `on_host` when the paste was on the computer.
    PasteFailed {
        host: String,
        on_host: bool,
        why: String,
    },
    /// Paste as Typing typed it.
    Typed { host: String },
    /// Files were not sent, and why.
    FilesHeld { host: String, why: FilesHeld },
    /// Files (and folders) at these paths here are on their way.
    FilesSending { host: String, paths: Vec<String> },
    /// A drag on the computer can't become one here, and why.
    DragOutHeld { host: String, why: String },
    /// What was dragged from the computer arrived here.
    DragArrived { host: String, what: String },
    /// What was dragged from the computer did not arrive.
    DragMissed { host: String, why: String },
    /// A drag out to this device could not start.
    DragWontStart { why: String },
    /// The session came back after a drop; `codec`, when its picture is
    /// now encoded another way.
    Reconnected { host: String, codec: Option<String> },
    /// The mouse was locked to the picture, or let go.
    MouseLocked { on: bool },
    /// Lock the Mouse did nothing, and why, in this platform's words.
    MouseNotLocked { why: String },
    /// Capture Keys was turned on or off.
    KeysCaptured { host: String, on: bool },
    /// Both the keyboard and the mouse were let go at once.
    Released,
    /// A monitor, or the monitors, are shown now (`what` as
    /// `monitors::describe` names it).
    Showing { what: String },
    /// Next Monitor was pressed and there is no other.
    OneMonitor { host: String },
    /// The monitor shown went away; `what` is shown in its place.
    MonitorGone { host: String, what: String },
    /// A screen this device's size was asked for.
    AskingForScreen { host: String },
    /// A touch now steers a pointer (`trackpad`), or lands where it is.
    TouchMode { trackpad: bool },
    /// The touch controller can't show; why, when the computer says.
    NoTouchController { host: String, why: Option<String> },
    /// A real controller connected and does not reach the computer.
    ControllerRefused { why: String },
}

/// The lines a notice says for `moment`: what happened, then what to do.
#[uniffi::export]
pub fn says(moment: Moment) -> Vec<String> {
    use Moment::*;
    let one = |line: String| vec![line];
    let two = |line: String, next: String| vec![line, next];
    match moment {
        NoSound { why } => one(format!("No sound: {}.", why.trim().trim_end_matches('.'))),
        Muted { muted: true } => two(
            "Sound muted".into(),
            "Ctrl+Alt+Shift+S turns it back on.".into(),
        ),
        Muted { muted: false } => one("Sound on".into()),
        MicrophoneOn { host } => one(format!("Your microphone is on for {host}.")),
        MicrophoneOff { why: Some(why) } => one(sentence(&why)),
        MicrophoneOff { why: None } => one("Your microphone is off.".into()),
        MicrophoneWontOpen { problem } => two(
            "Couldn't open this device's microphone".into(),
            sentence(&problem),
        ),
        ClipboardOffHere { device, turn_on } => two(
            format!("Clipboard sharing is off on this {device}."),
            match turn_on {
                true => "Turn it on here, then paste again.",
                false => "Turn it on in the Session Bar's More menu, or in Settings.",
            }
            .into(),
        ),
        ClipboardOnHere => one("Clipboard sharing is on. Paste again to send it.".into()),
        ClipboardForSession { on } => two(
            format!("Clipboard sharing is {} for this session.", on_off(on)),
            "Settings decide it for sessions you open later.".into(),
        ),
        ClipboardOffThere { host } => two(
            format!("{host} doesn't share its clipboard."),
            clipboard_off_there(&host),
        ),
        ClipboardThere { host, on: true } => one(format!("{host} shares its clipboard again.")),
        ClipboardThere { host, on: false } => two(
            format!("{host} stopped sharing its clipboard."),
            clipboard_off_there(&host),
        ),
        CopyTooLarge {
            host,
            what,
            why,
            phone,
        } => two(
            format!(
                "{} copied here didn't reach {host}: {why}.",
                sentence_start(&what)
            ),
            match phone {
                true => "Send it with Send Files instead.".into(),
                false => format!("Drop it on {host}'s screen as a file instead."),
            },
        ),
        HostCopyMissed {
            host,
            what,
            why,
            cleared,
            phone,
        } => {
            let files = if phone {
                "Browse Files".into()
            } else {
                format!("Files on {host}")
            };
            let mut next = format!("Save it as a file there and bring it here with {files}.");
            if cleared {
                next += &format!(
                    " The older copy from {host} was cleared here, so it isn't pasted by mistake."
                );
            }
            let what = sentence_start(&what);
            two(
                format!("{what} copied on {host} didn't arrive here: {why}."),
                next,
            )
        }
        PasteFailed { host, on_host, why } if on_host => two(
            format!("The paste on {host} didn't get what was copied here."),
            sentence(&why),
        ),
        PasteFailed { host, why, .. } => two(
            format!("What was copied on {host} didn't arrive for this paste."),
            format!("{} Paste again to try once more.", sentence(&why)),
        ),
        Typed { host } => one(format!("Typed it on {host}.")),
        FilesHeld { host, why } => match why {
            self::FilesHeld::NotConnected => {
                one(format!("Not connected to {host}: nothing was sent."))
            }
            self::FilesHeld::NotSaid => two(
                format!("{host} hasn't said yet whether it accepts files."),
                "Nothing was sent. Try again in a moment.".into(),
            ),
            self::FilesHeld::Off => two(
                format!("{host} doesn't accept files."),
                format!("On {host}, `pace share set file-drop on` turns it on."),
            ),
        },
        FilesSending { host, paths } => {
            let paths: Vec<_> = paths.iter().map(std::path::Path::new).collect();
            let what = match paths.as_slice() {
                [one] => one
                    .file_name()
                    .map_or_else(|| one.display().to_string(), |n| n.to_string_lossy().into()),
                all if all.iter().any(|p| p.is_dir()) => count(all.len(), "item"),
                all => count(all.len(), "file"),
            };
            one(format!("Sending {what} to {host}…"))
        }
        DragOutHeld { host, why } => two(
            format!("Files can't be dragged out of {host}'s screen."),
            format!("{} Browse Files brings them here.", sentence(&why)),
        ),
        DragArrived { host, what } => one(format!("{} came from {host}.", sentence_start(&what))),
        DragMissed { host, why } => one(format!(
            "What was dragged from {host} didn't arrive: {why}."
        )),
        DragWontStart { why } => one(format!("Couldn't start the drag: {why}.")),
        Reconnected { host, codec } => {
            let mut lines = one(format!("Reconnected to {host}."));
            lines.extend(codec.map(|c| format!("It now encodes with {c}.")));
            lines
        }
        MouseLocked { on: true } => two(
            "The mouse is locked to the picture, for games and 3D programs.".into(),
            "Ctrl+Alt+Shift+G releases it. Ctrl+Alt+Shift+R turns it off.".into(),
        ),
        MouseLocked { on: false } => one("The mouse is free again.".into()),
        MouseNotLocked { why } => two("The mouse isn't locked".into(), sentence(&why)),
        KeysCaptured { host, on: true } => two(
            format!("Every key goes to {host} now, shortcuts too."),
            "Ctrl+Alt+Shift+G gives them back.".into(),
        ),
        KeysCaptured { on: false, .. } => one("Shortcuts are this device's again.".into()),
        Released => one("Keyboard and mouse released.".into()),
        Showing { what } => one(format!("Showing {what}")),
        OneMonitor { host } => one(format!("{host} has one monitor to show")),
        MonitorGone { host, what } => two(
            format!("A monitor of {host} went away"),
            format!("Showing {what}"),
        ),
        AskingForScreen { host } => one(format!("Asking {host} for a screen this size…")),
        TouchMode { trackpad: true } => one(
            "Trackpad: one finger moves the pointer, a tap clicks, touch and hold to drag.".into(),
        ),
        TouchMode { trackpad: false } => one("Direct touch: tap where you want to click.".into()),
        NoTouchController { host, why } => two(
            "No Touch Controller".into(),
            why.unwrap_or_else(|| format!("{host} takes no more controllers.")),
        ),
        ControllerRefused { why } => two("Controller Not Passed On".into(), why),
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// How the computer's clipboard sharing is turned on: there, by command.
fn clipboard_off_there(host: &str) -> String {
    format!("On {host}, `pace share set clipboard on` turns it on.")
}

/// What a screen says while files dropped on it, or sent to it, are on
/// their way to `host`'s Downloads.
#[uniffi::export]
pub fn files_progress_lines(progress: crate::FilesProgress, host: String) -> Vec<String> {
    use pace_ssh::words::size_words;
    let p = progress;
    let which = if p.count > 1 {
        format!(" ({} of {})", p.index, p.count)
    } else {
        String::new()
    };
    let percent = (p.sent * 100).checked_div(p.total).unwrap_or(100);
    let rate = if p.rate > 0 {
        format!(" \u{b7} {}/s", size_words(p.rate))
    } else {
        String::new()
    };
    vec![
        format!("Sending {}{which} to {host}…", p.name),
        format!(
            "{percent}% \u{b7} {} of {}{rate}",
            size_words(p.sent),
            size_words(p.total)
        ),
    ]
}

/// What a screen says once files sent to `host` are there, or are not.
#[uniffi::export]
pub fn files_outcome_lines(outcome: crate::FilesOutcome, host: String) -> Vec<String> {
    let o = outcome;
    let mut lines = Vec::new();
    let tried = o.saved.len() + o.failed.len();
    match (o.saved.len(), o.failed.len()) {
        (0, _) if tried == 1 => {}
        (0, n) => lines.push(format!("No files were sent to {host}: {n} failed.")),
        (1, 0) => lines.push(format!("{} is in {host}'s Downloads.", o.saved[0].name)),
        (n, 0) => lines.push(format!("{} are in {host}'s Downloads.", count(n, "file"))),
        (n, _) => lines.push(format!(
            "{n} of {} are in {host}'s Downloads.",
            count(tried, "file")
        )),
    }
    let renamed: Vec<_> = o.saved.iter().filter(|s| s.name != s.saved_as).collect();
    match renamed.as_slice() {
        [] => {}
        [one] => lines.push(format!("{} was saved as {}.", one.name, one.saved_as)),
        many => lines.push(format!(
            "{} were saved under new names, because those names were taken.",
            many.len()
        )),
    }
    for f in o.failed.iter().take(3) {
        lines.push(format!("{} wasn't sent: {}.", f.name, f.reason));
    }
    if o.failed.len() > 3 {
        lines.push(format!("{} more weren't sent.", o.failed.len() - 3));
    }
    // A notice holds two lines: what happened, and the rest under it.
    if lines.len() > 2 {
        let rest = lines.split_off(1).join(" ");
        lines.push(rest);
    }
    lines
}

/// The statistics line a phone's or a tablet's Session Bar shows for the
/// session with `host`, from its latest `stats`: `sound` while its sound
/// plays here, `encoder` as the computer named it, `picture` while one
/// shows. A screen where nothing changes sends no frames, which is said
/// in a sentence rather than zeros that read as stalled.
#[uniffi::export]
pub fn statistics_line(
    stats: crate::SessionStats,
    host: String,
    sound: bool,
    encoder: String,
    picture: bool,
) -> String {
    let s = stats;
    let joined = |parts: &[&str]| {
        parts
            .iter()
            .filter(|p| !p.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" \u{b7} ")
    };
    let round_trip = format!("Round Trip {:.0} ms", s.rtt_ms);
    let still = s.fps < 0.5 && !s.reduced && s.rtt_ms > 0.0 && picture;
    let mut line = if still {
        joined(&[&s.path_label, &round_trip])
    } else {
        let delay = if s.latency_p50_ms > 0.0 {
            format!("Delay {:.0} ms", s.latency_p50_ms)
        } else {
            "Delay \u{2013}".to_owned()
        };
        // A reduced stream says more than the rate it replaces.
        let rate = if s.reduced {
            s.reduced_words.clone()
        } else if s.video_kbps >= 1000.0 {
            format!("{:.0} fps \u{b7} {:.1} Mb/s", s.fps, s.video_kbps / 1000.0)
        } else {
            format!("{:.0} fps \u{b7} {:.0} kb/s", s.fps, s.video_kbps)
        };
        joined(&[&s.path_label, &s.codec_label, &delay, &round_trip, &rate])
    };
    let sound = if sound {
        format!(
            "Sound {} frames, {} underruns",
            s.audio_frames, s.audio_underruns
        )
    } else {
        String::new()
    };
    let encoder = if encoder.is_empty() {
        encoder
    } else {
        format!("Encoder {encoder}")
    };
    let still = if still {
        format!("Nothing on {host}'s screen is changing, so no frames are sent.")
    } else {
        String::new()
    };
    for part in [sound, encoder, s.reduced_detail, s.codec_note, still] {
        if !part.is_empty() {
            line.push_str(" \u{b7} ");
            line.push_str(&part);
        }
    }
    line
}

/// A switch or choice in a phone's or a tablet's Session Bar, or
/// Settings' default for it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SessionSwitch {
    /// How typing goes: `terminal` while the Terminal Keyboard is on.
    Typing { terminal: bool },
    /// The Terminal Keyboard, and what Paste presses with it as it is.
    TerminalKeyboard { on: bool, pressed: String },
    /// What Paste presses on `host`: `pressed` now, chosen by the core
    /// (`automatic`) or by the person.
    PasteKeys {
        host: String,
        pressed: String,
        automatic: bool,
    },
    /// This session's clipboard sharing (`on`), and the computer's
    /// (`there`, before it says: `None`).
    Clipboard {
        host: String,
        on: bool,
        there: Option<bool>,
    },
    /// Settings' Share the Clipboard: the default for each new session.
    ClipboardDefault,
    /// Use My Microphone.
    Microphone { host: String, device: String },
}

/// A Session Bar switch's label and the line under it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SwitchWords {
    pub label: String,
    pub hint: String,
}

/// What a switch in a phone's or a tablet's Session Bar says.
#[uniffi::export]
pub fn switch_words(kind: SessionSwitch) -> SwitchWords {
    let words = |label: &str, hint: String| SwitchWords {
        label: label.into(),
        hint,
    };
    match kind {
        SessionSwitch::Typing { terminal } => words(
            "Typing",
            if terminal {
                "Every key goes at once"
            } else {
                "Corrected as usual"
            }
            .into(),
        ),
        SessionSwitch::TerminalKeyboard { on, pressed } => words(
            "Terminal Keyboard",
            if on {
                format!("Every key goes at once, uncorrected. Paste presses {pressed}.")
            } else {
                format!("Typing is corrected as usual. Paste presses {pressed}.")
            },
        ),
        SessionSwitch::PasteKeys {
            host,
            pressed,
            automatic,
        } => words(
            "Paste Presses",
            if automatic {
                format!("{pressed} now, for {host}. Shift+Insert suits Windows consoles.")
            } else {
                format!("For {host}, whatever the Terminal Keyboard says.")
            },
        ),
        SessionSwitch::Clipboard { host, on, there } => words(
            &crate::bar_words().share_clipboard,
            match (on, there) {
                (true, Some(false)) => format!(
                    "{host} doesn't share its clipboard. {}",
                    clipboard_off_there(&host)
                ),
                _ => format!(
                    "{} this session with {host}. Settings decide it for sessions you open later.",
                    if on { "For" } else { "Off for" }
                ),
            },
        ),
        SessionSwitch::ClipboardDefault => words(
            &crate::bar_words().share_clipboard,
            "Copy on either side, paste on the other. The Session Bar changes it for one session."
                .into(),
        ),
        SessionSwitch::Microphone { host, device } => words(
            &crate::bar_words().use_microphone,
            format!("Programs on {host} hear this {device} as Pace Remote Microphone."),
        ),
    }
}
