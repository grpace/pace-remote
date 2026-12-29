//! Control channel: length-prefixed JSON messages on the first
//! bidirectional stream. Rare and small, so readability wins over size.

use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

/// Largest control message either side accepts.
pub const MAX_MESSAGE: usize = 1 << 20;

/// A video codec. Listed from best compression to widest support.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

impl Codec {
    /// The codec's name for people, as in logs and reports.
    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
        }
    }
}

/// Reads a list of codec names, skipping the ones this build does not
/// know. A codec added later must not end the session of a viewer that
/// offers it beside the old ones.
fn known_codecs<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<Codec>, D::Error> {
    let names = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(names
        .into_iter()
        .filter_map(|name| serde_json::from_value(name).ok())
        .collect())
}

/// A viewer-to-host message that came after version 3's first release
/// (0.1.0), which a host names in `Welcome::takes` when it takes it. A
/// viewer sends it to no other host: one that does not know it ends the
/// session (docs/protocol.md, section 13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Takes {
    /// `Control::Preset`: a picture preset chosen mid-session.
    Preset,
    /// `Control::View`: the window or tab the picture is drawn in.
    View,
}

impl Takes {
    /// Every message this build's host takes, for its `Welcome`.
    pub const ALL: [Self; 2] = [Self::Preset, Self::View];
}

/// Reads the names of what a host takes, skipping the ones this build does
/// not know: a message added later must not end the session of a viewer
/// that has never heard of it.
fn known_takes<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<Takes>, D::Error> {
    let names = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(names
        .into_iter()
        .filter_map(|name| serde_json::from_value(name).ok())
        .collect())
}

/// How finely color is sampled. 4:2:0 keeps one color sample per 2x2
/// pixels, which smears colored text; 4:4:4 keeps one per pixel and costs
/// more bits and a decoder that can take it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Chroma {
    #[default]
    #[serde(rename = "420")]
    Yuv420,
    #[serde(rename = "444")]
    Yuv444,
}

impl Chroma {
    /// The sampling as a person reads it: "4:2:0" or "4:4:4".
    pub fn label(self) -> &'static str {
        match self {
            Self::Yuv420 => "4:2:0",
            Self::Yuv444 => "4:4:4",
        }
    }
}

/// A codec with its chroma sampling: what an encoder produces and a
/// decoder takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Format {
    pub codec: Codec,
    pub chroma: Chroma,
}

impl Format {
    /// What every encoder makes and every viewer decodes.
    pub const H264_420: Self = Self::new(Codec::H264, Chroma::Yuv420);

    /// A codec at a chroma sampling.
    pub const fn new(codec: Codec, chroma: Chroma) -> Self {
        Self { codec, chroma }
    }
}

impl std::fmt::Display for Format {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.codec.label(), self.chroma.label())
    }
}

/// The formats to try, best first, for a viewer that decodes `offered` and
/// `offered_444` (from its `Hello`), a host encoder that produces
/// `encodable`, and the host's own settings: `only` restricts the codec,
/// and `prefer_444` puts 4:4:4 ahead of 4:2:0 for the same codec.
///
/// The viewer's order is kept: it lists codecs in its own preference
/// (best compression first, unless decoding one costs it more). H.264 in
/// 4:2:0 is what every viewer and every encoder has, so it is normally
/// last on the list and never absent unless one side lacks it. An empty
/// list means the two sides have nothing in common.
pub fn choose_formats(
    offered: &[Codec],
    offered_444: &[Codec],
    encodable: &[Format],
    only: Option<Codec>,
    prefer_444: bool,
) -> Vec<Format> {
    let mut out = Vec::new();
    let mut seen = Vec::new();
    for &codec in offered {
        if seen.contains(&codec) || only.is_some_and(|c| c != codec) {
            continue;
        }
        seen.push(codec);
        let full = Format::new(codec, Chroma::Yuv444);
        let half = Format::new(codec, Chroma::Yuv420);
        if prefer_444 && offered_444.contains(&codec) && encodable.contains(&full) {
            out.push(full);
        }
        if encodable.contains(&half) {
            out.push(half);
        }
    }
    out
}

/// What a viewer would have a host give up first when its link cannot
/// carry the picture (`Hello::gives_up`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GivesUp {
    /// Halves the frame rate, then scales the picture: still text stays
    /// sharp.
    #[default]
    FrameRate,
    /// Scales the picture down, then halves the frame rate: motion stays
    /// smooth.
    Size,
}

impl GivesUp {
    /// Whether this is the default, the frame rate (`skip_serializing_if`).
    pub fn is_frame_rate(&self) -> bool {
        *self == Self::FrameRate
    }
}

/// What a viewer of 0.1.6 or 0.1.7 names as its bitrate for the Games
/// preset, with [`GivesUp::Size`]. Later viewers name none for it.
pub const OLD_GAMES_KBPS: u32 = 80_000;

/// The bitrate a viewer asks for, 0 for none, and whether it puts the delay
/// first, from what its `Hello` or `Preset` says: an older viewer's Games
/// is read as a later one's, so that a host sends it what the picture needs
/// and no more. A viewer whose person named that very bitrate says one
/// kilobit less.
pub fn asked_of(bitrate_kbps: u32, gives_up: GivesUp, delay_first: bool) -> (u32, bool) {
    match (bitrate_kbps, gives_up) {
        (OLD_GAMES_KBPS, GivesUp::Size) => (0, true),
        (named, _) => (named, delay_first),
    }
}

