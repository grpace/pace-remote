//! Sharing between the two desktops: the clipboard, both ways, and files
//! dropped on the viewer's window, viewer to host.
//!
//! None of it travels on the control stream or near the video. Every
//! message here goes on a bidirectional stream of its own, which the
//! sender gives a lower priority than control and input, so a large
//! transfer never holds up a frame or a key:
//!
//! - **The sharing channel.** After `Welcome`, the viewer opens one stream
//!   and says `Hello` (whether it shares its clipboard); the host answers
//!   `Allowed` (what it accepts) and the two then send each other
//!   `ClipboardOffer`s on it. Either side says its part again when its
//!   clipboard switch changes during the session. Until the host answers,
//!   the viewer treats it as "allows nothing".
//! - **A clipboard fetch.** The side that received an offer opens a stream
//!   and sends `ClipboardFetch`; the owner answers `ClipboardData` with the
//!   bytes of each kind after its header, or `ClipboardGone`.
//! - **A clipboard set.** Once the host has put a viewer's offer on its
//!   clipboard (or could not), it says `ClipboardSet` on the channel, so a
//!   paste pressed for that device follows at once rather than after a
//!   guess at how long that takes.
//! - **A file.** The viewer opens a stream per file and sends `File`, then
//!   exactly `size` bytes, then finishes; the host answers `FileSaved` or
//!   `FileRefused`. A file of a dropped folder says which folders it is in.
//!   A folder with nothing to send in it comes as `Folder`, on a stream of
//!   its own, with the same answers.
//! - **A drag out of the picture.** While a button is held and the pointer
//!   leaves the picture, the viewer says `DragAsk` on the channel and the
//!   host answers `DragOffer`: the files being dragged on its desktop, or
//!   why it cannot tell. For each file or folder the viewer opens a stream
//!   and sends `DragFetch`; the host answers with `File` (and its bytes)
//!   and `Folder` messages, and finishes, or `FileRefused`.
//!
//! Each message is a 4-byte little-endian length and JSON, as on the
//! control channel; raw bytes follow the messages that announce them.

use serde::{Deserialize, Serialize};

/// Largest message (not counting the raw bytes after it) either side
/// accepts.
pub const MAX_MESSAGE: usize = 64 << 10;

/// Largest clipboard item, per kind, either side sends or accepts: a
/// screenshot of a 4K screen with a photo on it is 10 to 25 MB as PNG.
/// Fetches are one at a time and end at a newer offer or their time
/// limit, so a peer holds at most this much per kind in memory on the
/// other side. What decoding costs is bounded apart, by `MAX_CLIP_PIXELS`.
pub const MAX_CLIPBOARD: u64 = 32 << 20;

/// Most pixels a clipboard image may have. A PNG's size in bytes says
/// little about the picture: a few kilobytes of one color can stand for
/// tens of thousands of pixels a side, gigabytes once decoded, and every
/// platform's clipboard code decodes it (a Mac's into TIFF, Windows' into
/// a bitmap) or hands it to programs that will. So an image is judged by
/// the size its own header declares, before anything decodes it, and the
/// same rule holds on every host and viewer. 40 million is an 8K screen
/// (33 million) with room to spare, and at most 160 MB as 8-bit RGBA.
pub const MAX_CLIP_PIXELS: u64 = 40_000_000;

/// Why a picture of `width` by `height` pixels is not taken as clipboard
/// content, or `None` when it is.
pub fn image_refusal(width: u32, height: u32) -> Option<String> {
    let pixels = u64::from(width) * u64::from(height);
    if width == 0 || height == 0 {
        Some(format!("the image says it is {width}x{height} pixels"))
    } else if pixels > MAX_CLIP_PIXELS {
        Some(format!(
            "the image is {width}x{height} pixels, more than the {} million a clipboard \
             image may have",
            MAX_CLIP_PIXELS / 1_000_000
        ))
    } else {
        None
    }
}

/// The width and height a PNG's header (its `IHDR`, which the format puts
/// first) declares, read without decoding anything. `None` when the bytes
/// do not start as a PNG does.
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if png.len() < 24 || &png[..8] != SIGNATURE || &png[8..16] != b"\0\0\0\x0dIHDR" {
        return None;
    }
    let at = |i: usize| u32::from_be_bytes([png[i], png[i + 1], png[i + 2], png[i + 3]]);
    Some((at(16), at(20)))
}

