//! The part of HTTP/3 (RFC 9114) a browser's WebTransport needs of a
//! computer, as bytes: the settings each side says first, the one request
//! that opens the session, the marks that tell its streams and datagrams
//! from HTTP/3's own, and the capsule that ends it. No I/O is here
//! (`super::session` has it) and nothing more of HTTP/3 is spoken: a
//! request for anything else is turned away.
//!
//! Everything read here is a stranger's, before any proof, so each reader
//! takes a limit before it takes a length, keeps no more than the one
//! frame it reads, and says [`Bad`] for what it does not know. Field
//! compression (QPACK, RFC 9204) is the smallest allowed: this end
//! advertises no table, so a caller that refers to one is refused, and no
//! state outlives a request. Fuzzed as `web` (`docs/fuzzing.md`).
//!
//! **Which WebTransport.** The drafts name themselves by setting. Chrome
//! and Firefox know drafts 2 and 7, and Safari the latter; a computer that
//! named draft 14 as well would have Safari wait for flow-control capsules
//! that draft asks for (hyperium/h3, issue 347). So drafts 2 and 7 are
//! named and no later one.

/// Why a caller's HTTP/3 was not understood: the error code its connection
/// is closed with, and words for this computer's log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bad {
    pub code: u32,
    pub why: &'static str,
}

const fn bad(code: u32, why: &'static str) -> Bad {
    Bad { code, why }
}

/// HTTP/3's error codes this end uses (RFC 9114, section 8.1; RFC 9204,
/// section 6).
pub mod code {
    pub const NO_ERROR: u32 = 0x100;
    pub const GENERAL_PROTOCOL: u32 = 0x101;
    pub const STREAM_CREATION: u32 = 0x103;
    pub const FRAME_UNEXPECTED: u32 = 0x105;
    pub const FRAME: u32 = 0x106;
    pub const EXCESSIVE_LOAD: u32 = 0x107;
    pub const MISSING_SETTINGS: u32 = 0x10a;
    pub const REQUEST_REJECTED: u32 = 0x10b;
    pub const DECOMPRESSION: u32 = 0x200;
}

/// What a unidirectional stream is, by its first number.
pub mod uni {
    pub const CONTROL: u64 = 0x00;
    pub const QPACK_ENCODER: u64 = 0x02;
    pub const QPACK_DECODER: u64 = 0x03;
    /// A WebTransport stream: the session's number follows.
    pub const SESSION: u64 = 0x54;
}

/// What a frame is.
pub mod frame {
    pub const DATA: u64 = 0x00;
    pub const HEADERS: u64 = 0x01;
    pub const SETTINGS: u64 = 0x04;
    /// Not a frame: a bidirectional stream that starts with it is a
    /// WebTransport stream, and the session's number follows.
    pub const SESSION: u64 = 0x41;
}

/// Most bytes of the settings a caller says, and of its request.
pub const MAX_SETTINGS: usize = 4 * 1024;
pub const MAX_REQUEST: usize = 8 * 1024;
/// Most fields a request may have.
const MAX_FIELDS: usize = 64;

/// Reads a QUIC variable-length number (RFC 9000, section 16): it, and how
/// many bytes it took. `None` until all of them are there.
pub fn number(bytes: &[u8]) -> Option<(u64, usize)> {
    let length = 1usize << (bytes.first()? >> 6);
    let taken = bytes.get(..length)?;
    let value = taken[1..]
        .iter()
        .fold(u64::from(taken[0] & 0x3f), |all, byte| {
            all << 8 | u64::from(*byte)
        });
    Some((value, length))
}

/// Writes one. Numbers past 62 bits do not occur: every one written here
/// is a constant, a length or a stream's own number.
pub fn put_number(out: &mut Vec<u8>, value: u64) {
    match value {
        0..=0x3f => out.push(value as u8),
        0x40..=0x3fff => out.extend_from_slice(&(value as u16 | 0x4000).to_be_bytes()),
        0x4000..=0x3fff_ffff => {
            out.extend_from_slice(&(value as u32 | 0x8000_0000).to_be_bytes());
        }
        _ => out.extend_from_slice(&(value | 0xc000_0000_0000_0000).to_be_bytes()),
    }
}

fn put_frame(out: &mut Vec<u8>, kind: u64, body: &[u8]) {
    put_number(out, kind);
    put_number(out, body.len() as u64);
    out.extend_from_slice(body);
}

