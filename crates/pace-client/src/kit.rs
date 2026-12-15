//! What every app draws the same way, decided once here: how long a
//! notice stays and which notices wait their turn, how a code is set in
//! large print, and what the admin lock chip says. The desktop app calls these from Rust, the phone and
//! tablet apps through UniFFI; each app only draws the answer.
//!
//! `brand/README.md`, "Components", describes each one, and its parity
//! table names the type or view that draws it on every platform.
//!
//! What a session tells the person is one of three kinds, each drawn one
//! way everywhere (brand/README.md, "Notice and Banner"):
//!
//! - **A state** that needs nothing of them and lasts as long as its
//!   cause (the picture turned down, this device not keeping up, guests
//!   watching, an added screen, the keyboard captured) is never drawn
//!   over the picture: a mark or a chip on the Session Bar, and on a
//!   desktop a chip at the picture's corner while the bar is away
//!   (`crate::picture_state`, `guest_chip`).
//! - **A confirmation** of what the person did, or news that needs
//!   nothing (`crate::says`, a first-time hint): a notice, gone after
//!   [`picture_notice_ms`], and put away sooner with a tap, a click, its
//!   close mark or a swipe toward its edge ([`picture_notice_ms`] says
//!   how, for every app).
//! - **What needs them**: a notice with its one action that stays until
//!   answered ([`needs_you`], an offer), and for a picture frozen or gone,
//!   the banner (reconnecting, nothing heard) or the panel (no picture,
//!   ended) with the way out.

use pace_brand as brand;

use crate::{
    flow::{CodeLook, KitNotice, LargeCode, Tone},
    flows::FlowEntry,
};

/// The least time a timed notice shows, in milliseconds.
const NOTICE_LEAST_MS: u32 = 6_000;
/// A moment to see that a notice arrived, before its words are read.
const NOTICE_ARRIVE_MS: u32 = 2_000;
/// Reading speed: three words a second.
const NOTICE_WORD_MS: u32 = 333;
/// How long a notice stays once the pointer or the finger that held it
/// lets go.
const NOTICE_RELEASE_MS: u32 = 2_000;
/// The least time a notice over a picture shows: the person is already
/// looking there, and it covers what they came to see.
const PICTURE_NOTICE_LEAST_MS: u32 = 4_000;
/// A moment to see a notice over a picture arrive.
const PICTURE_NOTICE_ARRIVE_MS: u32 = 1_000;

/// How often an app checks its computers (`Device::check_hosts`) while its
/// fleet page shows, in milliseconds: so a card says who has a computer
/// open, and a guest knocking is heard, within this long, on every
/// platform.
#[uniffi::export]
pub fn check_every_ms() -> u32 {
    10_000
}

/// How long a notice that was held stays once it is let go, in
/// milliseconds: the same on every platform.
#[uniffi::export]
pub fn notice_release_ms() -> u32 {
    NOTICE_RELEASE_MS
}

/// How long a notice with these words shows once nothing holds it, in
/// milliseconds: long enough to read at three words a second after a
/// moment to see it arrive, and never under six seconds. A pointer on it,
/// or a finger, holds it for as long as it stays there.
#[uniffi::export]
pub fn notice_ms(title: String, detail: String) -> u32 {
    let words = title.split_whitespace().count() + detail.split_whitespace().count();
    (NOTICE_ARRIVE_MS + NOTICE_WORD_MS * words as u32).max(NOTICE_LEAST_MS)
}

/// How long a notice over a session's picture shows once nothing holds
/// it, in milliseconds: a moment to see it arrive, then three words a
/// second, and never under four seconds. Shorter than a page's
/// ([`notice_ms`]): the eyes are already on the picture, and the notice
/// covers it.
///
/// It gets out of the way the same on every app (brand/README.md,
/// "Notice and Banner"): it hugs its words, at most `notice.width`
/// wide (brand/tokens.json), at the top on a phone or a tablet and at the
/// bottom center of a desktop window; it carries a close mark (an X, "Dismiss") at its
/// end; a tap or a click anywhere on it but its action puts it away; on a
/// touch screen a swipe of `notice.swipe` toward the edge it came
/// from puts it away; a pointer on it holds it, with
/// [`notice_release_ms`] more once it leaves.
#[uniffi::export]
pub fn picture_notice_ms(title: String, detail: String) -> u32 {
    let words = title.split_whitespace().count() + detail.split_whitespace().count();
    (PICTURE_NOTICE_ARRIVE_MS + NOTICE_WORD_MS * words as u32).max(PICTURE_NOTICE_LEAST_MS)
}