/// A control message: JSON with its `type`, framed by a 4-byte length
/// (docs/protocol.md, section 5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Control {
    /// Viewer to host, first message.
    Hello {
        version: u16,
        name: String,
        /// Codecs the viewer can decode in 4:2:0, in its order of
        /// preference. Each was tried on the viewer's decoder, not assumed.
        /// A name the host does not know is skipped, so a newer viewer
        /// that also offers a newer codec still gets a session.
        #[serde(deserialize_with = "known_codecs")]
        codecs: Vec<Codec>,
        /// The subset of `codecs` it can also decode in 4:4:4. Absent means
        /// none.
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "known_codecs"
        )]
        codecs_444: Vec<Codec>,
        /// The subset of `codecs` the viewer decodes on its GPU or media
        /// engine rather than on its CPU. The host prefers these, and takes
        /// a codec from outside them only when it has nothing else in
        /// common. Absent means none are.
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "known_codecs"
        )]
        codecs_hw: Vec<Codec>,
        /// The one codec the person set this device to (its Video Codec
        /// setting), one of `codecs`. The host sends it whenever it makes
        /// it and every device sharing the picture decodes it, or as a
        /// second encode of its own; where it cannot, it sends another of
        /// `codecs` and says why (`HostStats::codec_note`). Absent means
        /// the host chooses.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        codec_asked: Option<Codec>,
        /// Highest frame rate the viewer wants. The host may send fewer.
        max_fps: u32,
        /// Requested video bitrate; 0 lets the host choose.
        bitrate_kbps: u32,
        /// The largest picture, `[width, height]`, the viewer can show at
        /// one stream pixel per screen pixel: its display's physical
        /// pixels. A host that can scale cheaply sends no more than fits
        /// in it. Absent means no limit: the host's own size.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display: Option<[u32; 2]>,
        /// The viewer's display scale in percent: how many of its physical
        /// pixels make one of the points its system lays text out in,
        /// times 100 (200 on a display that doubles everything). A host
        /// that makes a screen for this viewer (`Shown::Fitted`) gives it
        /// this scale where its system can, so text there is the size the
        /// viewer's own is. Absent means 100.
        #[serde(default = "one_to_one", skip_serializing_if = "is_one_to_one")]
        scale: u32,
        /// The largest the viewer draws the picture now, `[width, height]`
        /// in physical pixels: the window or tab it is shown in, where that
        /// is smaller than `display`. A host that can scale cheaply sends no
        /// more than fits in it either, so the picture is not made large
        /// only to be drawn smaller; a screen it makes for this viewer is
        /// still `display`'s size. Absent means all of `display`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        view: Option<[u32; 2]>,
        /// Whether the viewer wants the host's sound. Absent means no.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        audio: bool,
        /// Whether the viewer can send game controller events, and plays
        /// rumble. Absent means no.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gamepads: Option<crate::gamepad::GamepadOffer>,
        /// Whether HEVC from a host that scales its picture shows on this
        /// viewer's decoder. NVIDIA's Vulkan decoder on Linux showed some
        /// scaled sizes from a Mac as a blank green picture, so a viewer
        /// decoding that way leaves this false, and a host that scales
        /// puts H.264 first for it. Absent means false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        scaled_hevc: bool,
        /// Whether the viewer's decoder takes an H.264 recovery frame: one
        /// that refers back past frames the viewer never had, so that its
        /// `frame_num` skips (`crate::video`, "Recovery"). Absent means
        /// no: the host answers this viewer's lost H.264 frames with a
        /// keyframe.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        h264_recovery: bool,
        /// Whether the viewer's H.264 decoder shows only a Constrained
        /// Baseline picture at once: OpenH264's, which holds a picture of
        /// any other profile until the next one arrives, and decodes
        /// another encoder's High profile inexactly. A host sends such a
        /// viewer its H.264 in Constrained Baseline. Absent means
        /// no: any profile the host's encoder makes.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        h264_baseline: bool,
        /// What the viewer would like the picture to show from the start:
        /// the choice it remembers for this host. Absent means the host's
        /// own choice: its primary monitor.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        show: Option<crate::monitor::Shown>,
        /// Whether the viewer wants the host's own monitors blanked while
        /// the session lasts (the privacy screen), as it remembers for
        /// this host. Absent means no.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        privacy: bool,
        /// How a screen made for this viewer should join the host's
        /// desktop, as it remembers for this host. Absent means the host
        /// decides when it makes one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join: Option<crate::monitor::Join>,
        /// The device is held upright: `display` is its long side across,
        /// and a screen made for it is made the other way round. Absent
        /// means it is as `display` has it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        upright: bool,
        /// Whether `show`, `join` and `privacy` are what this device
        /// remembers, what the person chose just now, or a second screen.
        /// Absent means remembered.
        #[serde(default, skip_serializing_if = "crate::monitor::Opens::is_remembered")]
        opens: crate::monitor::Opens,
        /// Whether the viewer's link costs money by the byte (a phone on
        /// cellular, a hotspot, a connection the system marks as metered).
        /// A host that hears it sends nothing to learn the path while the
        /// screen is idle and starts lower. Absent means no.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        metered: bool,
        /// Whether the viewer wants `FocusHint`s: a phone or tablet, whose
        /// keyboard follows the computer's text fields. A host watches the
        /// focus only for a viewer that asked. Absent means no.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        focus_hints: bool,
        /// What the host gives up first when the link cannot carry the
        /// picture: the frame rate, which keeps text sharp, or the size,
        /// which keeps motion smooth. Absent means the frame rate.
        #[serde(default, skip_serializing_if = "GivesUp::is_frame_rate")]
        gives_up: GivesUp,
        /// Whether the viewer would rather have each frame sooner than all
        /// of its detail (the Games preset): on a path that loses what it
        /// is sent, the host sends it less. Absent means no.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        delay_first: bool,
        /// The session is an AI agent's, using the computer through this
        /// device (`pace mcp`, `pace look`): its name as it gives it
        /// ("Claude Code"), or empty when it gives none. The host marks the
        /// agent's place on its own screen while it is connected, with a
        /// Stop for the person there (`Looking`, [`CLOSE_AGENT_STOPPED`]).
        /// A peer's word, shown as plain text. Absent means a person's
        /// viewer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        /// Whether the viewer wants the host's pointer drawn into the
        /// picture (`DrawPointer`): the pointer seen is then the computer's
        /// own, where it is and as it looks, a round trip behind. The host
        /// answers with `PointerDrawn`. Absent means no: the viewer draws
        /// the pointer from `Cursor` itself.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        draw_pointer: bool,
    },
    /// Host to viewer, answer to `Hello`. Video starts right after it.
    Welcome {
        version: u16,
        name: String,
        /// The codec of the video that follows: one the viewer offered.
        codec: Codec,
        /// Its chroma sampling. 4:4:4 only if the viewer listed `codec` in
        /// `codecs_444`.
        chroma: Chroma,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        /// The encoder in use, in words for a person, such as
        /// "NVIDIA NVENC".
        encoder: String,
        /// Whether sound follows, for a viewer that asked for it. Absent
        /// when it did not ask.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        audio: Option<crate::audio::AudioState>,
        /// The host's operating system, as Rust names it (`linux`,
        /// `windows`, `macos`), so a viewer knows its shortcuts (paste is
        /// Cmd+V on a Mac).
        os: String,
        /// The answer to `Hello::gamepads`: whether controller events are
        /// welcome, in how many slots, and whether rumble follows. Absent
        /// when the viewer did not offer; a viewer then sends none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gamepads: Option<crate::gamepad::GamepadAnswer>,
        /// The host's monitors and which the picture shows. The host takes
        /// `ChooseMonitor` from then on.
        monitors: crate::monitor::Monitors,
        /// The viewer-to-host messages this host takes that came after
        /// version 3's first release (`Takes`). A viewer sends one only to
        /// a host that lists it: a host of 0.1.0 leaves the list out, and
        /// would end the session on a message it does not know. Names this
        /// viewer does not know are skipped.
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "known_takes"
        )]
        takes: Vec<Takes>,
    },
    /// Viewer to host: a frame was lost, send a keyframe.
    RequestKeyframe,
    /// Host to viewer: the video changes soon, at a keyframe, to this codec,
    /// chroma sampling and size, made by an encoder that is ready. The
    /// stream goes on as it is meanwhile. A viewer whose decoder would have
    /// to start afresh for it opens one now, beside the one in use, and
    /// answers `UpcomingReady` once it is open: the change then costs no
    /// pause. The host waits a moment for the answer, and no longer: the
    /// keyframe itself is what changes the stream, and one may come that
    /// was never announced.
    Upcoming(Upcoming),
    /// Viewer to host: ready for the `Upcoming` of this number, with a
    /// decoder open for it or none needed.
    UpcomingReady {
        id: u32,
    },
    /// Viewer to host: its screen changed size mid-session (a phone
    /// turned, a tablet moved to an external display). The new
    /// `Hello::display`: the largest picture it shows at one stream pixel
    /// per screen pixel. A host that can scale cheaply restarts its
    /// encoder at the size that fits and sends a keyframe; one that
    /// cannot keeps its size. A host showing a screen it made for this
    /// viewer (`Shown::Fitted`) makes it this size.
    Display {
        width: u32,
        height: u32,
        /// The new `Hello::scale`. Absent means 100.
        #[serde(default = "one_to_one", skip_serializing_if = "is_one_to_one")]
        scale: u32,
    },
    /// Viewer to host: the window or tab the picture is drawn in changed
    /// size: the new `Hello::view`, in physical pixels. A host that scales
    /// fits its picture within it from now on, as for `Display`. Sent once
    /// the size has held still a moment, not at every step of a drag, and
    /// only to a host whose `Welcome::takes` lists it; another hears the
    /// size in the next connection's `Hello`, and ignores it there.
    View {
        width: u32,
        height: u32,
    },
    /// Viewer to host: blank the host's own monitors from now on, or show
    /// them again. The host answers with `Monitors`, whose `privacy` says
    /// what came of it; they are shown again when the session ends,
    /// whatever was last asked.
    Privacy {
        on: bool,
    },
    /// Viewer to host: One Screen on or off (`monitor::OneScreen`): the
    /// host's desktop keeps just the screen shown now, and with `sized`
    /// switches it to the mode nearest the viewer's shape. The host
    /// answers with `Monitors`, whose `one_screen` says what came of it.
    /// Everything goes back when the session ends, whatever was asked.
    OneScreen {
        on: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        sized: bool,
    },
    /// Viewer to host: a screen made for it joins the desktop this way
    /// from now on, at once if there is one. The host answers with
    /// `Monitors`, whose `join` says what came of it.
    Join {
        how: crate::monitor::Join,
    },
    /// Viewer to host: is someone using the computer now? Asked before a
    /// screen becomes its main one, which takes the panel from them.
    /// Answered with `AtComputer`.
    AskAtComputer,
    /// Host to viewer: whether someone is using the computer, by its own
    /// keyboard and mouse. A system that cannot say answers yes.
    AtComputer {
        someone: bool,
    },
    /// Viewer to host: its link started or stopped costing money by the
    /// byte (a phone that moved from Wi-Fi to cellular), as
    /// `Hello::metered`.
    Metered {
        metered: bool,
    },
    /// Viewer to host: the person chose another picture preset, which asks
    /// for a new `Hello::max_fps`, `Hello::bitrate_kbps`, `Hello::gives_up`
    /// and `Hello::delay_first` from now on. The session goes on: the host steers
    /// this viewer to them, and where the picture's size or frame rate
    /// changes with them, changes its encoder at the next keyframe, as for
    /// `Display`. Sent only to a host whose `Welcome::takes` lists it; to
    /// another, the viewer connects again with the new `Hello`.
    Preset {
        max_fps: u32,
        bitrate_kbps: u32,
        #[serde(default, skip_serializing_if = "GivesUp::is_frame_rate")]
        gives_up: GivesUp,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        delay_first: bool,
    },
    /// Viewer to host: this viewer's picture went off its screen (a screen
    /// open behind another) or came back. Hidden, it is sent no video and
    /// does not hold the capture or the encoder; shown again, it starts
    /// from a keyframe of the screen as it is then.
    StreamHidden {
        hidden: bool,
    },
    /// Viewer to host, from an agent's session (`Hello::agent`): the part
    /// of the picture the agent is looking at now, as `[x0, y0, x1, y1]`,
    /// each a fraction of the picture from 0 to 65535 as pointer positions
    /// travel; null for the whole picture. Sent with each screenshot. The
    /// host outlines that part on its own screen. A person's viewer sends
    /// none, and a host ignores one from it.
    Looking {
        part: Option<[u16; 4]>,
    },
    /// Viewer to host: show this from now on. The host changes what it
    /// captures without a reconnect, restarts its encoder at the new size
    /// with a keyframe, and answers with `Monitors`. A monitor it does not
    /// have leaves the picture as it is.
    ChooseMonitor {
        show: crate::monitor::Shown,
    },
    /// Host to viewer: its monitors or what the picture shows changed (a
    /// monitor plugged in, unplugged, turned or resized; a choice taken).
    Monitors(crate::monitor::Monitors),
    /// Host to viewer, just before `Welcome`, to the device that opened the
    /// picture from what the computer remembers of its last session: what
    /// that was, and why it could not be shown if it could not.
    Restored(crate::monitor::Restored),
    /// Host to viewer: what the computer's own screen is showing, when
    /// the host can see more than the signed-in user's desktop (a host
    /// that starts with the computer: its sign-in screen, its lock
    /// screen, a permission prompt). Sent when a session starts and
    /// whenever it changes; a host that only ever shows the desktop
    /// sends none, and a viewer that has heard none assumes the desktop.
    Showing {
        screen: HostScreen,
        /// Whether shells and files work whoever is signed in, and so
        /// also while nobody is: a Linux host installed as a system
        /// service runs them as the computer's owner, through a helper
        /// that starts with the computer. Absent means no: they wait for
        /// a sign-in, as on Windows.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        shells: bool,
        /// Why the host cannot read the screen it names, in words for the
        /// person, while it sends a black picture in its place: a Mac's
        /// system service that macOS has not given the Screen Recording
        /// permission. Absent while the screen is read.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unreadable: Option<String>,
        /// Why what a viewer types and clicks cannot reach the screen it
        /// names, in words for the person, while the picture still comes:
        /// a Mac's sign-in and lock screens, where macOS drops every key
        /// and click a program posts. Absent while they reach it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        untypeable: Option<String>,
    },
    /// Clock probe. The sender stamps `t_us`; the peer echoes it in `Pong`.
    Ping {
        t_us: u64,
    },
    Pong {
        t_us: u64,
        peer_us: u64,
    },
    /// Host to viewer, for a viewer whose `Hello::focus_hints` asked:
    /// whether a text field has keyboard focus, so a touch client can
    /// raise or lower its keyboard. Sent once at the start, saying how
    /// things stand (a viewer raises nothing for that one), then when the
    /// focus moves and when the caret does. A host that cannot tell sends
    /// none.
    FocusHint {
        editable: bool,
        /// The field hides what is typed: a viewer turns off suggestions
        /// and shows nothing of the text.
        password: bool,
        /// Which field: changes when the focus moves to another one, and
        /// stays while only the caret moves in it.
        field: u32,
        /// The caret or the field as `[x, y, width, height]`, each a
        /// fraction of the picture from 0 to 65535, as pointer positions
        /// travel. Null when not known, or not in the picture (another
        /// monitor).
        rect: Option<[u16; 4]>,
    },
    /// Host to viewer: the pointer's shape changed. The viewer shows this
    /// as its own cursor, so the pointer moves with no network delay and
    /// still looks like the remote one.
    Cursor {
        width: u16,
        height: u16,
        /// The pixel within the image that sits on the pointer position.
        hot_x: u16,
        hot_y: u16,
        /// `width * height` pixels of straight (not premultiplied) RGBA.
        #[serde(with = "base64_bytes")]
        rgba: Vec<u8>,
    },
    /// Host to viewer, once a second: where the host's time per frame goes.
    HostStats {
        fps: f32,
        capture_ms: f32,
        encode_ms: f32,
        send_ms: f32,
        bitrate_kbps: u32,
        /// Where the host's rate controller stands.
        rate: RateState,
        /// Present while the host owes the viewer a picture and has sent
        /// none for a few seconds: what is producing nothing. A host with
        /// nothing to send says so about once a second, with `fps` 0.
        /// Absent otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        no_picture: Option<NoPicture>,
        /// The roster's name for another device viewing this computer
        /// whose slower link is what holds the picture's bitrate, frame
        /// rate or size down for everyone, when one does. Absent while
        /// this viewer's own link is the limit, or nothing is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        held_by: Option<String>,
        /// Why the picture is not in the codec this viewer asked for
        /// (`Hello::codec_asked`), in words for the person: present while
        /// it is not. Absent otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        codec_note: Option<String>,
    },
    /// Host to viewer: every device that has this computer's screen open
    /// now, this viewer's own session among them (`you`). Sent after
    /// `Welcome` and whenever a device joins or leaves.
    Viewers {
        viewers: Vec<Viewer>,
    },
    /// Viewer to host: end the session numbered `id` (`Viewer::id`) on
    /// this computer. One of the person's devices disconnecting another:
    /// that session is closed with [`CLOSE_TAKEN_OVER`] and this device's
    /// name. A viewer disconnects every other at once (Disconnect Others)
    /// by sending one for each. A number that is not a session's, or is
    /// this session's own, does nothing.
    RemoveViewer {
        id: u32,
    },
    /// Host to viewer: run the motors of the controller in `slot`, `low`
    /// (the heavy, low-frequency one) and `high` (the light one) from 0 to
    /// 65535, for `ms` milliseconds; `ms` 0 stops them. Sent only to a
    /// viewer whose `Hello::gamepads` said it plays rumble.
    Rumble {
        slot: u8,
        low: u16,
        high: u16,
        ms: u16,
    },
    /// Host to viewer: what the host presents of the controller in `slot`,
    /// sent after it arrives. The viewer turns on that controller's
    /// sensors and sends `SensorsDatagram`s only for what is true here.
    PadFeatures {
        slot: u8,
        motion: bool,
        touchpad: bool,
    },
    /// Host to viewer: a game set the light of the controller in `slot`.
    PadLight {
        slot: u8,
        red: u8,
        green: u8,
        blue: u8,
    },
    /// Host to a guest: what it may do changed (the owner gave it the
    /// keyboard and mouse, or took them back). The host enforces it
    /// whatever the guest's app does with this; the message is so the app
    /// can say so.
    Seat(Seat),
    /// Viewer to host: tell this viewer where the pointer is even while it
    /// is the one moving it (section 6.3 of the protocol). A viewer with
    /// the mouse locked has no pointer of its own to draw, so it draws the
    /// host's, for a program that shows none in the picture.
    FollowPointer {
        on: bool,
    },
    /// Viewer to host: draw the pointer into the picture for this viewer
    /// from now on, or stop (`Hello::draw_pointer`, changed mid-session).
    /// The picture is shared, so it carries the pointer while any of its
    /// viewers asks.
    DrawPointer {
        on: bool,
    },
    /// Host to viewer: whether the picture carries the pointer now. Sent
    /// after `Welcome` to a viewer that asked (`DrawPointer`), and whenever
    /// it changes. False when the host cannot draw it there: the viewer
    /// then draws the pointer itself from `Cursor`.
    PointerDrawn {
        drawn: bool,
    },
    /// Viewer to host: carry this device's microphone from now on (audio
    /// datagrams follow, `crate::audio`), or stop. Only ever sent because
    /// the person turned it on; a reconnect asks again.
    Microphone {
        on: bool,
    },
    /// Host to viewer, answering `Microphone`: whether the host now plays
    /// what arrives into a microphone of its own, and if not, why.
    MicrophoneState {
        on: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
    },
    /// Host to viewer, between `Hello` and `Welcome`: the host cannot
    /// answer yet because its owner is being asked, in a dialog on its
    /// screen, to allow screen sharing. The viewer keeps waiting for
    /// `Welcome` or `Bye`, past the wait it gives a host that says nothing.
    AskingOwner {
        /// In words for a person, without a full stop.
        reason: String,
    },
    /// Either side, before closing on purpose.
    Bye {
        reason: String,
    },
    /// Either side of a join (`join`, `pair_invite`), in place of `Bye`
    /// when the other side turns the code away for a reason the person
    /// acts on: which one, so each app says it in its own words with the
    /// next step, and nothing reads a sentence for it.
    JoinRefused {
        why: JoinRefusal,
        /// The system's own words, for `key_not_kept`: why the key wasn't
        /// kept. Empty otherwise.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
    },

    // Guests: a device outside the fleet, let in to this one computer by
    // an invite (`crate::guest`). The first two answer a guest in its
    // exchange (`Purpose::Guest`); the rest are between one of the owner's
    // devices and the host, on the stream after an `invite` exchange.
    /// Host to guest, after the proofs: the people who can let it in are
    /// being asked. `GuestWelcome` or `Bye` follows.
    GuestWaiting,
    /// Host to guest: it is let in. A viewing session follows on the next
    /// stream. Nothing of the fleet is in it: not its ID, its roster or
    /// any device's name.
    GuestWelcome {
        /// The computer's own name for itself.
        name: String,
        /// What the guest may do as it joins.
        seat: Seat,
    },
    /// Host to a guest in a browser alone: another certificate takes the
    /// place of the one its link names, within a few hours at most, and
    /// this is its SHA-256, base64url (`crate::guest::web`). Said on the
    /// session the guest already proved, so a visit of many days can
    /// still reconnect. Browsers take a pinned certificate for two weeks
    /// at most.
    GuestCertificate {
        sha256: String,
    },
    /// Owner's device to host: make an invite. Unused, it ends after
    /// [`crate::guest::UNUSED_SECS`]; used, it lasts while its guest is
    /// there and [`crate::guest::AWAY_SECS`] after, unless its owner ends
    /// it sooner. `ask` false lets the
    /// first device that proves the link in without asking anyone.
    /// `elsewhere` says the guest is somewhere else on the internet: the
    /// host then asks its router to open the guest port for as long as an
    /// invite like this lives, and the link names the public address.
    /// Answered with `Guests`, whose `made` is the new invite's number.
    GuestInvite {
        ask: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        elsewhere: bool,
        /// Which of the computer's screens the guest may see. Absent means
        /// its main monitor alone.
        #[serde(default)]
        screens: GuestScreens,
    },
    /// Owner's device to host: let the device numbered `asker`
    /// (`Asker::id`) of those asking with invite `invite` in, or turn it
    /// away. Turned away, the invite stays open for the right device.
    GuestAnswer {
        invite: u32,
        asker: u32,
        let_in: bool,
    },
    /// Owner's device to host: what the guest of invite `invite` may do
    /// from now on, whether or not it is viewing now. A field left out
    /// stays as it is. Taking something back stops that guest's next
    /// event and lets go of what it held.
    GuestGrant {
        invite: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        controller: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keyboard_mouse: Option<bool>,
        /// Which of the computer's screens the guest may see from now on,
        /// in force from the next frame.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        screens: Option<GuestScreens>,
    },
    /// Owner's device to host: end invite `invite` now, and its guest's
    /// session with it.
    GuestEnd {
        invite: u32,
    },
    /// Host to owner's device: every invite this computer holds, sent when
    /// the stream opens, after each request and whenever one changes.
    Guests {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        invites: Vec<InviteState>,
        /// The number of the invite the request before this made.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        made: Option<u32>,
        /// Why the request before this was not done, for a person.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refused: Option<String>,
        /// The computer's monitors as it last listed them, in screen order
        /// and with the names its viewers see, for choosing which a guest
        /// may see. Absent while it has listed none since it started.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        monitors: Vec<crate::monitor::Monitor>,
    },

    // The fleet exchange: the first bidirectional stream of every
    // connection, opened by the client before the stream that carries
    // `Hello`. See `FleetHello`.
    /// Client to host, first message of a connection. Says what the
    /// connection is for and which fleet roster the client holds.
    FleetHello {
        version: u16,
        purpose: Purpose,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fleet: Option<FleetState>,
        /// With [`Purpose::Guest`]: the number of the invite the caller
        /// holds (`crate::guest::GuestLink::invite`). Absent otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        invite: Option<u32>,
    },
    /// Host to client, answer to `FleetHello` (except when pairing). Carries
    /// the host's signed roster when the client's is older or absent.
    FleetWelcome {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fleet: Option<FleetState>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        roster: Option<String>,
        /// The other rosters the host holds, each signed apart from
        /// `roster` by another admin device. Sent with it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        rivals: Vec<String>,
        /// What else the host serves right now. Sent to a viewing device;
        /// absent for another host of the fleet and for a device that
        /// proved the recovery code.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        services: Option<HostServices>,
        /// What the host says about waking it, signed by its key, and the
        /// newest it holds of the fleet's other hosts' (`crate::wake`).
        /// Sent only to a viewing member.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        wake: Vec<crate::wake::WakeCard>,
        /// The key this host has made to replace the one it answers with,
        /// and that key's proof, naming the old one. Sent only to a viewing
        /// member, until an admin device signs the new key in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key_change: Option<ViewerKey>,
    },
    /// A signed roster, sent by the side holding the newer one. The text is
    /// the roster document exactly as signed.
    Roster {
        signed: String,
    },
    /// The fleet's root signing key, PKCS#8 DER, inside an authenticated
    /// connection: admin to a machine joining by
    /// its code (`Join`), admin to the viewing key a hand-over names
    /// (`HandOver`).
    RootKey {
        #[serde(with = "base64_bytes")]
        pkcs8: Vec<u8>,
    },
    /// Pairing, both ways: a SPAKE2 message keyed by the join code. The
    /// joining machine's carries the name it asks for and, when it shares
    /// its screen, where its host is found: its TLS key is then a host key.
    PairStart {
        /// The name the joining machine asks for; empty from the admin.
        name: String,
        #[serde(with = "base64_bytes")]
        spake: Vec<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        /// What the person called the joining machine, as typed ("Mom's
        /// iPhone"), when that is more than `name` says: the fleet shows
        /// it as the machine's name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// From a guest in a browser alone, which shows no certificate:
        /// the public key it keeps, as a SubjectPublicKeyInfo, DER
        /// (`crate::guest::web`). It proves it holds that key in its
        /// `PairConfirm`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "base64_bytes_or_none"
        )]
        key: Option<Vec<u8>>,
    },
    /// Pairing, both ways: proof of the shared key, bound to this TLS
    /// connection. The admin's goes first. A host's may also name the
    /// key its machine views with, so the one pairing admits both, and a
    /// guest in a browser proves the key its `PairStart` named.
    PairConfirm {
        #[serde(with = "base64_bytes")]
        mac: Vec<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        viewer: Option<ViewerKey>,
        /// From a machine whose host is a system service, which listens
        /// with its viewing key: the service's key, vouching for that
        /// viewing key for a few minutes, on an administrator's approval.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vouch: Option<HostVouch>,
    },
    /// Host to client: the fleet exchange is over, and the roster version
    /// the host holds now, with the ID of the fleet it is of: after the
    /// root key was replaced, a host that did not follow still names the
    /// ID from before.
    FleetDone {
        roster_version: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fleet: Option<String>,
    },
    /// Caller to host, right after a `FleetHello` whose purpose is
    /// `recover`: proof for this connection that the caller holds the
    /// fleet's recovery key (`pace_network::recovery`). The caller's device
    /// key is one no roster lists.
    Recover {
        #[serde(with = "base64_bytes")]
        proof: Vec<u8>,
    },
    /// Host to host, on the stream after a `witness` exchange: lines of
    /// the sender's audit log, exactly as it wrote them, for the receiver
    /// to keep (`pace_network::witness`). An empty `lines` only asks what
    /// the receiver holds.
    Witness {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        lines: Vec<String>,
    },
    /// Answer to `Witness`: the number of the sender's newest entry the
    /// receiver now holds, 0 for none, and that entry's line exactly as
    /// it was handed over. The line is the proof: the sender checks its
    /// own signature on it before it believes the number, so a witness
    /// cannot claim to hold entries the sender never wrote and move its
    /// numbering (`pace_network::witness::Holds::proved`).
    Witnessed {
        seq: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<String>,
    },
    /// Host to client, instead of `FleetWelcome`: the roster removed the
    /// client's key. `signed` is the host's roster exactly as signed, which
    /// the client checks against the root key it holds: a host's word that
    /// a device was removed proves nothing, a roster signed by the fleet's
    /// root key does. Sent only to a client whose hello names this fleet.
    Removed {
        signed: String,
    },
    /// Member to host, on the stream after a `wake` exchange: send the
    /// magic packet for the host this card describes. The host checks the
    /// card against its own roster and sends only to the hardware
    /// addresses it names.
    WakeRequest {
        card: crate::wake::WakeCard,
    },
    /// Host to member, answer to `WakeRequest`: where it sent the packet.
    WakeReport {
        sent: Vec<crate::wake::WakeSent>,
        /// Whether the sender shares a local network with the sleeping
        /// machine, judged from both machines' facts. False means it tried
        /// the broadcast addresses anyway.
        same_network: bool,
    },
    /// Admin to host, on the stream after an `audit` exchange: the newest
    /// `limit` entries of the host's audit log before entry `before` (the
    /// newest of all when absent). `proof` is the fleet root key's
    /// signature over this connection, the host's key and the request
    /// (`pace_network::audit`): only an admin device reads a
    /// host's log.
    AuditRead {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<u64>,
        limit: u32,
        #[serde(with = "base64_bytes")]
        proof: Vec<u8>,
        /// Whose log: absent for the host's own, or the device key
        /// fingerprint of another host of the fleet, for the copy of that
        /// host's log this one keeps as its witness.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        of: Option<String>,
    },
    /// Host to admin, answer to `AuditRead`: the entries, oldest first,
    /// how many the log holds, and whether its hash chain is intact.
    AuditEntries {
        entries: Vec<AuditLine>,
        total: u64,
        intact: bool,
        /// What is wrong with it, in words: where its chain breaks, or
        /// what a host sent its witness that did not fit what it held.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        problems: Vec<String>,
        /// Base64 of the SubjectPublicKeyInfo of the host whose log this
        /// is, as the answering host wrote it down from the connection
        /// that handed the lines over. Only in a witness's copy (`of`
        /// named a host): the reader checks its fingerprint against the
        /// roster and then checks every line's signature against it, so
        /// that a copy is evidence of what that host signed and of
        /// nothing else.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signer: Option<String>,
        /// Base64 of the SubjectPublicKeyInfo of each key this host signed
        /// its log with before its current one, which it counts lines of
        /// because its roster says that key became this one (a key a
        /// system service replaced). Only with the host's own log, at most
        /// [`MAX_AUDIT_EARLIER`]. The reader counts a line signed by one
        /// only where its own roster says the same, so naming a key here
        /// proves nothing by itself.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        earlier: Vec<String>,
    },
}