/// The start of this end's control stream: what it speaks.
pub fn settings() -> Vec<u8> {
    let mut body = Vec::new();
    for (name, value) in [
        (0x06, MAX_REQUEST as u64), // SETTINGS_MAX_FIELD_SECTION_SIZE
        (0x08, 1),                  // SETTINGS_ENABLE_CONNECT_PROTOCOL
        (0x33, 1),                  // SETTINGS_H3_DATAGRAM
        (0x00ff_d277, 1),           // the same, as its draft named it
        (0x2b60_3742, 1),           // ENABLE_WEBTRANSPORT, draft 2
        (0x2b60_3743, 1),           // its WEBTRANSPORT_MAX_SESSIONS
        (0xc671_706a, 1),           // WEBTRANSPORT_MAX_SESSIONS, draft 7
    ] {
        put_number(&mut body, name);
        put_number(&mut body, value);
    }
    let mut out = Vec::with_capacity(body.len() + 4);
    put_number(&mut out, uni::CONTROL);
    put_frame(&mut out, frame::SETTINGS, &body);
    out
}

/// Whether a caller's settings say it speaks HTTP datagrams, which every
/// draft of WebTransport needs. What draft it speaks its request says by
/// asking.
pub fn takes_datagrams(mut body: &[u8]) -> Result<bool, Bad> {
    const TORN: Bad = bad(code::FRAME, "its settings are cut short");
    let mut datagrams = false;
    while !body.is_empty() {
        let (name, used) = number(body).ok_or(TORN)?;
        let (value, more) = number(&body[used..]).ok_or(TORN)?;
        body = &body[used + more..];
        datagrams |= matches!(name, 0x33 | 0x00ff_d277) && value == 1;
    }
    Ok(datagrams)
}

/// What a caller asked for, as far as this computer looks at it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub scheme: String,
    pub path: String,
    pub protocol: String,
    /// The page the browser says is asking. Only a browser says it
    /// truthfully.
    pub origin: Option<String>,
}

impl Request {
    /// Whether it asks for a WebTransport session.
    pub fn is_web_transport(&self) -> bool {
        self.method == "CONNECT"
            && self.scheme == "https"
            // Drafts up to 14, and the name after them.
            && matches!(self.protocol.as_str(), "webtransport" | "webtransport-h3")
    }

    fn field(&mut self, name: &[u8], value: &[u8]) -> Result<(), Bad> {
        const TWICE: Bad = bad(code::GENERAL_PROTOCOL, "its request says one thing twice");
        let text = || String::from_utf8_lossy(value).into_owned();
        let slot = match name {
            b":method" => &mut self.method,
            b":scheme" => &mut self.scheme,
            b":path" => &mut self.path,
            b":protocol" => &mut self.protocol,
            b"origin" => {
                return match self.origin.replace(text()) {
                    None => Ok(()),
                    Some(_) => Err(TWICE),
                };
            }
            _ => return Ok(()),
        };
        if !slot.is_empty() {
            return Err(TWICE);
        }
        *slot = text();
        Ok(())
    }
}

/// The fields of QPACK's own table a request can name that this computer
/// looks at; the others are passed over.
fn fixed_field(index: u64) -> Option<(&'static [u8], &'static [u8])> {
    Some(match index {
        0 => (b":authority", b""),
        1 => (b":path", b"/"),
        15 => (b":method", b"CONNECT"),
        16 => (b":method", b"DELETE"),
        17 => (b":method", b"GET"),
        18 => (b":method", b"HEAD"),
        19 => (b":method", b"OPTIONS"),
        20 => (b":method", b"POST"),
        21 => (b":method", b"PUT"),
        22 => (b":scheme", b"http"),
        23 => (b":scheme", b"https"),
        90 => (b"origin", b""),
        2..=14 | 24..=89 | 91..=98 => (b"", b""),
        _ => return None,
    })
}

const TORN: Bad = bad(code::DECOMPRESSION, "its request is cut short");
const TABLE: Bad = bad(
    code::DECOMPRESSION,
    "its request refers to a table this computer never offered",
);

