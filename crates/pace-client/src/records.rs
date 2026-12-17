//! What the apps and this library hand each other: the session's options,
//! what it reports, and the listener the app gives it.

use super::*;

/// Why something an app asked of this library did not happen. Each
/// message is for the person, in plain words.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum ClientError {
    /// Something the user can act on, in words for them.
    #[error("{message}")]
    Failed {
        /// What failed, and what the person can do.
        message: String,
    },
    /// A computer's terminal or files are not there, said as a title and
    /// what happened and what to do ("SSH is off on studio", and how to
    /// turn it on).
    #[error("{title}. {detail}")]
    Unavailable {
        /// What is not there, in a few words.
        title: String,
        /// Why, and how to turn it on.
        detail: String,
    },
    /// Another member of the fleet has that name: adding under it would
    /// replace that member's keys, which needs the person to say so.
    #[error("{detail}")]
    NameTaken {
        /// The name that is taken.
        name: String,
        /// Who has it, and what adding under it would do.
        detail: String,
    },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for ClientError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        failed(e.reason)
    }
}

pub(super) fn failed(message: impl Into<String>) -> ClientError {
    ClientError::Failed {
        message: message.into(),
    }
}

/// A video codec the app can decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum VideoCodec {
    /// H.264 (AVC).
    H264,
    /// HEVC (H.265).
    Hevc,
    /// AV1.
    Av1,
}

impl From<Codec> for VideoCodec {
    fn from(c: Codec) -> Self {
        match c {
            Codec::H264 => VideoCodec::H264,
            Codec::Hevc => VideoCodec::Hevc,
            Codec::Av1 => VideoCodec::Av1,
        }
    }
}

impl From<VideoCodec> for Codec {
    fn from(c: VideoCodec) -> Self {
        match c {
            VideoCodec::H264 => Codec::H264,
            VideoCodec::Hevc => Codec::Hevc,
            VideoCodec::Av1 => Codec::Av1,
        }
    }
}

/// What the app asks of a host.
#[derive(Debug, Clone, uniffi::Record)]
pub struct ConnectOptions {
    /// This device's name, as the host shows it.
    pub device_name: String,
    /// Codecs this device decodes, best first.
    pub codecs: Vec<VideoCodec>,
    /// Of those, the ones it decodes in hardware. The host prefers them.
    pub hardware_codecs: Vec<VideoCodec>,
    /// Of those, the ones its hardware also decodes in 4:4:4, as a decode
    /// of `hevc444_probe` showed: sharper colored text.
    pub codecs_444: Vec<VideoCodec>,
    /// Its decoder takes an H.264 recovery frame, as a decode of
    /// `h264_recovery_probe` whole and with frames lost showed
    /// (`Hello::h264_recovery`). Without it, a lost H.264 frame costs a
    /// keyframe.
    pub h264_recovery: bool,
    /// The highest frame rate to ask for.
    pub max_fps: u32,
    /// 0 lets the host choose.
    pub bitrate_kbps: u32,
    /// The highest frame rate this device's screen shows, for a preset
    /// that asks for all of it (`PicturePreset`); 0 is `max_fps`.
    pub screen_fps: u32,
    /// Ask for the host's sound, played through `Session::audio_render`.
    pub sound: bool,
    /// The screen's size in physical pixels, the way round it is held now;
    /// 0 for no limit. A host that can scale sends no more than fits,
    /// turned to landscape. A screen made for this device is made the way
    /// round it is held.
    pub display_width: u32,
    /// The screen's height in physical pixels, as `display_width`.
    pub display_height: u32,
    /// The screen's display scale in percent: how many physical pixels
    /// make one of the points the system lays text out in, times 100 (200
    /// on a display that doubles everything); 0 counts as 100. A computer
    /// asked for a screen this device's size (`Session::show_fitted`)
    /// gives it this scale where it can.
    pub display_scale: u32,
    /// End every other device's session on the host as this one joins:
    /// only after the person chose Disconnect Others.
    pub take_over: bool,
    /// Use this device as a second screen of the computer, for someone
    /// sitting at it: a screen made at this device's size and added beside
    /// the computer's own, with nothing blanked and nothing remembered.
    pub second_screen: bool,
    /// The codec Settings asks for (Video Codec), one of `codecs`; `None`
    /// for Automatic. `codecs` still lists every codec this device
    /// decodes: where the computer cannot send this one (it does not make
    /// it, or another device sharing the picture does not decode it), it
    /// sends another, and `Stats::codec_note` says why.
    #[uniffi(default = None)]
    pub asked_codec: Option<VideoCodec>,
    /// Wake the computer first, then open it once it answers: the ended
    /// panel's Wake (`SessionAct::Wake`).
    #[uniffi(default = false)]
    pub wake: bool,
}

