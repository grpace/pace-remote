//! Picture presets: what a person asks of one computer's picture, in words,
//! and what each means. The same on every app; each computer remembers its
//! own (`monitors::Screens`, in the device's data folder).
//!
//! A preset sets the frame rate asked for, the ceiling on the bitrate, and
//! what the host gives up first when the link cannot carry it: the frame
//! rate (text stays sharp) or the size (motion stays smooth). A computer
//! never sends more than its owner allows (`pace share set bitrate`). Where
//! the owner set nothing, Balanced and Games leave the ceiling to the
//! computer, which works it out from the picture's size and frame rate
//! (`Motion::enough_kbps` in `pace-host`: 20 Mb/s for 1080p at 60, 28 at
//! 120, 40 for 4K at 60): past it a game gains detail nobody sees in motion,
//! and every frame is longer on its way. Work names a higher one, for text.
//!
//! The size follows from the frame rate, on the host (`size_limit` in
//! `pace-host`): above 60 frames a second the picture is held to a
//! 1080p-class size, so the presets that favor motion (Games,
//! and Balanced on a phone or tablet whose screen shows 120) aim at 1080p at
//! 120; at 60 or fewer it is as large as the screen shows, so those that
//! favor quality (Work) aim at 4K at 60.

use std::time::{Duration, Instant};

use pace_protocol::control::{GivesUp, OLD_GAMES_KBPS};
use serde::{Deserialize, Serialize};

/// How long a lower frame rate holds before the screen is asked for it.
const PANEL_SETTLES: Duration = Duration::from_secs(10);

/// The refresh rate a phone or tablet asks its screen for while a
/// computer's picture shows (`SessionStats::panel_fps`), on every app.
///
/// A picture put up at once asks for no rate of its own, so a ProMotion or
/// high-refresh screen left to itself may run at 60 while 120 frames come,
/// and drop every other one. The rate follows what the computer sends: up
/// at once, as a frame that comes faster than the screen refreshes is
/// lost; down only once the lower rate has held for `PANEL_SETTLES`, as a
/// host stepping down and back up for its network would otherwise leave
/// the screen a step behind it, and a refresh faster than the frames costs
/// only power. Never below 60: the pointer drawn on the device moves at the
/// screen's rate, not the stream's.
#[derive(Debug, Default)]
pub(crate) struct PanelRate {
    asked: u32,
    lower_since: Option<Instant>,
}

impl PanelRate {
    /// The rate to ask for now. `sending` is the computer's frame rate (0
    /// before it says), `asked` the preset's, `screen` the most this
    /// screen shows (0 when not known).
    pub(crate) fn next(&mut self, sending: u32, asked: u32, screen: u32, now: Instant) -> u32 {
        let fps = if sending > 0 { sending } else { asked };
        let top = if screen > 0 { screen } else { fps.max(60) };
        let wanted = fps.clamp(top.min(60), top);
        let rises = wanted >= self.asked;
        if rises || now.duration_since(*self.lower_since.get_or_insert(now)) >= PANEL_SETTLES {
            self.asked = wanted;
            self.lower_since = None;
        }
        self.asked
    }
}

/// A screen that refreshes slower than pictures come, and what the
/// session asked of the computer before that was known
/// (`Session::screen_runs_at`).
#[derive(Debug, Default)]
pub(crate) struct HeldScreen {
    /// How many times in a row it was seen slower.
    slower: u32,
    /// The device's frame rate, bitrate and screen rate
    /// (`Shared::device_ask`) from before.
    full: Option<(u32, u32, u32)>,
}

impl HeldScreen {
    /// The screen runs at `hz` while `coming` pictures a second arrive:
    /// what to ask of the computer instead of `ask`, once more have come
    /// than it shows for a few seconds. Fewer say nothing: a screen may
    /// rest while its picture is still.
    pub(crate) fn runs_at(
        &mut self,
        hz: f64,
        coming: f64,
        ask: (u32, u32, u32),
    ) -> Option<(u32, u32, u32)> {
        /// Longer than a screen takes to change its rate.
        const SEEN: u32 = 3;
        if self.full.is_some() || hz <= 0.0 || coming < 1.25 * hz {
            self.slower = 0;
            return None;
        }
        self.slower += 1;
        if self.slower < SEEN {
            return None;
        }
        let shows = (hz.round() as u32).max(60);
        // Every preset asks for 60 whatever the screen.
        if ask.0.max(ask.2) <= shows {
            return None;
        }
        self.slower = 0;
        self.full = Some(ask);
        Some((ask.0.min(shows), ask.1, shows))
    }

    /// What was asked before, when the screen was held.
    pub(crate) fn let_go(&mut self) -> Option<(u32, u32, u32)> {
        self.slower = 0;
        self.full.take()
    }
}

/// What a person wants of a computer's picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum PicturePreset {
    /// This device's own frame rate, and the computer's own ceiling.
    #[default]
    Balanced,
    /// Desktop work: text stays sharp, and the frame rate gives way first.
    /// "Sharp Text", which 0.1.6 had beside it, is read as this.
    #[serde(alias = "sharp_text")]
    Work,
    /// Games and video: motion stays smooth, and the picture's size gives
    /// way first. 0.1.6's "Smooth Motion" is read as this.
    #[serde(alias = "smooth_motion")]
    Games,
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
    /// Would rather have each frame sooner than all of its detail.
    pub delay_first: bool,
    /// Sends nothing just to learn the network, as on a metered link.
    pub saves_data: bool,
}

impl PicturePreset {
    /// Every preset, in the order a menu lists them.
    pub const ALL: [Self; 4] = [Self::Balanced, Self::Work, Self::Games, Self::SaveData];