/// What a notice holds, for [`notice_frame`]: where it is, whether it has
/// a mark and a close mark, and its action's size when it has one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoticeParts {
    /// Over a session's picture: less padding, and it hugs its words.
    pub over_picture: bool,
    /// A mark (the lamp, the quiet check or the spinner) before the words.
    pub marked: bool,
    /// A close mark at the end of the first line.
    pub closable: bool,
    /// Its action button's width and height, or `None`.
    pub action: Option<(f32, f32)>,
}

/// Where a notice's parts go, from its top left, in the caller's units
/// (points, or pixels when `unit` is the display's scale).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoticeFrame {
    pub width: f32,
    pub height: f32,
    /// The mark's slot: its left edge, as wide as the icon.
    pub mark_x: f32,
    /// Where the words start, and how wide they may wrap.
    pub words_x: f32,
    pub words_width: f32,
    pub words_top: f32,
    /// The close mark's box, `notice.close` square, centered on the first
    /// line.
    pub close_x: f32,
    pub close_y: f32,
    pub close: f32,
    /// The action's top left.
    pub action_x: f32,
    pub action_y: f32,
}

/// How wide a notice's words may wrap when the notice is at most
/// `room` wide (the window's or the screen's width less its margins).
pub fn notice_words_room(parts: NoticeParts, room: f32, unit: f32) -> f32 {
    let n = |v: f32| v * unit;
    let width = room.min(n(brand::notice::WIDTH));
    let bare = NoticeParts {
        action: None,
        ..parts
    };
    (width - notice_frame(bare, (0.0, 0.0), 0.0, unit).width).max(n(40.0))
}

/// The notice's frame around its words (`words`: their width and height,
/// `first_line` the first line's height), the same on every app
/// (brand/README.md, "Notice and Banner"; brand/tokens.json, "notice").
/// The words sit after the mark's slot; the close mark's box is centered
/// on the first line, its icon `padding.x` from the edge as the words are
/// on the other side. One line alone (no taller than the close mark) is
/// centered in the notice, so the words and the close mark have the same
/// room above and below; several lines are centered as a block, the close
/// mark on the first. The action goes `action-gap` under the words, in
/// their column. A page's notice takes the width it is given
/// (`words.0` the room for its words); one over a picture hugs them.
pub fn notice_frame(
    parts: NoticeParts,
    words: (f32, f32),
    first_line: f32,
    unit: f32,
) -> NoticeFrame {
    use brand::notice as t;
    let n = |v: f32| v * unit;
    let (pad_x, pad_y) = if parts.over_picture {
        (n(t::picture_padding::X), n(t::picture_padding::Y))
    } else {
        (n(t::padding::X), n(t::padding::Y))
    };
    let mark = if parts.marked {
        n(brand::size::ICON) + n(t::MARK_GAP)
    } else {
        0.0
    };
    let close = n(t::CLOSE);
    // The close mark's icon is padding.x from the edge, as the words are
    // on the other side: its box reaches past that by half its inset.
    let close_inset = pad_x - (close - n(t::CLOSE_ICON)) / 2.0;
    let after_words = if parts.closable {
        n(t::CLOSE_GAP) + close + close_inset
    } else {
        pad_x
    };
    let (action_w, action_h) = parts.action.unwrap_or((0.0, 0.0));
    let words_width = words.0.max(action_w);
    let width = pad_x + mark + words_width + after_words;
    // One line alone takes the close mark's height, centered in it.
    let row = if parts.closable {
        words.1.max(close)
    } else {
        words.1
    };
    let words_top = pad_y + (row - words.1) / 2.0;
    let action_y = pad_y + row + n(t::ACTION_GAP);
    let height = if parts.action.is_some() {
        action_y + action_h + pad_y
    } else {
        pad_y + row + pad_y
    };
    NoticeFrame {
        width,
        height,
        mark_x: pad_x,
        words_x: pad_x + mark,
        words_width,
        words_top,
        close_x: width - close_inset - close,
        close_y: words_top + first_line / 2.0 - close / 2.0,
        close,
        action_x: pad_x + mark,
        action_y,
    }
}

/// A notice with this tone and these words, staying as long as they take
/// to read; a `Working` one ("Waking studio…") stays until the next
/// notice with its key takes its place.
pub fn notice(tone: Tone, title: String, detail: String) -> KitNotice {
    let ms = match tone {
        Tone::Working => 0,
        _ => notice_ms(title.clone(), detail.clone()),
    };
    KitNotice {
        tone,
        title,
        detail,
        ms,
        key: String::new(),
        action: None,
        answers: Vec::new(),
    }
}

/// A notice that waits its turn: it never takes the place of one being
/// read, but shows once nothing else is, and again after one that covers
/// it, until it has been read through. A first-time hint ("Drag to see the
/// rest of studio's screen.") is one: what needs the person, or what they
/// just did, goes first. Every app keeps one line of them, in order.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WaitingNotice {
    pub title: String,
    pub detail: String,
}

