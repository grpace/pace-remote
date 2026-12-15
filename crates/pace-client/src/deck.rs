//! The deck of a foldable stood up like a laptop: the half under the
//! crease, laid out as a MacBook's. A function row, five rows of keys in a
//! Mac's order with the arrows in their inverted T, and a trackpad centered
//! below them in a MacBook's proportions.
//!
//! [`laptop_deck`] places every key and the trackpad in points, so each app
//! only draws what it is given and reports the presses
//! ([`crate::Typing::deck_press`] says what a press sends). Under a
//! computer's screen the key in the place of a MacBook's Touch ID opens
//! the session's controls, which leaves the screen above the crease with
//! nothing on it; under a terminal, which has no such controls, the
//! function row fills that place and the trackpad scrolls.
//!
//! No I/O and nothing of one platform.

use crate::typing::{CAPS_LOCK, FN_LATCH, system_key, usage};

/// The width of every row, in widths of a letter key.
const ROW_UNITS: f64 = 14.5;
/// Between two keys.
const KEY_GAP: f64 = 4.0;
/// Between the two halves of the up and down arrows' key.
const ARROW_GAP: f64 = 2.0;
/// From the deck's sides to the keyboard.
const SIDE: f64 = 12.0;
/// From the crease to the function row.
const TOP: f64 = 8.0;
/// The least room under the trackpad, where no home indicator asks more.
const BOTTOM: f64 = 8.0;
/// Between the keyboard and the trackpad.
const PAD_GAP: f64 = 12.0;
/// The widest a letter key gets: a wider deck keeps a keyboard's shape and
/// centers it.
const MAX_UNIT: f64 = 64.0;
/// The share of the deck's height the keyboard may take, as on a MacBook,
/// where the rest is the trackpad and its palm rests.
const KEYBOARD_SHARE: f64 = 0.57;
/// The most the keyboard may take on a short deck, to keep its keys
/// [`COMFORT_ROW`] tall: a key a finger hits matters more there than a
/// MacBook's proportions (an Android foldable's deck is about 340 tall).
const KEYBOARD_SHARE_SHORT: f64 = 0.72;
/// The height under which a letter key gets hard to hit.
const COMFORT_ROW: f64 = 34.0;
/// The function row's height, as a share of a letter key's.
const FN_ROW: f64 = 0.66;
/// The shortest a letter key gets on a small deck.
const MIN_ROW: f64 = 24.0;
/// A MacBook trackpad's width over its height.
const PAD_ASPECT: f64 = 1.6;
/// The widest the trackpad gets, as a share of the keyboard.
const PAD_WIDTH: f64 = 0.52;
/// With a hardware keyboard the trackpad has the deck to itself.
const PAD_WIDTH_ALONE: f64 = 0.72;
/// The session key alone, beside a trackpad with no keys around it.
const SESSION_KEY: f64 = 44.0;

/// What a key of the deck does.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum DeckAction {
    /// Types a character as text, or, with Ctrl, Alt or the system key
    /// latched, presses `usage` with them.
    Char {
        /// What it types.
        plain: String,
        /// What it types with Shift.
        shifted: String,
        /// The key's HID usage.
        usage: u16,
        /// Caps Lock applies.
        letter: bool,
    },
    /// Presses a key; with Fn latched, `with_fn` instead when it has one
    /// (Fn+Left is Home, as on a Mac).
    Key {
        /// The key's HID usage.
        usage: u16,
        /// The key it is with Fn latched, when it has one.
        with_fn: Option<u16>,
    },
    /// Latches for the next key, or for as long as it is held.
    Modifier {
        /// The modifier's HID usage.
        usage: u16,
    },
    /// Fn: changes what the next key is, and is never sent.
    Function,
    /// Caps Lock, kept on the device: text goes as text.
    CapsLock,
    /// Opens the session's controls.
    Session,
}

