//! What a session says of its picture while it is less than it could be,
//! decided once for every app: turned down to fit a connection, turned
//! down so a device keeps up, or still not kept up with.
//!
//! A state, not news: it needs nothing of the person and lasts as long as
//! its cause, so no app says it in a notice over the picture. (On an
//! iPhone, a card across the top third of the picture saying the
//! connection is slow covers the browser being typed in, beside a pill
//! reading 31 ms, while the link carries 10 Mb/s of a 20 Mb/s picture.)
//! Each app draws a mark beside the Session Bar's Meter (on the folded pill of a
//! phone or a tablet too) and, on a desktop, where the bar goes away, a
//! chip at the picture's top right corner. As the state begins, its label
//! shows beside the mark for [`state_cue_ms`]; its words show on a tap
//! (the open bar) or under the pointer (brand/README.md, "Picture
//! State").
//!
//! The words name the real cause: how much the connection carries (not
//! "slow": its delay may be fine), this device or another that couldn't
//! show every frame (not the connection), or this device skipping ahead.

use pace_protocol::control::RateState;
use std::{
    collections::HashSet,
    sync::Mutex,
    time::{Duration, Instant},
};

/// How long a state's label shows beside its mark as it begins, in
/// milliseconds: then only the mark, until the state ends. On a phone or
/// a tablet the pill comes back from rest for as long.
#[uniffi::export]
pub fn state_cue_ms() -> u32 {
    5_000
}

/// A state stays this long after its cause ends, so a link that flaps
/// (a train of reports either side of a limit) does not flash the mark.
const LINGER: Duration = Duration::from_secs(5);

/// Why the picture is less than it could be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum PictureCause {
    /// Turned down to fit a connection that carries less than the
    /// picture: this device's, or with `held_by`, another device's.
    Connection,
    /// Turned down so a decoder keeps up: this device's, or with
    /// `held_by`, another device's. The connection is not the cause.
    Decoder,
    /// Turned down so the computer's own encoder keeps up. Neither the
    /// connection nor any device viewing is the cause.
    Encoder,
    /// This device still can't keep up with the picture turned down for
    /// it, and skips ahead.
    Behind,
}

/// Bits a pixel under which a moving picture starts to look soft, in
/// HEVC: 1080p at 60 frames a second on 10 Mb/s, at 120 on 20.
const SOFT_BITS: f64 = 0.08;

/// Whether what the host says of its rate is anything a person could see.
/// It says "reduced" of every bitrate held a tenth under its ceiling, which
/// is right for its pacer and wrong for a person: Games on Wi-Fi that
/// carries 50 of its 80 Mb/s looks the same as on a cable, and a mark that
/// says "Lower Quality" all evening is noise that hides the evening it is
/// true. So a connection's limit shows once it costs frames or size, or
/// leaves under half the bits `asked` and few for the pixels it draws. A
/// limit of a decoder's or an encoder's always costs frames or size.
pub(crate) fn shows(rate: &RateState, agreed_fps: u32, asked_kbps: u32, size: (u32, u32)) -> bool {
    if !rate.reduced {
        return false;
    }
    if rate.decoder || rate.encoder || rate.scale_percent < 100 || rate.fps < agreed_fps {
        return true;
    }
    let pixels = f64::from(size.0) * f64::from(size.1) * f64::from(rate.fps.max(1));
    let bits = f64::from(rate.target_kbps) * 1000.0;
    rate.target_kbps < asked_kbps / 2 && bits < SOFT_BITS * pixels
}

/// The picture's state, while it is less than it could be.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PictureState {
    pub cause: PictureCause,
    /// Another device whose connection or decoder sets the picture for
    /// every device; empty when it is this device's own.
    pub held_by: String,
    /// The mark's words, as a status: "Lower Quality", "Can't Keep Up".
    pub label: String,
    /// What happened, and why: the explanation's first line.
    pub title: String,
    /// What it means now, with its numbers, and what comes next.
    pub detail: String,
    /// Show the label beside the mark now, for [`state_cue_ms`]: the
    /// state just began, the first time for this computer and cause while
    /// the app runs. A link that flaps, a reconnect or a fold do not cue
    /// it again; the mark stays as long as the state.
    pub cue: bool,
}

/// The states cued while the app runs: the computer, the cause, and
/// whether another device held it.
static CUED: Mutex<Option<HashSet<(String, PictureCause, bool)>>> = Mutex::new(None);

/// A session's last state, kept through [`LINGER`].
#[derive(Default)]
pub(crate) struct Kept {
    last: Option<Found>,
    until: Option<Instant>,
}

/// A state as found, before its words.
#[derive(Debug, Clone, PartialEq)]
struct Found {
    cause: PictureCause,
    held_by: String,
    rate: Option<RateState>,
}