    /// Its name in a menu, in Title Case.
    pub fn name(self) -> &'static str {
        match self {
            Self::Balanced => "Balanced",
            Self::Work => "Work",
            Self::Games => "Games",
            Self::SaveData => "Save Data",
        }
    }

    /// What it is for, what it gives and what it gives up first, under
    /// its name: from what it asks on this device (`ask`), so the numbers
    /// are the ones in effect.
    pub fn says(self, ask: PresetAsk) -> String {
        // The host holds a picture above 60 to a 1080p-class size (above).
        let fps = ask.max_fps;
        let mut gives = format!("{fps} fps");
        gives += match self {
            Self::SaveData => "",
            _ if fps > 60 => " at 1080p",
            _ => " at up to 4K",
        };
        if ask.bitrate_kbps > 0 {
            gives += &format!(", up to {} Mb/s", ask.bitrate_kbps / 1000);
        }
        let keeps = match ask.gives_up {
            GivesUp::FrameRate => "text sharp",
            GivesUp::Size => "motion smooth",
        };
        let what = match self {
            Self::Balanced => "everyday use",
            Self::Work => "documents and code",
            Self::Games => "games and video",
            Self::SaveData => {
                return format!(
                    "For a metered connection: {gives}, and nothing sent only to test the network."
                );
            }
        };
        format!("For {what}: keeps {keeps} on a slow connection. {gives}.")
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
            Self::Work => (60, 80_000, GivesUp::FrameRate, false),
            Self::Games => (screen.max(60), device_kbps, GivesUp::Size, false),
            Self::SaveData => (30, 3_000, GivesUp::FrameRate, true),
        };
        // A host reads this one as an older viewer's Games
        // (`pace_protocol::control::asked_of`).
        let bitrate_kbps = match (bitrate_kbps, gives_up) {
            (OLD_GAMES_KBPS, GivesUp::Size) => OLD_GAMES_KBPS - 1,
            (kbps, _) => kbps,
        };
        PresetAsk {
            max_fps,
            bitrate_kbps,
            gives_up,
            delay_first: self == Self::Games,
            saves_data,
        }
    }

    /// Whether viewers prefer fast bilinear presentation (skipping the extra
    /// sharp-filter shader pass) when scaling the stream.
    pub fn prefers_bilinear(self) -> bool {
        matches!(self, Self::Games)
    }

    /// Whether the audio jitter buffer uses tighter latency bounds.
    pub fn low_latency_audio(self) -> bool {
        matches!(self, Self::Games)
    }
}

/// Every preset, in the order a menu lists them, as each reads on this
/// device: its own frame rate and bitrate, and the most its screen shows
/// (`ConnectOptions`).
pub(crate) fn listed((fps, kbps, screen): (u32, u32, u32)) -> Vec<PresetInfo> {
    PicturePreset::ALL
        .into_iter()
        .map(|preset| PresetInfo {
            preset,
            name: preset.name().to_owned(),
            says: preset.says(preset.ask(fps, kbps, screen)),
        })
        .collect()
}

/// The presets for a Settings page, before any computer is open, on a
/// device whose screen shows up to `screen_fps`: the default for each
/// computer none was chosen for (`ConnectOptions::picture`).
#[uniffi::export]
pub fn picture_presets(screen_fps: u32) -> Vec<PresetInfo> {
    listed((screen_fps, 0, screen_fps))
}

/// The word an app keeps `preset` by in its settings ("save_data").
#[uniffi::export]
pub fn preset_key(preset: PicturePreset) -> String {
    preset.name().to_lowercase().replace(' ', "_")
}

/// The preset an app kept by its word ([`preset_key`]), however it is
/// cased or joined (`saveData`, `SAVE_DATA`), 0.1.6's two others among
/// them; `Balanced` for none.
#[uniffi::export]
pub fn preset_named(key: String) -> PicturePreset {
    let plain = |s: &str| s.to_lowercase().replace(['_', ' '], "");
    match plain(&key).as_str() {
        "sharptext" => return PicturePreset::Work,
        "smoothmotion" => return PicturePreset::Games,
        _ => {}
    }
    PicturePreset::ALL
        .into_iter()
        .find(|p| plain(p.name()) == plain(&key))
        .unwrap_or_default()
}

/// What Settings' Picture says under its label: what `preset` gives on a
/// screen of `screen_fps`, and whose choice comes first.
#[uniffi::export]
pub fn picture_default_says(preset: PicturePreset, screen_fps: u32) -> String {
    format!(
        "{} A choice made in a computer's Session Bar comes first there.",
        preset.says(preset.ask(screen_fps, 0, screen_fps))
    )
}

/// Games, offered once for each computer as play begins on it with a
/// preset that favors something else: a notice with one button. Nobody
/// playing goes looking for a preset, and it is what makes a game smooth.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GamesOffer {
    pub text: String,
    /// What the button would do.
    pub detail: String,
    /// The button's words.
    pub button: String,
}

impl PicturePreset {
    /// Whether it already favors motion as a game wants.
    fn suits_games(self) -> bool {
        self == Self::Games
    }

    /// The offer to change to Games from this preset, on a device that
    /// asks as `ask` does; `None` where Games would change little, or
    /// data is being saved on purpose.
    pub(crate) fn games_offer(self, (fps, kbps, screen): (u32, u32, u32)) -> Option<GamesOffer> {
        if self.suits_games() || self == Self::SaveData {
            return None;
        }
        let games = Self::Games.ask(fps, kbps, screen);
        Some(GamesOffer {
            text: "Playing a game?".into(),
            detail: if games.max_fps > self.ask(fps, kbps, screen).max_fps {
                format!(
                    "The Games picture runs at {} frames a second and keeps motion smooth.",
                    games.max_fps
                )
            } else {
                "The Games picture keeps motion smooth.".into()
            },
            button: "Use Games".into(),
        })
    }
}
