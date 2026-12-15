//! Choosing an encoder: one mechanism for every platform.
//!
//! The platform lists its candidates in order (`super::candidates`): each
//! is a way of encoding (`Kind`) on a device. `open` walks the list. A
//! hardware candidate is opened and then **tried**: real frames go through
//! it, and what comes back is checked for everything a session relies on
//! (a keyframe when asked, parameter sets in front of it, a frame out for
//! every frame in, a new bitrate with no keyframe). One that passes is
//! used, and remembered as proven so the next session does not repeat the
//! trial. One that fails is **passed over**, with the reason, and
//! remembered as failed for a while so a broken driver is not tried again
//! for every viewer. Software is last and is not tried: it is what the
//! host ran on before any of this, and what it must never do worse than.
//!
//! Every attempt is kept in a `Report`, which the session logs in one
//! line and `doctor` and `bench` print in full, so a person can tell
//! which encoder was tried, why it was passed over and which is in use.
//!
//! During a session the encoder stays the one that was chosen
//! (`crate::session`): if it fails there, it is marked failed here and the
//! viewer is made to connect again, which runs this choice afresh.

use super::{Encoder, EncoderConfig, Format, nal::Contents};
use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::{Duration, Instant},
};

/// A way of encoding. Every system knows every name, so the reports and
/// the Windows service's helper speak one language; each builds only its
/// own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[allow(dead_code, reason = "each system constructs only the kinds it builds")]
pub enum Kind {
    /// NVIDIA's own API.
    Nvenc,
    /// AMD's own API, the Advanced Media Framework (Windows).
    Amf,
    /// Intel's encoder, reached through Media Foundation's hardware
    /// transform (Windows).
    QuickSync,
    /// Another vendor's Media Foundation hardware transform, or the same
    /// vendor's as the second way in when its own API fails (Windows).
    MediaFoundation,
    /// Microsoft's H.264 encoder on the CPU, through Media Foundation.
    /// Never chosen by itself: it exists so the Media Foundation path can
    /// be run on a computer with no GPU encoder (Windows).
    MediaFoundationSoftware,
    /// VA-API: AMD and Intel on Linux.
    Vaapi,
    /// Apple's media engine.
    VideoToolbox,
    /// A test build's stand-in for a GPU's AV1 encoder (`standin_av1`).
    #[cfg(feature = "standin-av1")]
    StandInAv1,
    /// Cisco's OpenH264 on the CPU.
    Software,
}

impl Kind {
    /// Whether this is tried before it is trusted, and watched
    /// afterwards: everything but OpenH264, which is what the host ran on
    /// before there was anything else.
    pub fn tried(self) -> bool {
        self != Self::Software
    }

    /// Whether it runs on a GPU or media engine rather than the CPU.
    pub fn hardware(self) -> bool {
        !matches!(self, Self::Software | Self::MediaFoundationSoftware)
    }

    /// The name people know it by.
    pub fn label(self) -> &'static str {
        match self {
            Self::Nvenc => "NVIDIA NVENC",
            Self::Amf => "AMD AMF",
            Self::QuickSync => "Intel Quick Sync",
            Self::MediaFoundation => "Media Foundation",
            Self::MediaFoundationSoftware => "Microsoft H.264 (software)",
            Self::Vaapi => "VA-API",
            Self::VideoToolbox => "Apple VideoToolbox",
            #[cfg(feature = "standin-av1")]
            Self::StandInAv1 => "stand-in AV1 (test build)",
            Self::Software => "OpenH264 (software)",
        }
    }
}

/// The GPU a candidate encodes on. Empty for encoders that have no choice
/// of one (software, a Mac's media engine, NVENC on Linux).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize)]
pub struct Device {
    /// What tells it from the computer's other GPUs: the adapter's LUID
    /// on Windows, the render node's number on Linux.
    pub id: u64,
    /// Its name as the system gives it, such as "NVIDIA GeForce RTX 3060".
    pub name: String,
    /// The PCI vendor: 0x10de NVIDIA, 0x1002 AMD, 0x8086 Intel.
    pub vendor: u32,
    /// The driver's version, where the system says.
    pub driver: String,
}

/// One candidate: a way of encoding, on a device.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Pick {
    pub kind: Kind,
    pub device: Device,
}

impl Pick {
    pub fn new(kind: Kind) -> Self {
        Pick {
            kind,
            device: Device::default(),
        }
    }

