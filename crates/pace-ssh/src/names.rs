//! File names that are not valid UTF-8, carried as text.
//!
//! On Unix a file's name is any bytes, and SFTP sends a name as bytes; the
//! SFTP library on both sides here holds a name as a Rust string, which
//! must be UTF-8. A name that is not would arrive with replacement
//! characters in place of its odd bytes: it would show in a listing, and
//! nothing could then open, download, rename or delete it, since the name
//! asked for is not the file's.
//!
//! So the host writes each byte that is not part of valid UTF-8 as one
//! private-use character, U+EF80 to U+EFFF for the bytes 0x80 to 0xFF, and
//! reads those characters back as the bytes when a client names a path.
//! A name that really holds one of those characters is written the same
//! way, byte by byte, so the mapping has one reading: every string a host
//! sends names exactly one file. Any SFTP client can use the name it was
//! given; the app shows such a byte as an escape (`\xFF`).
//!
//! A Windows name is UTF-16 and may hold a surrogate with no partner,
//! which no UTF-8 can say. It travels the same way: as the three bytes
//! WTF-8 gives that surrogate, each written as its stand-in, and read
//! back into the same surrogate. Bytes that mean nothing on the system
//! they arrive at (a Latin-1 name uploaded to Windows or a Mac, whose
//! file systems refuse them) become the Latin-1 characters they spell,
//! so the file lands under a name close to its own.

/// The byte a character stands for, when it is one of the private-use
/// characters a host writes a name's non-UTF-8 bytes as.
pub fn raw_byte(c: char) -> Option<u8> {
    match c as u32 {
        n @ 0xEF80..=0xEFFF => Some((n - 0xEF00) as u8),
        _ => None,
    }
}

fn raw_char(byte: u8) -> char {
    debug_assert!(byte >= 0x80);
    char::from_u32(0xEF00 + u32::from(byte)).expect("U+EF80 to U+EFFF are characters")
}

/// A name's bytes as the text a host sends for them.
pub fn from_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            if raw_byte(c).is_some() {
                // One of the stand-ins itself: sent as its own bytes, or
                // it would be read back as a single byte.
                let mut utf8 = [0u8; 4];
                out.extend(c.encode_utf8(&mut utf8).bytes().map(raw_char));
            } else {
                out.push(c);
            }
        }
        out.extend(chunk.invalid().iter().copied().map(raw_char));
    }
    out
}

/// The bytes that text from a client names: [`from_bytes`] undone.
pub fn to_bytes(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        match raw_byte(c) {
            Some(byte) => out.push(byte),
            None => out.extend_from_slice(c.encode_utf8(&mut [0u8; 4]).as_bytes()),
        }
    }
    out
}

/// A UTF-16 name as the text a host sends for it: a surrogate with no
/// partner goes as its three WTF-8 bytes.
pub fn from_wide(units: &[u16]) -> String {
    let mut bytes = Vec::with_capacity(units.len());
    for unit in char::decode_utf16(units.iter().copied()) {
        match unit {
            Ok(c) => bytes.extend_from_slice(c.encode_utf8(&mut [0u8; 4]).as_bytes()),
            Err(lone) => {
                let u = lone.unpaired_surrogate();
                bytes.extend([0xED, 0x80 | (u >> 6 & 0x3F) as u8, 0x80 | (u & 0x3F) as u8]);
            }
        }
    }
    from_bytes(&bytes)
}

/// The UTF-16 name that text names: [`from_wide`] undone. Bytes that are
/// neither UTF-8 nor a surrogate's three become the Latin-1 characters
/// they spell. None of them can make a path separator or a NUL: only a
/// byte below 0x80 does, and those are never written as stand-ins.
pub fn to_wide(text: &str) -> Vec<u16> {
    let bytes = to_bytes(text);
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = &bytes[..];
    while let Some(chunk) = rest.utf8_chunks().next() {
        out.extend(chunk.valid().encode_utf16());
        rest = &rest[chunk.valid().len()..];
        if let [0xED, b @ 0xA0..=0xBF, c @ 0x80..=0xBF, ..] = *rest {
            out.push(0xD000 | u16::from(b & 0x3F) << 6 | u16::from(c & 0x3F));
            rest = &rest[3..];
        } else if !chunk.invalid().is_empty() {
            out.push(u16::from(rest[0]));
            rest = &rest[1..];
        }
    }
    out
}