/// Most audit entries one `AuditRead` returns.
pub const MAX_AUDIT_READ: u32 = 200;

/// Most earlier keys an `AuditEntries` names; a reader looks at no more.
pub const MAX_AUDIT_EARLIER: usize = 16;

/// Most characters of an audit entry's `summary` or `result` sent to a
/// reader; the host's own log keeps them whole.
pub const MAX_AUDIT_TEXT: usize = 512;

/// One entry of a host's audit log, as a reader is sent it: the log's own
/// fields (docs/protocol.md section 11.3), the texts cut at
/// [`MAX_AUDIT_TEXT`] characters.
///
/// The fields the chain and the signature are made of (`prev`, `key`,
/// `hash`, `signature`) travel too, so a reader can hash the entry
/// itself, check that the host whose log it is signed exactly these
/// words, and follow the chain through a copy it was handed by somebody
/// else. Where a text was cut on the way the hash will not match, and the
/// reader says so instead of taking the words on trust.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditLine {
    pub seq: u64,
    pub time: String,
    /// The device that acted, by its name in the roster.
    pub device: String,
    pub node: String,
    pub action: String,
    pub summary: String,
    pub result: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<u64>,
    /// The hash of the entry before it, as the log has it.
    #[serde(default)]
    pub prev: String,
    /// The fingerprint the caller proved in TLS, when the entry has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The entry's own hash, as the log has it: what two copies of an
    /// entry are compared by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    /// Base64 of the signature of the host whose log it is over that hash
    /// (`pace_network::witness::LINE_CONTEXT`). A reader counts a copy as
    /// evidence only where this verifies under the key the roster gives
    /// that host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// In a witness's copy: when it received the entry, seconds since the
    /// Unix epoch by its own clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received: Option<u64>,
}