/// Reads an integer whose first `prefix` bits are the low bits of the
/// first byte (RFC 7541, section 5.1), and steps past it.
fn integer(bytes: &mut &[u8], prefix: u32) -> Result<u64, Bad> {
    let (&first, mut rest) = bytes.split_first().ok_or(TORN)?;
    let most = (1u64 << prefix) - 1;
    let mut value = u64::from(first) & most;
    if value == most {
        // Nothing here is near 2^28, so four bytes more are enough.
        for step in 0..4 {
            let (&next, after) = rest.split_first().ok_or(TORN)?;
            rest = after;
            value += u64::from(next & 0x7f) << (7 * step);
            if next & 0x80 == 0 {
                *bytes = rest;
                return Ok(value);
            }
        }
        return Err(bad(
            code::DECOMPRESSION,
            "a number in its request is too large",
        ));
    }
    *bytes = rest;
    Ok(value)
}

/// Reads a string: whether it is Huffman-coded is the bit above its
/// length's prefix.
fn string(bytes: &mut &[u8], prefix: u32) -> Result<Vec<u8>, Bad> {
    let coded = bytes.first().ok_or(TORN)? >> prefix & 1 == 1;
    let length = integer(bytes, prefix)? as usize;
    let (text, rest) = bytes.split_at_checked(length).ok_or(TORN)?;
    *bytes = rest;
    if coded {
        unhuffman(text)
    } else {
        Ok(text.to_vec())
    }
}

/// Reads a request's field section (the body of its HEADERS frame), which
/// its caller already held to [`MAX_REQUEST`].
pub fn request(mut body: &[u8]) -> Result<Request, Bad> {
    let body = &mut body;
    // The table entries it needs, which must be none, and a base that then
    // says nothing.
    if integer(body, 8)? != 0 {
        return Err(TABLE);
    }
    integer(body, 7)?;
    let mut out = Request::default();
    for _ in 0..MAX_FIELDS {
        let Some(&first) = body.first() else {
            return Ok(out);
        };
        let (name, value) = match first {
            // A whole field of the fixed table.
            0xc0..=0xff => {
                let (name, value) = fixed_field(integer(body, 6)?).ok_or(TABLE)?;
                (name.to_vec(), value.to_vec())
            }
            // A name of the fixed table, and a value.
            _ if first & 0xd0 == 0x50 => {
                let (name, _) = fixed_field(integer(body, 4)?).ok_or(TABLE)?;
                (name.to_vec(), string(body, 7)?)
            }
            // A name and a value.
            0x20..=0x3f => (string(body, 3)?, string(body, 7)?),
            _ => return Err(TABLE),
        };
        out.field(&name, &value)?;
    }
    Err(bad(code::EXCESSIVE_LOAD, "its request has too many fields"))
}

/// The answer to a request: a HEADERS frame with its status.
pub fn response(status: u16) -> Vec<u8> {
    // No table entries, no base; then `:status` by its name in the fixed
    // table (24), and the digits as they are.
    let digits = status.to_string();
    let mut body = vec![0, 0, 0x5f, 24 - 15, digits.len() as u8];
    body.extend_from_slice(digits.as_bytes());
    if status == 200 {
        // Draft 2 has the computer say so here as well.
        let (name, value) = ("sec-webtransport-http3-draft", "draft02");
        body.extend_from_slice(&[0x27, name.len() as u8 - 7]);
        body.extend_from_slice(name.as_bytes());
        body.push(value.len() as u8);
        body.extend_from_slice(value.as_bytes());
    }
    let mut out = Vec::with_capacity(body.len() + 2);
    put_frame(&mut out, frame::HEADERS, &body);
    out
}

/// The capsule that ends a session, and the most words it carries.
const CLOSE: u64 = 0x2843;
const MAX_WORDS: usize = 1024;

/// The end of a session, as the last frame on its request's stream: the
/// code and the words the page's `closed` promise gives it.
pub fn close(error: u32, reason: &[u8]) -> Vec<u8> {
    // Cut between characters: a browser reads the words as UTF-8.
    let mut most = reason.len().min(MAX_WORDS);
    while most < reason.len() && most > 0 && reason[most] & 0xc0 == 0x80 {
        most -= 1;
    }
    let reason = &reason[..most];
    let mut capsule = Vec::with_capacity(reason.len() + 12);
    put_number(&mut capsule, CLOSE);
    put_number(&mut capsule, 4 + reason.len() as u64);
    capsule.extend_from_slice(&error.to_be_bytes());
    capsule.extend_from_slice(reason);
    let mut out = Vec::with_capacity(capsule.len() + 4);
    put_frame(&mut out, frame::DATA, &capsule);
    out
}

/// What a request's stream may pass over in all, and how many frames and
/// capsules it may have: a browser sends one capsule there, the last.
const PASSED_MOST: u64 = 64 * 1024;
const HEADS_MOST: u32 = 1024;