/// What an app says when a bug stopped part of it and the rest goes on
/// (an error nothing caught, on a thread or in a job of its own): what
/// stopped, in `what`, and what to do. It stays until it is put away.
#[uniffi::export]
pub fn bug_notice(what: String) -> KitNotice {
    let what = what.trim().trim_end_matches('.');
    KitNotice {
        ms: 0,
        key: "bug".into(),
        ..notice(
            Tone::Danger,
            "Pace Remote Ran Into a Bug".into(),
            format!(
                "{what}. If something stopped working, close it and open it again, and report \
                 it if this happens again."
            ),
        )
    }
}

/// The most characters a line of large print holds, unless one group is
/// longer: a join code (`BF4CQ-CGYCZ`) fits on one, a recovery code goes
/// two groups a line, so a phone shows it at the large size.
const LARGE_LINE: usize = 11;

/// A code in large print: its groups (between hyphens, or spaces) as many
/// to a line as fit in eleven characters, never a group split, and a
/// hyphen at the end of each line the code goes on from. A code with
/// neither is one line. The hyphen a line ends with counts toward its
/// eleven.
pub fn large_print(code: String) -> Vec<String> {
    let code = code.trim();
    let sep = if code.contains('-') { '-' } else { ' ' };
    let groups: Vec<&str> = code.split(sep).filter(|g| !g.is_empty()).collect();
    let mut lines: Vec<String> = Vec::new();
    for (i, group) in groups.iter().enumerate() {
        // A line the code goes on from ends in a hyphen, which takes room.
        let more = usize::from(sep == '-' && i + 1 < groups.len());
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + group.chars().count() + more <= LARGE_LINE => {
                line.push(sep);
                line.push_str(group);
            }
            _ => lines.push((*group).to_owned()),
        }
    }
    if sep == '-' {
        let n = lines.len();
        for line in lines.iter_mut().take(n.saturating_sub(1)) {
            line.push('-');
        }
    }
    lines
}

/// What a code of this look opens in large print, if anything: a join
/// code (and its QR code), a recovery code, an invite link
/// (its QR code alone, the link being too long to read). A command and a
/// fingerprint do not open: a fingerprint is shown whole where it is.
pub(crate) fn large_for(text: &str, look: CodeLook) -> Option<LargeCode> {
    match look {
        CodeLook::Join => Some(LargeCode {
            title: "Join Code".into(),
            intro: "Type this code on the other device, or scan it there.".into(),
            lines: large_print(text.to_owned()),
            copy: text.to_owned(),
            copy_label: "Copy".into(),
            qr: Some(text.to_owned()),
            secret: false,
            note: String::new(),
        }),
        CodeLook::Secret => Some(LargeCode {
            title: "Recovery Code".into(),
            intro: "Write it down exactly as shown, dashes and all.".into(),
            lines: large_print(text.to_owned()),
            copy: text.to_owned(),
            copy_label: "Copy".into(),
            qr: None,
            secret: true,
            note: String::new(),
        }),
        CodeLook::Link => Some(LargeCode {
            title: "Invite Link".into(),
            intro: "Point the other device's camera here.".into(),
            lines: Vec::new(),
            copy: text.to_owned(),
            copy_label: "Copy Link".into(),
            qr: Some(text.to_owned()),
            secret: false,
            note: String::new(),
        }),
        CodeLook::Command | CodeLook::Fingerprint => None,
    }
}

/// A pairing card's large print: its QR code, and the code under it.
pub(crate) fn large_pairing(payload: &str, code: &str, note: &str) -> Option<LargeCode> {
    if payload.is_empty() && code.is_empty() {
        return None;
    }
    let shown = if code.is_empty() { payload } else { code };
    Some(LargeCode {
        title: "Join Code".into(),
        intro: "Scan it with the other device's camera, or type the code there.".into(),
        lines: if code.is_empty() {
            Vec::new()
        } else {
            large_print(code.to_owned())
        },
        copy: shown.to_owned(),
        copy_label: "Copy".into(),
        qr: (!payload.is_empty()).then(|| payload.to_owned()),
        secret: false,
        note: note.to_owned(),
    })
}