/// The stream, as the host described it when it answered.
#[derive(Debug, Clone, uniffi::Record)]
pub struct StreamInfo {
    /// The name the host gave itself.
    pub host_name: String,
    /// The host's key, as its fingerprint.
    pub host_key: String,
    /// The codec of the stream.
    pub codec: VideoCodec,
    /// The size the host announced. The decoded pictures' own size is the
    /// one to lay out by.
    pub width: u32,
    /// The height the host announced, as `width`.
    pub height: u32,
    /// The frame rate agreed.
    pub fps: u32,
    /// The bitrate the stream starts at, in kilobits per second.
    pub bitrate_kbps: u32,
    /// The host's encoder in words, or empty.
    pub encoder: String,
    /// The host's name in this device's fleet, when the roster lists it.
    pub fleet_member: Option<String>,
    /// The host's operating system (`linux`, `windows`, `macos`), or empty
    /// when the host does not say.
    pub host_os: String,
    /// Why there is no sound this session, in words; `None` while it plays.
    pub sound_off: Option<String>,
}

/// A point on the stream, as fractions of its width and height.
#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct StreamPoint {
    /// From the left edge, 0 to 1.
    pub x: f64,
    /// From the top edge, 0 to 1.
    pub y: f64,
}

/// The host's last word on its pointer as it arrived, for a trace of
/// trackpad steering (`Session::pointer_heard`).
#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct PointerHeard {
    /// The datagram's number.
    pub seq: u16,
    /// In the picture and to be drawn.
    pub shown: bool,
    /// Its place, as fractions of the picture.
    pub x: f64,
    pub y: f64,
    /// When it arrived, and when this device last moved the pointer
    /// itself (this device's clock, Unix microseconds).
    pub told_us: u64,
    pub own_us: u64,
}

/// A copy that was not carried between this device and the host, and
/// why, for the app to say: `what` is "the image" or "the text", and
/// `reason` the end of a sentence ("it is 41 MB, over the 32 MB limit").
#[derive(Debug, Clone, uniffi::Record)]
pub struct NotCarried {
    /// What was copied: "the image" or "the text".
    pub what: String,
    /// Why it was not carried, as the end of a sentence.
    pub reason: String,
}

impl From<pace_protocol::share::NotCarried> for NotCarried {
    fn from(why: pace_protocol::share::NotCarried) -> Self {
        Self {
            what: why.what().to_owned(),
            reason: why.reason(),
        }
    }
}

/// How far sending files has got.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FilesProgress {
    /// The file being sent.
    pub name: String,
    /// Its place among the files sent together, from 1.
    pub index: u32,
    /// How many files are being sent together.
    pub count: u32,
    /// Bytes sent of all of them, and their total.
    pub sent: u64,
    /// The bytes of all of them together.
    pub total: u64,
    /// Bytes a second since the batch began; 0 for its first moments.
    pub rate: u64,
}

/// A file the host saved.
#[derive(Debug, Clone, uniffi::Record)]
pub struct SavedFile {
    /// Its name on this device.
    pub name: String,
    /// The name the host saved it under, in its Downloads.
    pub saved_as: String,
}

/// One file or folder being dragged on the host's desktop.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DraggedItem {
    /// Its name, for showing: escaped where the host's name had characters
    /// that are not safe to show.
    pub name: String,
    /// The name it is saved under here, and promised as to a drop target:
    /// the host's name held to `pace_protocol::share::safe_file_name`, so a
    /// single component that is never `.`, `..` or a device. Never `name`
    /// in a file name's place.
    pub file_name: String,
    /// Its size in bytes; 0 for a folder.
    pub size: u64,
    /// It is a folder.
    pub folder: bool,
}

/// How fetching one dragged item ended.
#[derive(Debug, Clone, uniffi::Record)]
pub struct DragFetched {
    /// Where it landed: a file or folder directly inside the folder given.
    pub path: Option<String>,
    /// Why not, in words for the person.
    pub error: Option<String>,
}