/// One key, placed.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DeckKey {
    /// What the cap says.
    pub title: String,
    /// The smaller legend above it (`!` over `1`).
    pub shift_title: Option<String>,
    /// What a screen reader says.
    pub spoken: String,
    /// What pressing it does.
    pub action: DeckAction,
    /// Repeats while held.
    pub repeats: bool,
    /// The title is a key's name (Return), set smaller than a character.
    pub word: bool,
    /// The cap is lit while this is among the latched keys.
    pub lights: Option<u16>,
    /// Its left edge, in the deck's points.
    pub x: f64,
    /// Its top edge.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
}

/// A rectangle in the deck's points.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct DeckRect {
    /// Its left edge.
    pub x: f64,
    /// Its top edge.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
}

/// The deck, laid out.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LaptopDeck {
    /// Every key, placed.
    pub keys: Vec<DeckKey>,
    /// Where the trackpad is.
    pub trackpad: DeckRect,
}

/// Where a key sits in its row's height.
#[derive(Clone, Copy, PartialEq)]
enum Cell {
    Full,
    /// The upper half of a column, which the next key shares.
    Upper,
    Lower,
}

struct Spec {
    title: String,
    shift_title: Option<String>,
    spoken: String,
    action: DeckAction,
    units: f64,
    repeats: bool,
    word: bool,
    lights: Option<u16>,
    cell: Cell,
}

fn named(title: &str, spoken: &str, action: DeckAction, units: f64) -> Spec {
    let lights = match action {
        DeckAction::Modifier { usage } => Some(usage),
        DeckAction::Function => Some(FN_LATCH),
        DeckAction::CapsLock => Some(CAPS_LOCK),
        _ => None,
    };
    Spec {
        title: title.into(),
        shift_title: None,
        spoken: spoken.into(),
        action,
        units,
        repeats: false,
        word: true,
        lights,
        cell: Cell::Full,
    }
}

fn press(title: &str, spoken: &str, usage: u16, units: f64) -> Spec {
    named(
        title,
        spoken,
        DeckAction::Key {
            usage,
            with_fn: None,
        },
        units,
    )
}

/// A key that repeats while held, and is another key under Fn.
fn mover(title: &str, spoken: &str, usage: u16, with_fn: u16, units: f64, cell: Cell) -> Spec {
    Spec {
        repeats: true,
        word: false,
        cell,
        ..named(
            title,
            spoken,
            DeckAction::Key {
                usage,
                with_fn: Some(with_fn),
            },
            units,
        )
    }
}

fn modifier(title: &str, spoken: &str, usage: u16, units: f64) -> Spec {
    named(title, spoken, DeckAction::Modifier { usage }, units)
}

fn letter(c: char) -> Spec {
    let upper = c.to_ascii_uppercase().to_string();
    Spec {
        word: false,
        ..named(
            &upper,
            &upper,
            DeckAction::Char {
                plain: c.to_string(),
                shifted: upper.clone(),
                usage: usage(c).map_or(0, |(u, _)| u),
                letter: true,
            },
            1.0,
        )
    }
}

/// A key with two characters, the shifted one printed above.
fn symbol(plain: char, shifted: char, spoken: &str) -> Spec {
    Spec {
        shift_title: Some(shifted.to_string()),
        word: false,
        ..named(
            &plain.to_string(),
            spoken,
            DeckAction::Char {
                plain: plain.to_string(),
                shifted: shifted.to_string(),
                usage: usage(plain).map_or(0, |(u, _)| u),
                letter: false,
            },
            1.0,
        )
    }
}

fn session_spec(units: f64) -> Spec {
    named("", "Session Controls", DeckAction::Session, units)
}

