//! Typing on a phone or tablet that feels local: what to send a computer
//! for each change the on-screen keyboard makes.
//!
//! The typing preview is a real text field the system types into, so
//! autocorrection, suggestions, dictation and input methods all work, and
//! the person can put a finger in it as in any text field: tap or drag to
//! move the caret (or use the space bar as a trackpad), select, delete or
//! replace a selection. Whenever its text or selection changes,
//! [`Typing::field_changed`] says what the computer needs for its field to
//! hold the same text with its caret in the same place: Left and Right to
//! where the edit is, Backspace for what went, then the new text. A word
//! corrected on the space bar reaches the computer as the corrected word.
//!
//! The computer's caret follows the field's only along the text, one Left
//! or Right for each character: those cross a line its field wraps the
//! same as any other character, where Up, Down, Home and End would land
//! wherever the computer's wrapping puts them. Nothing is ever deleted
//! forward: Delete removes a file where the computer's focus is not in
//! text. When the field can no longer stand for the computer's text (a
//! click on the picture, the focus in another field, a key that moves the
//! caret out of what was typed, a new line, a long text), it empties, and
//! what is typed next goes wherever the computer's caret is.
//!
//! The Terminal Keyboard turns that off: every keystroke goes as it is
//! typed, since a shell acts on each one. A latched key from the key row
//! (Ctrl, Alt, Cmd, Shift) turns the next key into a combination.
//!
//! The key row's keys ([`key_row`]), what a key of the laptop deck sends
//! ([`Typing::deck_press`]) and when the keyboard follows the computer's
//! text fields ([`KeyboardFollow`]) are decided here too.
//!
//! This is the whole of the logic, shared by the iPhone and iPad app and
//! the Android app. What stays in each app is the hookup: the hidden
//! field and its traits, the key row's drawing, hardware keyboards.

use crate::deck::DeckAction;
use pace_network::lock::Locked;
use std::{collections::BTreeSet, sync::Mutex};
use unicode_segmentation::UnicodeSegmentation;

/// USB HID usages from the keyboard page.
const ENTER: u16 = 0x28;
const BACKSPACE: u16 = 0x2A;
const TAB: u16 = 0x2B;
const RIGHT: u16 = 0x4F;
const LEFT: u16 = 0x50;
const SHIFT: u16 = 0xE1;
/// Caps Lock's usage, reported among the latched keys while it is on. It
/// stays on the device and is never sent: text goes as text.
pub(crate) const CAPS_LOCK: u16 = 0x39;
/// Fn among the latched keys. It has no usage, as a Mac's Fn reaches no
/// computer: it only changes what the next key is.
pub(crate) const FN_LATCH: u16 = 0xFFFF;

/// The field is emptied once it holds this many characters: the computer
/// has them, a long field makes every change slower to compare, and a
/// caret moved across all of it is this many arrow keys.
const FIELD_LIMIT: usize = 500;

/// One thing to send the computer, in order.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Typed {
    /// Text, as text: the computer types it whatever its keyboard layout.
    Text {
        /// The text.
        text: String,
    },
    /// A key pressed and released, by its HID usage.
    Tap {
        /// The key.
        usage: u16,
    },
    /// A key held or let go: the modifiers around a combination.
    Key {
        /// The key.
        usage: u16,
        /// Held (true) or let go.
        down: bool,
    },
}

/// The typing preview: the line above the key row that shows what has
/// been typed since the device last lost track of the computer's text.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TypingPreview {
    /// What the line shows: the text, or what it says in its place.
    pub shown: String,
    /// `shown` is not what was typed (nothing was, or it is hidden): the
    /// line is drawn muted.
    pub muted: bool,
    /// The text is hidden (a password is being typed).
    pub hidden: bool,
    /// The field shows its own text and takes a finger: a caret to place
    /// and drag, text to select. Otherwise (hidden, or the Terminal
    /// Keyboard, whose field keeps nothing) `shown` is drawn in its place
    /// and the field takes no touch.
    pub editable: bool,
    /// For a screen reader: the line's name.
    pub label: String,
    /// The line's value, for a screen reader.
    pub value: String,
    /// The word on the button at the line's end that hides the text or
    /// shows it again, as a password field's: "Hide", "Show". A word, not
    /// an eye, which read as putting the keyboard away.
    pub toggle: String,
    /// What that button does, for a screen reader: "Hide Typing".
    pub eye: String,
}

