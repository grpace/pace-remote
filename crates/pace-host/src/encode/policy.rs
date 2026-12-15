//! Which format a session streams, and when it changes.
//!
//! One rule first: **a path that is hardware at both ends beats any path
//! that is not.** Among those, the link decides:
//!
//! - **A link with bits to spare** gets 4:4:4 where both ends have it in
//!   hardware: it is what keeps colored text sharp, and it buys nothing
//!   below about 8 Mb/s at 1080p (`docs/performance.md`, "Findings").
//! - **Any other link** gets the codec that saves the most bits: AV1, then
//!   HEVC, then H.264, in 4:2:0.
//!
//! Where one end has only software, the viewer's own order stands: it
//! lists first what is cheapest for it to decode. A person's setting
//! (`codec`, `chroma`) narrows all of this and is never overruled.
//!
//! The choice is made when a session starts and looked at again as the
//! rate controller learns the path ([`Switcher`]). Changing format costs a
//! keyframe, so it takes a large and lasting change: two thresholds apart,
//! held for [`DWELL`], and no sooner than [`COOLDOWN`] after the last.

use super::ChromaChoice;
use pace_protocol::control::{Chroma, Codec, Format, choose_formats};
use std::time::{Duration, Instant};

/// Bits per pixel at which a link counts as having bits to spare, and below
/// which it stops: 12.4 and 8.7 Mb/s at 1080p60. Measured, 4:4:4's chroma
/// gain is 14 dB at 20 Mb/s, 5 dB at 8 and none at 2.
const RICH_FROM_BPP: f64 = 0.10;
const RICH_UNTIL_BPP: f64 = 0.07;
/// More loss than this and bits are better spent on parity.
const LOSSY: f32 = 0.05;
/// Frame rates past this do not need proportionally more bits: successive
/// pictures differ less.
const BPP_FPS_MOST: u32 = 60;

/// How long a new reading of the link must last before the format follows.
pub const DWELL: Duration = Duration::from_secs(5);
/// The least time between two changes of format.
pub const COOLDOWN: Duration = Duration::from_secs(20);

/// What the link allows, as far as the format is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    /// Bits are what is short: the codec that saves the most.
    Tight,
    /// Bits to spare: 4:4:4 where it can be had.
    Rich,
}

/// One reading of the link.
#[derive(Debug, Clone, Copy)]
pub struct Sample {
    pub kbps: u32,
    pub pixels: u64,
    pub fps: u32,
    pub loss: f32,
    pub metered: bool,
}

impl Band {
    /// The band for `sample`, given the one it is in now: the thresholds
    /// differ by direction, so a link near one does not flap.
    pub fn of(sample: Sample, now: Band) -> Band {
        if sample.metered || sample.loss >= LOSSY {
            return Band::Tight;
        }
        let per_second = sample.pixels as f64 * sample.fps.clamp(1, BPP_FPS_MOST) as f64;
        let bpp = sample.kbps as f64 * 1000.0 / per_second.max(1.0);
        let from = if now == Band::Rich {
            RICH_UNTIL_BPP
        } else {
            RICH_FROM_BPP
        };
        if bpp >= from { Band::Rich } else { Band::Tight }
    }
}

/// What the two ends can do, and what the owner asked for.
#[derive(Debug, Clone)]
pub struct Ends {
    /// The viewer's codecs, in its order, and those it takes in 4:4:4.
    pub offered: Vec<Codec>,
    pub offered_444: Vec<Codec>,
    /// Those it decodes on its GPU or media engine.
    pub decoded_hw: Vec<Codec>,
    /// What this host encodes, and what of that on a GPU or media engine.
    pub encodable: Vec<Format>,
    pub encoded_hw: Vec<Format>,
    /// The owner's `codec` setting.
    pub only: Option<Codec>,
    /// A viewer's Video Codec setting (`Hello::codec_asked`), where every
    /// viewer these ends are for decodes it and this host makes it
    /// ([`Ends::asking`]). The owner's `only` comes first.
    pub asked: Option<Codec>,
    /// The owner's `chroma` setting.
    pub chroma: ChromaChoice,
    /// H.264 goes first whatever the link (`super::h264_first`).
    pub h264_first: bool,
    /// The picture is sent at more than 60 frames a second (motion asked
    /// for first, a 1080p picture): 4:4:4 is not chosen by itself then. Its
    /// sharper colored text barely shows in motion on a phone's screen, and
    /// it costs encode time and bits the frames need.
    pub motion: bool,
}