/// The host's rate controller, as `HostStats` reports it: what the stream
/// aims at now and why.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RateState {
    /// The bitrate everything the session sends aims at: video, its parity
    /// and sound.
    pub target_kbps: u32,
    /// The frame rate the host captures at now.
    pub fps: u32,
    /// Whether the stream has been reduced: the target is below the cap
    /// agreed at connect because the path showed a limit, or the frame
    /// rate or size below what was agreed, for the network, or (with
    /// `decoder`) for the viewer's decoder, or (with `encoder`) for the
    /// host's own encoder.
    pub reduced: bool,
    /// The frame rate or size is lower because the viewer's decoder did
    /// not keep up with more: its receiver reports said frames waited for
    /// it (`crate::report`). With `held_by`, that device's decoder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub decoder: bool,
    /// The frame rate or size is lower because the host's own encoder did
    /// not keep up with more: a frame took longer to capture and encode
    /// than its slot. Nothing the viewer or its connection can change.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub encoder: bool,
    /// The queue in front of the viewer, in milliseconds, as the controller
    /// estimates it.
    pub queue_ms: f32,
    /// Share of packets lost lately, in percent.
    pub loss_percent: f32,
    /// The picture's size, in percent of the size agreed (each side).
    /// 100 unless the host scaled it down for the network.
    pub scale_percent: u8,
}

/// A display scale of 100 percent: one physical pixel a point.
fn one_to_one() -> u32 {
    100
}

fn is_one_to_one(scale: &u32) -> bool {
    *scale == 100
}

/// Why a host is sending no picture, as `HostStats` says it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoPicture {
    /// The stage that is producing nothing.
    pub stage: Stage,
    /// How long the host has owed the viewer a picture, in milliseconds:
    /// since the session started, the viewer asked for a keyframe, or the
    /// encoder restarted.
    pub owed_ms: u32,
    /// What is producing nothing, in words for a person, without a
    /// capital or a full stop: "its encoder (Apple VideoToolbox) returned
    /// nothing for all 180 frames it was given at 1366x768".
    pub reason: String,
}

/// A stage of the host's video pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// The screen capture delivered no picture.
    Capture,
    /// The encoder was given pictures and returned nothing, or never
    /// finished one.
    Encoder,
    /// A stage this viewer does not know, from a newer host.
    #[serde(other)]
    Other,
}

/// What a connection is for, said in `FleetHello`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// A viewing session follows on the next stream. A computer other
    /// devices already have open is joined: they stay.
    View,
    /// A viewing session follows, as with `View`, and every other
    /// device's session on this computer ends ([`CLOSE_TAKEN_OVER`]):
    /// Disconnect Others, for a session left open in another room. Sent
    /// only after the person chose it; the host takes it from the devices
    /// it would let view and from no other key.
    TakeOver,
    /// Only compare rosters and pass the newer one on.
    Sync,
    /// Hand the host the root key, as releases to 0.1.8 did for a computer
    /// that opens no other: refused by every host.
    Promote,
    /// Add a machine that is waiting to join a fleet with a join code
    /// (`pace_network::join`): the pairing messages follow, keyed by the
    /// code's secret.
    Join,
    /// A new device dials an admin device that is showing a single-use pairing
    /// invite (`pace_network::join::accept_invite`): SPAKE2 proves the
    /// invite's secret, the admin device approves explicitly, and the signed
    /// roster follows.
    PairInvite,
    /// A member asks the host to wake another machine of the fleet: a
    /// `WakeRequest` follows on the next stream. Every host answers it,
    /// sending the packet from its own network.
    Wake,
    /// An admin device reads the host's audit log: an
    /// `AuditRead` follows on the next stream.
    Audit,
    /// A device whose key no roster lists, holding the fleet's recovery
    /// code: a `Recover` proof follows on this stream, then the host's
    /// roster, and the caller may pass on the roster that puts it in the
    /// fleet (`pace_network::recovery`).
    Recover,
    /// Another host of the fleet, with its host key: it hands over lines
    /// of its audit log for this host to keep (`Witness`), on the next
    /// stream. Rosters are compared first, as in any exchange.
    Witness,
    /// A viewing device at an admin device that is offering it the fleet's
    /// root key (`pace_network::handover`): the admin answers with the roster
    /// that makes the caller an admin, then `RootKey`, and the caller says
    /// `FleetDone`. Only to the viewing key the offer names.
    HandOver,
    /// A device outside the fleet, holding an invite to this one computer
    /// (`crate::guest`): the hello names the invite, the pairing messages
    /// follow keyed by its secret, and the host answers `GuestWaiting`,
    /// then `GuestWelcome` or `Bye`. Heard only at the host's guest port,
    /// and only while an invite lives.
    Guest,
    /// One of the owner's devices looks after this computer's guests:
    /// invites made and ended, who asks let in or turned away, what each
    /// may do (`GuestInvite` and the messages beside it), on the next
    /// stream, where the host says how its invites stand (`Guests`).
    Invite,
}

/// What a host serves besides its screen, as it says in its welcome, so
/// a device that syncs with it learns this without asking again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostServices {
    /// SSH's TCP port, when SSH is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<u16>,
    /// The Pace Remote version the host runs, such as `0.1.0`.
    pub version: String,
    /// The roster's names for the devices that have this host's screen
    /// open now, in the order they joined (a device the roster does not
    /// list is left out). Opening the computer joins them. A peer's
    /// words, shown as plain text. Absent, and empty, while nobody has it
    /// open.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub viewers: Vec<String>,
    /// The names the guests that have this host's screen open now gave
    /// themselves, in the order their invites were made: so every device
    /// of the fleet that checks on the computer can say a stranger is
    /// watching. Strangers' words, shown as plain text. Absent, and
    /// empty, while no guest has it open.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guests: Vec<String>,
    /// The devices asking now to be let in as guests, with any invite: so
    /// every device of the fleet that checks on the computer hears a
    /// knock, not only the one holding the invite open. Their names are
    /// strangers' words, shown as plain text. Absent, and empty, while
    /// nobody is asking.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asking: Vec<Asker>,
    /// Whether SSH here carries many commands on one connection, none
    /// holding up another. Absent before 0.2.1, whose devices then open a
    /// connection for each.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ssh_shared: bool,
}

