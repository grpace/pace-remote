//! A guest's invite: the link one computer's owner hands to somebody
//! outside the fleet, which lets one device watch that computer for as
//! long as its owner lets it (docs/protocol.md, section 10.10).
//!
//! The link says where to try, which invite it is, the invite's secret,
//! until when it may first be used, and the computer's name as its owner shows it, so the
//! person it is sent to knows whom they are asking before they are let
//! in. Nothing else in it is the fleet's: no fleet ID, no key. The name is
//! only what the link says until the computer welcomes the guest with its
//! own. The secret is never sent; both ends prove it to each other
//! (`pace_network::guest`).
//!
//! ```text
//! https://remote.greg.tech/guest#<number>-<secret>?at=<address>[,<address>…]&end=<seconds>[&name=<name>][&web=<hash>[,<hash>]]
//! ```
//!
//! The link people are sent is a web page's, so a guest without the app
//! lands somewhere that says what it is and where to get it. Everything
//! after `#` is the page's fragment, which a browser never sends to a
//! server: the secret stays between the two devices. The page opens the
//! app with the same text after [`APP`] (`paceremote://guest/…`), and
//! every app reads either form.
//!
//! `number` is the invite's number as 7 characters of Crockford's base32
//! and `secret` its 80 bits as 16, both most significant bit first; each
//! `address` is a socket address (`192.168.1.20:47603`,
//! `%5Bfd7a::1%5D:47603`), its brackets written as `%5B` and `%5D` so a
//! message app's link finder keeps the whole link (a bracket as typed is
//! read too); `end` is seconds since the Unix epoch; `name` is UTF-8, at
//! most [`MAX_COMPUTER_NAME`] characters, with every byte but a letter, a
//! digit and `-._~` written as `%` and two hex digits; `web` is what a
//! guest without the app needs to watch in its browser instead: the SHA-256
//! of the certificate the computer shows a browser ([`web`]), base64url.

use std::net::SocketAddr;

pub mod web;
pub mod words;

/// What every invite link starts with: the page a guest without the app
/// lands on, the rest of the link its fragment.
pub const PAGE: &str = concat!(crate::guest_origin!(), "/guest#");

/// What invite links started with before the project's site moved to an
/// origin of its own. Still read, since links already sent exist; that
/// address now sends a browser on to [`PAGE`], the fragment kept.
pub const OLD_PAGE: &str = "https://greg.tech/remote/guest#";

/// What the page opens the app with: the same text after this.
pub const APP: &str = "paceremote://guest/";

/// Where an invite link starts in `text`, and where what follows its
/// start begins: either form, in any case.
pub fn link_start(text: &str) -> Option<(usize, usize)> {
    let lower = text.to_ascii_lowercase();
    [PAGE, OLD_PAGE, APP]
        .iter()
        .filter_map(|prefix| lower.find(prefix).map(|at| (at, at + prefix.len())))
        .min()
}

/// The UDP port a host hears guests on while an invite lives, unless its
/// owner set another.
pub const DEFAULT_PORT: u16 = 47603;

/// How long an invite nobody has used stays open, seconds.
pub const UNUSED_SECS: u64 = 15 * 60;

/// How long a used invite outlives its guest's leaving, seconds: time to
/// come back after a dropped connection. While its guest is there, an
/// invite has no end; its owner ends it, or the guest leaves.
pub const AWAY_SECS: u64 = 15 * 60;

/// Bytes of an invite's secret: 80 bits.
pub const SECRET_BYTES: usize = 10;

/// Most places a link names.
pub const MAX_PLACES: usize = 8;

/// Most characters of the name a guest gives itself that a host keeps.
pub const MAX_NAME: usize = 40;