impl Ends {
    fn hardware(&self, format: Format) -> bool {
        self.encoded_hw.contains(&format) && self.decoded_hw.contains(&format.codec)
    }

    /// These ends narrowed to the first of `asks` (the viewers' Video
    /// Codec settings, longest here first) that every viewer they are for
    /// decodes and this host makes. An ask that cannot be had narrows
    /// nothing: those viewers then get what they all decode, and are told
    /// why (`Picture::codec_note`).
    pub fn asking(mut self, asks: impl IntoIterator<Item = Codec>) -> Self {
        if self.only.is_some() {
            return self;
        }
        for codec in asks {
            let narrowed = Self {
                asked: Some(codec),
                ..self.clone()
            };
            if !rank(&narrowed, Band::Tight).is_empty() {
                self = narrowed;
                break;
            }
        }
        self
    }
}

/// How many bits a codec saves, best first.
fn compression(codec: Codec) -> u8 {
    match codec {
        Codec::Av1 => 0,
        Codec::Hevc => 1,
        Codec::H264 => 2,
    }
}

/// Every format the two ends share, best first for `band`. Empty when they
/// share none.
pub fn rank(ends: &Ends, band: Band) -> Vec<Format> {
    let mut formats = choose_formats(
        &ends.offered,
        &ends.offered_444,
        &ends.encodable,
        ends.only.or(ends.asked),
        ends.chroma != ChromaChoice::Yuv420,
    );
    let wants_444 = match ends.chroma {
        ChromaChoice::Yuv444 => true,
        ChromaChoice::Yuv420 => false,
        ChromaChoice::Auto => band == Band::Rich && !ends.motion,
    };
    // A stable sort: what it leaves equal stays in the viewer's order.
    formats.sort_by_key(|&f| {
        let full = f.chroma == Chroma::Yuv444;
        if ends.hardware(f) {
            (0, full != wants_444, compression(f.codec))
        } else {
            // Software at one end: 4:4:4 only when asked for by name.
            let tier = if ends.encoded_hw.contains(&f) { 1 } else { 2 };
            (tier, full != (ends.chroma == ChromaChoice::Yuv444), 0)
        }
    });
    if ends.h264_first {
        formats.sort_by_key(|f| *f != Format::H264_420);
    }
    formats
}

/// Why `format` was chosen, in words for the log.
pub fn why(ends: &Ends, format: Format, band: Band, kbps: Option<u32>) -> String {
    let link = kbps.map_or("a link not measured yet".to_owned(), |kbps| {
        format!("a link at {:.1} Mb/s", kbps as f64 / 1000.0)
    });
    if ends.only == Some(format.codec) {
        return format!("the host's codec setting asks for {}", format.codec.label());
    }
    if ends.asked == Some(format.codec) {
        return format!(
            "the viewer's Video Codec setting asks for {}",
            format.codec.label()
        );
    }
    if ends.offered.len() == 1 {
        return format!(
            "{} is the only codec the viewer offers",
            format.codec.label()
        );
    }
    if ends.h264_first && format == Format::H264_420 {
        return "this Mac scales its picture, and the viewer's decoder does not show scaled HEVC"
            .to_owned();
    }
    if !ends.encoded_hw.contains(&format) {
        return "this host has only a software encoder for the formats the viewer takes".to_owned();
    }
    if !ends.decoded_hw.contains(&format.codec) {
        return format!(
            "the viewer decodes on its CPU here, and {} is the first it asks for",
            format.codec.label()
        );
    }
    if format.chroma == Chroma::Yuv444 {
        return if ends.chroma == ChromaChoice::Yuv444 {
            "both ends do it in hardware, and the host's chroma setting asks for 4:4:4".to_owned()
        } else {
            format!("both ends do it in hardware, and {link} has bits to spare for sharp text")
        };
    }
    let saves = match band {
        Band::Tight => format!("the fewest bits for {link}"),
        Band::Rich => format!("the fewest bits, with no 4:4:4 in hardware at both ends, on {link}"),
    };
    format!("both ends do it in hardware, and it takes {saves}")
}