/// What one keyboard event comes to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TypingStep {
    /// What to send the computer, in order.
    pub send: Vec<Typed>,
    /// Let the field take the event itself (insert the text, delete
    /// backward): the change it makes comes back through
    /// [`Typing::field_changed`], so a correction can hold it.
    pub to_field: bool,
    /// Empty the field: past this point what it holds is no longer what
    /// the computer has.
    pub clear_field: bool,
    /// Put the field's caret here, as a UTF-16 offset: a key of the key
    /// row moved the computer's caret, and the field's follows.
    pub caret: Option<u32>,
    /// The typing preview after this event.
    pub preview: TypingPreview,
    /// The keys latched now, by HID usage.
    pub latched: Vec<u16>,
}

#[derive(Default)]
struct State {
    /// What the computer has been sent since the field was last emptied:
    /// the field's text, as the computer's field has it.
    sent: String,
    /// Where the computer's caret is in `sent`, in characters (graphemes).
    caret: usize,
    /// The field's selection when last told, in characters of `sent`:
    /// equal ends are a caret.
    selection: (usize, usize),
    /// The field the computer last said has the focus.
    focus: Option<u32>,
    /// With the Terminal Keyboard on, what was typed since the last Enter
    /// (the field keeps nothing then), for the preview.
    line: String,
    terminal: bool,
    hidden: bool,
    latched: BTreeSet<u16>,
    /// Caps Lock on the laptop deck.
    caps: bool,
}

/// One keyboard's typing: the session's, or a terminal's.
#[derive(uniffi::Object, Default)]
pub struct Typing {
    state: Mutex<State>,
}

/// The key that types `c` on a US layout, and whether it needs Shift. Only
/// for combinations such as Ctrl+C, and keys an agent names
/// (`pace_viewer`'s `agent::keys`); text goes as text.
pub fn usage(c: char) -> Option<(u16, bool)> {
    Some(match c {
        'a'..='z' => (0x04 + (c as u16 - 'a' as u16), false),
        'A'..='Z' => (0x04 + (c as u16 - 'A' as u16), true),
        '1'..='9' => (0x1E + (c as u16 - '1' as u16), false),
        '0' => (0x27, false),
        ' ' => (0x2C, false),
        '-' => (0x2D, false),
        '=' => (0x2E, false),
        '[' => (0x2F, false),
        ']' => (0x30, false),
        '\\' => (0x31, false),
        ';' => (0x33, false),
        '\'' => (0x34, false),
        '`' => (0x35, false),
        ',' => (0x36, false),
        '.' => (0x37, false),
        '/' => (0x38, false),
        '\n' => (ENTER, false),
        '\t' => (TAB, false),
        '!' => (0x1E, true),
        '@' => (0x1F, true),
        '#' => (0x20, true),
        '$' => (0x21, true),
        '%' => (0x22, true),
        '^' => (0x23, true),
        '&' => (0x24, true),
        '*' => (0x25, true),
        '(' => (0x26, true),
        ')' => (0x27, true),
        '_' => (0x2D, true),
        '+' => (0x2E, true),
        '{' => (0x2F, true),
        '}' => (0x30, true),
        '|' => (0x31, true),
        ':' => (0x33, true),
        '"' => (0x34, true),
        '~' => (0x35, true),
        '<' => (0x36, true),
        '>' => (0x37, true),
        '?' => (0x38, true),
        _ => return None,
    })
}

