//! Keys as an agent names them: `Return`, `ctrl+l`, `cmd+space`,
//! `alt+F4`, `Page_Down`, the names xdotool and Claude's computer use
//! take, as the physical keys the wire carries (HID usages). The host's own
//! layout decides what a key types, as it does for a keyboard.

/// One key with the modifiers held for it, all as HID usages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chord {
    pub held: Vec<u16>,
    /// The key pressed while they are held; `None` for modifiers alone
    /// (`super`), which are pressed and let go.
    pub key: Option<u16>,
}

const SHIFT: u16 = 0xE1;

/// A modifier by name.
pub fn modifier(name: &str) -> Option<u16> {
    Some(match plain(name).as_str() {
        "ctrl" | "control" | "controll" | "ctrll" => 0xE0,
        "shift" | "shiftl" => SHIFT,
        "alt" | "option" | "opt" | "altl" => 0xE2,
        "super" | "cmd" | "command" | "win" | "windows" | "meta" | "superl" | "metal" | "gui" => {
            0xE3
        }
        "controlr" | "ctrlr" => 0xE4,
        "shiftr" => 0xE5,
        "altr" | "altgr" | "isolevel3shift" => 0xE6,
        "superr" | "metar" => 0xE7,
        _ => return None,
    })
}

/// A name in lower case, without `_`, `-` and spaces: `Page_Down` and
/// `page-down` are `pagedown`.
fn plain(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '_' | '-' | ' '))
        .flat_map(char::to_lowercase)
        .collect()
}

/// A key that is not a modifier, by name or as the one character it
/// types, and whether that character needs Shift.
fn key(name: &str) -> Option<(u16, bool)> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return pace_client::us_key_for_char(c);
    }
    let named = plain(name);
    Some((
        match named.as_str() {
            "return" | "enter" | "ret" => 0x28,
            "escape" | "esc" => 0x29,
            "backspace" | "bksp" => 0x2A,
            "tab" => 0x2B,
            "space" | "spacebar" => 0x2C,
            "minus" | "hyphen" => 0x2D,
            "equal" | "equals" => 0x2E,
            "bracketleft" | "leftbracket" => 0x2F,
            "bracketright" | "rightbracket" => 0x30,
            "backslash" => 0x31,
            "semicolon" => 0x33,
            "apostrophe" | "quote" | "quoteright" => 0x34,
            "grave" | "backquote" | "backtick" | "quoteleft" => 0x35,
            "comma" => 0x36,
            "period" | "dot" => 0x37,
            "slash" => 0x38,
            "capslock" | "caps" => 0x39,
            "print" | "printscreen" | "prtsc" | "sysreq" => 0x46,
            "scrolllock" => 0x47,
            "pause" | "break" => 0x48,
            "insert" | "ins" => 0x49,
            "home" => 0x4A,
            "pageup" | "prior" | "pgup" => 0x4B,
            "delete" | "del" => 0x4C,
            "end" => 0x4D,
            "pagedown" | "next" | "pgdn" => 0x4E,
            "right" | "arrowright" => 0x4F,
            "left" | "arrowleft" => 0x50,
            "down" | "arrowdown" => 0x51,
            "up" | "arrowup" => 0x52,
            "numlock" => 0x53,
            "kpdivide" => 0x54,
            "kpmultiply" => 0x55,
            "kpsubtract" => 0x56,
            "kpadd" => 0x57,
            "kpenter" => 0x58,
            "kpdecimal" | "kpdelete" => 0x63,
            "menu" | "application" | "apps" | "contextmenu" => 0x65,
            "xf86audiomute" | "mute" | "audiomute" | "volumemute" => 0x7F,
            "xf86audioraisevolume" | "volumeup" | "audioraisevolume" => 0x80,
            "xf86audiolowervolume" | "volumedown" | "audiolowervolume" => 0x81,
            "xf86audioplay" | "mediaplaypause" | "playpause" => {
                pace_protocol::input::media::PLAY_PAUSE
            }
            "xf86audionext" | "medianexttrack" | "mediatracknext" => {
                pace_protocol::input::media::NEXT
            }
            "xf86audioprev" | "mediaprevioustrack" | "mediatrackprevious" => {
                pace_protocol::input::media::PREVIOUS
            }
            // Characters by name.
            "plus" => return Some((0x2E, true)),
            "asterisk" => return Some((0x25, true)),
            "underscore" => return Some((0x2D, true)),
            "colon" => return Some((0x33, true)),
            "question" | "questionmark" => return Some((0x38, true)),
            "exclam" | "exclamation" => return Some((0x1E, true)),
            "at" => return Some((0x1F, true)),
            "numbersign" | "hash" => return Some((0x20, true)),
            "dollar" => return Some((0x21, true)),
            "percent" => return Some((0x22, true)),
            "ampersand" => return Some((0x24, true)),
            "less" => return Some((0x36, true)),
            "greater" => return Some((0x37, true)),
            other => match other.strip_prefix("kp").and_then(|d| d.parse::<u16>().ok()) {
                Some(0) => 0x62,
                Some(n @ 1..=9) => 0x58 + n,
                Some(_) => return None,
                None => match other.strip_prefix('f')?.parse::<u16>().ok()? {
                    n @ 1..=12 => 0x39 + n,
                    n @ 13..=24 => 0x68 + n - 13,
                    _ => return None,
                },
            },
        },
        false,
    ))
}