/// Reads what follows a request on its stream: frames of capsules, of
/// which one matters. Holds no more than that one, whole, and passes over
/// no more than `PASSED_MOST` bytes or `HEADS_MOST` frames and capsules.
#[derive(Default)]
pub struct Capsules {
    passed: u64,
    heads: u32,
    /// The guest proved its invite: nothing more is counted.
    uncounted: bool,
    /// Bytes of a frame's or a capsule's head not yet whole, or of the
    /// capsule being kept.
    held: Vec<u8>,
    /// Of the DATA frame being read, still to come.
    frame: u64,
    /// Of a frame or capsule being passed over.
    skip_frame: u64,
    skip_capsule: u64,
    /// The capsule being kept, and its length.
    keeping: Option<usize>,
}

impl Capsules {
    /// Takes more of the stream. `Some` once the browser ended the
    /// session: its code and words.
    pub fn push(&mut self, mut bytes: &[u8]) -> Result<Option<(u32, Vec<u8>)>, Bad> {
        while !bytes.is_empty() {
            if self.skip_frame > 0 {
                let n = self.skip_frame.min(bytes.len() as u64);
                self.skip_frame -= n;
                bytes = &bytes[n as usize..];
                continue;
            }
            if self.frame == 0 {
                // A frame's head: two numbers, sixteen bytes at most.
                self.held.push(bytes[0]);
                bytes = &bytes[1..];
                let Some((kind, used)) = number(&self.held) else {
                    continue;
                };
                let Some((length, _)) = number(&self.held[used..]) else {
                    continue;
                };
                self.held.clear();
                match kind {
                    frame::DATA => self.counted(0)?,
                    frame::HEADERS | frame::SETTINGS => {
                        return Err(bad(code::FRAME_UNEXPECTED, "a frame out of place"));
                    }
                    _ => self.counted(length)?,
                }
                match kind {
                    frame::DATA => self.frame = length,
                    _ => self.skip_frame = length,
                }
                continue;
            }
            let here = (bytes.len() as u64).min(self.frame) as usize;
            let used = match self.capsule(&bytes[..here])? {
                Step::Took(used) => used,
                Step::Closed(code, words) => return Ok(Some((code, words))),
            };
            self.frame -= used as u64;
            bytes = &bytes[used..];
            if self.frame == 0 {
                // A capsule part-way at a frame's end, which no browser
                // sends: let go of, so that its bytes are never read as
                // the next frame's head.
                self.held.clear();
                self.keeping = None;
            }
        }
        Ok(None)
    }

    /// Stops counting: the caller proved its invite, and a visit may be long.
    pub fn uncounted(&mut self) {
        self.uncounted = true;
    }

    /// One more frame or capsule, and `length` more bytes to pass over.
    fn counted(&mut self, length: u64) -> Result<(), Bad> {
        if self.uncounted {
            return Ok(());
        }
        self.heads += 1;
        self.passed = self.passed.saturating_add(length);
        if self.heads > HEADS_MOST || self.passed > PASSED_MOST {
            return Err(bad(
                code::EXCESSIVE_LOAD,
                "it sends more on its request's stream than any browser does",
            ));
        }
        Ok(())
    }

    /// One step through capsule bytes: how many were used.
    fn capsule(&mut self, bytes: &[u8]) -> Result<Step, Bad> {
        if self.skip_capsule > 0 {
            let n = self.skip_capsule.min(bytes.len() as u64);
            self.skip_capsule -= n;
            return Ok(Step::Took(n as usize));
        }
        if let Some(length) = self.keeping {
            let n = (length - self.held.len()).min(bytes.len());
            self.held.extend_from_slice(&bytes[..n]);
            if self.held.len() < length {
                return Ok(Step::Took(n));
            }
            self.keeping = None;
            let body = std::mem::take(&mut self.held);
            let (code, words) = body.split_at(4);
            let code = u32::from_be_bytes(code.try_into().expect("four bytes"));
            return Ok(Step::Closed(code, words.to_vec()));
        }
        self.held.push(bytes[0]);
        if let Some((kind, used)) = number(&self.held)
            && let Some((length, _)) = number(&self.held[used..])
        {
            self.held.clear();
            if kind != CLOSE {
                self.counted(length)?;
                self.skip_capsule = length;
            } else if (4..=4 + MAX_WORDS as u64).contains(&length) {
                self.keeping = Some(length as usize);
            } else {
                return Err(bad(code::FRAME, "the end of its session is not one"));
            }
        }
        Ok(Step::Took(1))
    }
}