/// Most characters of the computer's name a link carries.
pub const MAX_COMPUTER_NAME: usize = 40;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// An invite link, taken apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestLink {
    /// Where the computer hears guests, in the order to try them.
    pub at: Vec<SocketAddr>,
    /// The invite's number.
    pub invite: u32,
    /// Its secret. Never sent: proved (`pace_network::guest`).
    pub secret: [u8; SECRET_BYTES],
    /// Until when it may first be used, seconds since the Unix epoch.
    pub ends: u64,
    /// The computer's name as its owner shows it ("Family PC"), plain
    /// text; empty when the link names none.
    pub name: String,
    /// The certificates the computer shows a guest's browser, by their
    /// SHA-256, in the order to try them ([`web`]). Empty for a computer
    /// that takes guests in the app alone.
    pub web: Vec<[u8; 32]>,
}

/// Why a text is not an invite link, for the person who pasted it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    #[error("that is not an invite link: one starts with {}", PAGE)]
    NotALink,
    #[error("that invite link is not whole: copy all of it, or scan its code")]
    Damaged,
}

/// `bits` of `value`, most significant first, five to a character.
fn base32(value: u128, bits: u32) -> String {
    let chars = bits.div_ceil(5);
    (0..chars)
        .rev()
        .map(|i| ALPHABET[((value >> (i * 5)) & 31) as usize] as char)
        .collect()
}

/// `text` with every byte but a letter, a digit and `-._~` as `%XX`.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The reverse of [`escaped`]: `None` for a `%` not followed by two hex
/// digits, or bytes that are not UTF-8.
fn unescaped(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&b, after)) = rest.split_first() {
        if b == b'%' {
            let hex = std::str::from_utf8(after.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &after[2..];
        } else {
            bytes.push(b);
            rest = after;
        }
    }
    String::from_utf8(bytes).ok()
}

/// The reverse of [`base32`]: exactly as many characters as `bits` take,
/// and nothing set above them.
fn unbase32(text: &str, bits: u32) -> Option<u128> {
    if text.len() as u32 != bits.div_ceil(5) {
        return None;
    }
    let mut value = 0u128;
    for c in text.bytes() {
        let digit = ALPHABET.iter().position(|a| *a == c.to_ascii_uppercase())?;
        value = value << 5 | digit as u128;
    }
    (bits >= 128 || value >> bits == 0).then_some(value)
}

impl GuestLink {
    /// The link as text, as it is pasted and as its QR code holds it.
    pub fn to_text(&self) -> String {
        let secret = self
            .secret
            .iter()
            .fold(0u128, |all, b| all << 8 | *b as u128);
        let at: Vec<String> = self
            .at
            .iter()
            .map(|at| {
                at.to_string()
                    .replace('%', "%25")
                    .replace('[', "%5B")
                    .replace(']', "%5D")
            })
            .collect();
        let name = crate::text::shown_within(self.name.trim(), MAX_COMPUTER_NAME);
        let name = name.trim_end_matches('…');
        format!(
            "{PAGE}{}-{}?at={}&end={}{}{}",
            base32(self.invite as u128, 32),
            base32(secret, 80),
            at.join(","),
            self.ends,
            if name.is_empty() {
                String::new()
            } else {
                format!("&name={}", escaped(name))
            },
            if self.web.is_empty() {
                String::new()
            } else {
                let hashes: Vec<String> = self.web.iter().map(web::certificate_text).collect();
                format!("&web={}", hashes.join(","))
            }
        )
    }

