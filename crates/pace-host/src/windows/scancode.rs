//! USB HID keyboard usages (what travels on the wire) to the scan codes
//! `SendInput` takes. Scan codes name physical keys, so the host's own
//! keyboard layout decides what each one types, as on a local keyboard.
//!
//! Codes are PC/XT "set 1", the ones Windows uses internally. Keys whose
//! set-1 code starts with an `E0` prefix are sent with the extended-key
//! flag instead of the prefix.

/// How one key is injected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WinKey {
    /// A scan code, with the extended-key flag when `extended`.
    Scan { code: u16, extended: bool },
    /// Pause has no plain scan code (it is the `E1 1D 45` sequence), and
    /// `SendInput` cannot send that prefix, so it goes as the virtual key.
    Pause,
}

const fn scan(code: u16) -> WinKey {
    WinKey::Scan {
        code,
        extended: false,
    }
}

const fn ext(code: u16) -> WinKey {
    WinKey::Scan {
        code,
        extended: true,
    }
}

/// How to inject the key with HID keyboard-page usage `usage`, or `None`
/// for usages with no key on a PC keyboard.
pub fn hid_to_key(usage: u16) -> Option<WinKey> {
    // A to Z, in HID order.
    const LETTERS: [u16; 26] = [
        0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18,
        0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C,
    ];
    Some(match usage {
        0x04..=0x1D => scan(LETTERS[(usage - 0x04) as usize]),
        0x1E..=0x26 => scan(usage - 0x1E + 0x02), // 1..9
        0x27 => scan(0x0B),                       // 0
        0x28 => scan(0x1C),                       // Enter
        0x29 => scan(0x01),                       // Escape
        0x2A => scan(0x0E),                       // Backspace
        0x2B => scan(0x0F),                       // Tab
        0x2C => scan(0x39),                       // Space
        0x2D => scan(0x0C),                       // -
        0x2E => scan(0x0D),                       // =
        0x2F => scan(0x1A),                       // [
        0x30 => scan(0x1B),                       // ]
        0x31 | 0x32 => scan(0x2B),                // \ and the ISO # key
        0x33 => scan(0x27),                       // ;
        0x34 => scan(0x28),                       // '
        0x35 => scan(0x29),                       // `
        0x36 => scan(0x33),                       // ,
        0x37 => scan(0x34),                       // .
        0x38 => scan(0x35),                       // /
        0x39 => scan(0x3A),                       // Caps Lock
        0x3A..=0x43 => scan(usage - 0x3A + 0x3B), // F1..F10
        0x44 => scan(0x57),                       // F11
        0x45 => scan(0x58),                       // F12
        0x46 => ext(0x37),                        // Print Screen
        0x47 => scan(0x46),                       // Scroll Lock
        0x48 => WinKey::Pause,
        0x49 => ext(0x52), // Insert
        0x4A => ext(0x47), // Home
        0x4B => ext(0x49), // Page Up
        0x4C => ext(0x53), // Delete
        0x4D => ext(0x4F), // End
        0x4E => ext(0x51), // Page Down
        0x4F => ext(0x4D), // Right
        0x50 => ext(0x4B), // Left
        0x51 => ext(0x50), // Down
        0x52 => ext(0x48), // Up
        // Num Lock shares 0x45 with Pause; Windows tells them apart by the
        // extended flag, which it sets on Num Lock (MapVirtualKey agrees).
        0x53 => ext(0x45),
        0x54 => ext(0x35),  // Keypad /
        0x55 => scan(0x37), // Keypad *
        0x56 => scan(0x4A), // Keypad -
        0x57 => scan(0x4E), // Keypad +
        0x58 => ext(0x1C),  // Keypad Enter
        0x59 => scan(0x4F), // Keypad 1
        0x5A => scan(0x50), // Keypad 2
        0x5B => scan(0x51), // Keypad 3
        0x5C => scan(0x4B), // Keypad 4
        0x5D => scan(0x4C), // Keypad 5
        0x5E => scan(0x4D), // Keypad 6
        0x5F => scan(0x47), // Keypad 7
        0x60 => scan(0x48), // Keypad 8
        0x61 => scan(0x49), // Keypad 9
        0x62 => scan(0x52), // Keypad 0
        0x63 => scan(0x53), // Keypad .
        0x64 => scan(0x56), // ISO key left of Z
        0x65 => ext(0x5D),  // Menu (Application)
        0x67 => scan(0x59), // Keypad =
        0x68..=0x73 => {
            // F13..F24
            const F13_UP: [u16; 12] = [
                0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x6B, 0x6C, 0x6D, 0x6E, 0x76,
            ];
            scan(F13_UP[(usage - 0x68) as usize])
        }
        0x7F => ext(0x20),  // Mute
        0x80 => ext(0x30),  // Volume Up
        0x81 => ext(0x2E),  // Volume Down
        0x85 => scan(0x7E), // Keypad , (Brazilian)
        0x87 => scan(0x73), // International 1 (Ro)
        0x88 => scan(0x70), // International 2 (Katakana/Hiragana)
        0x89 => scan(0x7D), // International 3 (Yen)
        0x8A => scan(0x79), // International 4 (Henkan)
        0x8B => scan(0x7B), // International 5 (Muhenkan)
        0xE0 => scan(0x1D), // Left Ctrl
        0xE1 => scan(0x2A), // Left Shift
        0xE2 => scan(0x38), // Left Alt
        0xE3 => ext(0x5B),  // Left Windows
        0xE4 => ext(0x1D),  // Right Ctrl
        0xE5 => scan(0x36), // Right Shift (not extended)
        0xE6 => ext(0x38),  // Right Alt (AltGr)
        0xE7 => ext(0x5C),  // Right Windows
        0xE8 => ext(0x22),  // Play/Pause
        0xE9 => ext(0x24),  // Stop
        0xEA => ext(0x10),  // Previous
        0xEB => ext(0x19),  // Next
        _ => return None,
    })
}