/// One device that has a computer's screen open (`Control::Viewers`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewer {
    /// The host's number for this session: it stays the same for as long
    /// as the session lasts, and no two sessions open at once share one.
    pub id: u32,
    /// The roster's name for the device; empty when the roster does not
    /// list it. A peer's word, shown as plain text.
    pub name: String,
    /// This entry is the session the message was sent on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub you: bool,
    /// The entry is a guest, and `name` the name it gave itself: its own
    /// word, so every place that shows it says "Guest" first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guest: bool,
    /// What a guest may do, as the owner's devices are told it. Absent in
    /// what a guest is sent, and for the owner's own devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat: Option<Seat>,
    /// Which of the computer's screens a guest may see, as the owner's
    /// devices are told it, beside `seat`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screens: Option<GuestScreens>,
    /// A guest sent nothing of the picture now, and why, as the owner's
    /// devices are told it. Absent while it sees the picture, and in
    /// what a guest is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unseen: Option<GuestUnseen>,
}

/// What a guest may do on a computer beside watching and hearing it. The
/// host's injector enforces it; a guest's app only shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Seat {
    /// One game controller, its Guide button withheld.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub controller: bool,
    /// The keyboard and the mouse: the owner's hands at that computer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keyboard_mouse: bool,
}

/// Which of a computer's screens a guest may see. The host enforces it:
/// a guest is sent the picture only while it shows a screen the guest may
/// see, and its input reaches the computer only then.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuestScreens {
    /// The computer's main monitor alone: the one its system calls
    /// primary, or its only monitor. The host names it (`Monitor`) as
    /// soon as it knows its monitors, so it never moves to another
    /// monitor afterwards. A computer with several monitors and none
    /// called primary (Sway, Hyprland, an X11 desk without one) has no
    /// main monitor, and refuses an invite to it: a guess would show a
    /// stranger a monitor nobody chose.
    #[default]
    Main,
    /// Every screen, whichever the picture shows.
    All,
    /// This one monitor alone, by its `id` (`crate::monitor::Monitor`):
    /// never another, a monitor plugged in later, or every monitor as one
    /// picture.
    Monitor(String),
}

impl GuestScreens {
    /// The one monitor meant, as an id: `None` for every screen, and for
    /// the main monitor before the host has named it.
    pub fn monitor(&self) -> Option<&str> {
        match self {
            Self::Monitor(id) => Some(id),
            Self::Main | Self::All => None,
        }
    }
}

/// Why one side of a join turned the code away (`Control::JoinRefused`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JoinRefusal {
    /// The proof was made with another code: one mistyped, or an older
    /// one (each code works once). Tries are left.
    WrongCode,
    /// Three wrong codes were tried: this code no longer works, and the
    /// side that shows it needs a new one.
    CodeSpent,
    /// Nothing here waits for this kind of join: a computer already
    /// sharing, a device waiting with a code of its own when an admin
    /// device's code was typed, or one showing a code when its own was.
    NotWaiting,
    /// The person at the admin device chose Cancel.
    Declined,
    /// The admin device couldn't use its fleet key (its person didn't
    /// confirm). The same code still works.
    KeyLocked,
    /// The joining device couldn't keep the fleet key it was given (its
    /// person declined the system's prompt): it joined nothing, and the
    /// same code still works.
    KeyNotKept,
}

/// Why a guest is sent nothing of the picture as it is now
/// (`InviteState::unseen`, `Viewer::unseen`): it may see one monitor, and
/// the picture shows something else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuestUnseen {
    /// The monitor it may see is not there: unplugged, turned off, or not
    /// yet known.
    Gone,
    /// The picture shows something else: another monitor, every monitor
    /// as one picture, or a screen made for one of the owner's devices.
    Elsewhere,
    /// One Screen is on: every window of the desktop was moved onto one
    /// screen, so even the guest's own shows what it was not invited to.
    OneScreen,
}

/// One invite, as the host tells the owner's devices (`Control::Guests`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteState {
    /// Its number, which the requests name it by.
    pub invite: u32,
    /// The link to hand to the guest (`crate::guest::GuestLink`).
    pub link: String,
    /// When it ends unless something changes, seconds since the Unix
    /// epoch: while nobody has used it, when the link stops working
    /// ([`crate::guest::UNUSED_SECS`] after it was made); once a guest is
    /// let in, [`crate::guest::AWAY_SECS`] after that guest left. Absent
    /// while its guest is there: it then has no end but its owner's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<u64>,
    /// Whether someone is asked before a device is let in.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ask: bool,
    /// The name the device it was used by gave itself; absent while
    /// nobody has been let in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest: Option<String>,
    /// Whether that guest has the screen open now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub here: bool,
    /// Its guest is here and sent nothing of the picture now, and why:
    /// what the owner's devices show decides what a guest of one monitor
    /// sees. Absent while the guest sees the picture, and while it is not
    /// here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unseen: Option<GuestUnseen>,
    /// What its guest may do.
    pub seat: Seat,
    /// Which of the computer's screens its guest may see.
    #[serde(default)]
    pub screens: GuestScreens,
    /// The devices asking to be let in with it now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asking: Vec<Asker>,
    /// How the way in from the internet stands, for an invite made for
    /// someone elsewhere. Absent for any other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elsewhere: Option<Elsewhere>,
}

/// How an invite for someone elsewhere reaches them
/// (`InviteState::elsewhere`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Elsewhere {
    /// The computer is asking its router.
    Asking,
    /// Open: the link names `at`, the public address and port, first.
    Open {
        at: SocketAddr,
        by: OpenedBy,
        /// A second way in, of the other IP version, which the link names
        /// next.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        also: Option<AlsoOpen>,
        /// Open on IPv6 alone: why IPv4 is not, so a guest with no IPv6
        /// can be told.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        no_ipv4: Option<DoorBlocked>,
    },
    /// No way in from the internet: the link works only where the
    /// computer's other addresses reach.
    Blocked { why: DoorBlocked },
}

/// The second way in of an invite open on both IPv4 and IPv6
/// (`Elsewhere::Open`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlsoOpen {
    pub at: SocketAddr,
    pub by: OpenedBy,
}

/// What opened the guest port to the internet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenedBy {
    /// The router, asked with PCP.
    Pcp,
    /// The router, asked with NAT-PMP.
    NatPmp,
    /// The router, asked with UPnP.
    Upnp,
    /// The person forwarded the port on the router themselves.
    ByHand,
    /// Nothing was asked of a router: this computer has a public IPv6
    /// address, so only a firewall stands between it and a caller.
    Direct,
}

/// Why the guest port could not be opened to the internet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoorBlocked {
    /// Nothing on this network answers PCP, NAT-PMP or UPnP.
    NoRouter,
    /// No router was asked: this computer has no IPv4 network with a
    /// router where the guest port is open, or it is a stand-in machine
    /// with no test router named.
    NotAsked,
    /// The router answered and would not open the port.
    Refused,
    /// The router's own outside address is a carrier's shared one
    /// (100.64.0.0/10): nothing from the internet reaches it.
    CarrierNat,
    /// The router's outside address is itself private: it sits behind
    /// another router.
    DoubleNat,
    /// Another device on this network already holds the port.
    Taken,
    /// This computer's own firewall would drop callers from the internet.
    Firewall,
    /// The router stopped holding the port after it was opened.
    Lost,
}

/// A device asking to be let in with an invite (`InviteState::asking`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asker {
    /// The host's number for it, which `Control::GuestAnswer` names.
    pub id: u32,
    /// The name it gave itself. A stranger's word, shown as plain text.
    pub name: String,
    /// The address it calls from.
    pub from: String,
}

/// Most guests one computer has at once: invites a device was let in
/// with that have not ended.
pub const MAX_GUESTS: usize = 3;

/// Most devices that may have one computer's screen open at once.
pub const MAX_VIEWERS: usize = 8;

/// The QUIC close code a host turns a viewer away with while as many
/// devices have its screen open as may ([`MAX_VIEWERS`]). The close's
/// reason names them, as a sentence's end ("laptop, tablet and 6 more").
pub const CLOSE_FULL: u32 = 1;

/// The QUIC close code a host ends a viewing session with when another of
/// the person's devices disconnected it: Disconnect Others, chosen as it
/// joined ([`Purpose::TakeOver`]) or while viewing
/// (`Control::RemoveViewer`). The close's reason is the roster's name for
/// the device that did. Final: the viewer does not reconnect.
pub const CLOSE_TAKEN_OVER: u32 = 8;

/// The QUIC close code a host ends a viewing session with when the person
/// at that computer chose Disconnect on its connected sign. Final: the
/// viewer does not reconnect, or Disconnect would undo itself a moment
/// later.
pub const CLOSE_DISCONNECTED: u32 = 9;

/// The QUIC close code a host ends a guest's session with when its invite
/// ended: nobody used it in time, its guest stayed away, or the owner
/// removed the guest or ended the invite. The close's reason says which. Final: the link opens nothing
/// again.
pub const CLOSE_INVITE_ENDED: u32 = 10;

/// The QUIC close code a host ends a connection with when it can't read
/// what the device sent: another protocol version, or a message it doesn't
/// know (another build of Pace Remote, most often). The close's reason is
/// the host's own software version (`0.1.0-nightly.20261124.1`), so the
/// device can say which of the two to update. Final.
pub const CLOSE_OTHER_BUILD: u32 = 11;

/// The QUIC close code a host ends an agent's session with
/// (`Hello::agent`) when the person at that computer chose Stop on the
/// agent's mark or Disconnect on its connected sign. For a while after,
/// the host turns away agent sessions from the same device with this
/// code too; the close's reason is how many seconds are left of that, in
/// digits, or empty. Final: the agent does not reconnect.
pub const CLOSE_AGENT_STOPPED: u32 = 12;

/// The reason a viewer closes its connection with (code 0) when its person
/// left. A host lets the picture go at once (protocol section 4.5).
pub const VIEWER_CLOSED: &[u8] = b"viewer closed";

/// The reason a viewer closes its connection with (code 0) when it is
/// about to connect again at once, as for a change of picture preset: a
/// host keeps what it had for it a moment, a screen made for it and the
/// privacy screen included, as for a connection that dropped (protocol
/// section 4.5).
pub const VIEWER_BACK: &[u8] = b"viewer reconnecting";

/// The key a pairing host's machine views with, and proof it holds it: a
/// signature by that key over this connection (`pace_network::pairing`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewerKey {
    /// Its SubjectPublicKeyInfo, DER: what its fingerprint is the hash of.
    #[serde(with = "base64_bytes")]
    pub key: Vec<u8>,
    /// ECDSA P-256 with SHA-256, as r and s of 32 bytes each.
    #[serde(with = "base64_bytes")]
    pub proof: Vec<u8>,
}

/// A system service's key, saying that one viewing key may pair this
/// computer into a fleet for a few minutes (`pace_network::rekey`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostVouch {
    /// The service's key: its SubjectPublicKeyInfo, DER.
    #[serde(with = "base64_bytes")]
    pub key: Vec<u8>,
    /// Until when, in seconds since 1970.
    pub until: u64,
    /// ECDSA P-256 with SHA-256, as r and s of 32 bytes each.
    #[serde(with = "base64_bytes")]
    pub proof: Vec<u8>,
}