/// The rows, top to bottom, each 14.5 units wide. The system key keeps the
/// place of a Mac's Command under the name its computer gives it. Without
/// the session key, F1 to F12 share its place.
fn rows(host_os: &str, with_session_key: bool) -> Vec<Vec<Spec>> {
    let (system, system_spoken) = system_key(host_os);
    let (alt, alt_spoken) = if matches!(host_os, "windows" | "linux" | "freebsd") {
        ("Alt", "Alt")
    } else {
        ("Opt", "Option")
    };
    let mut function = vec![press("Esc", "Escape", 0x29, 1.5)];
    let f_units = if with_session_key { 1.0 } else { 13.0 / 12.0 };
    for n in 0..12u16 {
        let name = format!("F{}", n + 1);
        function.push(press(&name, &name, 0x3A + n, f_units));
    }
    if with_session_key {
        function.push(session_spec(1.0));
    }

    let mut numbers: Vec<Spec> = [
        ('`', '~', "Backtick"),
        ('1', '!', "1"),
        ('2', '@', "2"),
        ('3', '#', "3"),
        ('4', '$', "4"),
        ('5', '%', "5"),
        ('6', '^', "6"),
        ('7', '&', "7"),
        ('8', '*', "8"),
        ('9', '(', "9"),
        ('0', ')', "0"),
        ('-', '_', "Hyphen"),
        ('=', '+', "Equals"),
    ]
    .into_iter()
    .map(|(p, s, spoken)| symbol(p, s, spoken))
    .collect();
    numbers.push(Spec {
        word: true,
        ..mover("Delete", "Delete", 0x2A, 0x4C, 1.5, Cell::Full)
    });

    let mut top = vec![press("Tab", "Tab", 0x2B, 1.5)];
    top.extend("qwertyuiop".chars().map(letter));
    top.push(symbol('[', '{', "Left Bracket"));
    top.push(symbol(']', '}', "Right Bracket"));
    top.push(symbol('\\', '|', "Backslash"));

    let mut home = vec![named("Caps", "Caps Lock", DeckAction::CapsLock, 1.75)];
    home.extend("asdfghjkl".chars().map(letter));
    home.push(symbol(';', ':', "Semicolon"));
    home.push(symbol('\'', '"', "Quote"));
    home.push(press("Return", "Return", 0x28, 1.75));

    let mut bottom = vec![modifier("Shift", "Shift", 0xE1, 2.25)];
    bottom.extend("zxcvbnm".chars().map(letter));
    bottom.push(symbol(',', '<', "Comma"));
    bottom.push(symbol('.', '>', "Period"));
    bottom.push(symbol('/', '?', "Slash"));
    bottom.push(modifier("Shift", "Shift", 0xE1, 2.25));

    let space = Spec {
        repeats: true,
        ..named(
            "",
            "Space",
            DeckAction::Char {
                plain: " ".into(),
                shifted: " ".into(),
                usage: 0x2C,
                letter: false,
            },
            5.0,
        )
    };
    let thumbs = vec![
        named("Fn", "Function", DeckAction::Function, 1.0),
        modifier("Ctrl", "Control", 0xE0, 1.0),
        modifier(alt, alt_spoken, 0xE2, 1.0),
        modifier(system, system_spoken, 0xE3, 1.25),
        space,
        modifier(system, system_spoken, 0xE3, 1.25),
        modifier(alt, alt_spoken, 0xE2, 1.0),
        mover("\u{2190}", "Left Arrow", 0x50, 0x4A, 1.0, Cell::Full),
        mover("\u{2191}", "Up Arrow", 0x52, 0x4B, 1.0, Cell::Upper),
        mover("\u{2193}", "Down Arrow", 0x51, 0x4E, 1.0, Cell::Lower),
        mover("\u{2192}", "Right Arrow", 0x4F, 0x4D, 1.0, Cell::Full),
    ];
    vec![function, numbers, top, home, bottom, thumbs]
}

fn placed(spec: Spec, x: f64, y: f64, width: f64, height: f64) -> DeckKey {
    DeckKey {
        title: spec.title,
        shift_title: spec.shift_title,
        spoken: spec.spoken,
        action: spec.action,
        repeats: spec.repeats,
        word: spec.word,
        lights: spec.lights,
        x,
        y,
        width,
        height,
    }
}