/// The first band of a session: what this viewer's last session showed,
/// and otherwise tight until the path has been measured.
pub fn first_band(known_kbps: Option<u32>, metered: bool, pixels: u64, fps: u32) -> Band {
    known_kbps.map_or(Band::Tight, |kbps| {
        Band::of(
            Sample {
                kbps,
                pixels,
                fps,
                loss: 0.0,
                metered,
            },
            Band::Tight,
        )
    })
}

/// A change of format the capture thread should make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switch {
    pub format: Format,
    pub why: String,
}

/// Watches the link for a change large and lasting enough to change the
/// session's format.
pub struct Switcher {
    ends: Ends,
    band: Band,
    current: Format,
    /// The format before the last change, for a change that failed.
    previous: Format,
    /// The other band, and since when the link has read as it.
    leaving: Option<(Band, Instant)>,
    /// When the format last changed; `None` before the first change, which
    /// waits only for the link's reading to last.
    last_change: Option<Instant>,
}

impl Switcher {
    pub fn new(ends: Ends, band: Band, current: Format) -> Self {
        Self {
            ends,
            band,
            current,
            previous: current,
            leaving: None,
            last_change: None,
        }
    }

    /// The band the link was last read as.
    pub fn band(&self) -> Band {
        self.band
    }

    /// The format the stream is in, as far as this was told.
    pub fn current(&self) -> Format {
        self.current
    }

    /// The viewers changed, and with them what both ends can do: the
    /// format is chosen from `ends` from now on.
    pub fn set_ends(&mut self, ends: Ends) {
        self.ends = ends;
    }

    /// The best format for the ends and the band as they stand, when it is
    /// not the one in use: taken as the format from now on. For a change
    /// that cannot wait for the link's reading to move (a viewer joined
    /// that does not decode the format in use), and for one that follows a
    /// change of viewers.
    pub fn choose_again(&mut self) -> Option<Format> {
        let format = *rank(&self.ends, self.band).first()?;
        if format == self.current {
            return None;
        }
        self.previous = self.current;
        self.current = format;
        Some(format)
    }

    /// The capture thread could not open `format`: it stays on the one
    /// before, and `format` is not asked for again this session.
    pub fn refused(&mut self, format: Format) {
        self.ends.encodable.retain(|f| *f != format);
        self.ends.encoded_hw.retain(|f| *f != format);
        if self.current == format {
            self.current = self.previous;
        }
    }

    /// Takes a reading; returns a change of format when one is due.
    pub fn tick(&mut self, now: Instant, sample: Sample) -> Option<Switch> {
        let band = Band::of(sample, self.band);
        if band == self.band {
            self.leaving = None;
            return None;
        }
        let since = match self.leaving {
            Some((b, since)) if b == band => since,
            _ => {
                self.leaving = Some((band, now));
                now
            }
        };
        if now - since < DWELL || self.last_change.is_some_and(|at| now - at < COOLDOWN) {
            return None;
        }
        self.band = band;
        self.leaving = None;
        let format = *rank(&self.ends, band).first()?;
        if format == self.current {
            return None;
        }
        self.previous = self.current;
        self.current = format;
        self.last_change = Some(now);
        Some(Switch {
            format,
            why: why(&self.ends, format, band, Some(sample.kbps)),
        })
    }
}

/// A format as one byte for an atomic, never 0.
pub fn pack(format: Format) -> u8 {
    let codec = match format.codec {
        Codec::H264 => 0,
        Codec::Hevc => 1,
        Codec::Av1 => 2,
    };
    1 + codec * 2 + u8::from(format.chroma == Chroma::Yuv444)
}

/// The format [`pack`] made; `None` for 0.
pub fn unpack(byte: u8) -> Option<Format> {
    let n = byte.checked_sub(1)?;
    let codec = match n / 2 {
        0 => Codec::H264,
        1 => Codec::Hevc,
        2 => Codec::Av1,
        _ => return None,
    };
    let chroma = if n % 2 == 1 {
        Chroma::Yuv444
    } else {
        Chroma::Yuv420
    };
    Some(Format::new(codec, chroma))
}

#[cfg(test)]
mod tests {
    use super::*;