/// Why a clipboard PNG is not taken, judged from its header alone, or
/// `None` when it is. Applied to everything sent or received as a
/// clipboard image (`Clip::within_limits`), before any platform decodes it.
pub fn png_refusal(png: &[u8]) -> Option<String> {
    match png_size(png) {
        None => Some("the image is not a PNG".to_owned()),
        Some((w, h)) => image_refusal(w, h),
    }
}

/// Why a copy was not carried to the other side: said to whoever is at
/// the viewing device, whichever side it was copied on, so a paste never
/// gives an older copy without a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum NotCarried {
    /// Larger than `MAX_CLIPBOARD`: `size` bytes, or 0 when reading
    /// stopped at the limit and the whole size is not known.
    TooLarge { kind: ClipKind, size: u64 },
    /// An image whose header declares more pixels than `MAX_CLIP_PIXELS`
    /// (or none).
    TooManyPixels { width: u32, height: u32 },
    /// Offered as a PNG, and not one.
    NotPng,
}

impl NotCarried {
    /// What it was: "the image" or "the text".
    pub fn what(&self) -> &'static str {
        match self {
            NotCarried::TooLarge {
                kind: ClipKind::Text,
                ..
            } => "the text",
            _ => "the image",
        }
    }

    /// Why, as the end of a sentence: "it is 9.9 MB, over the 32 MB limit".
    pub fn reason(&self) -> String {
        let mb = |bytes: u64| {
            let mb = bytes as f64 / f64::from(1u32 << 20);
            if mb < 10.0 {
                format!("{mb:.1} MB")
            } else {
                format!("{mb:.0} MB")
            }
        };
        match *self {
            NotCarried::TooLarge { size: 0, .. } => {
                format!("it is over the {} limit", mb(MAX_CLIPBOARD))
            }
            NotCarried::TooLarge { size, .. } => {
                format!("it is {}, over the {} limit", mb(size), mb(MAX_CLIPBOARD))
            }
            NotCarried::TooManyPixels { width, height } => format!(
                "it is {width} × {height} pixels, over the {} million a copied image may have",
                MAX_CLIP_PIXELS / 1_000_000
            ),
            NotCarried::NotPng => "it is not a PNG image".to_owned(),
        }
    }
}

/// Longest file name, in bytes, the host saves under. Longer names are
/// shortened, keeping their extension.
pub const MAX_NAME: usize = 200;

/// How many folders deep a dropped folder may reach: past any real tree,
/// and short of what a path can hold.
pub const MAX_DEPTH: usize = 32;

/// The most files and folders one `DragOffer` lists, so it stays well
/// under [`MAX_MESSAGE`] at the longest names. A larger drag is cut here.
pub const MAX_DRAGGED: usize = 200;

/// One file or folder being dragged on the host's desktop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DragItem {
    /// Its name, which the viewer treats as untrusted (`safe_file_name`).
    pub name: String,
    /// Its size in bytes; 0 for a folder, whose size is not added up.
    pub size: u64,
    pub folder: bool,
}

/// Why a host cannot say what is being dragged on its desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DragGap {
    /// A Wayland desktop shows a drag only to the window under the
    /// pointer, and to no other program.
    Wayland,
    /// Dropped Files is off on this host, which covers both directions.
    Off,
    /// The person's desktop could not be reached (nobody is signed in, or
    /// it is showing a lock screen).
    NoDesktop,
}

/// What a clipboard item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipKind {
    /// UTF-8 text.
    Text,
    /// A PNG image.
    Png,
}

/// One item of an offered clipboard: its kind and size in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipItem {
    pub kind: ClipKind,
    pub size: u64,
}

/// What a clipboard holds, in the kinds carried between machines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Clip {
    pub text: Option<String>,
    pub png: Option<Vec<u8>>,
    /// What the copy also held and `within_limits` left out, and why. Not
    /// content: it is said, not carried, and no digest counts it.
    pub withheld: Option<NotCarried>,
}