/// One combination, `ctrl+shift+t`: its parts joined by `+`. A letter
/// held with Ctrl, Alt or Cmd is that key whatever its case (`ctrl+C`
/// copies); alone, a capital letter or a symbol is typed with Shift.
pub fn chord(text: &str) -> Result<Chord, String> {
    let text = text.trim();
    // `ctrl++` and a lone `+` name the plus key.
    let parts: Vec<&str> = match text.strip_suffix("++") {
        Some(rest) => rest.split('+').chain(["+"]).collect(),
        None if text == "+" => vec!["+"],
        None => text.split('+').collect(),
    };
    let Some((last, firsts)) = parts.split_last() else {
        return Err("name a key, such as Return or ctrl+l".to_owned());
    };
    let mut held = Vec::new();
    for part in firsts {
        let usage = modifier(part.trim()).ok_or_else(|| {
            format!(
                "{part:?} in {text:?} isn't a modifier: ctrl, shift, alt (option) or super (cmd, \
                 the Windows key) come before the key"
            )
        })?;
        if !held.contains(&usage) {
            held.push(usage);
        }
    }
    let name = last.trim();
    if name.is_empty() {
        return Err(format!("{text:?} ends with a + and no key"));
    }
    if let Some(usage) = modifier(name) {
        held.push(usage);
        return Ok(Chord { held, key: None });
    }
    let (usage, shift) = key(name).ok_or_else(|| {
        format!(
            "no key is called {name:?}: use a character, or a name such as Return, Escape, Tab, \
             BackSpace, Delete, Home, End, Page_Up, Page_Down, Up, Down, Left, Right, F1 to F24, \
             space"
        )
    })?;
    // A letter held with Ctrl, Alt or Cmd is that key whatever its case.
    let letter = name.chars().count() == 1 && name.chars().all(char::is_alphabetic);
    let commanded = held.iter().any(|&m| !matches!(m, SHIFT | 0xE5));
    if shift && !(letter && commanded) && !held.contains(&SHIFT) && !held.contains(&0xE5) {
        held.push(SHIFT);
    }
    Ok(Chord {
        held,
        key: Some(usage),
    })
}

/// Several combinations, one after another, separated by spaces:
/// `ctrl+a Delete`.
pub fn chords(text: &str) -> Result<Vec<Chord>, String> {
    let all: Result<Vec<_>, _> = text.split_whitespace().map(chord).collect();
    match all? {
        none if none.is_empty() => Err("name a key, such as Return or ctrl+l".to_owned()),
        some => Ok(some),
    }
}