/// The one character `text` is, when it is one.
fn one(text: &str) -> Option<char> {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

/// Text to the computer; new lines are the Return key, not text.
fn text(added: &str, send: &mut Vec<Typed>) {
    for (i, line) in added.split('\n').enumerate() {
        if i > 0 {
            send.push(Typed::Tap { usage: ENTER });
        }
        if !line.is_empty() {
            send.push(Typed::Text {
                text: line.to_owned(),
            });
        }
    }
}

/// Left or Right, once for each character from `from` to `to`.
fn arrows(from: usize, to: usize, send: &mut Vec<Typed>) {
    let usage = if to < from { LEFT } else { RIGHT };
    send.extend(std::iter::repeat_n(Typed::Tap { usage }, from.abs_diff(to)));
}

/// How many characters of `text` come before the UTF-16 offset `at`, as
/// the field reports places. One inside a character counts it.
fn characters_before(text: &str, at: u32) -> usize {
    let mut units = 0;
    text.graphemes(true)
        .take_while(|g| {
            let before = units < at as usize;
            units += g.encode_utf16().count();
            before
        })
        .count()
}

/// Where the field puts its caret after `characters` characters of `text`:
/// a UTF-16 offset.
fn offset_of(text: &str, characters: usize) -> u32 {
    let units: usize = text
        .graphemes(true)
        .take(characters)
        .map(|g| g.encode_utf16().count())
        .sum();
    units as u32
}

impl State {
    fn preview(&self) -> TypingPreview {
        let typed = if self.terminal {
            &self.line
        } else {
            &self.sent
        };
        TypingPreview {
            // Hidden shows nothing of the text, not even its length.
            shown: if self.hidden {
                "Typing hidden".to_owned()
            } else if typed.is_empty() {
                "What you type shows here".to_owned()
            } else {
                typed.clone()
            },
            muted: self.hidden || typed.is_empty(),
            hidden: self.hidden,
            editable: !self.hidden && !self.terminal,
            label: "Typing Preview".into(),
            value: if self.hidden {
                "Hidden".to_owned()
            } else {
                typed.clone()
            },
            toggle: if self.hidden { "Show" } else { "Hide" }.into(),
            eye: if self.hidden {
                "Show Typing"
            } else {
                "Hide Typing"
            }
            .into(),
        }
    }

    fn step(&self, send: Vec<Typed>) -> TypingStep {
        TypingStep {
            send,
            to_field: false,
            clear_field: false,
            caret: None,
            preview: self.preview(),
            latched: self
                .latched
                .iter()
                .copied()
                .chain(self.caps.then_some(CAPS_LOCK))
                .collect(),
        }
    }

    /// Forgets what was sent: the field is emptied with it.
    fn cleared(&mut self, send: Vec<Typed>) -> TypingStep {
        self.sent.clear();
        self.caret = 0;
        self.selection = (0, 0);
        self.line.clear();
        TypingStep {
            clear_field: true,
            ..self.step(send)
        }
    }

    /// The latched keys (or `holding`) held around one key, then released.
    /// The text system lost track of the computer's text after it.
    fn combo(&mut self, usage: u16, shift: bool, holding: Option<Vec<u16>>) -> TypingStep {
        let mut mods: Vec<u16> = match holding {
            Some(held) => {
                let mut held = held;
                held.sort_unstable();
                held.dedup();
                held
            }
            None => self.latched.iter().copied().collect(),
        };
        // Neither is a key the computer is told about.
        mods.retain(|&m| m != FN_LATCH && m != CAPS_LOCK);
        if shift && !mods.contains(&SHIFT) {
            mods.push(SHIFT);
        }
        let mut send: Vec<Typed> = mods
            .iter()
            .map(|&usage| Typed::Key { usage, down: true })
            .collect();
        send.push(Typed::Tap { usage });
        send.extend(
            mods.iter()
                .rev()
                .map(|&usage| Typed::Key { usage, down: false }),
        );
        self.latched.clear();
        self.cleared(send)
    }
}

#[uniffi::export]
impl Typing {
    /// A device that has typed nothing yet.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }

    /// The Terminal Keyboard, on or off: on, every keystroke goes at
    /// once, with nothing between it and the computer. A change empties
    /// the field.
    pub fn set_terminal(&self, on: bool) -> TypingStep {
        let mut s = self.state.locked();
        if s.terminal == on {
            return s.step(Vec::new());
        }
        s.terminal = on;
        s.cleared(Vec::new())
    }

    /// Hides the preview's text (for a password), or shows it again.
    pub fn set_hidden(&self, hidden: bool) -> TypingStep {
        let mut s = self.state.locked();
        s.hidden = hidden;
        s.step(Vec::new())
    }

    /// The preview as it stands.
    pub fn preview(&self) -> TypingPreview {
        self.state.locked().preview()
    }

    /// The field's text or its selection changed, and no input method is
    /// still composing: its whole text now, and its selection as UTF-16
    /// offsets (equal for a caret). The computer's caret goes to where the
    /// text changed, Backspace takes what went, the new text follows, and
    /// a caret the person moved is followed with Left and Right. While text
    /// is selected the computer's caret waits where it was. A new line, or
    /// a long field, empties the field after.
    pub fn field_changed(
        &self,
        now: String,
        selection_start: u32,
        selection_end: u32,
    ) -> TypingStep {
        let mut s = self.state.locked();
        let was: Vec<&str> = s.sent.graphemes(true).collect();
        let is: Vec<&str> = now.graphemes(true).collect();
        let start = characters_before(&now, selection_start.min(selection_end));
        let end = characters_before(&now, selection_start.max(selection_end));
        let mut caret = s.caret.min(was.len());
        let mut send = Vec::new();
        let mut new_line = false;
        if was != is {
            // A change ends where the caret now stands, so what follows
            // the caret is what followed it before: that bounds the
            // unchanged end, which tells "aa" less one "a" apart.
            let most = was.len().min(is.len() - end);
            let same_end = was
                .iter()
                .rev()
                .zip(is.iter().rev())
                .take(most)
                .take_while(|(a, b)| a == b)
                .count();
            let (was_mid, is_mid) = (&was[..was.len() - same_end], &is[..is.len() - same_end]);
            let same_start = was_mid
                .iter()
                .zip(is_mid)
                .take_while(|(a, b)| a == b)
                .count();
            let gone = was_mid.len() - same_start;
            let added = is_mid[same_start..].concat();
            // Backspace from the end of what went.
            arrows(caret, same_start + gone, &mut send);
            send.extend(std::iter::repeat_n(Typed::Tap { usage: BACKSPACE }, gone));
            text(&added, &mut send);
            caret = is_mid.len();
            new_line = added.contains('\n');
        }
        if start == end && start != caret {
            arrows(caret, start, &mut send);
            caret = start;
        }
        let long = is.len() > FIELD_LIMIT;
        s.sent = now;
        s.caret = caret;
        s.selection = (start, end);
        if new_line || long {
            s.cleared(send)
        } else {
            s.step(send)
        }
    }

    /// The computer said which field has the focus. Another one than
    /// before empties the field: what it holds is not in that one.
    pub fn focus(&self, field: u32) -> TypingStep {
        let mut s = self.state.locked();
        let before = s.focus.replace(field);
        if before.is_some_and(|f| f != field) && !s.sent.is_empty() {
            s.cleared(Vec::new())
        } else {
            s.step(Vec::new())
        }
    }

    /// The keyboard, or a character of the key row, typed `text`. With a
    /// key latched, one character is the combination with the key that
    /// types it; with the Terminal Keyboard on it goes straight out;
    /// otherwise the field takes it.
    pub fn insert(&self, text: String) -> TypingStep {
        let mut s = self.state.locked();
        if !s.latched.is_empty()
            && let Some((usage, shift)) = one(&text).and_then(usage)
        {
            return s.combo(usage, shift, None);
        }
        if !s.terminal {
            return TypingStep {
                to_field: true,
                ..s.step(Vec::new())
            };
        }
        let mut send = Vec::new();
        self::text(&text, &mut send);
        // The preview keeps the line being typed, to the last Enter.
        for c in text.chars() {
            if c == '\n' {
                s.line.clear();
            } else {
                s.line.push(c);
            }
        }
        s.step(send)
    }

    /// The keyboard's delete key. `at_start`: nothing comes before the
    /// field's caret (it is empty, or the caret is at its start with
    /// nothing selected), so the computer deletes what comes before the
    /// typed text, and the field keeps what it holds.
    pub fn delete_backward(&self, at_start: bool) -> TypingStep {
        let mut s = self.state.locked();
        if !s.latched.is_empty() {
            return s.combo(BACKSPACE, false, None);
        }
        if !s.terminal && !at_start {
            return TypingStep {
                to_field: true,
                ..s.step(Vec::new())
            };
        }
        if s.terminal {
            let end = s.line.grapheme_indices(true).next_back().map(|(i, _)| i);
            if let Some(end) = end {
                s.line.truncate(end);
            }
        }
        s.step(vec![Typed::Tap { usage: BACKSPACE }])
    }

    /// A key of the key row (Esc, Tab, an arrow): pressed with the latched
    /// keys held around it, which lets go of them. `holding`: the keys
    /// that were latched when a repeating key went down, held for each
    /// repeat. Left and Right alone, within what the field holds, move its
    /// caret too, as they would in it; anything else leaves the field no
    /// longer knowing where the computer's caret is, and empties it.
    pub fn key(&self, usage: u16, holding: Option<Vec<u16>>) -> TypingStep {
        let mut s = self.state.locked();
        let alone = s
            .latched
            .iter()
            .chain(holding.iter().flatten())
            .all(|&m| m == FN_LATCH || m == CAPS_LOCK);
        if alone && !s.terminal && matches!(usage, LEFT | RIGHT) {
            let length = s.sent.graphemes(true).count();
            let (start, end) = s.selection;
            // With text selected, the arrow goes to that end of it.
            let to = match (usage == LEFT, start == end) {
                (true, false) => Some(start),
                (false, false) => Some(end),
                (true, true) => start.checked_sub(1),
                (false, true) => (start < length).then_some(start + 1),
            };
            if let Some(to) = to {
                let mut send = Vec::new();
                arrows(s.caret, to, &mut send);
                s.caret = to;
                s.selection = (to, to);
                s.latched.clear();
                return TypingStep {
                    caret: Some(offset_of(&s.sent, to)),
                    ..s.step(send)
                };
            }
        }
        s.combo(usage, false, holding)
    }

    /// Latches a modifier for the next key, or lets go of it.
    pub fn toggle(&self, modifier: u16) -> TypingStep {
        let mut s = self.state.locked();
        if !s.latched.remove(&modifier) {
            s.latched.insert(modifier);
        }
        s.step(Vec::new())
    }

    /// A key of the laptop deck ([`crate::laptop_deck`]). A character goes
    /// as text, in the case Shift and Caps Lock say, so the computer's
    /// keyboard layout does not change it; with Ctrl, Alt or the system
    /// key it is that combination. `holding`: the keys latched when a
    /// repeating key went down, held for each repeat.
    pub fn deck_press(&self, action: DeckAction, holding: Option<Vec<u16>>) -> TypingStep {
        let mut s = self.state.locked();
        let held: BTreeSet<u16> = match &holding {
            Some(keys) => keys.iter().copied().collect(),
            None => s.latched.clone(),
        };
        match action {
            DeckAction::Char {
                plain,
                shifted,
                usage,
                letter,
            } => {
                if held
                    .iter()
                    .any(|m| !matches!(*m, SHIFT | FN_LATCH | CAPS_LOCK))
                {
                    return s.combo(usage, false, holding);
                }
                let shift = held.contains(&SHIFT);
                let upper = if letter { shift != s.caps } else { shift };
                let typed = if upper { shifted } else { plain };
                s.latched.clear();
                let mut send = Vec::new();
                text(&typed, &mut send);
                s.cleared(send)
            }
            DeckAction::Key { usage, with_fn } => {
                let usage = if held.contains(&FN_LATCH) {
                    with_fn.unwrap_or(usage)
                } else {
                    usage
                };
                s.combo(usage, false, holding)
            }
            DeckAction::Modifier { usage } => {
                if !s.latched.remove(&usage) {
                    s.latched.insert(usage);
                }
                s.step(Vec::new())
            }
            DeckAction::Function => {
                if !s.latched.remove(&FN_LATCH) {
                    s.latched.insert(FN_LATCH);
                }
                s.step(Vec::new())
            }
            DeckAction::CapsLock => {
                s.caps = !s.caps;
                s.step(Vec::new())
            }
            DeckAction::Session => s.step(Vec::new()),
        }
    }

    /// The device no longer knows what the computer's field holds (a tap
    /// on the picture, another monitor, a reconnect, a paste, the keyboard
    /// put away): the preview empties, and the field with it.
    /// `field_empty`: the field holds nothing, not even text an input
    /// method is still composing.
    pub fn reset(&self, field_empty: bool) -> TypingStep {
        let mut s = self.state.locked();
        if s.sent.is_empty() && s.line.is_empty() && field_empty {
            return s.step(Vec::new());
        }
        s.cleared(Vec::new())
    }
}

/// What one key of the key row does.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RowAction {
    /// Pressed and released with any latched keys held around it;
    /// `repeats` while held, as a keyboard's arrows do.
    Key {
        /// The key.
        usage: u16,
        /// It repeats while held.
        repeats: bool,
    },
    /// Latches for the next key.
    Modifier {
        /// The modifier key.
        usage: u16,
    },
    /// Typed as text, or with latched keys, as the key that types it.
    Symbol {
        /// What it types.
        text: String,
    },
}