    /// Reads a link someone pasted or scanned. Spaces around it are let
    /// go; anything else that is not exactly a link is refused, so a
    /// damaged one costs no try at the computer.
    pub fn parse(text: &str) -> Result<Self, LinkError> {
        let text = text.trim();
        let rest = match link_start(text) {
            Some((0, after)) => &text[after..],
            _ => return Err(LinkError::NotALink),
        };
        let (code, query) = rest.split_once('?').ok_or(LinkError::Damaged)?;
        let (number, secret) = code.split_once('-').ok_or(LinkError::Damaged)?;
        let invite = unbase32(number, 32).ok_or(LinkError::Damaged)? as u32;
        let bits = unbase32(secret, 80).ok_or(LinkError::Damaged)?;
        let mut secret = [0u8; SECRET_BYTES];
        secret.copy_from_slice(&bits.to_be_bytes()[16 - SECRET_BYTES..]);
        let (mut at, mut ends, mut name) = (Vec::new(), None, String::new());
        let mut web = Vec::new();
        for part in query.split('&') {
            match part.split_once('=') {
                Some(("at", places)) => {
                    for place in places.split(',') {
                        let place = unescaped(place).ok_or(LinkError::Damaged)?;
                        at.push(place.parse().map_err(|_| LinkError::Damaged)?);
                    }
                }
                Some(("end", secs)) => ends = Some(secs.parse().map_err(|_| LinkError::Damaged)?),
                // Plain text within its length, or the link is not whole.
                Some(("name", text)) => {
                    let text = unescaped(text).ok_or(LinkError::Damaged)?;
                    if text.chars().count() > MAX_COMPUTER_NAME {
                        return Err(LinkError::Damaged);
                    }
                    name = crate::text::shown(text.trim()).trim().to_owned();
                }
                // Whole, or the link was cut short on its way.
                Some(("web", hashes)) => {
                    for hash in hashes.split(',') {
                        web.push(web::certificate_of(hash).ok_or(LinkError::Damaged)?);
                    }
                    web.truncate(web::MAX_CERTIFICATES);
                }
                // A part a later version adds says nothing to this one.
                _ => {}
            }
        }
        if invite == 0 || at.is_empty() || at.len() > MAX_PLACES {
            return Err(LinkError::Damaged);
        }
        Ok(Self {
            at,
            invite,
            secret,
            ends: ends.ok_or(LinkError::Damaged)?,
            name,
            web,
        })
    }
}