/// A file that did not reach the host.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FailedFile {
    /// Its name on this device.
    pub name: String,
    /// Why, in words for the person.
    pub reason: String,
}

/// How sending a set of files ended.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FilesOutcome {
    /// The files that arrived.
    pub saved: Vec<SavedFile>,
    /// The files that did not, each with why.
    pub failed: Vec<FailedFile>,
}

/// Why a session ended, so the app can offer the right next step.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum EndKind {
    /// Left on purpose, by either side.
    Closed,
    /// The host's roster does not list this device yet, or this device is
    /// in no fleet.
    NotInFleet,
    /// Nothing answered.
    Unreachable,
    /// The host answered and said no, with a reason.
    Refused,
    /// As many devices have the computer's screen open as can at once:
    /// who, as the end of a sentence ("laptop, tablet and 6 more"; empty
    /// when the host did not say). The app offers Disconnect Others, which
    /// connects again with `take_over`.
    Full {
        /// Who has it open, as the end of a sentence; may be empty.
        on: String,
    },
    /// Another of the person's devices disconnected this one (Disconnect
    /// Others): its name. Final; opening the computer again joins it.
    TakenOver {
        /// The name of the device that did.
        by: String,
    },
    /// The connection broke.
    Lost,
    /// Anything else: the message says what.
    Other,
}

/// How good the session is for the Meter, 0 (Excellent) to 3 (Poor), the
/// same in every app. With a host that has a rate controller, its view of
/// the path decides (the queue, the loss, whether it reduced the stream
/// for this device's connection: a picture turned down so a decoder keeps
/// up, or for another device's connection, says nothing of this link);
/// until the host says, the round trip does. `troubled` (frames given up on
/// lately) costs a step. The delay the bar shows beside the word caps it:
/// a picture 150 ms behind is at best Fair, 400 ms behind Poor, however
/// clear the path.
#[uniffi::export]
pub fn quality_level(stats: SessionStats, troubled: bool) -> u8 {
    let mut level: u8 = if stats.target_kbps > 0 {
        let mut level = match stats.queue_ms {
            q if q < 10.0 => 0,
            q if q < 30.0 => 1,
            q if q < 100.0 => 2,
            _ => 3,
        };
        if stats.loss_percent >= 1.0 {
            level = level.max(1);
        }
        if stats.loss_percent >= 5.0 {
            level = level.max(2);
        }
        if stats.link_reduced {
            level = level.max(if stats.target_fps >= 30 { 2 } else { 3 });
        }
        level
    } else {
        match stats.rtt_ms {
            r if r < 20.0 => 0,
            r if r < 50.0 => 1,
            r if r < 120.0 => 2,
            _ => 3,
        }
    };
    if troubled {
        level += 1;
    }
    if stats.delay_ms >= 400.0 {
        level = level.max(3);
    } else if stats.delay_ms >= 150.0 {
        level = level.max(2);
    }
    level.min(3)
}

/// Where a session stands, told to [`SessionListener::state_changed`]
/// each time it changes.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum SessionState {
    /// Reaching the computer, before it has answered: the panel's heading
    /// and its line, which change while the computer's owner is asked to
    /// allow screen sharing, or the computer is woken (up to two minutes
    /// for either). `Connected` or `Ended` follows.
    Connecting {
        /// "Connecting to studio…", "Waking studio…".
        title: String,
        /// The address, or what is being waited for.
        message: String,
    },
    /// The computer answered and the stream is running.
    Connected {
        /// The stream as the host described it.
        info: StreamInfo,
    },
    /// A session that was working dropped. The next try comes after
    /// `wait_ms`; `reason` says what happened. Input made meanwhile is
    /// thrown away, not replayed.
    Reconnecting {
        /// What happened, in words for the person.
        reason: String,
        /// Which try comes next, from 1.
        attempt: u32,
        /// How long until that try, in milliseconds.
        wait_ms: u64,
        /// What the banner over the last picture says and offers: since
        /// when nothing has arrived, why, and its buttons, Disconnect
        /// first (Wake while nothing answers and the fleet can wake it).
        banner: crate::ReconnectingBanner,
    },
    /// The session is over: `panel` is what to show, the same in every
    /// app.
    Ended {
        /// Why, for what follows the session (a guest's visit).
        kind: EndKind,
        /// What happened, in words for the person.
        message: String,
        /// Its heading, its words and its buttons.
        panel: crate::EndedPanel,
    },
}