/// One key of the key row.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RowKey {
    /// What the cap says.
    pub title: String,
    /// What a screen reader says.
    pub spoken: String,
    /// What pressing it does.
    pub action: RowAction,
    /// The first key of a group, set a little apart from the last.
    pub starts_group: bool,
}

/// The system key, under the name its computer gives it, and what a
/// screen reader calls it.
pub(crate) fn system_key(host_os: &str) -> (&'static str, &'static str) {
    match host_os {
        "windows" => ("Win", "Windows Key"),
        "linux" | "freebsd" => ("Super", "Super Key"),
        _ => ("\u{2318}", "Command"),
    }
}

/// The keys above the on-screen keyboard, in order, for a computer on
/// `host_os` (as `StreamInfo::host_os` names it; empty before it is
/// known). The first seven are what a shell reaches for and fit a small
/// phone; then the other modifiers, the keys that move through text, the
/// symbols a phone's keyboard hides, and F1 to F12.
#[uniffi::export]
pub fn key_row(host_os: String) -> Vec<RowKey> {
    fn key(title: &str, usage: u16, spoken: &str) -> RowKey {
        let repeats = matches!(usage, 0x4B | 0x4C | 0x4E | 0x4F | 0x50 | 0x51 | 0x52);
        RowKey {
            title: title.into(),
            spoken: spoken.into(),
            action: RowAction::Key { usage, repeats },
            starts_group: false,
        }
    }
    fn modifier(title: &str, usage: u16, spoken: &str) -> RowKey {
        RowKey {
            title: title.into(),
            spoken: spoken.into(),
            action: RowAction::Modifier { usage },
            starts_group: false,
        }
    }
    fn symbol(c: &str, spoken: &str) -> RowKey {
        RowKey {
            title: c.into(),
            spoken: spoken.into(),
            action: RowAction::Symbol { text: c.into() },
            starts_group: false,
        }
    }
    fn group(mut keys: Vec<RowKey>) -> Vec<RowKey> {
        if let Some(first) = keys.first_mut() {
            first.starts_group = true;
        }
        keys
    }
    let (system, spoken) = system_key(&host_os);
    let mut row = vec![
        key("Esc", 0x29, "Escape"),
        key("Tab", TAB, "Tab"),
        modifier("Ctrl", 0xE0, "Control"),
        key("\u{2190}", 0x50, "Left Arrow"),
        key("\u{2191}", 0x52, "Up Arrow"),
        key("\u{2193}", 0x51, "Down Arrow"),
        key("\u{2192}", 0x4F, "Right Arrow"),
    ];
    row.extend(group(vec![
        modifier("Alt", 0xE2, "Alt"),
        modifier(system, 0xE3, spoken),
        modifier("Shift", SHIFT, "Shift"),
    ]));
    row.extend(group(vec![
        key("Home", 0x4A, "Home"),
        key("End", 0x4D, "End"),
        key("PgUp", 0x4B, "Page Up"),
        key("PgDn", 0x4E, "Page Down"),
        key("Del", 0x4C, "Delete Forward"),
    ]));
    row.extend(group(vec![
        symbol("|", "Vertical Bar"),
        symbol("~", "Tilde"),
        symbol("-", "Hyphen"),
        symbol("/", "Slash"),
        symbol("_", "Underscore"),
        symbol("\\", "Backslash"),
        symbol("`", "Backtick"),
        symbol("<", "Less Than"),
        symbol(">", "Greater Than"),
        symbol("{", "Left Brace"),
        symbol("}", "Right Brace"),
        symbol("[", "Left Bracket"),
        symbol("]", "Right Bracket"),
        symbol(";", "Semicolon"),
        symbol(":", "Colon"),
    ]));
    row.extend(group(
        (0..12)
            .map(|n| {
                let name = format!("F{}", n + 1);
                key(&name, 0x3A + n, &name)
            })
            .collect(),
    ));
    row
}

