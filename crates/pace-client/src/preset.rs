//! Picture presets: what a person asks of one computer's picture, in words,
//! and what each means. The same on every app; each computer remembers its
//! own (`monitors::Screens`, in the device's data folder).
//!
//! A preset sets the frame rate asked for, the ceiling on the bitrate, and
//! what the host gives up first when the link cannot carry it: the frame
//! rate (text stays sharp) or the size (motion stays smooth). A computer
//! never sends more than its owner allows (`pace share set bitrate`); a
//! ceiling above the default takes effect where the owner left it at its
//! default.
//!
//! The size follows from the frame rate, on the host (`size_limit` in
//! `pace-host`): above 60 frames a second the picture is held to a
//! 1080p-class size, so the presets that favor motion (Games, Smooth Motion,
//! and Balanced on a phone or tablet whose screen shows 120) aim at 1080p at
//! 120; at 60 or fewer it is as large as the screen shows, so those that
//! favor quality (Work, Sharp Text) aim at 4K at 60.

use pace_protocol::control::GivesUp;
use serde::{Deserialize, Serialize};

/// What a person wants of a computer's picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum PicturePreset {
    /// As this device's own settings ask.
    #[default]
    Balanced,
    /// Desktop work: text stays sharp, and the frame rate gives way first.
    Work,
    /// Games: motion stays smooth, and the picture's size gives way first.
    Games,
    /// 60 frames a second with twice Work's data a frame: for reading.
    SharpText,
    /// As fast as this screen shows; the picture's size gives way first.
    SmoothMotion,
    /// 30 frames a second and a low bitrate, with nothing sent only to test
    /// the network.
    SaveData,
}

/// A preset for a menu.
#[derive(Debug, Clone, uniffi::Record)]
pub struct PresetInfo {
    /// The preset.
    pub preset: PicturePreset,
    /// Its name, in Title Case.
    pub name: String,
    /// One sentence on what it does.
    pub says: String,
}

/// What a preset asks of the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresetAsk {
    pub max_fps: u32,
    /// 0 for the computer's own ceiling.
    pub bitrate_kbps: u32,
    pub gives_up: GivesUp,
    /// Sends nothing just to learn the network, as on a metered link.
    pub saves_data: bool,
}

impl PicturePreset {
    /// Every preset, in the order a menu lists them.
    pub const ALL: [Self; 6] = [
        Self::Balanced,
        Self::Work,
        Self::Games,
        Self::SharpText,
        Self::SmoothMotion,
        Self::SaveData,
    ];

    /// Its name in a menu, in Title Case.
    pub fn name(self) -> &'static str {
        match self {
            Self::Balanced => "Balanced",
            Self::Work => "Work",
            Self::Games => "Games",
            Self::SharpText => "Sharp Text",
            Self::SmoothMotion => "Smooth Motion",
            Self::SaveData => "Save Data",
        }
    }

    /// What it does, as a sentence under its name.
    pub fn says(self) -> &'static str {
        match self {
            Self::Balanced => "As this device's settings ask.",
            Self::Work => {
                "60 frames a second at up to 4K, up to 30 Mb/s. On a slow connection the frame \
                    rate drops first, so text stays sharp."
            }
            Self::Games => {
                "As fast as this screen shows (120 at 1080p, or 60 at up to 4K), up to 80 Mb/s. \
                    On a slow connection the picture gets smaller first, so motion stays smooth."
            }
            Self::SharpText => {
                "60 frames a second at up to 4K, with twice Work's data a frame, up to 60 Mb/s. \
                    Best for reading."
            }
            Self::SmoothMotion => {
                "As fast as this screen shows (120 at 1080p, or 60 at up to 4K), up to 50 Mb/s. \
                    On a slow connection the picture gets smaller first."
            }
            Self::SaveData => {
                "30 frames a second, at most 3 Mb/s, and nothing sent only to test the network."
            }
        }
    }

    /// What this preset asks for on a device whose own settings asked for
    /// `device_fps` and whose screen shows up to `screen_fps`. Balanced
    /// gives up the frame rate first, unless the device asks for more than
    /// 60 frames a second (a phone that favors motion): then the size.
    pub fn ask(self, device_fps: u32, device_kbps: u32, screen_fps: u32) -> PresetAsk {
        let screen = if screen_fps > 0 {
            screen_fps
        } else {
            device_fps
        };
        let (max_fps, bitrate_kbps, gives_up, saves_data) = match self {
            Self::Balanced if device_fps > 60 => (device_fps, device_kbps, GivesUp::Size, false),
            Self::Balanced => (device_fps, device_kbps, GivesUp::FrameRate, false),
            Self::Work => (60, 30_000, GivesUp::FrameRate, false),
            Self::Games => (screen.max(60), 80_000, GivesUp::Size, false),
            Self::SharpText => (60, 60_000, GivesUp::FrameRate, false),
            Self::SmoothMotion => (screen.max(60), 50_000, GivesUp::Size, false),
            Self::SaveData => (30, 3_000, GivesUp::FrameRate, true),
        };
        PresetAsk {
            max_fps,
            bitrate_kbps,
            gives_up,
            saves_data,
        }
    }
}

/// Every preset, in the order a menu lists them.
#[uniffi::export]
pub fn picture_presets() -> Vec<PresetInfo> {
    PicturePreset::ALL
        .into_iter()
        .map(|preset| PresetInfo {
            preset,
            name: preset.name().to_owned(),
            says: preset.says().to_owned(),
        })
        .collect()
}