/// One complete encoded frame, ready for VideoToolbox.
#[derive(Debug, Clone, uniffi::Record)]
pub struct VideoFrame {
    /// The codec it is in.
    pub codec: VideoCodec,
    /// Counts up by one per frame; a gap means frames were skipped.
    pub number: u32,
    /// It can be decoded with nothing before it.
    pub keyframe: bool,
    /// The host made this picture smaller than its full size because the
    /// network is slow: lay it out where the full-size picture is, without
    /// starting the view over.
    pub reduced: bool,
    /// Present only when they changed, which includes the first frame and
    /// the first of a new codec: the parameter sets without start codes, in
    /// the order a format description takes them (HEVC: VPS, SPS, PPS;
    /// H.264: SPS, PPS). For AV1, one entry: the `av1C` record.
    pub parameter_sets: Vec<Vec<u8>>,
    /// For H.264 and HEVC the picture's NAL units, each behind a 4-byte
    /// big-endian length; on Android the frame as the host sent it (Annex
    /// B, NAL units after start codes), with the parameter sets in front
    /// of every keyframe. For AV1 its OBUs as they came, without the
    /// temporal delimiter.
    pub data: Vec<u8>,
    /// The picture's size where the stream says it apart from the picture
    /// (AV1's sequence header), for a format description; otherwise 0.
    pub width: u32,
    /// The picture's height, as `width`.
    pub height: u32,
    /// When the host captured it, on the host's clock (Unix microseconds).
    /// Hand it back through `Session::frame_shown` for latency.
    pub capture_us: u64,
    /// When its last packet arrived, on this device's clock.
    pub received_us: u64,
}

/// The shape of the host's pointer, for a device that draws it itself.
#[derive(Debug, Clone, uniffi::Record)]
pub struct CursorImage {
    /// Its width in pixels.
    pub width: u16,
    /// Its height in pixels.
    pub height: u16,
    /// The pixel that sits on the pointer position.
    pub hot_x: u16,
    /// The row of that pixel.
    pub hot_y: u16,
    /// Straight (not premultiplied) RGBA, `width * height` pixels.
    pub rgba: Vec<u8>,
}

/// Where a focused text field or its caret is, as fractions of the
/// picture (0 to 1), so it holds at any scale.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FocusRect {
    /// Its left edge.
    pub x: f64,
    /// Its top edge.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
}

/// What the host's own screen shows (`SessionListener::showing`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HostScreen {
    /// The signed-in user's desktop.
    Desktop,
    /// Nobody is signed in.
    SignIn,
    /// Someone is signed in and the computer is locked.
    Locked,
    /// The system asks for permission on a desktop of its own (Windows' User
    /// Account Control).
    Prompt,
}

impl From<pace_protocol::control::HostScreen> for HostScreen {
    fn from(screen: pace_protocol::control::HostScreen) -> Self {
        use pace_protocol::control::HostScreen as Wire;
        match screen {
            Wire::Desktop => Self::Desktop,
            Wire::SignIn => Self::SignIn,
            Wire::Locked => Self::Locked,
            Wire::Prompt => Self::Prompt,
        }
    }
}

/// Whether a text field on the host has keyboard focus.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FocusHint {
    /// A field that takes text has focus.
    pub editable: bool,
    /// The field hides what is typed.
    pub password: bool,
    /// Which field: changes when the focus moves to another one.
    pub field: u32,
    /// The caret or field, when known and in the picture.
    pub rect: Option<FocusRect>,
}

/// One of the host's monitors, in its desktop's physical pixels.
#[derive(Debug, Clone, uniffi::Record)]
pub struct MonitorInfo {
    /// What to pass to `Session::show_monitor`, and to remember.
    pub id: String,
    /// Its name as the host's system gives it.
    pub name: String,
    /// Its left edge on the desktop.
    pub x: i32,
    /// Its top edge on the desktop.
    pub y: i32,
    /// Its width.
    pub width: u32,
    /// Its height.
    pub height: u32,
    /// It is the host's primary monitor.
    pub primary: bool,
    /// Whether the picture shows it now.
    pub shown: bool,
}