/// What the on-screen keyboard should do after a focus hint or a tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum KeyboardMove {
    /// Leave it as it is.
    Stay,
    /// Bring it up.
    Raise,
    /// Put it away.
    Lower,
}

/// What a focus hint comes to for the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FollowStep {
    /// What the keyboard should do.
    pub keyboard: KeyboardMove,
    /// The focused field hides what is typed: the typing preview and the
    /// keyboard's suggestions go off for as long as it has the focus.
    pub password: bool,
}

#[derive(Default)]
struct Follow {
    /// The keyboard is up.
    up: bool,
    /// It is up because a hint raised it, so a hint may lower it. One the
    /// person raised stays until they put it away.
    raised: bool,
    /// A text field has the focus, and which.
    editable: bool,
    password: bool,
    field: Option<u32>,
    /// The caret's or field's line: its middle and height, as fractions
    /// of the picture's height.
    line: Option<(f64, f64)>,
    /// The person put the keyboard away while this field had the focus:
    /// it stays down until the focus moves or they tap the field.
    declined: bool,
    /// A tap just reached the computer: a caret that moves now moved
    /// because of it.
    tapping: bool,
}

impl Follow {
    fn raise(&mut self) -> KeyboardMove {
        if self.up || self.declined || !self.editable {
            return KeyboardMove::Stay;
        }
        self.up = true;
        self.raised = true;
        KeyboardMove::Raise
    }