/// The Fleet ID as Settings shows it: in groups of four, spaced.
#[uniffi::export]
pub fn grouped_fleet_id(id: String) -> String {
    id.chars()
        .collect::<Vec<_>>()
        .chunks(4)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The Fleet ID in large print, opened from Settings, to compare across
/// devices.
#[uniffi::export]
pub fn fleet_id_large(id: String) -> LargeCode {
    LargeCode {
        title: "Fleet ID".into(),
        intro: "Compare this ID across your devices to confirm they belong to the same fleet."
            .into(),
        lines: large_print(grouped_fleet_id(id.clone())),
        copy: id,
        copy_label: "Copy".into(),
        qr: None,
        secret: false,
        note: String::new(),
    }
}

/// The admin lock chip at the Fleet page's head: whether routine fleet
/// changes go ahead without asking now. Pressing it always opens what it
/// means first (`title`, `help`), with `press` there to do it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LockChip {
    /// Changes ask first: the closed lock.
    pub locked: bool,
    /// Its words: "Unlocked · 14 min Left", "Locked".
    pub label: String,
    /// The heading of what it means: "Fleet Changes Locked".
    pub title: String,
    /// What it means, in plain words: its explanation, tooltip and
    /// spoken hint.
    pub help: String,
    /// The button in its explanation ("Lock Now", "Unlock"); empty when
    /// there is nothing to do there, and `help` says how it changes.
    pub press: String,
}

/// The admin lock chip, or `None` where there is none: on a device that
/// is not an admin device, or whose Admin Unlock asks every time (nothing
/// stays unlocked to show). `minutes_left` is what remains of a timed
/// unlock; `can_unlock_now`, whether this device can ask for the person
/// at once (Face ID, a fingerprint) rather than at the next change.
#[uniffi::export]
pub fn admin_lock_chip(
    admin: bool,
    stays_unlocked: bool,
    unlocked: bool,
    minutes_left: Option<u32>,
    can_unlock_now: bool,
) -> Option<LockChip> {
    if !admin || !stays_unlocked {
        return None;
    }
    // Routine changes; removing a device or setting a recovery code
    // always asks.
    const CHANGES: &str = "adding or renaming a device";
    Some(if unlocked {
        LockChip {
            locked: false,
            label: match minutes_left {
                Some(m) => format!("Unlocked \u{b7} {} min Left", m.max(1)),
                None => "Unlocked".into(),
            },
            title: "Fleet Changes Unlocked".into(),
            help: match minutes_left {
                Some(m) => format!(
                    "For {} more min, {CHANGES} goes ahead without asking for you first. \
                     Removing one always asks.",
                    m.max(1)
                ),
                None => format!(
                    "Until you lock it, {CHANGES} goes ahead without asking for you first. \
                     Removing one always asks."
                ),
            },
            press: "Lock Now".into(),
        }
    } else {
        LockChip {
            locked: true,
            label: "Locked".into(),
            title: "Fleet Changes Locked".into(),
            help: if can_unlock_now {
                format!(
                    "Before {CHANGES}, Pace Remote asks for you. Unlock to make a few changes in \
                     a row without being asked each time."
                )
            } else {
                format!(
                    "Before {CHANGES}, Pace Remote asks for you. Once you confirm one, the next \
                     few go ahead without asking for a while."
                )
            },
            press: if can_unlock_now {
                "Unlock".into()
            } else {
                String::new()
            },
        }
    })
}

/// Settings' words for how long fleet changes stay unlocked, the same on
/// every platform.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UnlockWords {
    /// The setting's label: "Stay Unlocked For".
    pub setting: String,
    /// What the setting does.
    pub setting_help: String,
    /// The row while unlocked: "Unlocked Now".
    pub now: String,
    /// Under it: when it locks.
    pub now_detail: String,
    /// Its button: "Lock Now".
    pub lock_now: String,
}

/// Settings' unlock words. `minutes_left` is what remains of a timed
/// unlock; `phone`, whether leaving the app locks it too (a phone or a
/// tablet).
#[uniffi::export]
pub fn admin_unlock_words(minutes_left: Option<u32>, phone: bool) -> UnlockWords {
    let leaving = if phone {
        ", or when you leave the app"
    } else {
        ""
    };
    UnlockWords {
        setting: "Stay Unlocked For".into(),
        setting_help: "Once you confirm a fleet change, how long adding or renaming a device \
                       goes ahead without asking for you again. Removing a device or setting a \
                       recovery code always asks."
            .into(),
        now: "Unlocked Now".into(),
        now_detail: match minutes_left {
            Some(m) => format!("Locks in {} min{leaving}.", m.max(1)),
            None => format!("Locks when you lock it{leaving}."),
        },
        lock_now: "Lock Now".into(),
    }
}

/// A notice that needs the person, with the way to answer it: it stays
/// until answered, put away or withdrawn by its key.
pub(crate) fn needs_you(
    title: String,
    detail: String,
    key: String,
    action: FlowEntry,
) -> KitNotice {
    KitNotice {
        tone: Tone::Warning,
        title,
        detail,
        ms: 0,
        key,
        action: Some(action),
        answers: Vec::new(),
    }
}