/// The host's monitors and what the picture shows.
#[derive(Debug, Clone, uniffi::Record)]
pub struct MonitorList {
    /// Every monitor the host has.
    pub monitors: Vec<MonitorInfo>,
    /// Whether the picture shows every monitor as one.
    pub all_shown: bool,
    /// Whether the host can show every monitor as one picture.
    pub can_show_all: bool,
    /// Whether the screen shown was chosen on the host, in its own
    /// screen-sharing dialog (a Wayland desktop), so the app cannot change
    /// it.
    pub chosen_on_host: bool,
    /// How large the host sends every monitor as one picture, as a share of
    /// the desktop's width (1 at full size; less when it scales the picture
    /// down to fit its encoder, this screen or the network). The desktop is
    /// the smallest rectangle holding every monitor; gaps between monitors
    /// are black.
    pub all_scale: f32,
    /// Whether the picture shows a screen the computer made at this
    /// device's size (`Session::show_fitted`); no monitor is `shown` then.
    pub fitted_shown: bool,
    /// Whether the computer makes such a screen when asked, and when it
    /// cannot, why, as a sentence to show beside the choice ("" when it
    /// can, or when it does not say). `chosen_on_host` does not stand in
    /// its way.
    pub can_fit: bool,
    /// Why it cannot make one, as a sentence; "" when it can.
    pub cannot_fit: String,
    /// The privacy screen: whether the computer's own monitors are blanked
    /// now, whether it can blank them, and when it cannot, why ("" when it
    /// can, or when it does not say).
    pub privacy_on: bool,
    /// Whether the computer can blank its own monitors.
    pub can_blank: bool,
    /// Why it cannot, as a sentence; "" when it can.
    pub cannot_blank: String,
    /// One Screen: whether the computer keeps just one screen now, and
    /// whether this device's shape was asked for it.
    pub one_screen_on: bool,
    pub one_screen_sized: bool,
    /// Whether the computer can, and when it cannot, why ("" when it can,
    /// or when it does not say).
    pub can_one_screen: bool,
    pub cannot_one_screen: String,
    /// Whether the computer says anything of One Screen: the menu offers
    /// its rows only then.
    pub says_one_screen: bool,
    /// What came of the shape asked for: the size taken ("2560 × 1600"),
    /// or why none was, as a sentence; "" when it was not asked.
    pub one_screen_note: String,
    /// Why the picture is black: the screen this device chose (an added
    /// screen, or this device as a second screen) is not there, and the
    /// computer shows nothing else in its place. Empty while it shows what
    /// was chosen. `SessionStats::no_picture` says it for the panel, which
    /// offers `try_again`.
    pub withheld: String,
    /// The menu's words for this computer, the ways to add a screen and
    /// the map of its screens.
    pub menu: monitors::ScreenMenu,
}

/// The words of the entry that opens a computer as a second screen.
#[derive(Debug, Clone, uniffi::Record)]
pub struct SecondScreenWords {
    /// The entry's label.
    pub label: String,
    /// The sentence under it.
    pub hint: String,
}

/// The second-screen entry's words, so every app says the same.
#[uniffi::export]
pub fn second_screen_words() -> SecondScreenWords {
    SecondScreenWords {
        label: monitors::SECOND_SCREEN.to_owned(),
        hint: monitors::SECOND_SCREEN_HINT.to_owned(),
    }
}

/// What `Session::paste` presses on the host once its clipboard holds the
/// text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PasteKeys {
    /// Cmd+V on a Mac; on Linux Ctrl+Shift+V for a terminal (the
    /// `terminal` flag) and Ctrl+V otherwise; Ctrl+V on Windows.
    Automatic,
    /// Ctrl+V.
    CtrlV,
    /// Ctrl+Shift+V: most Linux terminals.
    CtrlShiftV,
    /// Shift+Insert: Windows consoles. (xterm and Konsole paste the
    /// primary selection with it, which the host leaves alone.)
    ShiftInsert,
}

/// What a phone's Paste says: what it sent and pressed, or why nothing
/// went (`Session::paste`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Pasted {
    pub title: String,
    /// Empty when there is nothing to add.
    pub detail: String,
    /// The notice's button that types the text in instead ("Paste as
    /// Typing"), for one line; empty when there is none.
    pub type_label: String,
}