impl Clip {
    /// Leaves out empty items, items larger than `MAX_CLIPBOARD`, and an
    /// image `png_refusal` refuses, and keeps why in `withheld`.
    pub fn within_limits(mut self) -> Self {
        let too_large = |kind: ClipKind, len: usize| {
            (len as u64 > MAX_CLIPBOARD).then_some(NotCarried::TooLarge {
                kind,
                size: len as u64,
            })
        };
        if let Some(text) = &self.text {
            if let Some(why) = too_large(ClipKind::Text, text.len()) {
                self.withheld.get_or_insert(why);
                self.text = None;
            } else if text.is_empty() {
                self.text = None;
            }
        }
        if let Some(png) = &self.png {
            let why = too_large(ClipKind::Png, png.len()).or_else(|| match png_size(png) {
                None if !png.is_empty() => Some(NotCarried::NotPng),
                Some((0, _) | (_, 0)) => Some(NotCarried::NotPng),
                Some((width, height)) if image_refusal(width, height).is_some() => {
                    Some(NotCarried::TooManyPixels { width, height })
                }
                _ => None,
            });
            if let Some(why) = why {
                self.withheld = Some(why);
                self.png = None;
            } else if png.is_empty() {
                self.png = None;
            }
        }
        self
    }

    /// Whether it holds nothing.
    pub fn is_empty(&self) -> bool {
        self.text.is_none() && self.png.is_none()
    }

    /// What an offer of this content lists.
    pub fn items(&self) -> Vec<ClipItem> {
        [ClipKind::Text, ClipKind::Png]
            .into_iter()
            .filter_map(|kind| {
                self.bytes(kind).map(|b| ClipItem {
                    kind,
                    size: b.len() as u64,
                })
            })
            .collect()
    }

    /// The bytes of `kind`, when it holds that kind.
    pub fn bytes(&self, kind: ClipKind) -> Option<&[u8]> {
        match kind {
            ClipKind::Text => self.text.as_deref().map(str::as_bytes),
            ClipKind::Png => self.png.as_deref(),
        }
    }

    /// A fingerprint of the content, to recognize it coming back. Carriage
    /// returns are left out of text, since a Windows clipboard adds them.
    pub fn digest(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        if let Some(text) = &self.text {
            1u8.hash(&mut h);
            for part in text.split('\r') {
                h.write(part.as_bytes());
            }
        }
        if let Some(png) = &self.png {
            2u8.hash(&mut h);
            png.hash(&mut h);
        }
        h.finish()
    }
}

/// A message on a sharing stream: the clipboard and files (docs/protocol.md,
/// section 9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Share {
    /// Viewer to host, first message of the sharing channel, and again on
    /// it whenever the viewer's clipboard switch changes. `clipboard` false
    /// says this device does not share its clipboard: it offers nothing,
    /// and the host offers it nothing.
    Hello { clipboard: bool },
    /// Host to viewer, the answer to `Hello`: what this host takes, and
    /// again whenever its clipboard setting changes during the session.
    /// Either can be turned off on the host (its `clipboard` and
    /// `file-drop` settings).
    Allowed { clipboard: bool, files: bool },
    /// Either way, on the sharing channel: the sender's clipboard changed
    /// and now holds these items. `serial` names this content in a fetch.
    ClipboardOffer { serial: u64, items: Vec<ClipItem> },
    /// First message of a fetch stream: send these kinds of the offer
    /// `serial`.
    ClipboardFetch { serial: u64, kinds: Vec<ClipKind> },
    /// Answer to a fetch, once per kind asked for and still held: `size`
    /// bytes of it follow.
    ClipboardData { kind: ClipKind, size: u64 },
    /// Answer to a fetch: the offer is no longer the clipboard's content,
    /// or sharing it is not allowed.
    ClipboardGone,
    /// Host to viewer, on the sharing channel: the viewer's offer `serial`
    /// is on this machine's clipboard (`in_place`), or could not be put
    /// there. A paste the viewer asked for is pressed on this and on nothing
    /// earlier, so it can never paste what was there before. A host that
    /// claimed a large offer says `in_place` once it holds the claim, and
    /// says it again as false if a paste then could not fetch the content.
    ClipboardSet { serial: u64, in_place: bool },
    /// Either way, on the sharing channel: the sender's clipboard changed
    /// and this was not carried (a `ClipboardOffer` before it carries the
    /// rest, if any). The viewing device says so to whoever is at it.
    /// `alone` when nothing of the copy was carried: the receiver then
    /// clears its clipboard if it still holds what came from the sender
    /// before, so a paste there gives nothing rather than an older copy.
    ClipboardNotCarried {
        #[serde(flatten)]
        not_carried: NotCarried,
        alone: bool,
    },
    /// Viewer to host, first message of a file stream: `size` bytes of the
    /// file follow. `name` is the file's name on the viewer, which the host
    /// treats as untrusted (`safe_file_name`). `folder` is the folders it
    /// is in when it came with a dropped folder, the outermost first, as
    /// untrusted as the name (`safe_folder`).
    File {
        name: String,
        size: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        folder: Vec<String>,
    },
    /// Viewer to host, first message of a stream: make this folder of a
    /// dropped folder, one with no file to carry it there (`safe_folder`).
    /// The host answers `FileSaved` with its name, or `FileRefused`.
    Folder { folder: Vec<String> },
    /// Host to viewer, after the last byte: where the file was saved, by
    /// the name it was given there.
    FileSaved { name: String },
    /// Host to viewer: the file was not saved, and why, in words for the
    /// user. Nothing of it is left on the host. Also the answer to a
    /// `DragFetch` it will not serve.
    FileRefused { reason: String },
    /// Viewer to host, on the sharing channel: a button is held and the
    /// pointer left the picture. What is being dragged there? `serial`
    /// names this question, from 1 up.
    DragAsk { serial: u64 },
    /// Host to viewer, on the sharing channel: the answer to `DragAsk`,
    /// the files being dragged (at most [`MAX_DRAGGED`]). Empty when
    /// nothing is, and then `gap` says when the host has no way to tell.
    DragOffer {
        serial: u64,
        items: Vec<DragItem>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<DragGap>,
    },
    /// Viewer to host, first message of a stream: send item `index` of the
    /// offer `serial`. The host answers with `File` and `Folder` messages,
    /// each file's bytes after its `File`, and finishes the stream; or
    /// with `FileRefused`.
    DragFetch { serial: u64, index: u32 },
}

