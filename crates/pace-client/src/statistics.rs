//! What Statistics says of a session, decided once for every app: which
//! facts, in what order, in which words, and the one line kept over the
//! picture. The desktop app and viewer call it from Rust, the phones and
//! tablets through UniFFI; each only draws the facts (brand/README.md,
//! "Statistics").
//!
//! It answers what a person looks for when a game or a call goes soft:
//! what am I getting (the size, the frames, the bits), beside what was
//! asked or what the connection carries now, then how late it is, then how
//! it is made. A value held to less than it could be reads "42 of 60 fps".
//! Why it is less is the picture's state (`crate::PictureState`), whose
//! words every app shows beside these.

use crate::{SessionStats, net::Shared, session::Session};
use pace_network::lock::Locked;
use std::sync::atomic::Ordering;

/// One fact of a session.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Fact {
    /// "Frame Rate".
    pub name: String,
    /// "42 of 60 fps".
    pub value: String,
    /// The value is numbers, set in the kit's Mono; else a word.
    pub number: bool,
}

/// What Statistics shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct Statistics {
    /// In order, one to a line.
    pub facts: Vec<Fact>,
    /// Sentences under them: why the picture is in another codec than the
    /// one asked for. Mostly none.
    pub notes: Vec<String>,
    /// The line kept over the picture while Keep in View is on:
    /// "58 fps \u{b7} 14 ms \u{b7} 12.4 Mb/s \u{b7} 1920 \u{d7} 1080".
    pub brief: String,
}

/// What only the app knows of how it shows the picture.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct PictureShown {
    /// The decoded picture's size, 0 before there is one.
    pub width: u32,
    /// Its height, as `width`.
    pub height: u32,
    /// How this device decodes and draws it ("Hardware"), or empty.
    pub decoder: String,
}

/// Below this share of packets lost, a connection's loss is no news.
const LOSS_WORTH_SAYING: f64 = 0.5;

/// `now` beside `most` where it is held under it: "42 of 60".
fn of(now: String, most: Option<String>) -> String {
    match most {
        Some(most) if most != now => format!("{now} of {most}"),
        _ => now,
    }
}

/// "1920 \u{d7} 1080".
fn size(width: u32, height: u32) -> String {
    format!("{width} \u{d7} {height}")
}

/// Megabits a second without their unit: "12.4", "0.3".
fn megabits(kbps: f64) -> String {
    format!("{:.1}", kbps / 1000.0)
}

/// The delay the Session Bar shows beside the Meter, the same in every
/// app: "14 ms", or "\u{2013} ms" until a picture has moved. Never the round trip
/// in its place, which says nothing of how late the picture is.
#[uniffi::export]
pub fn delay_words(stats: SessionStats) -> String {
    if stats.delay_ms > 0.0 {
        format!("{:.0} ms", stats.delay_ms.max(1.0))
    } else {
        "\u{2013} ms".into()
    }
}

/// The Meter's level in a word ([`crate::quality_level`]).
#[uniffi::export]
pub fn quality_word(level: u8) -> String {
    ["Excellent", "Good", "Fair", "Poor"][usize::from(level.min(3))].into()
}

#[uniffi::export]
impl Session {
    /// What Statistics shows, from the latest `stats` (ask once a second,
    /// as they are read) and the Meter's `level` for them.
    pub fn statistics(&self, stats: SessionStats, level: u8, shown: PictureShown) -> Statistics {
        said(&self.shared, stats, level, shown)
    }

    /// Whether Statistics' one line stays over the picture (Keep in View),
    /// as chosen for this computer.
    pub fn statistics_kept(&self) -> bool {
        self.shared.statistics_kept.load(Ordering::Relaxed)
    }

    /// Keep in View, on or off: remembered for this computer.
    pub fn set_statistics_kept(&self, on: bool) {
        self.shared.statistics_kept.store(on, Ordering::Relaxed);
        if let Some((screens, host)) = &self.shared.monitors.locked().screens {
            screens.change(*host, |asked| asked.statistics = on);
        }
    }
}

fn said(shared: &Shared, stats: SessionStats, level: u8, shown: PictureShown) -> Statistics {
    let fact = |name: &str, value: String, number: bool| Fact {
        name: name.into(),
        value,
        number,
    };
    // Nothing on the computer's screen changes, so no frames are sent:
    // said, rather than zeros that read as stalled.
    let still = stats.fps < 0.5;
    let screen = shared
        .monitors
        .locked()
        .list
        .as_ref()
        .and_then(crate::monitors::shown_size);
    let own = (shown.width > 0).then(|| size(shown.width, shown.height));
    let agreed = shared.agreed_fps.load(Ordering::Relaxed);
    let fps = format!("{:.0}", stats.fps);
    let delay = delay_words(stats.clone());
    let bitrate = megabits(stats.video_kbps);

    let mut facts = Vec::with_capacity(12);
    // A guest chooses nothing of what the picture favors.
    if shared.seat.locked().is_none() {
        facts.push(fact("Preset", shared.preset_now().name().into(), false));
    }
    if let Some(own) = &own {
        let most = screen
            .filter(|&(w, h)| w > shown.width && h > shown.height)
            .map(|(w, h)| size(w, h));
        facts.push(fact("Size", of(own.clone(), most), true));
    }
    facts.push(if still {
        fact("Frame Rate", "Screen Idle".into(), false)
    } else {
        // A film at 24 is not held back: only what the computer lowered is.
        let held = stats.target_fps > 0 && stats.target_fps < agreed;
        let most = held.then(|| agreed.to_string());
        fact("Frame Rate", format!("{} fps", of(fps.clone(), most)), true)
    });
    // What the connection carries now, where that holds the picture down:
    // of a screen that needs little, it would read as a limit there isn't.
    let held = stats.reduced && !still && f64::from(stats.target_kbps) > stats.video_kbps;
    let most = held.then(|| megabits(f64::from(stats.target_kbps)));
    facts.push(fact(
        "Bitrate",
        format!("{} Mb/s", of(bitrate.clone(), most)),
        true,
    ));
    facts.push(fact("Delay", delay.clone(), true));
    facts.push(fact(
        "Round Trip",
        format!("{:.0} ms", stats.rtt_ms.max(1.0)),
        true,
    ));
    if stats.loss_percent >= LOSS_WORTH_SAYING {
        facts.push(fact(
            "Packets Lost",
            format!("{:.1}%", stats.loss_percent),
            true,
        ));
    }
    facts.push(fact("Connection", quality_word(level), false));
    let codec = format!("{} {}", stats.codec_label, *shared.chroma_label.locked());
    let made = [
        ("Path", stats.path_label),
        ("Codec", codec.trim().to_owned()),
        ("Encoder", shared.encoder.locked().clone()),
        ("Decoder", shown.decoder),
    ];
    facts.extend(
        made.into_iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(name, value)| fact(name, value, false)),
    );
    // A still screen has no rate, and the delay of when it last moved is
    // no news over the picture.
    let own = own.unwrap_or_default();
    let brief = if still {
        ["Idle".into(), own].to_vec()
    } else {
        [format!("{fps} fps"), delay, format!("{bitrate} Mb/s"), own].to_vec()
    };
    Statistics {
        facts,
        notes: [stats.codec_note]
            .into_iter()
            .filter(|note| !note.is_empty())
            .map(|note| pace_protocol::text::sentence(&note))
            .collect(),
        brief: brief
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" \u{b7} "),
    }
}