/// Which fleet a device belongs to, and which roster it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetState {
    /// The fleet's ID: derived from its root public key.
    pub id: String,
    pub roster_version: u64,
    /// Names every roster the device holds. Two devices with one digest
    /// have nothing to give each other; two with different ones pass on
    /// what they hold, whatever the versions, since a lower version may be
    /// a change another admin device signed at the same moment.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub digest: String,
}

/// Largest cursor either side sends or accepts, per side, in pixels.
pub const MAX_CURSOR_SIDE: u16 = 256;

/// A viewer's rule for the hot spots of the pointer images a host sends
/// ([`Control::Cursor`]), one for every client. A hot spot is the image's
/// own, so the same pixels sent again with another one are drawn with the
/// first (a host that worked it out from a moving pointer sends a new
/// one with every move), and one outside the image is moved to its edge.
#[derive(Debug, Default)]
pub struct SteadyCursor {
    last: Option<SentCursor>,
}

/// The image a [`SteadyCursor`] last passed, with the hot spot drawn.
#[derive(Debug)]
struct SentCursor {
    size: (u16, u16),
    rgba: Vec<u8>,
    hot: (u16, u16),
}

impl SteadyCursor {
    /// The hot spot to draw an image with; `None` when its sizes are not
    /// ones to draw by.
    pub fn hot(
        &mut self,
        width: u16,
        height: u16,
        hot_x: u16,
        hot_y: u16,
        rgba: &[u8],
    ) -> Option<(u16, u16)> {
        let sides = 1..=MAX_CURSOR_SIDE;
        if !sides.contains(&width)
            || !sides.contains(&height)
            || rgba.len() != usize::from(width) * usize::from(height) * 4
        {
            return None;
        }
        if let Some(last) = &self.last
            && last.size == (width, height)
            && last.rgba == rgba
        {
            return Some(last.hot);
        }
        let hot = (hot_x.min(width - 1), hot_y.min(height - 1));
        self.last = Some(SentCursor {
            size: (width, height),
            rgba: rgba.to_vec(),
            hot,
        });
        Some(hot)
    }
}

/// Binary fields travel as base64 text inside the JSON.
pub(crate) mod base64_bytes {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}

/// [`base64_bytes`] for a field that may be absent.
mod base64_bytes_or_none {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        match bytes {
            Some(bytes) => super::base64_bytes::serialize(bytes, s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
        #[derive(Deserialize)]
        struct Held(#[serde(with = "super::base64_bytes")] Vec<u8>);
        Ok(Option::<Held>::deserialize(d)?.map(|held| held.0))
    }
}

/// What a host's own screen is showing (`Control::Showing`). The host
/// shares its clipboard only on the desktop, and runs shells and saves
/// files only while someone is signed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostScreen {
    /// The signed-in user's desktop.
    Desktop,
    /// Nobody is signed in.
    SignIn,
    /// Someone is signed in and the computer is locked.
    Locked,
    /// The system is asking for permission on a desktop of its own
    /// (Windows' User Account Control, Ctrl+Alt+Del's screen).
    Prompt,
}

impl HostScreen {
    /// Two lines for a viewer to show when the host says this: what the
    /// computer shows, and what that changes. `was` is what it showed
    /// before, when the viewer heard; `shells` is whether the host said
    /// shells and files work whoever is signed in (`Control::Showing`).
    /// `None` when there is nothing worth saying (the desktop, with
    /// nothing before it).
    /// `untypeable` is the host's reason what is typed and clicked can't
    /// reach the screen (`Control::Showing`), said first when given.
    pub fn notice(
        self,
        host: &str,
        was: Option<HostScreen>,
        shells: bool,
        untypeable: Option<&str>,
    ) -> Option<[String; 2]> {
        if let Some(why) = untypeable.filter(|_| self != Self::Desktop) {
            let why = crate::text::shown_within(why.trim(), 400);
            let mut detail =
                format!("You can see it, but typing and clicking there don't reach it: {why}");
            if !detail.ends_with(['.', '!', '?']) {
                detail.push('.');
            }
            let title = match self {
                Self::Locked => format!("{host} is locked."),
                Self::Prompt => format!("{host} is asking for permission."),
                _ => format!("{host} is at its sign-in screen."),
            };
            return Some([title, detail]);
        }
        Some(match self {
            Self::Desktop => {
                was.filter(|w| *w != Self::Desktop)?;
                [
                    format!("{host} shows its desktop."),
                    "The clipboard is shared again.".to_owned(),
                ]
            }
            Self::SignIn if shells => [
                format!("{host} is at its sign-in screen."),
                "Nobody is signed in: the clipboard waits until someone is. Shells and files \
                 work."
                    .to_owned(),
            ],
            Self::SignIn => [
                format!("{host} is at its sign-in screen."),
                "Nobody is signed in: the clipboard, files and shells wait until someone is."
                    .to_owned(),
            ],
            Self::Locked => [
                format!("{host} is locked."),
                "The clipboard is not shared until it is unlocked.".to_owned(),
            ],
            Self::Prompt => [
                format!("{host} is asking for permission."),
                "The clipboard is not shared while it asks.".to_owned(),
            ],
        })
    }
}

/// Two lines for a viewer to show when a host says it cannot read its
/// screen (`Control::Showing`'s `unreadable`), with its reason, and when
/// it can again (`why` is `None`).
pub fn unreadable_notice(host: &str, why: Option<&str>) -> [String; 2] {
    match why {
        Some(why) => {
            let why = crate::text::shown_within(why.trim(), 400);
            let mut chars = why.chars();
            let mut detail: String = chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect())
                .unwrap_or_default();
            if !detail.ends_with(['.', '!', '?']) {
                detail.push('.');
            }
            [format!("{host}'s screen cannot be read."), detail]
        }
        None => [
            format!("{host}'s screen can be read again."),
            "The picture is back.".to_owned(),
        ],
    }
}

/// Why a control message could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    #[error("control message of {0} bytes exceeds the limit")]
    TooLarge(usize),
    #[error("malformed control message: {0}")]
    Malformed(#[from] serde_json::Error),
}

/// What the video is about to change to (`Control::Upcoming`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Upcoming {
    /// The host's number for the change, higher than the last one's.
    pub id: u32,
    pub codec: Codec,
    pub chroma: Chroma,
    pub width: u32,
    pub height: u32,
    /// A keyframe of a blank picture, made as the stream to come is, with
    /// the parameter sets its keyframes carry: what a decoder has to see
    /// before it starts in earnest. Never shown. Empty when the host has
    /// none. At most [`Upcoming::START_MOST`] bytes.
    #[serde(with = "base64_bytes")]
    pub start: Vec<u8>,
}

impl Upcoming {
    /// The largest `start`: a blank picture takes a few hundred bytes to a
    /// few kilobytes, whatever its size.
    pub const START_MOST: usize = 64 << 10;
}

impl Control {
    /// Encodes as a 4-byte little-endian length followed by JSON.
    pub fn encode(&self) -> Vec<u8> {
        let body = serde_json::to_vec(self).expect("control messages always serialize");
        let mut out = Vec::with_capacity(4 + body.len());
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// Reads the length prefix. Returns the body length to read next.
    pub fn body_len(prefix: [u8; 4]) -> Result<usize, ControlError> {
        let len = u32::from_le_bytes(prefix) as usize;
        if len > MAX_MESSAGE {
            return Err(ControlError::TooLarge(len));
        }
        Ok(len)
    }

    /// Reads a message from its JSON body, the framing already taken off.
    pub fn decode_body(body: &[u8]) -> Result<Self, ControlError> {
        Ok(serde_json::from_slice(body)?)
    }
}

#[cfg(test)]
mod tests {

