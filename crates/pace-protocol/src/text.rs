//! Text that came from another machine, made safe to show.
//!
//! A peer chooses the words it sends: a host's name, its reason for a
//! refusal, a monitor's or an adapter's name, an agent's command line. Put
//! into a terminal as they are, control characters in them could move the
//! cursor, erase lines and print text of their own (fake "On:" or "May:"
//! lines above a prompt), and in a dialog a line break could mimic the rows
//! around it; bidirectional overrides could show a name backwards. So
//! everything a peer supplies goes through [`shown`] before any terminal or
//! window draws it.
//!
//! [`shown`] also takes out characters that draw nothing at all
//! ([`is_invisible`]): Unicode's format characters, the tag characters
//! among them, and variation selectors. A person reading a log or a list
//! sees nothing there, but a model reading the same text reads every one
//! of them, so they could carry words to an agent that no person saw. The
//! cost is small and visual: an emoji built with a zero-width joiner shows
//! as its parts, and a word in a script that uses a zero-width non-joiner
//! (Persian, some Indic scripts) joins letters that its writer kept apart.
//! What a peer supplies here is names, reasons and command lines, where
//! that costs nothing anyone needs.

use std::{borrow::Cow, collections::BTreeSet, sync::RwLock};

/// The longest text [`shown`] passes on, in characters: past this it is
/// cut, with an ellipsis, so one string cannot push everything else off a
/// screen.
pub const SHOWN_MAX: usize = 2000;

/// Whether `c` would change how the text around it is drawn: a control
/// character (C0, DEL, C1), a line or paragraph separator, or a
/// bidirectional mark, embedding, override or isolate.
pub fn is_unsafe(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{2028}'
                | '\u{2029}'
                | '\u{061C}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
        )
}

/// Whether `c` draws nothing: a format character (Unicode's general
/// category Cf: the zero-width space and joiners, the byte order mark, the
/// tag characters U+E0000 to U+E007F, and the bidirectional marks), a
/// variation selector, or one of the few letters and marks that are blank
/// by design (Hangul fillers, the combining grapheme joiner, Khmer's
/// inherent vowels). Text made of these is read by a model and seen by no
/// one.
pub fn is_invisible(c: char) -> bool {
    use unicode_general_category::{GeneralCategory, get_general_category};
    get_general_category(c) == GeneralCategory::Format
        || matches!(
            c,
            '\u{034F}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{17B4}'
                | '\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FFA0}'
                | '\u{E0100}'..='\u{E01EF}'
        )
}

/// A count in words: "1 computer", "3 computers", "2 entries". `one` is the
/// singular.
pub fn count<N>(n: N, one: &str) -> String
where
    N: std::fmt::Display + PartialEq + From<u8>,
{
    if n == N::from(1) {
        return format!("{n} {one}");
    }
    match one.strip_suffix('y') {
        Some(stem) if !stem.ends_with(['a', 'e', 'i', 'o', 'u']) => format!("{n} {stem}ies"),
        _ => format!("{n} {one}s"),
    }
}

/// `text` with every character [`is_unsafe`] or [`is_invisible`] names
/// taken out (a line break, tab or separator becomes a space, so words
/// stay apart), and cut at [`SHOWN_MAX`] characters. Borrowed when nothing
/// had to change.
pub fn shown(text: &str) -> Cow<'_, str> {
    shown_within(text, SHOWN_MAX)
}

/// [`shown`], cut at `max` characters instead.
pub fn shown_within(text: &str, max: usize) -> Cow<'_, str> {
    let hidden = |c: char| is_unsafe(c) || is_invisible(c);
    if !text.chars().any(hidden) && text.chars().nth(max).is_none() {
        return Cow::Borrowed(text);
    }
    let mut kept = text.chars().filter_map(|c| match c {
        '\n' | '\r' | '\t' | '\u{2028}' | '\u{2029}' => Some(' '),
        c if hidden(c) => None,
        c => Some(c),
    });
    let mut out: String = kept.by_ref().take(max).collect();
    if kept.next().is_some() {
        out.push('…');
    }
    Cow::Owned(out)
}

/// Whether `text` is a plain line: 1 to `max` characters and nothing
/// [`is_unsafe`] or [`is_invisible`] names.
pub fn is_plain(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.chars().count() <= max
        && !text.chars().any(|c| is_unsafe(c) || is_invisible(c))
}

/// The names this program has read for devices of the fleet, a guest or
/// a computer it opened. A message that starts with one keeps it as
/// written ([`sentence_start`]): `studio` is never "Studio".
static NAMES: RwLock<BTreeSet<String>> = RwLock::new(BTreeSet::new());

