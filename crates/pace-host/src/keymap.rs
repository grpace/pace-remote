//! USB HID keyboard usages (what travels on the wire) to what X11 wants.

/// Linux input key code for a HID keyboard-page usage. X keycodes on an
/// evdev server are this plus 8.
pub fn hid_to_evdev(usage: u16) -> Option<u8> {
    const LETTERS: [u8; 26] = [
        30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17,
        45, 21, 44,
    ];
    Some(match usage {
        0x04..=0x1D => LETTERS[(usage - 0x04) as usize],
        0x1E..=0x26 => (usage - 0x1E) as u8 + 2,  // 1..9
        0x27 => 11,                               // 0
        0x28 => 28,                               // Enter
        0x29 => 1,                                // Escape
        0x2A => 14,                               // Backspace
        0x2B => 15,                               // Tab
        0x2C => 57,                               // Space
        0x2D => 12,                               // -
        0x2E => 13,                               // =
        0x2F => 26,                               // [
        0x30 => 27,                               // ]
        0x31 | 0x32 => 43,                        // \ and the ISO # key
        0x33 => 39,                               // ;
        0x34 => 40,                               // '
        0x35 => 41,                               // `
        0x36 => 51,                               // ,
        0x37 => 52,                               // .
        0x38 => 53,                               // /
        0x39 => 58,                               // Caps Lock
        0x3A..=0x43 => (usage - 0x3A) as u8 + 59, // F1..F10
        0x44 => 87,                               // F11
        0x45 => 88,                               // F12
        0x46 => 99,                               // Print Screen
        0x47 => 70,                               // Scroll Lock
        0x48 => 119,                              // Pause
        0x49 => 110,                              // Insert
        0x4A => 102,                              // Home
        0x4B => 104,                              // Page Up
        0x4C => 111,                              // Delete
        0x4D => 107,                              // End
        0x4E => 109,                              // Page Down
        0x4F => 106,                              // Right
        0x50 => 105,                              // Left
        0x51 => 108,                              // Down
        0x52 => 103,                              // Up
        0x53 => 69,                               // Num Lock
        0x54 => 98,                               // Keypad /
        0x55 => 55,                               // Keypad *
        0x56 => 74,                               // Keypad -
        0x57 => 78,                               // Keypad +
        0x58 => 96,                               // Keypad Enter
        0x59 => 79,                               // Keypad 1
        0x5A => 80,
        0x5B => 81,
        0x5C => 75,
        0x5D => 76,
        0x5E => 77,
        0x5F => 71,
        0x60 => 72,
        0x61 => 73,                                // Keypad 9
        0x62 => 82,                                // Keypad 0
        0x63 => 83,                                // Keypad .
        0x64 => 86,                                // ISO key left of Z
        0x65 => 127,                               // Menu
        0x67 => 117,                               // Keypad =
        0x68..=0x73 => 183 + (usage - 0x68) as u8, // F13..F24
        0x7F => 113,                               // Mute
        0x80 => 115,                               // Volume Up
        0x81 => 114,                               // Volume Down
        0x87 => 89,                                // Ro
        0x88 => 93,                                // Katakana/Hiragana
        0x89 => 124,                               // Yen
        0x8A => 92,                                // Henkan
        0x8B => 94,                                // Muhenkan
        0x90 => 122,                               // Hangul
        0x91 => 123,                               // Hanja
        0xE0 => 29,                                // Left Ctrl
        0xE1 => 42,                                // Left Shift
        0xE2 => 56,                                // Left Alt
        0xE3 => 125,                               // Left Super
        0xE4 => 97,                                // Right Ctrl
        0xE5 => 54,                                // Right Shift
        0xE6 => 100,                               // Right Alt
        0xE7 => 126,                               // Right Super
        0xE8 => 164,                               // Play/Pause
        0xE9 => 166,                               // Stop
        0xEA => 165,                               // Previous
        0xEB => 163,                               // Next
        _ => return None,
    })
}

/// X keysym a US keyboard produces for a HID usage with no modifier held.
/// Used on X servers whose keycodes are not evdev's.
pub fn hid_to_keysym(usage: u16) -> Option<u32> {
    Some(match usage {
        0x04..=0x1D => 'a' as u32 + (usage - 0x04) as u32,
        0x1E..=0x26 => '1' as u32 + (usage - 0x1E) as u32,
        0x27 => '0' as u32,
        0x28 => 0xFF0D,
        0x29 => 0xFF1B,
        0x2A => 0xFF08,
        0x2B => 0xFF09,
        0x2C => 0x20,
        0x2D => '-' as u32,
        0x2E => '=' as u32,
        0x2F => '[' as u32,
        0x30 => ']' as u32,
        0x31 | 0x32 => '\\' as u32,
        0x33 => ';' as u32,
        0x34 => '\'' as u32,
        0x35 => '`' as u32,
        0x36 => ',' as u32,
        0x37 => '.' as u32,
        0x38 => '/' as u32,
        0x39 => 0xFFE5,
        0x3A..=0x45 => 0xFFBE + (usage - 0x3A) as u32, // F1..F12
        0x46 => 0xFF61,
        0x47 => 0xFF14,
        0x48 => 0xFF13,
        0x49 => 0xFF63,
        0x4A => 0xFF50,
        0x4B => 0xFF55,
        0x4C => 0xFFFF,
        0x4D => 0xFF57,
        0x4E => 0xFF56,
        0x4F => 0xFF53,
        0x50 => 0xFF51,
        0x51 => 0xFF54,
        0x52 => 0xFF52,
        0x53 => 0xFF7F,
        0x54 => 0xFFAF,
        0x55 => 0xFFAA,
        0x56 => 0xFFAD,
        0x57 => 0xFFAB,
        0x58 => 0xFF8D,
        0x59..=0x61 => 0xFFB1 + (usage - 0x59) as u32, // Keypad 1..9
        0x62 => 0xFFB0,
        0x63 => 0xFFAE,
        0x64 => '<' as u32,
        0x65 => 0xFF67,
        0x67 => 0xFFBD,
        0x68..=0x73 => 0xFFCA + (usage - 0x68) as u32, // F13..F24
        0x7F => 0x1008_FF12,                           // XF86AudioMute
        0x80 => 0x1008_FF13,                           // XF86AudioRaiseVolume
        0x81 => 0x1008_FF11,                           // XF86AudioLowerVolume
        0xE0 => 0xFFE3,
        0xE1 => 0xFFE1,
        0xE2 => 0xFFE9,
        0xE3 => 0xFFEB,
        0xE4 => 0xFFE4,
        0xE5 => 0xFFE2,
        0xE6 => 0xFFEA,
        0xE7 => 0xFFEC,
        0xE8 => 0x1008_FF14, // XF86AudioPlay
        0xE9 => 0x1008_FF15, // XF86AudioStop
        0xEA => 0x1008_FF16, // XF86AudioPrev
        0xEB => 0x1008_FF17, // XF86AudioNext
        _ => return None,
    })
}

/// X keysym for a character of typed text.
pub fn char_to_keysym(c: char) -> Option<u32> {
    Some(match c {
        '\n' | '\r' => 0xFF0D,
        '\t' => 0xFF09,
        '\u{8}' => 0xFF08,
        // Latin-1 keysyms equal their code points.
        ' '..='~' | '\u{A0}'..='\u{FF}' => c as u32,
        c if c.is_control() => return None,
        // Everything else uses the Unicode keysym range.
        c => 0x0100_0000 | c as u32,
    })
}