/// One keystroke of typed text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stroke {
    /// A key with a meaning beyond its character (Enter, Tab, Backspace).
    Key(WinKey),
    /// A character to type.
    Char(char),
}

/// The keystrokes that type `text`. Line breaks (`\n`, `\r` or `\r\n`)
/// press Enter; other control characters are dropped.
pub fn text_strokes(text: &str) -> Vec<Stroke> {
    let mut out = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let key = |usage| Stroke::Key(hid_to_key(usage).expect("a mapped key"));
        match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                out.push(key(0x28));
            }
            '\n' => out.push(key(0x28)),
            '\t' => out.push(key(0x2B)),
            '\u{8}' => out.push(key(0x2A)),
            c if c.is_control() => {}
            c => out.push(Stroke::Char(c)),
        }
    }
    out
}

/// Whether a character can be typed with a plain key press on the host's
/// keyboard layout, and if so the virtual key and whether Shift is needed.
/// `scan` is what `VkKeyScanEx` returned for it: the virtual key in the low
/// byte, the modifiers in the high byte (1 Shift, 2 Ctrl, 4 Alt), or -1.
/// Characters that need Ctrl or Alt (AltGr) are left to Unicode input, so
/// typing them can never trigger a shortcut. With Caps Lock on, Shift
/// inverts for letters.
pub fn layout_key(scan: i16, caps_lock: bool, c: char) -> Option<(u8, bool)> {
    if scan == -1 {
        return None;
    }
    let [vk, mods] = scan.to_le_bytes();
    if mods & !1 != 0 {
        return None;
    }
    let shift = mods & 1 != 0;
    Some((vk, shift ^ (caps_lock && c.is_alphabetic())))
}

/// The HID usage and whether Shift is needed to type `c` on a US keyboard.
/// For the input test, which sends real key presses as a viewer would.
pub fn us_key_for_char(c: char) -> Option<(u16, bool)> {
    const SHIFTED_DIGITS: &str = ")!@#$%^&*(";
    const PUNCTUATION: [(char, char, u16); 11] = [
        ('-', '_', 0x2D),
        ('=', '+', 0x2E),
        ('[', '{', 0x2F),
        (']', '}', 0x30),
        ('\\', '|', 0x31),
        (';', ':', 0x33),
        ('\'', '"', 0x34),
        ('`', '~', 0x35),
        (',', '<', 0x36),
        ('.', '>', 0x37),
        ('/', '?', 0x38),
    ];
    Some(match c {
        'a'..='z' => (0x04 + (c as u16 - 'a' as u16), false),
        'A'..='Z' => (0x04 + (c as u16 - 'A' as u16), true),
        '1'..='9' => (0x1E + (c as u16 - '1' as u16), false),
        '0' => (0x27, false),
        ' ' => (0x2C, false),
        '\n' => (0x28, false),
        c => {
            if let Some(i) = SHIFTED_DIGITS.find(c) {
                return Some((if i == 0 { 0x27 } else { 0x1E + i as u16 - 1 }, true));
            }
            let &(plain, _, usage) = PUNCTUATION.iter().find(|p| p.0 == c || p.1 == c)?;
            (usage, c != plain)
        }
    })
}