    /// "NVIDIA NVENC on GeForce RTX 3060": the encoder as a viewer's
    /// Statistics shows it, the maker's name said once.
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    pub fn short(&self) -> String {
        let label = self.kind.label();
        let gpu = self.device.name.as_str();
        let maker = label.split(' ').next().unwrap_or_default();
        let gpu = [format!("{maker} "), format!("{maker}(R) ")]
            .iter()
            .find_map(|prefix| gpu.strip_prefix(prefix.as_str()))
            .unwrap_or(gpu);
        if gpu.is_empty() {
            label.to_owned()
        } else {
            format!("{label} on {gpu}")
        }
    }

    /// "NVIDIA NVENC on NVIDIA GeForce RTX 3060 (driver 32.0.15.6094)":
    /// the encoder as a report names it, with what ran it.
    pub fn name(&self) -> String {
        let d = &self.device;
        match (d.name.is_empty(), d.driver.is_empty()) {
            (true, _) => self.kind.label().to_owned(),
            (false, true) => format!("{} on {}", self.kind.label(), d.name),
            (false, false) => format!("{} on {} (driver {})", self.kind.label(), d.name, d.driver),
        }
    }
}

/// What a trial measured.
#[derive(Debug, Clone, Copy, Default)]
pub struct Trial {
    /// Opening the encoder, in milliseconds.
    pub open_ms: f32,
    /// The first frame, a keyframe, through it. Zero when the trial was
    /// not repeated because this encoder had passed one in this process.
    pub first_frame_ms: f32,
    /// A later frame through it.
    pub frame_ms: f32,
}

/// How one candidate fared.
#[derive(Debug, Clone)]
pub enum Outcome {
    /// It is the encoder in use.
    Used,
    /// It was tried now and passed over: why.
    Passed(String),
    /// It failed earlier and is not tried again yet: why, and how long
    /// until it is.
    Remembered { why: String, retry_in: Duration },
}

#[derive(Debug, Clone)]
pub struct Attempt {
    pub pick: Pick,
    pub format: Format,
    pub outcome: Outcome,
}

fn minutes(d: Duration) -> String {
    match d.as_secs().div_ceil(60) {
        0 | 1 => "a minute".to_owned(),
        m if m < 120 => format!("{m} minutes"),
        m => format!("{} hours", m / 60),
    }
}

/// Every candidate that was looked at for one choice, in order.
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub attempts: Vec<Attempt>,
}

impl Report {
    /// What was passed over and why, each candidate once: one that gave
    /// the same reason for several formats names them together.
    fn passed(&self) -> Vec<String> {
        let mut grouped: Vec<(String, String, Vec<Format>)> = Vec::new();
        for a in &self.attempts {
            let why = match &a.outcome {
                Outcome::Used => continue,
                Outcome::Passed(why) => why.clone(),
                Outcome::Remembered { why, retry_in } => format!(
                    "it failed earlier: {why}; tried again in {}",
                    minutes(*retry_in)
                ),
            };
            let name = a.pick.name();
            match grouped.iter_mut().find(|(n, w, _)| *n == name && *w == why) {
                Some((.., formats)) => {
                    if !formats.contains(&a.format) {
                        formats.push(a.format);
                    }
                }
                None => grouped.push((name, why, vec![a.format])),
            }
        }
        grouped
            .into_iter()
            .map(|(name, why, formats)| {
                let formats: Vec<String> = formats.iter().map(ToString::to_string).collect();
                format!("{name} for {}: passed over ({why})", formats.join(" and "))
            })
            .collect()
    }

    /// One line for the log: what is in use, then what was tried first
    /// and passed over.
    pub fn line(&self) -> String {
        let used = match self
            .attempts
            .iter()
            .find(|a| matches!(a.outcome, Outcome::Used))
        {
            Some(a) => format!("encoding {} with {}", a.format, a.pick.name()),
            None => "no encoder would start".to_owned(),
        };
        let passed = self.passed();
        if passed.is_empty() {
            used
        } else {
            format!("{used}. Tried first: {}", passed.join("; "))
        }
    }

    /// The reasons alone, for an error.
    pub fn reasons(&self) -> String {
        self.passed().join("; ")
    }

    pub fn extend(&mut self, other: Report) {
        self.attempts.extend(other.attempts);
    }
}

/// A failure is remembered this long the first time, and twice as long
/// each time after, up to a day: a driver that breaks again and again is
/// tried less and less often, and one that was only busy comes back soon.
const REMEMBER: Duration = Duration::from_secs(600);
const REMEMBER_MOST: Duration = Duration::from_secs(24 * 3600);