/// Remembers `names` as names, for [`sentence_start`].
pub fn know_names<'a>(names: impl IntoIterator<Item = &'a str>) {
    let new: Vec<&str> = {
        let known = NAMES.read().unwrap_or_else(|e| e.into_inner());
        names
            .into_iter()
            .filter(|n| !n.is_empty() && !known.contains(*n))
            .collect()
    };
    if !new.is_empty() {
        let mut known = NAMES.write().unwrap_or_else(|e| e.into_inner());
        known.extend(new.into_iter().map(str::to_owned));
    }
}

/// Whether `text` starts with a name [`know_names`] was told, as a whole
/// word: `studio's key` does, `studios` does not.
fn starts_with_name(text: &str) -> bool {
    let known = NAMES.read().unwrap_or_else(|e| e.into_inner());
    known.iter().any(|name| {
        text.strip_prefix(name.as_str()).is_some_and(|rest| {
            !rest
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '-' || c == '_')
        })
    })
}

/// `text` as the start of a sentence: its first letter in capitals,
/// unless its first word is something whose case is its own. That is a
/// name of the fleet, or any word that is not plain lowercase letters: a
/// command (`pace-host`), a path, an address, `macOS`.
pub fn sentence_start(text: &str) -> String {
    let first = text.split_whitespace().next().unwrap_or_default();
    let plain = first
        .trim_end_matches([',', ':', ';', '.'])
        .chars()
        .all(|c| c.is_lowercase() || c == '\'' || c == '’');
    if !plain || starts_with_name(text) {
        return text.to_owned();
    }
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// What an operating system said, as a person reads it: no `(os error 54)`,
/// and its stock phrases for a connection in plain words.
pub fn without_os_words(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(" (os error ") {
        out.push_str(&rest[..at]);
        rest = match rest[at..].find(')') {
            Some(end) => &rest[at + end + 1..],
            None => "",
        };
    }
    out.push_str(rest);
    for (said, plain) in [
        ("Connection reset by peer", "the connection was reset"),
        ("connection reset by peer", "the connection was reset"),
        ("Broken pipe", "the connection broke"),
        ("broken pipe", "the connection broke"),
    ] {
        out = out.replace(said, plain);
    }
    out
}

/// `text` as a sentence of its own: [`sentence_start`], and a full stop
/// unless it ends in a mark of its own. Empty stays empty.
pub fn sentence(text: &str) -> String {
    let text = without_os_words(text);
    let text = text.trim().trim_end_matches('.');
    if text.is_empty() {
        return String::new();
    }
    let mut out = sentence_start(text);
    if !out.ends_with(['!', '?']) {
        out.push('.');
    }
    out
}

/// A command's error as it prints it: one line, after the name of the
/// program the person typed (`program`, or the name `pace` asked it to go
/// by when it runs an engine for them: `PACE_CALLED_AS`), and with nothing
/// in its words that moves the cursor.
pub fn error_line(program: &str, called_as: Option<&str>, message: &str) -> String {
    format!("{}: {}", called_as.unwrap_or(program), shown(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a peer could use to forge lines on a terminal or in a dialog
    /// never reaches either.
    #[test]
    fn a_peers_text_cannot_draw_lines_of_its_own() {
        let forged = "studio\r\n  On:      nothing\x1b[2K\x1b[1A\u{9b}31m\u{202E}cba\u{2066}";
        let out = shown(forged);
        assert!(!out.chars().any(is_unsafe), "{out:?}");
        assert_eq!(out, "studio    On:      nothing[2K[1A31mcba");
        assert!(matches!(shown("studio"), Cow::Borrowed("studio")));
        let long = "a".repeat(SHOWN_MAX + 10);
        assert_eq!(shown(&long).chars().count(), SHOWN_MAX + 1);
        assert!(is_plain("Ethernet 2", 64));
        assert!(!is_plain("eth0\n", 64));
        assert!(!is_plain("", 64));
    }

    /// Words a model would read and a person would not see never pass:
    /// tag characters (which spell ASCII invisibly), zero-width
    /// characters, the byte order mark and variation selectors.
    #[test]
    fn text_that_draws_nothing_is_taken_out() {
        let tags: String = "run this"
            .chars()
            .map(|c| char::from_u32(0xE0000 + c as u32).unwrap())
            .collect();
        for hidden in [
            tags.as_str(),
            "\u{200B}",
            "\u{200C}",
            "\u{200D}",
            "\u{2060}",
            "\u{FEFF}",
            "\u{00AD}",
            "\u{FE0F}",
            "\u{E0101}",
            "\u{3164}",
        ] {
            let text = format!("Build{hidden} Box");
            assert_eq!(shown(&text), "Build Box", "{:?}", text);
            assert!(!is_plain(&text, 64), "{:?}", text);
        }
        // Letters of every script stay, accents included.
        assert!(is_plain("Café Ελληνικά 日本語 فارسی", 64));
        assert_eq!(shown_within("a long reason", 6), "a long…");
    }
}