enum Step {
    Took(usize),
    Closed(u32, Vec<u8>),
}

/// How many bits each symbol's code has, in order, the end mark last (RFC
/// 7541, appendix B). The codes themselves are the canonical ones for
/// these lengths.
#[rustfmt::skip]
const LENGTHS: [u8; 257] = [
    13, 23, 28, 28, 28, 28, 28, 28, 28, 24, 30, 28, 28, 30, 28, 28,
    28, 28, 28, 28, 28, 28, 30, 28, 28, 28, 28, 28, 28, 28, 28, 28,
    6, 10, 10, 12, 13, 6, 8, 11, 10, 10, 8, 11, 8, 6, 6, 6,
    5, 5, 5, 6, 6, 6, 6, 6, 6, 6, 7, 8, 15, 6, 12, 10,
    13, 6, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7,
    7, 7, 7, 7, 7, 7, 7, 7, 8, 7, 8, 13, 19, 13, 14, 6,
    15, 5, 6, 5, 6, 5, 6, 6, 6, 5, 7, 7, 6, 6, 6, 5,
    6, 7, 6, 5, 5, 6, 7, 7, 7, 7, 7, 15, 11, 14, 13, 28,
    20, 22, 20, 20, 22, 22, 22, 23, 22, 23, 23, 23, 23, 23, 24, 23,
    24, 24, 22, 23, 24, 23, 23, 23, 23, 21, 22, 23, 22, 23, 23, 24,
    22, 21, 20, 22, 22, 23, 23, 21, 23, 22, 22, 24, 21, 22, 23, 23,
    21, 21, 22, 21, 23, 22, 23, 23, 20, 22, 22, 22, 23, 22, 22, 23,
    26, 26, 20, 19, 22, 23, 22, 25, 26, 26, 26, 27, 27, 26, 24, 25,
    19, 21, 26, 27, 27, 26, 27, 24, 21, 21, 26, 26, 28, 27, 27, 27,
    20, 24, 20, 21, 22, 21, 21, 23, 22, 22, 25, 25, 24, 24, 26, 23,
    26, 27, 26, 26, 27, 27, 27, 27, 27, 28, 27, 27, 27, 27, 27, 26,
    30,
];
const END: u16 = 256;

/// The codes of one length: the first, how many there are, and where their
/// symbols start in [`Codes::symbols`].
#[derive(Clone, Copy, Default)]
struct Run {
    first: u32,
    count: u32,
    at: u16,
}

struct Codes {
    runs: [Run; 31],
    /// Every symbol, the shortest codes first.
    symbols: [u16; 257],
}

const CODES: Codes = {
    let mut runs = [Run {
        first: 0,
        count: 0,
        at: 0,
    }; 31];
    let mut symbols = [0u16; 257];
    let (mut next, mut filled, mut bits) = (0u32, 0usize, 1usize);
    while bits <= 30 {
        next <<= 1;
        runs[bits].first = next;
        runs[bits].at = filled as u16;
        let mut symbol = 0;
        while symbol < LENGTHS.len() {
            if LENGTHS[symbol] as usize == bits {
                symbols[filled] = symbol as u16;
                filled += 1;
                next += 1;
                runs[bits].count += 1;
            }
            symbol += 1;
        }
        bits += 1;
    }
    Codes { runs, symbols }
};