    fn step(&self, keyboard: KeyboardMove) -> FollowStep {
        FollowStep {
            keyboard,
            password: self.editable && self.password,
        }
    }
}

/// When the keyboard follows the computer's text fields: up when one gets
/// the focus, down when the focus leaves, and never against the person. A
/// field that already had the focus when the session began raises nothing
/// until it is tapped, so opening a computer does not cover its screen. A
/// keyboard the person put away stays away for that field; one they raised
/// themselves is theirs to lower. A host that says nothing changes
/// nothing.
#[derive(uniffi::Object, Default)]
pub struct KeyboardFollow {
    state: Mutex<Follow>,
}

#[uniffi::export]
impl KeyboardFollow {
    /// A follower that has heard no focus hint yet.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }

    /// The host said where the focus is. Its first word in a connection
    /// is how things already stood, and moves nothing.
    pub fn hint(
        &self,
        editable: bool,
        password: bool,
        field: u32,
        rect: Option<crate::FocusRect>,
    ) -> FollowStep {
        let mut s = self.state.locked();
        let first = s.field.is_none();
        let moved = s.field != Some(field);
        let caret_moved =
            !moved && s.line != rect.as_ref().map(|r| (r.y + r.height / 2.0, r.height));
        if moved || (s.tapping && caret_moved) {
            s.declined = false;
        }
        s.field = Some(field);
        s.editable = editable;
        s.password = password;
        s.line = rect.map(|r| (r.y + r.height / 2.0, r.height));
        let keyboard = if !editable {
            s.declined = false;
            if s.up && s.raised {
                s.up = false;
                s.raised = false;
                KeyboardMove::Lower
            } else {
                KeyboardMove::Stay
            }
        } else if first {
            KeyboardMove::Stay
        } else {
            s.raise()
        };
        s.step(keyboard)
    }