/// Why a sharing message could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum ShareError {
    #[error("sharing message of {0} bytes exceeds the limit")]
    TooLarge(usize),
    #[error("malformed sharing message: {0}")]
    Malformed(#[from] serde_json::Error),
}

impl Share {
    /// Encodes as a 4-byte little-endian length followed by JSON.
    pub fn encode(&self) -> Vec<u8> {
        let body = serde_json::to_vec(self).expect("sharing messages always serialize");
        let mut out = Vec::with_capacity(4 + body.len());
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// Reads the length prefix. Returns the body length to read next.
    pub fn body_len(prefix: [u8; 4]) -> Result<usize, ShareError> {
        let len = u32::from_le_bytes(prefix) as usize;
        if len > MAX_MESSAGE {
            return Err(ShareError::TooLarge(len));
        }
        Ok(len)
    }

    /// Reads a message from its JSON body, the framing already taken off.
    pub fn decode_body(body: &[u8]) -> Result<Self, ShareError> {
        Ok(serde_json::from_slice(body)?)
    }
}

/// Why a file name from the viewer cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    #[error("the file has no name")]
    Empty,
    #[error("the file's name is only dots")]
    Dots,
    #[error("the folder is more than {MAX_DEPTH} levels deep")]
    TooDeep,
}

/// The name a host saves a viewer's file under, from the name the viewer
/// sent, which is untrusted: it may be a path, on any operating system's
/// rules, meant to land outside the Downloads folder.
///
/// Only the last path component is kept, with `/` and `\` both taken as
/// separators (and a drive prefix such as `C:` dropped). Characters that
/// are control codes or not allowed in Windows file names become `_`, and
/// trailing dots and spaces, which Windows drops, go, as do leading and
/// trailing spaces. Names Windows reserves for devices (`CON`, `NUL`,
/// `COM1`, `CONIN$`...) get a `_` in front. The characters and devices are
/// [`refused_in_name`] and [`windows_device`], the rule every name made
/// from another computer's word is held to. What is left must have a character other
/// than a dot. The result is a single component that is never `.` or `..`,
/// so joined to a folder it names a file directly inside that folder.
pub fn safe_file_name(sent: &str) -> Result<String, NameError> {
    let last = sent.rsplit(['/', '\\']).next().unwrap_or("");
    // A drive-relative name such as `C:report.txt`.
    let last = match last.as_bytes() {
        [d, b':', ..] if d.is_ascii_alphabetic() => &last[2..],
        _ => last,
    };
    let replaced: String = last
        .chars()
        .map(|c| if refused_in_name(c, true) { '_' } else { c })
        .collect();
    // Cut to length before the checks: a cut can leave a trailing space
    // or dot, which Windows drops, and what is left then (`CON` and 197
    // spaces) can be a device name.
    let mut name = tidied(replaced.trim_start().to_owned());
    if name.is_empty() {
        return Err(if last.trim().is_empty() {
            NameError::Empty
        } else {
            NameError::Dots
        });
    }
    if name.chars().all(|c| c == '.') {
        return Err(NameError::Dots);
    }
    if windows_device(&name) {
        name.insert(0, '_');
        name = tidied(name);
    }
    Ok(name)
}