/// A button of a mouse.
#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum MouseButton {
    /// The main button.
    Left,
    /// The wheel's button.
    Middle,
    /// The button that opens a menu.
    Right,
    /// A mouse's side buttons.
    Back,
    /// The other side button.
    Forward,
}

/// A snapshot of how the session is doing.
#[derive(Debug, Clone, uniffi::Record)]
pub struct SessionStats {
    /// Frames handed to the app per second, since the last snapshot.
    pub fps: f64,
    /// Video received, kilobits per second, since the last snapshot.
    pub video_kbps: f64,
    /// The round trip to the host, in milliseconds.
    pub rtt_ms: f64,
    /// Host capture to this device showing the frame, from the frames
    /// reported through `frame_shown`: median and 95th percentile of the
    /// last few seconds. 0 until there are some.
    pub latency_p50_ms: f64,
    /// The same, for the slowest twentieth of those frames.
    pub latency_p95_ms: f64,
    /// The one delay every Session Bar shows beside the Meter, in
    /// milliseconds: the middle of the last three seconds' frames, leaving
    /// out a still screen's frame the decoder held for the next one, and
    /// while nothing moves, what it was when the picture last did. 0 until
    /// a picture has moved.
    pub delay_ms: f64,
    /// Frames completed by rebuilding lost packets from parity, since the
    /// session began.
    pub frames_rebuilt: u64,
    /// Packets that arrived after this device asked for them again.
    pub packets_resent: u64,
    /// Frames that could not be recovered in time.
    pub frames_given_up: u64,
    /// Keyframes this device asked for.
    pub keyframe_requests: u64,
    /// The host's time to capture a frame, in milliseconds.
    pub host_capture_ms: f64,
    /// The host's time to encode a frame, in milliseconds.
    pub host_encode_ms: f64,
    /// The host's rate controller: the bitrate everything the session
    /// sends aims at, the frame rate it captures at, and whether the stream
    /// has been reduced (show `reduced_words` when it has). 0, 0 and false
    /// from a host without a rate controller.
    pub target_kbps: u32,
    /// The frame rate the host's rate controller captures at.
    pub target_fps: u32,
    /// The refresh rate to ask this device's screen for while the picture
    /// shows: the rate the computer sends now (the preset's until it
    /// says), never below 60, where the pointer drawn here keeps up, nor
    /// above what the screen shows. It rises at once and falls only once
    /// the lower rate has held for a while (`preset::PanelRate`).
    pub panel_fps: u32,
    /// The stream has been reduced, for the network or for a decoder.
    pub reduced: bool,
    /// It has been reduced for this device's own connection: what the
    /// Meter reads (`quality_level`). Not when a decoder set it, nor
    /// another device's connection, which this device's link is not to
    /// blame for.
    pub link_reduced: bool,
    /// What it was reduced for, in a sentence to show while it lasts
    /// ("Reduced for a slow connection: 2.1 Mb/s, 30 fps", "Reduced so this
    /// device keeps up: 12 fps"); empty while it is not.
    pub reduced_words: String,
    /// A second line under it, when another device's slower link holds it
    /// there ("Held to that by tablet's slower connection"); empty
    /// otherwise.
    pub reduced_detail: String,
    /// The picture's size in percent of the size agreed (each side): below
    /// 100 when the host scaled it down for the network.
    pub scale_percent: u32,
    /// The queue in front of this device, in milliseconds, and the share of
    /// packets lost, in percent, as the host's controller sees them: what
    /// a connection-quality meter should read.
    pub queue_ms: f64,
    /// The share of packets lost, in percent, as the host's controller sees
    /// it.
    pub loss_percent: f64,
    /// Another device viewing the same computer whose slower link holds
    /// the picture down for everyone (show "Held to 2.1 Mb/s by tablet");
    /// empty while none does.
    pub held_by: String,
    /// Active network path in plain words ("LAN Direct", "Tailscale Direct",
    /// "Tailscale Relay", "Loopback", "Direct"); empty before connecting.
    pub path_label: String,
    /// Active video codec label ("AV1", "HEVC", "H.264"); empty before welcome.
    pub codec_label: String,
    /// Why the picture is not in the codec Settings asks for (Video
    /// Codec), in words to show as they are; empty while it is, or
    /// Settings asks for none.
    pub codec_note: String,
    /// Sound: frames played, underruns (the buffer ran dry), frames lost
    /// and rebuilt or concealed, and capture-to-play delay in milliseconds.
    /// Zero when there is no sound.
    pub audio_frames: u64,
    /// Times the sound's buffer ran dry.
    pub audio_underruns: u64,
    /// Frames of sound lost, and rebuilt or concealed.
    pub audio_lost: u64,
    /// From the host's capture of a sound to playing it, in milliseconds.
    pub audio_delay_ms: f64,
    /// The sound is muted on this device.
    pub audio_muted: bool,
    /// How long nothing at all has arrived from the computer, in
    /// milliseconds: 0 while it is heard. `quiet_banner` says when that
    /// is long enough to show, and what to show.
    pub silent_ms: u64,
}