struct Failure {
    why: String,
    when: Instant,
    strikes: u32,
}

impl Failure {
    fn lasts(&self) -> Duration {
        REMEMBER
            .saturating_mul(1 << (self.strikes.saturating_sub(1)).min(8))
            .min(REMEMBER_MOST)
    }
}

/// A candidate for one format, or for every format (`None`).
type Key = (Kind, u64, Option<Format>);

#[derive(Default)]
struct Health {
    failed: HashMap<Key, Failure>,
    proven: HashSet<Key>,
}

static HEALTH: Mutex<Option<Health>> = Mutex::new(None);

fn health<T>(f: impl FnOnce(&mut Health) -> T) -> T {
    let mut guard = HEALTH.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(Health::default))
}

/// Marks a candidate failed: for `format`, or for every format when it
/// failed in the middle of a session, where the device is in doubt rather
/// than one of its settings.
pub fn fail(pick: &Pick, format: Option<Format>, why: &str) {
    health(|h| {
        let key = (pick.kind, pick.device.id, format);
        h.proven.retain(|k| !(k.0 == key.0 && k.1 == key.1));
        let strikes = h.failed.get(&key).map_or(0, |f| f.strikes) + 1;
        h.failed.insert(
            key,
            Failure {
                why: why.to_owned(),
                when: Instant::now(),
                strikes,
            },
        );
    });
}

/// Why and for how much longer a candidate is passed over, if it is.
pub fn failed(pick: &Pick, format: Format) -> Option<(String, Duration)> {
    health(|h| {
        [Some(format), None].into_iter().find_map(|f| {
            let failure = h.failed.get(&(pick.kind, pick.device.id, f))?;
            let left = failure.lasts().checked_sub(failure.when.elapsed())?;
            Some((failure.why.clone(), left))
        })
    })
}

fn proven(pick: &Pick, format: Format) -> bool {
    health(|h| {
        h.proven
            .contains(&(pick.kind, pick.device.id, Some(format)))
    })
}

fn prove(pick: &Pick, format: Format) {
    health(|h| {
        let key = (pick.kind, pick.device.id, Some(format));
        // The strikes stay: a driver that fails every tenth session is
        // still one to be wary of.
        h.proven.insert(key);
    });
}

/// How a candidate is opened: every time (`doctor` and `bench`, which are
/// asked what works now), or as a session does, skipping what failed
/// lately and the trial of what has passed one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Session,
    /// As a session does, beside an encoder that goes on meanwhile: one
    /// that will not start says only that there was no room for both, and
    /// is not remembered as failed.
    Beside,
    Afresh,
}

/// Opens the first candidate that makes `config.format` and passes its
/// trial. `explicit` is a choice the owner made by name: nothing is
/// skipped for having failed earlier.
pub fn open(
    picks: &[Pick],
    config: EncoderConfig,
    link: &super::Link,
    mode: Mode,
    explicit: bool,
) -> (Option<Encoder>, Report) {
    let mut report = Report::default();
    for pick in picks {
        let mut attempt = |outcome| {
            report.attempts.push(Attempt {
                pick: pick.clone(),
                format: config.format,
                outcome,
            });
        };
        if let Err(why) = super::supports(pick, config.format) {
            // A GPU's encoder that cannot make the format says why; that
            // software makes H.264 only needs no saying.
            if pick.kind.tried() {
                attempt(Outcome::Passed(why));
            }
            continue;
        }
        if mode != Mode::Afresh
            && !explicit
            && pick.kind.tried()
            && let Some((why, retry_in)) = failed(pick, config.format)
        {
            attempt(Outcome::Remembered { why, retry_in });
            continue;
        }
        match open_one(pick, config, link, mode) {
            Ok((encoder, _)) => {
                attempt(Outcome::Used);
                return (Some(encoder), report);
            }
            Err(e) => {
                // A GPU's encoder that would not start on a card nearly
                // out of memory says so: its own error rarely does.
                let full = pick.kind.tried().then(crate::vram::nearly_full).flatten();
                let why = match full {
                    Some(full) => format!("{e:#}; {full}"),
                    None => format!("{e:#}"),
                };
                if pick.kind.tried()
                    && mode != Mode::Beside
                    && !refused_size(pick, config, link, mode)
                {
                    fail(pick, Some(config.format), &why);
                }
                attempt(Outcome::Passed(why));
            }
        }
    }
    (None, report)
}