impl Kept {
    /// The state now: what `rate`, `held_by` and `behind` say, or the
    /// last one while it lingers.
    fn now(
        &mut self,
        rate: Option<RateState>,
        held_by: Option<&str>,
        behind: bool,
        now: Instant,
    ) -> Option<Found> {
        let held_by = held_by.map(str::trim).unwrap_or_default().to_owned();
        let found = if behind {
            Some(Found {
                cause: PictureCause::Behind,
                held_by: String::new(),
                rate,
            })
        } else {
            rate.filter(|r| r.reduced).map(|r| Found {
                cause: if r.decoder {
                    PictureCause::Decoder
                } else if r.encoder {
                    PictureCause::Encoder
                } else {
                    PictureCause::Connection
                },
                // The computer's own limit is nobody's in particular.
                held_by: if r.encoder && !r.decoder {
                    String::new()
                } else {
                    held_by
                },
                rate: Some(r),
            })
        };
        match found {
            Some(found) => {
                self.last = Some(found.clone());
                self.until = Some(now + LINGER);
                Some(found)
            }
            None if self.until.is_some_and(|until| now < until) => self.last.clone(),
            None => {
                self.last = None;
                self.until = None;
                None
            }
        }
    }
}

/// The picture's state for a session, from what the host last said of
/// its rate (`rate`, `held_by`), whether this device is still behind,
/// and the frame rate agreed at connect. `computer` is the computer's
/// name as the app shows it; `device`, this device's word ("iPhone",
/// "device").
pub(crate) fn state(
    kept: &Mutex<Kept>,
    rate: Option<RateState>,
    held_by: Option<&str>,
    behind: bool,
    agreed_fps: u32,
    computer: &str,
    device: &str,
) -> Option<PictureState> {
    let found = kept.lock().unwrap_or_else(|e| e.into_inner()).now(
        rate,
        held_by,
        behind,
        Instant::now(),
    )?;
    let computer = pace_protocol::text::shown(computer).into_owned();
    let held = pace_protocol::text::shown(&found.held_by).into_owned();
    let cue = CUED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashSet::new)
        .insert((computer.clone(), found.cause, !held.is_empty()));
    let (label, title, detail) = words(
        found.cause,
        &computer,
        device,
        &held,
        found.rate,
        agreed_fps,
    );
    Some(PictureState {
        cause: found.cause,
        held_by: held,
        label,
        title,
        detail,
        cue,
    })
}

/// The mark's label, the title and the detail for a cause.
fn words(
    cause: PictureCause,
    computer: &str,
    device: &str,
    held_by: &str,
    rate: Option<RateState>,
    agreed_fps: u32,
) -> (String, String, String) {
    let device = device.trim();
    let device = if device.is_empty() { "device" } else { device };
    let lower = "Lower Quality".to_owned();
    // What was turned down besides the bits: the frame rate below the one
    // agreed, and the size.
    let fps = rate.map_or(0, |r| r.fps);
    let scale = rate.map_or(100, |r| r.scale_percent);
    let slower = fps > 0 && (agreed_fps == 0 || fps < agreed_fps);
    let at = match (slower, scale < 100) {
        (true, true) => format!("{fps} fps at {scale}% size"),
        (true, false) => format!("{fps} fps"),
        (false, true) => format!("{scale}% size"),
        (false, false) => String::new(),
    };
    let carries = rate
        .map(|r| crate::keeping_up::bitrate(r.target_kbps))
        .unwrap_or_default();
    match (cause, held_by.is_empty()) {
        (PictureCause::Encoder, _) => (
            lower,
            format!("{computer}'s picture is turned down so {computer} keeps up."),
            format!(
                "{computer} couldn't encode every frame in time, so it makes {}. More comes \
                 back once it keeps up.",
                if at.is_empty() {
                    "fewer frames".to_owned()
                } else {
                    at
                }
            ),
        ),
        (PictureCause::Behind, _) => (
            "Can't Keep Up".into(),
            format!("This {device} can't keep up with {computer}'s picture."),
            "It skips ahead to stay current. Closing other apps may help.".into(),
        ),
        (PictureCause::Connection, true) => (
            lower,
            format!("{computer}'s picture is turned down to fit the connection."),
            format!(
                "The connection carries about {carries}, so the picture is less sharp{}. It \
                 comes back as the connection carries more.",
                if at.is_empty() {
                    String::new()
                } else {
                    format!(", at {at}")
                }
            ),
        ),
        (PictureCause::Connection, false) => (
            lower,
            format!("{computer}'s picture is turned down to fit {held_by}'s connection."),
            format!(
                "Every device sees the same picture, so the connection that carries least sets \
                 it: about {carries}{}. It comes back as {held_by}'s connection carries more.",
                if at.is_empty() {
                    String::new()
                } else {
                    format!(", at {at}")
                }
            ),
        ),
        (PictureCause::Decoder, true) => (
            lower,
            format!("{computer}'s picture is turned down so this {device} keeps up."),
            format!(
                "This {device} couldn't show every frame, so it gets {}. More comes back once it \
                 keeps up.",
                if at.is_empty() {
                    "fewer frames".to_owned()
                } else {
                    at
                }
            ),
        ),
        (PictureCause::Decoder, false) => (
            lower,
            format!("{computer}'s picture is turned down so {held_by} keeps up."),
            format!(
                "Every device sees the same picture, and {held_by} couldn't show every frame, so \
                 it's sent {}. More comes back once {held_by} keeps up.",
                if at.is_empty() {
                    "fewer frames".to_owned()
                } else {
                    at
                }
            ),
        ),
    }
}