    const H264: Format = Format::H264_420;
    const HEVC: Format = Format::new(Codec::Hevc, Chroma::Yuv420);
    const HEVC_444: Format = Format::new(Codec::Hevc, Chroma::Yuv444);
    const AV1: Format = Format::new(Codec::Av1, Chroma::Yuv420);

    fn ends(decoded_hw: &[Codec], encoded_hw: &[Format]) -> Ends {
        Ends {
            offered: vec![Codec::Av1, Codec::Hevc, Codec::H264],
            offered_444: vec![Codec::Hevc],
            decoded_hw: decoded_hw.to_vec(),
            encodable: vec![AV1, HEVC_444, HEVC, H264],
            encoded_hw: encoded_hw.to_vec(),
            only: None,
            asked: None,
            chroma: ChromaChoice::Auto,
            h264_first: false,
            motion: false,
        }
    }

    const EVERY: [Codec; 3] = [Codec::Av1, Codec::Hevc, Codec::H264];

    /// The promise no machine here can show whole (none has AV1 encoding):
    /// a software path is never taken while a hardware one exists.
    #[test]
    fn hardware_at_both_ends_beats_any_software_path() {
        // AV1 is software on the viewer: HEVC in hardware wins.
        let e = ends(&[Codec::Hevc, Codec::H264], &[AV1, HEVC_444, HEVC, H264]);
        assert_eq!(rank(&e, Band::Tight)[0], HEVC);
        assert_eq!(rank(&e, Band::Rich)[0], HEVC_444);
        // AV1 in hardware at both ends, on a slow link.
        let e = ends(&EVERY, &[AV1, HEVC, H264]);
        assert_eq!(rank(&e, Band::Tight)[0], AV1);
        // HEVC only in software on the host: H.264 in hardware wins.
        let e = ends(&EVERY, &[H264]);
        assert_eq!(rank(&e, Band::Tight)[0], H264);
        assert_eq!(rank(&e, Band::Rich)[0], H264);
        // No hardware decoder at all: the viewer's order stands.
        let mut e = ends(&[], &[AV1, HEVC, H264]);
        e.offered = vec![Codec::H264, Codec::Hevc, Codec::Av1];
        assert_eq!(rank(&e, Band::Tight)[0], H264);
    }

    #[test]
    fn a_setting_is_never_overruled() {
        let mut e = ends(&EVERY, &[AV1, HEVC_444, HEVC, H264]);
        e.only = Some(Codec::H264);
        assert_eq!(rank(&e, Band::Rich), [H264]);
        let mut e = ends(&EVERY, &[AV1, HEVC_444, HEVC, H264]);
        e.chroma = ChromaChoice::Yuv420;
        assert!(!rank(&e, Band::Rich).contains(&HEVC_444));
        let mut e = ends(&EVERY, &[AV1, HEVC_444, HEVC, H264]);
        e.chroma = ChromaChoice::Yuv444;
        assert_eq!(rank(&e, Band::Tight)[0], HEVC_444);
    }

    #[test]
    fn the_format_changes_only_for_a_large_lasting_change() {
        let e = ends(&EVERY, &[HEVC_444, HEVC, H264]);
        let start = Instant::now();
        let mut s = Switcher::new(e, Band::Tight, HEVC);
        let fast = Sample {
            kbps: 20_000,
            pixels: 1920 * 1080,
            fps: 60,
            loss: 0.0,
            metered: false,
        };
        let slow = Sample {
            kbps: 2_000,
            ..fast
        };
        let at = |secs| start + Duration::from_secs(secs);
        // A blip too short to count, then a reading that lasts.
        assert_eq!(s.tick(at(1), fast), None);
        assert_eq!(s.tick(at(2), slow), None);
        assert_eq!(s.tick(at(30), fast), None);
        let up = s.tick(at(36), fast).expect("a lasting change");
        assert_eq!(up.format, HEVC_444);
        // Back down, no sooner than the cooldown allows.
        assert_eq!(s.tick(at(40), slow), None);
        assert_eq!(s.tick(at(50), slow), None);
        assert_eq!(s.tick(at(57), slow).expect("down again").format, HEVC);
        // A format that would not open is not asked for again.
        s.refused(HEVC_444);
        assert_eq!(s.tick(at(90), fast), None);
        assert_eq!(s.tick(at(96), fast), None);
    }
}