/// Whether an encoder that would not start at a size fitted to a viewer's
/// screen starts at the screen's own size: then the size chosen for the
/// viewer was refused, not the encoder failing, and it is not passed over
/// for other sessions.
fn refused_size(pick: &Pick, config: EncoderConfig, link: &super::Link, mode: Mode) -> bool {
    let Some(source) = config.scaled_from() else {
        return false;
    };
    let whole = EncoderConfig {
        width: source.0,
        height: source.1,
        source: None,
        ..config
    };
    let opens = open_one(pick, whole, link, mode).is_ok();
    if opens {
        tracing::info!(
            "{} would not start at {}x{}, fitted to the viewer's screen, but does at the \
             screen's own size, {}x{}",
            pick.name(),
            config.width,
            config.height,
            source.0,
            source.1
        );
    }
    opens
}

/// Opens one candidate and, for hardware that has not passed a trial in
/// this process, tries it.
pub fn open_one(
    pick: &Pick,
    config: EncoderConfig,
    link: &super::Link,
    mode: Mode,
) -> anyhow::Result<(Encoder, Trial)> {
    let started = Instant::now();
    let mut encoder = super::open_pick(pick, config, link)?;
    let mut trial = Trial {
        open_ms: started.elapsed().as_secs_f32() * 1000.0,
        ..Trial::default()
    };
    if pick.kind.tried() && (mode == Mode::Afresh || !proven(pick, config.format)) {
        try_out(&mut encoder, config, &mut trial)?;
        prove(pick, config.format);
    }
    Ok((encoder, trial))
}

/// The longest a trial frame may take. Hardware returns a frame in a few
/// milliseconds; one that takes this long is holding frames back, or
/// waiting for something that will not come.
const TRIAL_FRAME: Duration = Duration::from_millis(1500);

/// Puts real frames through a freshly opened encoder and checks what a
/// session relies on. The frames are thrown away: a session starts with a
/// keyframe of its own.
fn try_out(encoder: &mut Encoder, config: EncoderConfig, trial: &mut Trial) -> anyhow::Result<()> {
    use anyhow::{bail, ensure};
    let codec = config.format.codec;
    // An encoder that reads the screen where the capture keeps it has the
    // real picture already. One that is handed pixels gets a picture with
    // detail in it: a flat one would hide a frame that codes nothing. It
    // is handed what a session hands it, the source's size, which it
    // scales down when that is larger.
    if !encoder.direct() {
        let (width, height) = config
            .scaled_from()
            .unwrap_or((config.width, config.height));
        let (w, h) = (width as usize, height as usize);
        let mut pixels = vec![0u8; w * h * 4];
        for (i, px) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (i % w, i / w);
            *px = [
                (x * 255 / w) as u8,
                (y * 255 / h) as u8,
                ((x ^ y) & 0xff) as u8,
                0,
            ];
        }
        let whole = super::Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        encoder.upload(&pixels, w * 4, whole)?;
    }

    let started = Instant::now();
    let first = encoder.encode(true)?;
    let took = started.elapsed();
    trial.first_frame_ms = took.as_secs_f32() * 1000.0;
    ensure!(
        !first.data.is_empty(),
        "it returned nothing for the first frame: it holds frames back, which a live stream \
         cannot wait for"
    );
    ensure!(first.keyframe, "its first frame was not marked a keyframe");
    let contents = Contents::of(codec, first.data);
    ensure!(
        contents.idr,
        "its first frame holds no picture a decoder can start from (no IDR slice in {} bytes)",
        first.data.len()
    );
    ensure!(
        contents.parameter_sets(),
        "its keyframe came without the parameter sets a viewer needs to start from it"
    );
    ensure!(
        took < TRIAL_FRAME,
        "its first frame took {:.1} s",
        took.as_secs_f32()
    );

    let started = Instant::now();
    let second = encoder.encode(false)?;
    trial.frame_ms = started.elapsed().as_secs_f32() * 1000.0;
    if second.keyframe && !second.data.is_empty() {
        bail!("it made a keyframe nobody asked for: every frame would cost a keyframe's bits");
    }
    ensure!(
        started.elapsed() < TRIAL_FRAME,
        "a frame took {:.1} s",
        started.elapsed().as_secs_f32()
    );

    // The rate controller changes the bitrate many times a minute, and a
    // keyframe each time would undo what it is for.
    let other = (config.bitrate_kbps / 2).max(50);
    encoder
        .set_bitrate(other)
        .map_err(|e| e.context("it cannot change its bitrate while running"))?;
    let third = encoder.encode(false)?;
    if third.keyframe && !third.data.is_empty() {
        bail!("it answers a new bitrate with a keyframe");
    }
    encoder
        .set_bitrate(config.bitrate_kbps)
        .map_err(|e| e.context("it cannot change its bitrate while running"))?;

    // Loss recovery asks for a keyframe and must get one. Rate control may
    // drop the frames that come soon after a keyframe, a forced one
    // included, to pay for it: VideoToolbox's low-latency mode does at a
    // few megabits a second, on a detailed screen. A session asks again
    // with every frame until one comes (`picture::frames`), so the trial
    // does too, as far as the session's own watch would wait.
    let started = Instant::now();
    let mut dropped = 0;
    let asked = loop {
        let asked = encoder.encode(true)?;
        if !asked.data.is_empty() || dropped + 1 >= EMPTY_MOST || started.elapsed() >= TRIAL_FRAME {
            break asked;
        }
        dropped += 1;
    };
    if dropped > 0 {
        tracing::debug!("the keyframe asked for came after {dropped} dropped frames");
    }
    ensure!(
        !asked.data.is_empty(),
        "it dropped every frame when asked for a keyframe, {} in a row",
        dropped + 1
    );
    ensure!(
        asked.keyframe,
        "it did not make a keyframe when asked for one"
    );
    ensure!(
        started.elapsed() < TRIAL_FRAME,
        "the keyframe asked for took {:.1} s",
        started.elapsed().as_secs_f32()
    );
    let contents = Contents::of(codec, asked.data);
    ensure!(
        contents.idr && contents.parameter_sets(),
        "the keyframe it made when asked came without {}",
        if contents.idr {
            "its parameter sets"
        } else {
            "an IDR picture"
        }
    );
    Ok(())
}