/// The trackpad in `room`: a MacBook's proportions, centered, at most
/// `widest` wide.
fn trackpad(room: DeckRect, widest: f64) -> DeckRect {
    let width = (room.height * PAD_ASPECT).min(widest).floor();
    let height = (width / PAD_ASPECT).floor();
    DeckRect {
        x: (room.x + (room.width - width) / 2.0).round(),
        y: (room.y + (room.height - height) / 2.0).round(),
        width,
        height,
    }
}

/// The deck for a room `width` by `height` points, for a computer on
/// `host_os` (as `StreamInfo::host_os` names it; empty before it is known).
/// `bottom_inset` is the system's band at the bottom (a home indicator).
/// With `keyboard_attached` the keys give way to a larger trackpad, and
/// only the session key stays. `session_key`: the deck is under a
/// computer's screen and has the key that opens its controls; under a
/// terminal it has none.
#[uniffi::export]
pub fn laptop_deck(
    host_os: String,
    width: f64,
    height: f64,
    bottom_inset: f64,
    keyboard_attached: bool,
    session_key: bool,
) -> LaptopDeck {
    let with_key = session_key;
    let bottom = bottom_inset.max(BOTTOM);
    let room_height = (height - TOP - bottom).max(0.0);
    let room_width = (width - 2.0 * SIDE).max(0.0);

    if keyboard_attached {
        let keys = if with_key {
            vec![placed(
                session_spec(1.0),
                width - SIDE - SESSION_KEY,
                TOP,
                SESSION_KEY,
                SESSION_KEY,
            )]
        } else {
            Vec::new()
        };
        let room = DeckRect {
            x: SIDE,
            y: TOP,
            width: room_width,
            height: room_height,
        };
        return LaptopDeck {
            keys,
            trackpad: trackpad(room, room_width * PAD_WIDTH_ALONE),
        };
    }

    let unit = ((room_width + KEY_GAP) / ROW_UNITS).min(MAX_UNIT);
    let keyboard_width = unit * ROW_UNITS - KEY_GAP;
    let left = (width - keyboard_width) / 2.0;
    // Five rows and the shorter function row, in the keyboard's share of
    // the height, never taller than a letter key is wide.
    // At least MIN_ROW where the room allows, never more than fits it.
    let fits = ((room_height - 5.0 * KEY_GAP) / (5.0 + FN_ROW)).max(0.0);
    let rows_in = |share: f64| (room_height * share - 5.0 * KEY_GAP) / (5.0 + FN_ROW);
    let row = rows_in(KEYBOARD_SHARE)
        .max(rows_in(KEYBOARD_SHARE_SHORT).min(COMFORT_ROW))
        .min(unit - KEY_GAP)
        .max(MIN_ROW)
        .min(fits)
        .floor();
    let fn_row = (row * FN_ROW).round();

    let mut keys = Vec::new();
    let mut y = TOP;
    for (i, specs) in rows(&host_os, with_key).into_iter().enumerate() {
        let row_height = if i == 0 { fn_row } else { row };
        let mut at = 0.0;
        for spec in specs {
            let x0 = (left + at * unit).round();
            let x1 = (left + (at + spec.units) * unit - KEY_GAP).round();
            let half = ((row_height - ARROW_GAP) / 2.0).floor();
            let (key_y, key_height) = match spec.cell {
                Cell::Full => (y, row_height),
                Cell::Upper => (y, half),
                Cell::Lower => (y + row_height - half, half),
            };
            // The upper arrow shares its column with the lower.
            if spec.cell != Cell::Upper {
                at += spec.units;
            }
            keys.push(placed(spec, x0, key_y, x1 - x0, key_height));
        }
        y += row_height + KEY_GAP;
    }

    let pad_top = y - KEY_GAP + PAD_GAP;
    let room = DeckRect {
        x: left,
        y: pad_top,
        width: keyboard_width,
        height: (height - bottom - pad_top).max(0.0),
    };
    LaptopDeck {
        keys,
        trackpad: trackpad(room, keyboard_width * PAD_WIDTH),
    }
}