/// Whether `c` never goes into a file name made from another computer's
/// word: a path separator, a control or bidirectional character
/// ([`crate::text::is_unsafe`]: a right-to-left override would make
/// `cod.exe` read as `exe.doc`), and, with `windows`, the characters
/// Windows does not allow in a name.
pub fn refused_in_name(c: char, windows: bool) -> bool {
    matches!(c, '/' | '\\')
        || crate::text::is_unsafe(c)
        || (windows && matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
}

/// Whether Windows takes `name` for a device whatever folder it is in:
/// `CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM0` to `COM9` and
/// `LPT0` to `LPT9` (and their superscript `¹²³` forms), in any case, with
/// any extension, and with spaces before the extension (`COM1 .txt`).
pub fn windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end();
    let stem = stem.to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let Some(n) = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
    else {
        return false;
    };
    let mut n = n.chars();
    matches!(
        (n.next(), n.next()),
        (Some('0'..='9' | '¹' | '²' | '³'), None)
    )
}

/// `name` cut to [`MAX_NAME`] bytes, without the trailing spaces and dots
/// Windows would drop from it.
fn tidied(name: String) -> String {
    let name = shorten(name);
    match name.trim_end_matches([' ', '.']) {
        kept if kept.len() == name.len() => name,
        kept => kept.to_owned(),
    }
}

/// The folders a host saves a dropped folder's file in, from what the
/// viewer sent, which is untrusted: each is held to what
/// [`safe_file_name`] holds a name to, so none can be a separator, `.`,
/// `..` or a drive, and joined one after another they stay inside the
/// folder they start from. At most [`MAX_DEPTH`] of them.
pub fn safe_folder(sent: &[String]) -> Result<Vec<String>, NameError> {
    if sent.len() > MAX_DEPTH {
        return Err(NameError::TooDeep);
    }
    sent.iter().map(|part| safe_file_name(part)).collect()
}

/// Cuts a name to `MAX_NAME` bytes at a character boundary, keeping a
/// short extension.
fn shorten(name: String) -> String {
    if name.len() <= MAX_NAME {
        return name;
    }
    let ext = match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= 16 => &name[dot..],
        _ => "",
    };
    let mut end = MAX_NAME - ext.len();
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ext}", &name[..end])
}