    /// A change announced ahead, and its answer, exactly as protocol
    /// section 4 has them.
    #[test]
    fn a_change_is_announced_before_it_comes() {
        let upcoming = Control::Upcoming(Upcoming {
            id: 3,
            codec: Codec::Hevc,
            chroma: Chroma::Yuv444,
            width: 1920,
            height: 1080,
            start: vec![0, 0, 0, 1, 0x40],
        });
        let text = serde_json::to_string(&upcoming).unwrap();
        assert_eq!(
            text,
            r#"{"type":"upcoming","id":3,"codec":"hevc","chroma":"444","width":1920,"height":1080,"start":"AAAAAUA="}"#
        );
        assert_eq!(serde_json::from_str::<Control>(&text).unwrap(), upcoming);
        let ready = Control::UpcomingReady { id: 3 };
        let text = serde_json::to_string(&ready).unwrap();
        assert_eq!(text, r#"{"type":"upcoming_ready","id":3}"#);
        assert_eq!(serde_json::from_str::<Control>(&text).unwrap(), ready);
    }

    /// What a host keeps for a viewer that leaves depends on these words,
    /// exactly as protocol section 4.5 has them.
    #[test]
    fn a_viewer_says_whether_it_comes_back() {
        assert_eq!(VIEWER_CLOSED, b"viewer closed");
        assert_eq!(VIEWER_BACK, b"viewer reconnecting");
    }

    /// An invite open on both IP versions names both on the wire, and
    /// one open on one of them carries neither of the extra fields.
    #[test]
    fn a_way_in_on_both_ip_versions_travels_whole() {
        let both = Elsewhere::Open {
            at: "[2001:db8:1::20]:47603".parse().unwrap(),
            by: OpenedBy::Pcp,
            also: Some(AlsoOpen {
                at: "203.0.113.7:47603".parse().unwrap(),
                by: OpenedBy::Upnp,
            }),
            no_ipv4: None,
        };
        let text = serde_json::to_string(&both).unwrap();
        assert_eq!(
            text,
            r#"{"state":"open","at":"[2001:db8:1::20]:47603","by":"pcp","also":{"at":"203.0.113.7:47603","by":"upnp"}}"#
        );
        assert_eq!(serde_json::from_str::<Elsewhere>(&text).unwrap(), both);

        let alone = Elsewhere::Open {
            at: "[2001:db8:1::20]:47603".parse().unwrap(),
            by: OpenedBy::Direct,
            also: None,
            no_ipv4: Some(DoorBlocked::CarrierNat),
        };
        let text = serde_json::to_string(&alone).unwrap();
        assert_eq!(
            text,
            r#"{"state":"open","at":"[2001:db8:1::20]:47603","by":"direct","no_ipv4":"carrier_nat"}"#
        );
        assert_eq!(serde_json::from_str::<Elsewhere>(&text).unwrap(), alone);

        let unasked = Elsewhere::Blocked {
            why: DoorBlocked::NotAsked,
        };
        let text = serde_json::to_string(&unasked).unwrap();
        assert_eq!(text, r#"{"state":"blocked","why":"not_asked"}"#);
        assert_eq!(serde_json::from_str::<Elsewhere>(&text).unwrap(), unasked);
    }

    use super::*;

    /// A viewer reconnects after any close it does not know as final, so
    /// these numbers are the wire format.
    #[test]
    fn the_final_close_codes_keep_their_numbers() {
        assert_eq!(
            (
                CLOSE_FULL,
                CLOSE_TAKEN_OVER,
                CLOSE_DISCONNECTED,
                CLOSE_INVITE_ENDED
            ),
            (1, 8, 9, 10)
        );
    }

    /// Section 5.2's `showing`, as the specification's example has it.
    #[test]
    fn a_host_says_which_screen_it_shows() {
        for (screen, name) in [
            (HostScreen::Desktop, "desktop"),
            (HostScreen::SignIn, "sign_in"),
            (HostScreen::Locked, "locked"),
            (HostScreen::Prompt, "prompt"),
        ] {
            let json = format!(r#"{{"type":"showing","screen":"{name}"}}"#);
            let msg = Control::Showing {
                screen,
                shells: false,
                unreadable: None,
                untypeable: None,
            };
            assert_eq!(Control::decode_body(json.as_bytes()).unwrap(), msg);
            assert_eq!(&msg.encode()[4..], json.as_bytes());
        }
        // The desktop is worth a line only after something else.
        assert!(
            HostScreen::Desktop
                .notice("build-box", None, false, None)
                .is_none()
        );
        assert!(
            HostScreen::Desktop
                .notice("build-box", Some(HostScreen::Locked), false, None)
                .is_some()
        );
        let [title, detail] = HostScreen::SignIn
            .notice("build-box", None, false, None)
            .unwrap();
        assert!(title.contains("build-box") && title.contains("sign-in screen"));
        assert!(detail.contains("clipboard") && detail.contains("shells wait"));
        // A host that runs shells as its owner whoever is signed in says
        // so, and the line does not claim they wait.
        let [_, detail] = HostScreen::SignIn
            .notice("studio", None, true, None)
            .unwrap();
        assert!(detail.contains("Shells and files work"));
    }

    /// A viewer's word that its picture went off its screen, as the wire
    /// spells it: the host sends it no video until it says otherwise.
    #[test]
    fn stream_hidden_is_spelled_on_the_wire() {
        for hidden in [true, false] {
            let message = Control::StreamHidden { hidden };
            let json = serde_json::to_value(&message).unwrap();
            assert_eq!(json["type"], "stream_hidden");
            assert_eq!(json["hidden"], hidden);
            let back: Control = serde_json::from_value(json).unwrap();
            assert!(matches!(back, Control::StreamHidden { hidden: h } if h == hidden));
        }
    }

    /// A preset chosen mid-session, as the wire spells it: the session goes
    /// on, so a host that misread it would steer to the wrong frame rate or
    /// bitrate with nothing to say so.
    #[test]
    fn preset_is_spelled_on_the_wire() {
        let message = Control::Preset {
            max_fps: 120,
            bitrate_kbps: 80_000,
            gives_up: GivesUp::Size,
            delay_first: true,
        };
        let json = serde_json::to_value(&message).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "preset",
                "max_fps": 120,
                "bitrate_kbps": 80_000,
                "gives_up": "size",
                "delay_first": true,
            })
        );
        assert_eq!(serde_json::from_value::<Control>(json).unwrap(), message);
        // Giving up the frame rate is the default, and goes unsaid.
        let back: Control =
            serde_json::from_str(r#"{"type":"preset","max_fps":60,"bitrate_kbps":0}"#).unwrap();
        assert_eq!(
            back,
            Control::Preset {
                max_fps: 60,
                bitrate_kbps: 0,
                gives_up: GivesUp::FrameRate,
                delay_first: false,
            }
        );
    }

    /// Games from a viewer of 0.1.6 or 0.1.7 names 80 Mb/s, which nobody
    /// chose; any other bitrate is a person's own word and stands.
    #[test]
    fn only_an_older_viewers_games_is_read_as_a_later_ones() {
        assert_eq!(asked_of(80_000, GivesUp::Size, false), (0, true));
        assert_eq!(asked_of(79_999, GivesUp::Size, false), (79_999, false));
        assert_eq!(asked_of(80_000, GivesUp::FrameRate, false), (80_000, false));
        assert_eq!(asked_of(0, GivesUp::Size, false), (0, false));
        assert_eq!(asked_of(0, GivesUp::Size, true), (0, true));
    }

    /// The window or tab a viewer draws the picture in, in its hello and as
    /// it changes: a host that misread it would send a picture too small
    /// for the window, or larger than it draws.
    #[test]
    fn view_travels_in_hello_and_on_its_own() {
        let message = Control::View {
            width: 1600,
            height: 900,
        };
        let json = serde_json::to_value(&message).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "view", "width": 1600, "height": 900})
        );
        assert_eq!(serde_json::from_value::<Control>(json).unwrap(), message);
        let hello = br#"{"type":"hello","version":3,"name":"v","codecs":["h264"],"max_fps":60,"bitrate_kbps":0,"display":[2560,1440],"view":[1600,900]}"#;
        assert!(matches!(
            Control::decode_body(hello).unwrap(),
            Control::Hello {
                display: Some([2560, 1440]),
                view: Some([1600, 900]),
                ..
            }
        ));
        // Absent, the whole display.
        let plain = br#"{"type":"hello","version":3,"name":"v","codecs":["h264"],"max_fps":60,"bitrate_kbps":0}"#;
        assert!(matches!(
            Control::decode_body(plain).unwrap(),
            Control::Hello { view: None, .. }
        ));
    }

    #[test]
    fn round_trips_through_the_length_prefix() {
        let msg = Control::Welcome {
            version: 0,
            name: "host".into(),
            codec: Codec::Hevc,
            chroma: Chroma::Yuv444,
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_kbps: 20_000,
            encoder: "NVIDIA NVENC".into(),
            audio: Some(crate::audio::AudioState::Off("no sound server".into())),
            os: "macos".into(),
            gamepads: None,
            monitors: crate::monitor::Monitors {
                one_screen: None,
                monitors: Vec::new(),
                shown: crate::monitor::Shown::All,
                all: true,
                chosen_on_host: false,
                all_size: None,
                added: None,
                join: None,
                fitted: None,
                privacy: None,
                withheld: None,
                only_screen: false,
            },
            takes: vec![Takes::View],
        };
        let bytes = msg.encode();
        let len = Control::body_len(bytes[..4].try_into().unwrap()).unwrap();
        assert_eq!(len, bytes.len() - 4);
        assert_eq!(Control::decode_body(&bytes[4..]).unwrap(), msg);
    }

    /// A viewer that does not read this as "keep waiting" gives up on a
    /// host whose owner has not reached the dialog yet.
    #[test]
    fn a_host_asking_its_owner_is_spelled_as_documented() {
        let msg = Control::AskingOwner {
            reason: "studio is waiting for its owner".into(),
        };
        let bytes = msg.encode();
        let body: serde_json::Value = serde_json::from_slice(&bytes[4..]).unwrap();
        assert_eq!(body["type"], "asking_owner");
        assert_eq!(body["reason"], "studio is waiting for its owner");
        assert_eq!(Control::decode_body(&bytes[4..]).unwrap(), msg);
    }

    /// Off carries the host's reason; on carries none on the wire.
    #[test]
    fn a_microphone_is_asked_for_and_answered() {
        for msg in [
            Control::FollowPointer { on: true },
            Control::Microphone { on: true },
            Control::MicrophoneState {
                on: true,
                why: None,
            },
            Control::MicrophoneState {
                on: false,
                why: Some("needs a signed audio driver".into()),
            },
        ] {
            let bytes = msg.encode();
            assert_eq!(Control::decode_body(&bytes[4..]).unwrap(), msg);
        }
        let on = Control::MicrophoneState {
            on: true,
            why: None,
        }
        .encode();
        let body: serde_json::Value = serde_json::from_slice(&on[4..]).unwrap();
        assert_eq!(body["type"], "microphone_state");
        assert!(body.get("why").is_none());
    }

    #[test]
    fn a_cursor_image_survives_the_trip() {
        let msg = Control::Cursor {
            width: 2,
            height: 1,
            hot_x: 1,
            hot_y: 0,
            rgba: vec![255, 0, 0, 255, 0, 0, 0, 0],
        };
        let bytes = msg.encode();
        assert_eq!(Control::decode_body(&bytes[4..]).unwrap(), msg);
        // Binary travels as text, not as a JSON array of numbers.
        assert!(String::from_utf8_lossy(&bytes).contains("/wAA/wAAAAA="));
        assert!(Control::decode_body(br#"{"type":"cursor","width":1,"height":1,"hot_x":0,"hot_y":0,"rgba":"not base64!"}"#).is_err());
    }

    #[test]
    fn a_resent_cursor_keeps_its_hot_spot_inside_it() {
        let mut steady = SteadyCursor::default();
        let (arrow, beam) = (vec![1u8; 4 * 4 * 4], vec![2u8; 4 * 4 * 4]);
        assert_eq!(steady.hot(4, 4, 1, 2, &arrow), Some((1, 2)));
        // The same pixels with another hot spot are drawn as before.
        assert_eq!(steady.hot(4, 4, 3, 0, &arrow), Some((1, 2)));
        // A new image takes its own, moved inside it.
        assert_eq!(steady.hot(4, 4, 90, 2, &beam), Some((3, 2)));
        // Sizes the pixels do not fill are refused.
        assert_eq!(steady.hot(4, 4, 0, 0, &beam[1..]), None);
        assert_eq!(steady.hot(0, 4, 0, 0, &[]), None);
    }

    #[test]
    fn what_a_viewer_gives_up_travels_and_defaults_to_the_frame_rate() {
        let plain = br#"{"type":"hello","version":3,"name":"v","codecs":["h264"],"max_fps":60,"bitrate_kbps":0}"#;
        assert!(matches!(
            Control::decode_body(plain).unwrap(),
            Control::Hello {
                gives_up: GivesUp::FrameRate,
                ..
            }
        ));
        let size = br#"{"type":"hello","version":3,"name":"v","codecs":["h264"],"max_fps":60,"bitrate_kbps":0,"gives_up":"size"}"#;
        assert!(matches!(
            Control::decode_body(size).unwrap(),
            Control::Hello {
                gives_up: GivesUp::Size,
                ..
            }
        ));
    }

    /// An agent's session says so in its hello, with the name it gave,
    /// and a person's viewer, which leaves it out, is read as no agent.
    /// The part it looks at travels as pointer fractions, or null.
    #[test]
    fn an_agent_says_so_in_its_hello() {
        let plain = br#"{"type":"hello","version":3,"name":"v","codecs":["h264"],"max_fps":60,"bitrate_kbps":0}"#;
        assert!(matches!(
            Control::decode_body(plain).unwrap(),
            Control::Hello { agent: None, .. }
        ));
        let agent = br#"{"type":"hello","version":3,"name":"v","codecs":["h264"],"max_fps":60,"bitrate_kbps":0,"agent":"Claude Code"}"#;
        assert!(matches!(
            Control::decode_body(agent).unwrap(),
            Control::Hello { agent: Some(ref name), .. } if name == "Claude Code"
        ));
        let part = Control::Looking {
            part: Some([0, 100, 32768, 65535]),
        };
        let bytes = part.encode();
        assert_eq!(
            &bytes[4..],
            br#"{"type":"looking","part":[0,100,32768,65535]}"#
        );
        assert_eq!(Control::decode_body(&bytes[4..]).unwrap(), part);
        let whole = Control::Looking { part: None }.encode();
        assert_eq!(&whole[4..], br#"{"type":"looking","part":null}"#);
        assert_eq!(CLOSE_AGENT_STOPPED, 12);
    }

    #[test]
    fn a_codec_from_the_future_is_skipped() {
        let hello = Control::decode_body(
            br#"{"type":"hello","version":3,"name":"v","codecs":["vvc","hevc","h264"],"codecs_444":["vvc","hevc"],"max_fps":60,"bitrate_kbps":0}"#,
        )
        .unwrap();
        assert!(matches!(
            hello,
            Control::Hello { ref codecs, ref codecs_444, .. }
                if codecs == &[Codec::Hevc, Codec::H264] && codecs_444 == &[Codec::Hevc]
        ));
    }

    #[test]
    fn the_hello_is_spelled_as_documented() {
        let body = Control::Hello {
            version: 1,
            name: "v".into(),
            codecs: vec![Codec::Hevc, Codec::H264],
            codecs_444: vec![Codec::Hevc],
            codecs_hw: vec![],
            codec_asked: None,
            max_fps: 60,
            bitrate_kbps: 0,
            display: Some([1920, 1080]),
            scale: 100,
            view: None,
            audio: false,
            gamepads: None,
            scaled_hevc: false,
            h264_recovery: false,
            h264_baseline: false,
            join: None,
            opens: Default::default(),
            upright: false,
            show: None,
            privacy: false,
            metered: false,
            focus_hints: false,
            gives_up: GivesUp::FrameRate,
            delay_first: false,
            agent: None,
            draw_pointer: false,
        }
        .encode();
        let text = String::from_utf8_lossy(&body[4..]).into_owned();
        assert!(
            text.contains(r#""codecs":["hevc","h264"],"codecs_444":["hevc"]"#),
            "{text}"
        );
        assert!(text.contains(r#""display":[1920,1080]"#), "{text}");
    }

    /// A viewer whose decoder holds back every H.264 profile but
    /// Constrained Baseline says so in one word, and one that leaves it
    /// out is read as taking any profile.
    #[test]
    fn the_hello_asks_for_constrained_baseline_in_one_word() {
        let hello = |h264_baseline| Control::Hello {
            version: 1,
            name: "v".into(),
            codecs: vec![Codec::H264],
            codecs_444: vec![],
            codecs_hw: vec![],
            codec_asked: None,
            max_fps: 60,
            bitrate_kbps: 0,
            display: None,
            scale: 100,
            view: None,
            audio: false,
            gamepads: None,
            scaled_hevc: false,
            h264_recovery: false,
            h264_baseline,
            join: None,
            opens: Default::default(),
            upright: false,
            show: None,
            privacy: false,
            metered: false,
            focus_hints: false,
            gives_up: GivesUp::FrameRate,
            delay_first: false,
            agent: None,
            draw_pointer: false,
        };
        let asks = hello(true).encode();
        let text = String::from_utf8_lossy(&asks[4..]).into_owned();
        assert!(text.contains(r#""h264_baseline":true"#), "{text}");
        assert_eq!(Control::decode_body(&asks[4..]).unwrap(), hello(true));
        let plain = hello(false).encode();
        let text = String::from_utf8_lossy(&plain[4..]).into_owned();
        assert!(!text.contains("h264_baseline"), "{text}");
        assert_eq!(Control::decode_body(&plain[4..]).unwrap(), hello(false));
    }

    const H264: Format = Format::new(Codec::H264, Chroma::Yuv420);
    const HEVC: Format = Format::new(Codec::Hevc, Chroma::Yuv420);
    const HEVC_444: Format = Format::new(Codec::Hevc, Chroma::Yuv444);

    #[test]
    fn the_best_shared_codec_comes_first_and_h264_stays_last() {
        let nvenc = [H264, HEVC, HEVC_444];
        let both = [Codec::Av1, Codec::Hevc, Codec::H264];
        // AV1 is offered but nobody here encodes it.
        assert_eq!(
            choose_formats(&both, &[], &nvenc, None, false),
            [HEVC, H264]
        );
        // A software encoder only has H.264.
        assert_eq!(choose_formats(&both, &[], &[H264], None, false), [H264]);
        // A viewer that offers H.264 alone.
        assert_eq!(
            choose_formats(&[Codec::H264], &[], &nvenc, None, true),
            [H264]
        );
        // The viewer's order wins over the host's.
        assert_eq!(
            choose_formats(&[Codec::H264, Codec::Hevc], &[], &nvenc, None, false),
            [H264, HEVC]
        );
    }

    #[test]
    fn four_four_four_needs_both_ends_and_the_hosts_preference() {
        let nvenc = [H264, HEVC, HEVC_444];
        let offered = [Codec::Hevc, Codec::H264];
        assert_eq!(
            choose_formats(&offered, &[Codec::Hevc], &nvenc, None, true),
            [HEVC_444, HEVC, H264]
        );
        // Not preferred: 4:2:0 only.
        assert_eq!(
            choose_formats(&offered, &[Codec::Hevc], &nvenc, None, false),
            [HEVC, H264]
        );
        // The viewer cannot decode it, or the encoder cannot make it.
        assert_eq!(
            choose_formats(&offered, &[], &nvenc, None, true),
            [HEVC, H264]
        );
        assert_eq!(
            choose_formats(&offered, &[Codec::Hevc], &[H264, HEVC], None, true),
            [HEVC, H264]
        );
    }

    #[test]
    fn a_forced_codec_is_used_or_nothing_is() {
        let nvenc = [H264, HEVC, HEVC_444];
        let offered = [Codec::Hevc, Codec::H264];
        assert_eq!(
            choose_formats(&offered, &[], &nvenc, Some(Codec::H264), false),
            [H264]
        );
        assert_eq!(
            choose_formats(&offered, &[], &nvenc, Some(Codec::Hevc), false),
            [HEVC]
        );
        assert!(choose_formats(&[Codec::H264], &[], &nvenc, Some(Codec::Hevc), false).is_empty());
        assert!(choose_formats(&offered, &[], &[H264], Some(Codec::Hevc), false).is_empty());
    }

    #[test]
    fn fleet_messages_round_trip() {
        let msgs = [
            Control::FleetHello {
                version: crate::VERSION,
                purpose: Purpose::Sync,
                fleet: Some(FleetState {
                    id: "0011223344556677".into(),
                    roster_version: 4,
                    digest: String::new(),
                }),
                invite: None,
            },
            Control::FleetWelcome {
                fleet: None,
                roster: Some("{}".into()),
                rivals: Vec::new(),
                services: None,
                wake: Vec::new(),
                key_change: None,
            },
            Control::FleetWelcome {
                fleet: None,
                roster: None,
                rivals: Vec::new(),
                services: Some(HostServices {
                    ssh: Some(47601),
                    version: "0.1.0-nightly.20261124.1".into(),
                    viewers: vec!["laptop".into(), "tablet".into()],
                    guests: vec!["Sam (Phone)".into()],
                    asking: Vec::new(),
                    ssh_shared: true,
                }),
                wake: Vec::new(),
                key_change: None,
            },
            Control::PairStart {
                name: "desk".into(),
                spake: vec![1, 2, 3],
                host: Some("desk:47600".into()),
                label: Some("Desk".into()),
                key: None,
            },
            Control::RootKey { pkcs8: vec![9; 8] },
            Control::JoinRefused {
                why: JoinRefusal::WrongCode,
                detail: String::new(),
            },
            Control::JoinRefused {
                why: JoinRefusal::KeyNotKept,
                detail: "the person canceled".into(),
            },
            Control::FleetHello {
                version: crate::VERSION,
                purpose: Purpose::Join,
                fleet: None,
                invite: None,
            },
        ];
        for msg in msgs {
            let bytes = msg.encode();
            assert_eq!(Control::decode_body(&bytes[4..]).unwrap(), msg);
        }
        // A refusal names its reason, never a sentence to be read for it.
        let refused = Control::JoinRefused {
            why: JoinRefusal::CodeSpent,
            detail: String::new(),
        }
        .encode();
        assert_eq!(
            &refused[4..],
            br#"{"type":"join_refused","why":"code_spent"}"#
        );
        // A client outside any fleet leaves the field out.
        let join = Control::FleetHello {
            version: crate::VERSION,
            purpose: Purpose::Join,
            fleet: None,
            invite: None,
        }
        .encode();
        assert!(String::from_utf8_lossy(&join).contains(r#""purpose":"join""#));
        let pair_invite = Control::FleetHello {
            version: crate::VERSION,
            purpose: Purpose::PairInvite,
            fleet: None,
            invite: None,
        }
        .encode();
        assert!(String::from_utf8_lossy(&pair_invite).contains(r#""purpose":"pair_invite""#));
        assert_eq!(
            Control::decode_body(&pair_invite[4..]).unwrap().encode(),
            pair_invite
        );
        let hand_over = Control::FleetHello {
            version: crate::VERSION,
            purpose: Purpose::HandOver,
            fleet: None,
            invite: None,
        }
        .encode();
        assert!(String::from_utf8_lossy(&hand_over).contains(r#""purpose":"hand_over""#));
        assert_eq!(
            Control::decode_body(&hand_over[4..]).unwrap().encode(),
            hand_over
        );
        let hello = Control::decode_body(br#"{"type":"fleet_hello","version":3,"purpose":"view"}"#);
        assert!(matches!(
            hello,
            Ok(Control::FleetHello {
                purpose: Purpose::View,
                fleet: None,
                ..
            })
        ));
    }

    #[test]
    fn rejects_an_oversized_length() {
        let prefix = ((MAX_MESSAGE + 1) as u32).to_le_bytes();
        assert!(matches!(
            Control::body_len(prefix),
            Err(ControlError::TooLarge(_))
        ));
    }

    #[test]
    fn rejects_an_unknown_message_type() {
        assert!(Control::decode_body(br#"{"type":"format_disk"}"#).is_err());
    }

    #[test]
    fn the_baseline_fields_are_required() {
        // From 0.1.0 a host always says its version in `services`, and
        // never leaves out `os`, `encoder` or `chroma` from `welcome`.
        let no_version = br#"{"type":"fleet_welcome","services":{"ssh":47601}}"#;
        assert!(serde_json::from_slice::<Control>(no_version).is_err());
        let services = br#"{"type":"fleet_welcome","services":{"version":"0.1.0"}}"#;
        match serde_json::from_slice::<Control>(services) {
            Ok(Control::FleetWelcome {
                services: Some(services),
                ..
            }) => {
                assert_eq!(services.ssh, None);
                assert_eq!(services.version, "0.1.0");
                // An older host is never sent many commands at once.
                assert!(!services.ssh_shared);
            }
            other => panic!("not a welcome with services: {other:?}"),
        }
        let welcome = |leave_out: &str| {
            let mut v = serde_json::json!({
                "type": "welcome", "version": 3, "name": "desk", "codec": "h264",
                "chroma": "420", "width": 1920, "height": 1080, "fps": 60,
                "bitrate_kbps": 20000, "encoder": "NVIDIA NVENC", "os": "linux",
                "monitors": {"monitors": [], "shown": "all"},
            });
            v.as_object_mut().unwrap().remove(leave_out);
            serde_json::from_value::<Control>(v)
        };
        assert!(welcome("nothing").is_ok());
        for field in ["os", "encoder", "chroma"] {
            assert!(
                welcome(field).is_err(),
                "a welcome without {field} is refused"
            );
        }
    }
}