/// A name or a path on this machine as the text to send for it.
pub fn from_os(name: &std::ffi::OsStr) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        match name.to_str() {
            Some(text) if !text.chars().any(|c| raw_byte(c).is_some()) => text.to_owned(),
            _ => from_bytes(name.as_bytes()),
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        match name.to_str() {
            Some(text) if !text.chars().any(|c| raw_byte(c).is_some()) => text.to_owned(),
            _ => from_wide(&name.encode_wide().collect::<Vec<_>>()),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        name.to_string_lossy().into_owned()
    }
}

/// The name or path on this machine that text from a client names.
pub fn to_os(text: &str) -> std::ffi::OsString {
    // Apple's file systems take only valid UTF-8, so what is not is
    // spelled in Latin-1 there rather than refused.
    #[cfg(target_vendor = "apple")]
    {
        std::ffi::OsString::from(String::from_utf16_lossy(&to_wide(text)))
    }
    #[cfg(all(unix, not(target_vendor = "apple")))]
    {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(to_bytes(text))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&to_wide(text))
    }
    #[cfg(not(any(unix, windows)))]
    {
        std::ffi::OsString::from(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever bytes a file is named with, the text sent for it names
    /// that file and no other: without that a listed file cannot be
    /// opened, or a request reaches a different file.
    #[test]
    fn any_name_travels_as_text_and_comes_back_the_same() {
        // A plain name is sent as it is.
        assert_eq!(
            from_bytes("notes é 日本.txt".as_bytes()),
            "notes é 日本.txt"
        );
        assert_eq!(to_bytes("notes é 日本.txt"), "notes é 日本.txt".as_bytes());
        // Latin-1, a cut-off sequence, a lone continuation byte, every
        // high byte, and a name already holding a stand-in character.
        let mut every = (0x80..=0xFFu8).collect::<Vec<u8>>();
        every.extend_from_slice(b".bin");
        let names: [&[u8]; 6] = [
            b"caf\xe9.txt",
            b"cut \xe6\x97",
            b"\x80",
            b"\xff\xfe report \xff",
            &every,
            "real \u{EF80}\u{EFFF} here".as_bytes(),
        ];
        let mut sent = std::collections::HashSet::new();
        for name in names {
            let text = from_bytes(name);
            assert_eq!(to_bytes(&text), name, "{text:?}");
            assert!(sent.insert(text));
        }
        assert_eq!(from_bytes(b"caf\xe9.txt"), "caf\u{EFE9}.txt");
        // A stand-in that was in the name is not one byte coming back.
        assert_ne!(from_bytes("\u{EF80}".as_bytes()), "\u{EF80}");
    }

    /// A Windows name holding a surrogate with no partner comes back as
    /// that same name, so the file it lists can be opened, and what a
    /// client sends can never spell a separator a name did not have.
    #[test]
    fn a_windows_name_with_a_lone_surrogate_comes_back_the_same() {
        let names: [&[u16]; 6] = [
            &[0x61, 0xD800, 0x62],
            &[0xDFFF],
            &[0xDC00, 0xD800],
            // A real pair stays one character.
            &[0x61, 0xD83D, 0xDE00, 0x62],
            // A character that is one of the stand-ins.
            &[0xEF80, 0xEFFF],
            &[0x72, 0xE9, 0x73],
        ];
        let mut sent = std::collections::HashSet::new();
        for name in names {
            let text = from_wide(name);
            assert_eq!(to_wide(&text), name, "{text:?}");
            assert!(sent.insert(text));
        }
        assert_eq!(from_wide(&[0x61, 0xD83D, 0xDE00]), "a😀");
        // A Latin-1 name from a Unix computer, on a system that has no
        // such bytes: the characters they spell.
        assert_eq!(
            to_wide(&from_bytes(b"caf\xe9.txt")),
            "café.txt".encode_utf16().collect::<Vec<_>>()
        );
        // Overlong spellings of `/`, `\` and NUL stay harmless characters.
        for odd in [&b"\xC0\xAF"[..], b"\xC1\x9C", b"\xC0\x80", b"\xE0\x80\xAF"] {
            let wide = to_wide(&from_bytes(odd));
            assert!(
                !wide.iter().any(|&u| u == 0x2F || u == 0x5C || u == 0),
                "{odd:?}"
            );
        }
    }
}