/// Undoes HPACK's Huffman code. At most eight fifths of the bytes come out,
/// so the text is as bounded as the request.
fn unhuffman(coded: &[u8]) -> Result<Vec<u8>, Bad> {
    const BROKEN: Bad = bad(
        code::DECOMPRESSION,
        "text in its request is not in its code",
    );
    let mut out = Vec::with_capacity(coded.len() * 8 / 5 + 1);
    let (mut code, mut bits) = (0u32, 0usize);
    for byte in coded {
        for shift in (0..8).rev() {
            code = code << 1 | u32::from(byte >> shift & 1);
            bits += 1;
            let run = CODES.runs.get(bits).ok_or(BROKEN)?;
            let Some(nth) = code.checked_sub(run.first).filter(|n| *n < run.count) else {
                continue;
            };
            let symbol = CODES.symbols[usize::from(run.at) + nth as usize];
            if symbol == END {
                return Err(BROKEN);
            }
            out.push(symbol as u8);
            (code, bits) = (0, 0);
        }
    }
    // What is left fills the last byte with ones, and no more than that.
    if bits > 7 || code != (1 << bits) - 1 {
        return Err(BROKEN);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 7541's own examples of its code, and text that breaks it.
    #[test]
    fn text_comes_out_of_its_code() {
        let coded = |hex: &str| hex::decode(hex).unwrap();
        assert_eq!(
            unhuffman(&coded("f1e3c2e5f23a6ba0ab90f4ff")).unwrap(),
            b"www.example.com"
        );
        assert_eq!(unhuffman(&coded("a8eb10649cbf")).unwrap(), b"no-cache");
        assert_eq!(
            unhuffman(&coded("9d29ad171863c78f0b97c8e9ae82ae43d3")).unwrap(),
            b"https://www.example.com"
        );
        // Padding that is not all ones, more than a byte of it, and the
        // end mark itself.
        for broken in ["a8eb10649cbe", "ffff", "fffffffc"] {
            assert!(unhuffman(&coded(broken)).is_err(), "{broken}");
        }
    }

    /// A request as a browser sends one, and what is refused in its place.
    #[test]
    fn only_a_whole_request_for_a_session_is_one() {
        let mut body = vec![0, 0];
        // Indexed: CONNECT, https; by name: the authority; literal.
        body.extend_from_slice(&[0xc0 | 15, 0xc0 | 23, 0x50, 9]);
        body.extend_from_slice(b"127.0.0.1");
        let literal = |name: &str, value: &str| {
            let mut out = Vec::new();
            match name.len() {
                n @ 0..=6 => out.push(0x20 | n as u8),
                n => out.extend_from_slice(&[0x27, n as u8 - 7]),
            }
            out.extend_from_slice(name.as_bytes());
            out.push(value.len() as u8);
            out.extend_from_slice(value.as_bytes());
            out
        };
        body.extend(literal(":path", "/paceremote/guest"));
        body.extend(literal(":protocol", "webtransport"));
        let without_origin = request(&body).unwrap();
        assert_eq!(without_origin.origin, None);
        // The origin, by its name in the fixed table (90).
        let origin = b"https://remote.greg.tech";
        body.extend_from_slice(&[0x5f, 90 - 15, origin.len() as u8]);
        body.extend_from_slice(origin);
        let asked = request(&body).unwrap();
        assert!(asked.is_web_transport());
        assert_eq!(asked.path, "/paceremote/guest");
        assert_eq!(asked.origin.as_deref(), Some("https://remote.greg.tech"));
        // A second origin, cut short, and a table of the caller's own.
        let twice = [&body[..], &literal("origin", "https://remote.greg.tech")].concat();
        assert!(request(&twice).is_err());
        for cut in 3..body.len() {
            if let Ok(part) = request(&body[..cut]) {
                assert!(part.origin.is_none(), "cut at {cut}");
            }
        }
        assert!(request(&[1, 0, 0x80]).is_err());
        assert!(request(&[0, 0, 0x80]).is_err());
        assert!(request(&[0, 0, 0xff, 0x80]).is_err());
    }

    /// The end of a session, read back a byte at a time past capsules and
    /// frames this computer has no use for.
    #[test]
    fn the_end_of_a_session_is_read_however_it_arrives() {
        let mut stream = Vec::new();
        // A frame of no known kind, then a capsule of none.
        put_frame(&mut stream, 0x21, b"grease");
        put_frame(&mut stream, frame::DATA, &[0x40, 0x99, 2, 7, 7]);
        stream.extend(close(10, b"viewer closed"));
        let mut capsules = Capsules::default();
        let mut ended = None;
        for byte in &stream {
            ended = capsules.push(&[*byte]).unwrap().or(ended);
        }
        assert_eq!(ended, Some((10, b"viewer closed".to_vec())));
        assert_eq!(
            Capsules::default().push(&stream).unwrap(),
            Some((10, b"viewer closed".to_vec()))
        );
        // One that says it is a megabyte is refused before it is kept.
        let mut huge = Vec::new();
        put_number(&mut huge, CLOSE);
        put_number(&mut huge, 1 << 20);
        let mut framed = Vec::new();
        put_number(&mut framed, frame::DATA);
        put_number(&mut framed, 1 << 21);
        framed.extend(huge);
        assert!(Capsules::default().push(&framed).is_err());
    }
}