/// The name a guest gave itself, as a host keeps and shows it: plain
/// text, cut short, and never empty.
pub fn shown_name(name: &str) -> String {
    let name = crate::text::shown_within(name.trim(), MAX_NAME).into_owned();
    if name.trim().is_empty() {
        "Unnamed".to_owned()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link() -> GuestLink {
        GuestLink {
            at: vec![
                "192.168.1.20:47603".parse().unwrap(),
                "[fd7a:115c:a1e0::1]:47603".parse().unwrap(),
            ],
            invite: 0x1234_5678,
            secret: [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x10, 0x32],
            ends: 1_795_312_345,
            name: String::new(),
            web: Vec::new(),
        }
    }

    #[test]
    fn a_link_reads_back_as_it_was_written() {
        let text = link().to_text();
        assert_eq!(
            text,
            "https://remote.greg.tech/guest#0938NKR-04HMASW9NF6YY41J?at=192.168.1.20:47603,\
             %5Bfd7a:115c:a1e0::1%5D:47603&end=1795312345"
        );
        // As links were written before the site moved, which were sent.
        assert_eq!(GuestLink::parse(&text.replace(PAGE, OLD_PAGE)), Ok(link()));
        assert_eq!(GuestLink::parse(&text), Ok(link()));
        // The same text after the app's own scheme, as the page opens the
        // app with it, and with its brackets as typed.
        let payload = text.strip_prefix(PAGE).unwrap();
        assert_eq!(GuestLink::parse(&format!("{APP}{payload}")), Ok(link()));
        assert_eq!(
            GuestLink::parse(&format!(
                "paceremote://guest/{}",
                payload.replace("%5B", "[").replace("%5D", "]")
            )),
            Ok(link())
        );
        // The page's address in another case, as a phone may write it.
        assert_eq!(
            GuestLink::parse(&text.replace("https://remote.greg.tech", "HTTPS://Remote.Greg.Tech")),
            Ok(link())
        );
        // Pasted with a space and a line break around it, in lower case.
        let pasted = format!("  {}\n", text.replace("0938NKR", "0938nkr"));
        assert_eq!(GuestLink::parse(&pasted), Ok(link()));
        // A part this version does not know is read past.
        assert_eq!(GuestLink::parse(&format!("{text}&via=door")), Ok(link()));
    }

    #[test]
    fn a_link_carries_the_computers_name() {
        let named = GuestLink {
            name: "Dad's PC ☕".to_owned(),
            ..link()
        };
        let text = named.to_text();
        assert!(
            text.ends_with("&end=1795312345&name=Dad%27s%20PC%20%E2%98%95"),
            "{text}"
        );
        assert_eq!(GuestLink::parse(&text), Ok(named));
        // Too long a name is cut as it is written, so a link never says
        // more than its reader keeps.
        let long = GuestLink {
            name: "x".repeat(100),
            ..link()
        };
        assert_eq!(
            GuestLink::parse(&long.to_text()).unwrap().name,
            "x".repeat(MAX_COMPUTER_NAME)
        );
        // A name with control characters reads as plain text.
        let base = link().to_text();
        assert_eq!(
            GuestLink::parse(&format!("{base}&name=%1B%5B2JStudio"))
                .unwrap()
                .name,
            "[2JStudio"
        );
        // A broken escape, bytes that are not UTF-8, or a name longer than
        // any link is written with: the link is not whole.
        for damaged in [
            format!("{base}&name=Stu%2"),
            format!("{base}&name=%FF%FE"),
            format!("{base}&name={}", "y".repeat(MAX_COMPUTER_NAME + 1)),
        ] {
            assert_eq!(
                GuestLink::parse(&damaged),
                Err(LinkError::Damaged),
                "{damaged}"
            );
        }
    }

    #[test]
    fn anything_that_is_not_a_whole_link_is_refused() {
        let text = link().to_text();
        for other in [
            "paceremote://open/studio",
            "https://greg.tech/remote/",
            "https://remote.greg.tech/",
            "https://remote.greg.tech/guest",
            // An invite's text inside something else is not a link.
            "see https://remote.greg.tech/guest#0938NKR-04HMASW9NF6YY41J?at=10.0.0.1:1&end=1",
            "see https://greg.tech/remote/guest#0938NKR-04HMASW9NF6YY41J?at=10.0.0.1:1&end=1",
        ] {
            assert_eq!(GuestLink::parse(other), Err(LinkError::NotALink), "{other}");
        }
        for damaged in [
            // Cut short, in the secret and after it.
            &text[..PAGE.len() + 12],
            &text[..PAGE.len() + 26],
            // No place to try, no end, or a place that is no address.
            "paceremote://guest/0938NKR-04HMASW9NF6YY41J?end=1795312345",
            "https://remote.greg.tech/guest#0938NKR-04HMASW9NF6YY41J?at=%5Bfd7a::1:1&end=1",
            "paceremote://guest/0938NKR-04HMASW9NF6YY41J?at=192.168.1.20:47603",
            "paceremote://guest/0938NKR-04HMASW9NF6YY41J?at=studio&end=1",
            // A character outside the alphabet, and a number of zero.
            "paceremote://guest/0938NKU-04HMASW9NF6YY41J?at=10.0.0.1:1&end=1",
            "paceremote://guest/0000000-04HMASW9NF6YY41J?at=10.0.0.1:1&end=1",
            // More bits than a number holds.
            "paceremote://guest/ZZZZZZZ-04HMASW9NF6YY41J?at=10.0.0.1:1&end=1",
        ] {
            assert_eq!(
                GuestLink::parse(damaged),
                Err(LinkError::Damaged),
                "{damaged}"
            );
        }
    }

    #[test]
    fn a_guests_name_is_kept_short_and_plain() {
        assert_eq!(shown_name("  Sam  "), "Sam");
        assert_eq!(shown_name(""), "Unnamed");
        assert_eq!(shown_name("\u{1b}[2J"), "[2J");
        assert!(shown_name(&"x".repeat(200)).chars().count() <= MAX_NAME + 1);
    }
}