/// What a session that is connected but shows no picture says, in the
/// panel over the place of its picture (`Session::no_picture`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NoPicturePanel {
    /// "No picture from studio", "Can't decode the picture from studio".
    pub title: String,
    /// What the computer said, or how long nothing has come, and what to do.
    pub body: String,
    /// Black for want of the screen this device chose: Try Again asks for
    /// it again (`Session::try_again`).
    pub try_again: bool,
    /// What Copy for AI copies ([`crate::for_ai_words`]); empty where
    /// nothing is wrong.
    pub for_ai: String,
}

/// What the app hears from a session. Called on the library's threads.
#[uniffi::export(with_foreign)]
pub trait SessionListener: Send + Sync {
    /// The session's state changed.
    fn state_changed(&self, state: SessionState);
    /// A frame to decode. Called in order, from one thread. Returns
    /// whether the decoder took it: the host may make later frames refer
    /// back to a frame once the decoder has it, and to no other.
    fn frame(&self, frame: VideoFrame) -> bool;
    /// The stream changes soon, at a keyframe, to one that starts with the
    /// parameter sets of `start`, a keyframe of a blank picture never to be
    /// shown. A decoder that would have to start afresh for it is opened
    /// for `start` now, off this thread, while the one in use goes on, and
    /// takes over at the frame that carries the same parameter sets. Then,
    /// or when none is needed, `Session::upcoming_ready(id)`. `start`'s
    /// `width` and `height` are the stream's for every codec.
    fn upcoming(&self, id: u32, start: VideoFrame);
    /// The remote pointer changed shape.
    fn cursor(&self, cursor: CursorImage);
    /// A text field on the host gained or lost keyboard focus.
    fn focus(&self, hint: FocusHint);
    /// The host's own screen changed to something worth saying: its
    /// sign-in screen, its lock screen, a permission prompt, or back to
    /// the desktop. `title` and `detail` are the two lines to show ("…
    /// is at its sign-in screen." and what waits meanwhile). The
    /// clipboard is not shared except on the desktop, so a paste there
    /// should be typed instead.
    fn showing(&self, screen: HostScreen, title: String, detail: String);
    /// What the host shares, after each connect: its clipboard, and
    /// whether it accepts files.
    fn sharing(&self, clipboard: bool, files: bool);
    /// Something was copied on the host: put it on this device's
    /// pasteboard.
    fn host_clipboard(&self, text: Option<String>, png: Option<Vec<u8>>);
    /// Something copied on the host did not come, and why: said to the
    /// user at once. `alone` when none of that copy came: what the host
    /// gave before is still on this device's pasteboard, unless something
    /// was copied here since, and should be cleared.
    fn host_clipboard_not_carried(&self, why: NotCarried, alone: bool);
    /// A paste waited for a copy from the other side and could not be
    /// given it: `on_host` when a program on the host pasted what this
    /// device copied, otherwise a program here pasted what the host
    /// copied. `why` is in words for the person.
    fn paste_failed(&self, on_host: bool, why: String);
    /// The answer to `Session::drag_ask`: what is being dragged on the
    /// host's desktop. Empty when nothing is; `why_not` then says, as the
    /// end of a sentence, when the host has no way to tell.
    fn dragged(&self, serial: u64, items: Vec<DraggedItem>, why_not: Option<String>);
    /// How far sending files has got.
    fn files_progress(&self, progress: FilesProgress);
    /// Sending files ended, and how.
    fn files_sent(&self, outcome: FilesOutcome);
}