/// The name to try after `name` is taken, for the `n`th time: `report.pdf`
/// becomes `report (1).pdf`, then `report (2).pdf`. A leading dot is part
/// of the stem, so `.bashrc` becomes `.bashrc (1)`.
pub fn numbered_name(name: &str, n: u32) -> String {
    match name.rfind('.') {
        Some(dot) if dot > 0 => format!("{} ({n}){}", &name[..dot], &name[dot..]),
        _ => format!("{name} ({n})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The header of a PNG declaring `w` by `h` pixels, with a few bytes
    /// after it: all a peer needs to send to ask for a huge picture.
    fn png_header(w: u32, h: u32) -> Vec<u8> {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend_from_slice(&w.to_be_bytes());
        png.extend_from_slice(&h.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        png
    }

    /// What a peer may make a host or viewer decode: an image is judged
    /// by the size its header declares, so a small PNG standing for a huge
    /// picture never reaches a platform's decoder, and bytes that are not
    /// a PNG are not passed on as one.
    #[test]
    fn a_clipboard_image_is_refused_by_its_declared_size() {
        let clip = |png: Vec<u8>| {
            Clip {
                png: Some(png),
                ..Clip::default()
            }
            .within_limits()
            .png
        };
        assert!(clip(png_header(1920, 1080)).is_some());
        assert!(clip(png_header(7680, 4320)).is_some());
        assert!(clip(png_header(8000, 5000)).is_some(), "exactly the limit");
        for (w, h) in [
            (8000, 5001),
            (50_000, 50_000),
            (u32::MAX, u32::MAX),
            (1, 40_000_001),
        ] {
            let png = png_header(w, h);
            assert!(png.len() < 64);
            assert!(clip(png.clone()).is_none(), "{w}x{h}");
            assert!(png_refusal(&png).unwrap().contains("40 million"), "{w}x{h}");
        }
        for (w, h) in [(0, 100), (100, 0)] {
            assert!(clip(png_header(w, h)).is_none(), "{w}x{h}");
        }
        assert!(clip(b"GIF89a not a png at all, but long enough".to_vec()).is_none());
        assert!(
            clip(png_header(10, 10)[..20].to_vec()).is_none(),
            "cut short"
        );
        let mut wrong_chunk = png_header(10, 10);
        wrong_chunk[12..16].copy_from_slice(b"tEXt");
        assert!(clip(wrong_chunk).is_none(), "IHDR must come first");
        // Text beside a refused image still goes.
        let both = Clip {
            text: Some("kept".into()),
            png: Some(png_header(50_000, 50_000)),
            ..Clip::default()
        }
        .within_limits();
        assert_eq!(both.text.as_deref(), Some("kept"));
        assert!(both.png.is_none());
    }

    /// What is left out of a copy is said, not dropped without a word: a
    /// paste on the other side would otherwise give an older copy.
    #[test]
    fn what_a_copy_leaves_out_is_kept_with_why() {
        let big = MAX_CLIPBOARD as usize + 1;
        let clip = Clip {
            text: Some("x".repeat(big)),
            ..Clip::default()
        }
        .within_limits();
        assert!(clip.is_empty());
        assert_eq!(
            clip.withheld,
            Some(NotCarried::TooLarge {
                kind: ClipKind::Text,
                size: big as u64
            })
        );

        let mut huge = png_header(12_000, 9_000);
        huge.resize(4096, 0);
        let clip = Clip {
            text: Some("caption".into()),
            png: Some(huge),
            ..Clip::default()
        }
        .within_limits();
        assert_eq!(clip.text.as_deref(), Some("caption"));
        assert!(clip.png.is_none());
        assert_eq!(
            clip.withheld,
            Some(NotCarried::TooManyPixels {
                width: 12_000,
                height: 9_000
            })
        );

        let mut fits = png_header(3840, 2160);
        fits.resize(MAX_CLIPBOARD as usize, 0);
        let clip = Clip {
            png: Some(fits),
            ..Clip::default()
        }
        .within_limits();
        assert!(clip.png.is_some() && clip.withheld.is_none());

        let mut over = png_header(3840, 2160);
        over.resize(big, 0);
        let clip = Clip {
            png: Some(over),
            ..Clip::default()
        }
        .within_limits();
        assert!(clip.is_empty());
        assert!(matches!(
            clip.withheld,
            Some(NotCarried::TooLarge {
                kind: ClipKind::Png,
                ..
            })
        ));
        assert_eq!(Clip::default().within_limits(), Clip::default());
    }

    #[test]
    fn every_message_round_trips() {
        let msgs = [
            Share::Hello { clipboard: false },
            Share::Allowed {
                clipboard: true,
                files: false,
            },
            Share::ClipboardOffer {
                serial: 7,
                items: vec![
                    ClipItem {
                        kind: ClipKind::Text,
                        size: 12,
                    },
                    ClipItem {
                        kind: ClipKind::Png,
                        size: 4096,
                    },
                ],
            },
            Share::ClipboardFetch {
                serial: 7,
                kinds: vec![ClipKind::Text],
            },
            Share::ClipboardData {
                kind: ClipKind::Png,
                size: 4096,
            },
            Share::ClipboardGone,
            Share::ClipboardSet {
                serial: 7,
                in_place: true,
            },
            Share::ClipboardSet {
                serial: u64::MAX,
                in_place: false,
            },
            Share::ClipboardNotCarried {
                not_carried: NotCarried::TooLarge {
                    kind: ClipKind::Png,
                    size: 40 << 20,
                },
                alone: true,
            },
            Share::ClipboardNotCarried {
                not_carried: NotCarried::TooManyPixels {
                    width: 12_000,
                    height: 9_000,
                },
                alone: false,
            },
            Share::ClipboardNotCarried {
                not_carried: NotCarried::NotPng,
                alone: true,
            },
            Share::File {
                name: "report.pdf".into(),
                size: 3 << 30,
                folder: Vec::new(),
            },
            Share::File {
                name: "cover.jpg".into(),
                size: 12,
                folder: vec!["Trip".into(), "Day 1".into()],
            },
            Share::Folder {
                folder: vec!["Trip".into(), "Empty".into()],
            },
            Share::FileSaved {
                name: "report (1).pdf".into(),
            },
            Share::FileRefused {
                reason: "the disk is full".into(),
            },
            Share::DragAsk { serial: 3 },
            Share::DragOffer {
                serial: 3,
                items: vec![
                    DragItem {
                        name: "report.pdf".into(),
                        size: 4096,
                        folder: false,
                    },
                    DragItem {
                        name: "Trip".into(),
                        size: 0,
                        folder: true,
                    },
                ],
                gap: None,
            },
            Share::DragOffer {
                serial: 4,
                items: Vec::new(),
                gap: Some(DragGap::Wayland),
            },
            Share::DragFetch {
                serial: 3,
                index: 1,
            },
        ];
        for msg in msgs {
            let bytes = msg.encode();
            let len = Share::body_len(bytes[..4].try_into().unwrap()).unwrap();
            assert_eq!(len, bytes.len() - 4);
            assert_eq!(Share::decode_body(&bytes[4..]).unwrap(), msg);
        }
        assert!(matches!(
            Share::body_len(((MAX_MESSAGE + 1) as u32).to_le_bytes()),
            Err(ShareError::TooLarge(_))
        ));
        assert!(Share::decode_body(br#"{"type":"run","command":"rm"}"#).is_err());
    }

    /// The longest offer a host can send still fits one message, so a drag
    /// of many long names is never an error on the wire.
    #[test]
    fn the_largest_drag_offer_fits_a_message() {
        let items = (0..MAX_DRAGGED)
            .map(|_| DragItem {
                name: "é".repeat(MAX_NAME / 2),
                size: u64::MAX,
                folder: false,
            })
            .collect();
        let offer = Share::DragOffer {
            serial: u64::MAX,
            items,
            gap: None,
        }
        .encode();
        assert!(offer.len() - 4 <= MAX_MESSAGE, "{} bytes", offer.len());
    }

    /// What a paste waits for, as both ends must read it: the serial of the
    /// offer it pasted, and whether the content is really there. Read wrong,
    /// a paste presses the key over whatever the host held before.
    #[test]
    fn a_clipboard_set_says_which_offer_and_whether_it_landed() {
        let said = Share::ClipboardSet {
            serial: 42,
            in_place: true,
        }
        .encode();
        assert_eq!(
            std::str::from_utf8(&said[4..]).unwrap(),
            r#"{"type":"clipboard_set","serial":42,"in_place":true}"#
        );
        assert_eq!(
            Share::decode_body(br#"{"type":"clipboard_set","serial":9,"in_place":false}"#).unwrap(),
            Share::ClipboardSet {
                serial: 9,
                in_place: false
            }
        );
        // Neither half may be left to a default.
        for partial in [
            &br#"{"type":"clipboard_set","serial":9}"#[..],
            &br#"{"type":"clipboard_set","in_place":true}"#[..],
        ] {
            assert!(Share::decode_body(partial).is_err());
        }
    }

    #[test]
    fn a_name_from_the_viewer_never_leaves_the_folder() {
        let ok = |sent: &str, saved: &str| {
            assert_eq!(safe_file_name(sent).as_deref(), Ok(saved), "{sent:?}");
        };
        ok("report.pdf", "report.pdf");
        ok("Résumé 2026.docx", "Résumé 2026.docx");
        ok(".bashrc", ".bashrc");
        // Paths, absolute or climbing, on either system's separators.
        ok("../../.ssh/authorized_keys", "authorized_keys");
        ok("/etc/passwd", "passwd");
        ok("..\\..\\Windows\\System32\\evil.dll", "evil.dll");
        ok("C:\\Users\\me\\x.txt", "x.txt");
        ok("C:x.txt", "x.txt");
        ok("\\\\server\\share\\y.txt", "y.txt");
        ok("a/b\\c/d.txt", "d.txt");
        // Characters Windows refuses, and control codes.
        ok("what?<now>|*.txt", "what__now___.txt");
        ok("new\nline\t.txt", "new_line_.txt");
        // Trailing dots and spaces, which Windows would drop.
        ok("  notes.txt. . ", "notes.txt");
        // Device names on Windows.
        ok("CON", "_CON");
        ok("nul.txt", "_nul.txt");
        ok("com1.log", "_com1.log");
        ok("console.txt", "console.txt");
        ok("COM", "COM");
        ok("COM1 .txt", "_COM1 .txt");
        ok("lpt1   .pdf", "_lpt1   .pdf");
        ok("CONIN$", "_CONIN$");
        ok("conout$.log", "_conout$.log");
        ok("COM¹.txt", "_COM¹.txt");
        ok("COM10.txt", "COM10.txt");
        // Bidirectional controls, which make a name read as another.
        ok("invoice\u{202E}fdp.exe", "invoice_fdp.exe");
        ok("\u{2066}a\u{2069}.txt", "_a_.txt");

        let refused = |sent: &str, why: NameError| {
            assert_eq!(safe_file_name(sent), Err(why), "{sent:?}");
        };
        refused("", NameError::Empty);
        refused("   ", NameError::Empty);
        refused("dir/", NameError::Empty);
        refused("/", NameError::Empty);
        refused("C:", NameError::Empty);
        refused(".", NameError::Dots);
        refused("..", NameError::Dots);
        refused("...", NameError::Dots);
        refused("a/..", NameError::Dots);
        refused("x\\. .", NameError::Dots);

        // Whatever comes back is one component and never climbs.
        for sent in ["../x", "..\\x", "x/../..", "./.", "a\0b", "....//....//etc"] {
            if let Ok(name) = safe_file_name(sent) {
                assert!(!name.contains(['/', '\\', '\0']), "{sent:?} -> {name:?}");
                assert!(name != "." && name != "..", "{sent:?} -> {name:?}");
            }
        }

        // Long names are cut on a character boundary, keeping the extension.
        let long = format!("{}.tar.gz", "é".repeat(300));
        let saved = safe_file_name(&long).unwrap();
        assert!(saved.len() <= MAX_NAME && saved.ends_with(".gz"), "{saved}");
    }

    /// Found by fuzzing (`fuzz/`, target `names`): a long name cut where
    /// spaces or dots stand ended in them, which Windows drops, and what
    /// it kept could then be a device name.
    #[test]
    fn a_long_name_cut_short_is_still_safe() {
        let cut = format!("{}x", "a ".repeat(150));
        let saved = safe_file_name(&cut).unwrap();
        assert!(
            !saved.ends_with([' ', '.']) && saved.len() <= MAX_NAME,
            "{saved:?}"
        );

        let device = format!("CON{}x", " ".repeat(250));
        assert_eq!(safe_file_name(&device).as_deref(), Ok("_CON"));
        let device = format!("LPT1{}", ". ".repeat(150));
        assert_eq!(safe_file_name(&device).as_deref(), Ok("_LPT1"));
        let device = format!("aux{}{}", ".".repeat(250), "é".repeat(20));
        assert_eq!(safe_file_name(&device).as_deref(), Ok("_aux"));

        let dots = format!("{}{}", ".".repeat(250), "b".repeat(20));
        assert_eq!(safe_file_name(&dots), Err(NameError::Dots));
    }

    /// A dropped folder's path is the viewer's word, and it is joined to
    /// a folder on the host: no part of it may climb out or name a drive.
    #[test]
    fn a_dropped_folder_never_leaves_the_folder() {
        let safe =
            |sent: &[&str]| safe_folder(&sent.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(safe(&[]), Ok(vec![]));
        assert_eq!(
            safe(&["Trip", "Day 1"]),
            Ok(vec!["Trip".to_owned(), "Day 1".to_owned()])
        );
        // A part that is a path keeps only its last piece.
        assert_eq!(safe(&["../../etc", "a/b"]).unwrap(), ["etc", "b"]);
        assert_eq!(safe(&["C:\\Windows"]).unwrap(), ["Windows"]);
        assert_eq!(safe(&["CON"]).unwrap(), ["_CON"]);
        for bad in [
            &[".."][..],
            &["ok", "."],
            &["ok", ""],
            &["a/.."],
            &["..\\.."],
        ] {
            assert!(safe(bad).is_err(), "{bad:?}");
        }
        let deep = vec!["d".to_owned(); MAX_DEPTH];
        assert!(safe_folder(&deep).is_ok());
        let deeper = vec!["d".to_owned(); MAX_DEPTH + 1];
        assert_eq!(safe_folder(&deeper), Err(NameError::TooDeep));
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        assert_eq!(numbered_name("report.pdf", 1), "report (1).pdf");
        assert_eq!(numbered_name("archive.tar.gz", 2), "archive.tar (2).gz");
        assert_eq!(numbered_name("README", 3), "README (3)");
        assert_eq!(numbered_name(".bashrc", 1), ".bashrc (1)");
    }
}