    /// The keyboard went up or down, whoever moved it. Put away while a
    /// field has the focus, it stays down for that field.
    pub fn keyboard_changed(&self, up: bool) {
        let mut s = self.state.locked();
        if s.up == up {
            return;
        }
        s.up = up;
        s.raised = false;
        if !up && s.editable {
            s.declined = true;
        }
    }

    /// A tap or click reached the computer. Call [`Self::tap_settled`]
    /// once it has had time to move its focus.
    pub fn tapped(&self) {
        self.state.locked().tapping = true;
    }

    /// The tap at `y` (a fraction of the picture's height) has had its
    /// effect. On the line of the caret it was a tap on the field that
    /// has the focus, which sends no hint when nothing moved, and asks
    /// for the keyboard all the same. Anywhere else it asks for nothing.
    pub fn tap_settled(&self, y: f64) -> FollowStep {
        let mut s = self.state.locked();
        s.tapping = false;
        let on_line = s
            .line
            .is_some_and(|(middle, height)| (y - middle).abs() <= (height * 1.5).max(0.02));
        let keyboard = if on_line {
            s.declined = false;
            s.raise()
        } else {
            KeyboardMove::Stay
        };
        s.step(keyboard)
    }

    /// The connection is new: what the last one said no longer holds.
    pub fn reset(&self) -> FollowStep {
        let mut s = self.state.locked();
        let up = s.up;
        *s = Follow {
            up,
            ..Follow::default()
        };
        s.step(KeyboardMove::Stay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The computer's field, as Left, Right, Backspace and text change
    /// it. It held "Dear " before the phone typed, the caret after it.
    struct Computer {
        text: Vec<String>,
        caret: usize,
    }

    impl Computer {
        fn take(&mut self, step: &TypingStep) {
            for typed in &step.send {
                match typed {
                    Typed::Text { text } => {
                        for g in text.graphemes(true) {
                            self.text.insert(self.caret, g.to_owned());
                            self.caret += 1;
                        }
                    }
                    Typed::Tap { usage: LEFT } => self.caret = self.caret.saturating_sub(1),
                    Typed::Tap { usage: RIGHT } => {
                        self.caret = (self.caret + 1).min(self.text.len())
                    }
                    Typed::Tap { usage: BACKSPACE } if self.caret > 0 => {
                        self.caret -= 1;
                        self.text.remove(self.caret);
                    }
                    other => panic!("sent {other:?}"),
                }
            }
        }
    }

    /// The field now holds `text` with characters `from..to` selected:
    /// the computer's field ends up holding the same after "Dear ", with
    /// its caret at the field's.
    fn field(typing: &Typing, computer: &mut Computer, text: &str, (from, to): (usize, usize)) {
        let step = typing.field_changed(text.into(), offset_of(text, from), offset_of(text, to));
        computer.take(&step);
        assert_eq!(
            computer.text.concat(),
            format!("Dear {text}"),
            "{:?}",
            step.send
        );
        if from == to {
            assert_eq!(computer.caret, 5 + from, "{:?}", step.send);
        }
    }

    #[test]
    fn the_computer_holds_what_the_field_holds() {
        let typing = Typing::new();
        let mut c = Computer {
            text: "Dear ".graphemes(true).map(str::to_owned).collect(),
            caret: 5,
        };
        let c = &mut c;
        for n in 1..="helo wrld".len() {
            field(&typing, c, &"helo wrld"[..n], (n, n));
        }
        // The caret moved, then typing in the middle.
        field(&typing, c, "helo wrld", (3, 3));
        field(&typing, c, "hello wrld", (4, 4));
        field(&typing, c, "hello wrld", (7, 7));
        field(&typing, c, "hello world", (8, 8));
        // A selection replaced, and one deleted.
        field(&typing, c, "hello world", (6, 11));
        field(&typing, c, "hello there", (11, 11));
        field(&typing, c, "hello there", (0, 6));
        field(&typing, c, "there", (0, 0));
        // An autocorrection on the space bar, the caret elsewhere first.
        field(&typing, c, "there teh", (9, 9));
        field(&typing, c, "there teh ", (10, 10));
        field(&typing, c, "there the ", (10, 10));
        // Backspace in the middle, of one of two alike, and at the start,
        // where the computer deletes what came before.
        field(&typing, c, "there the ", (3, 3));
        field(&typing, c, "thre the ", (2, 2));
        field(&typing, c, "thre the ", (7, 7));
        field(&typing, c, "thre te ", (6, 6));
        field(&typing, c, "thre te ", (0, 0));
        c.take(&typing.delete_backward(true));
        assert_eq!(c.text.concat(), "Dearthre te ");
        c.text.splice(4..4, [" ".to_owned()]);
        c.caret += 1;
        // Characters longer than one unit, and the key row's arrows.
        field(&typing, c, "thre te 👍🏽 café", (14, 14));
        field(&typing, c, "thre te 👍🏽 café", (9, 9));
        let step = typing.key(LEFT, None);
        c.take(&step);
        assert_eq!(
            (c.caret, step.caret),
            (5 + 8, Some(offset_of("thre te 👍🏽 café", 8)))
        );
        field(&typing, c, "thre te x👍🏽 café", (9, 9));
    }
}