/// What the capture thread watches an encoder for once a session runs:
/// frames that never come out, and keyframes that never come when asked.
/// An error from the encoder needs no counting.
#[derive(Default)]
pub struct Watch {
    empty: u32,
    unanswered: u32,
}

/// A hardware encoder that returns nothing this many frames in a row has
/// stopped: about a second at 60 frames a second.
const EMPTY_MOST: u32 = 60;
/// And one asked for a keyframe this many frames in a row without making
/// one is not going to.
const UNANSWERED_MOST: u32 = 30;

impl Watch {
    /// Takes one frame's outcome. Returns what is wrong, once it is clear
    /// that something is.
    pub fn frame(&mut self, empty: bool, asked_key: bool, keyframe: bool) -> Option<String> {
        self.empty = if empty { self.empty + 1 } else { 0 };
        self.unanswered = if asked_key && !keyframe && !empty {
            self.unanswered + 1
        } else if !empty {
            0
        } else {
            self.unanswered
        };
        if self.empty >= EMPTY_MOST {
            return Some(format!(
                "it returned nothing for {} frames in a row",
                self.empty
            ));
        }
        if self.unanswered >= UNANSWERED_MOST {
            return Some(format!(
                "it was asked for a keyframe {} frames in a row and made none",
                self.unanswered
            ));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pace_protocol::control::{Chroma, Codec};

    /// The decision this module exists for, which nothing here can show on
    /// real hardware: a candidate that failed is passed over until its
    /// time is up, a failure in the middle of a session passes over every
    /// format on that device, and other devices are untouched.
    #[test]
    fn a_failed_encoder_is_passed_over_and_others_are_not() {
        let h264 = Format::new(Codec::H264, Chroma::Yuv420);
        let hevc = Format::new(Codec::Hevc, Chroma::Yuv420);
        let on = |id| Pick {
            kind: Kind::Amf,
            device: Device {
                id,
                ..Device::default()
            },
        };
        let (first, second) = (on(0xfeed_0001), on(0xfeed_0002));
        assert!(failed(&first, hevc).is_none());

        fail(&first, Some(hevc), "it would not open");
        let (why, left) = failed(&first, hevc).expect("remembered");
        assert_eq!(why, "it would not open");
        assert!(left <= REMEMBER && left > REMEMBER - Duration::from_secs(5));
        assert!(
            failed(&first, h264).is_none(),
            "its other format still stands"
        );
        assert!(failed(&second, hevc).is_none(), "and so does the other GPU");

        // In the middle of a session: the device, whatever the format.
        prove(&first, h264);
        fail(&first, None, "it stopped");
        assert!(failed(&first, h264).is_some());
        assert!(!proven(&first, h264), "and it must pass a trial again");

        // Each failure is remembered longer than the last.
        fail(&first, Some(hevc), "again");
        assert!(failed(&first, hevc).expect("remembered").1 > REMEMBER);
    }
}
