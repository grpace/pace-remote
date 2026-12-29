//! What the service and a helper say to each other over the helper's
//! standard input and output: a request, then its answer. Each message is
//! two little-endian lengths (header, payload), a JSON header, and raw
//! bytes after it for what is too big for JSON (pixels, sound, a
//! clipboard image, input events as the wire encodes them).
//!
//! Neither side ever logs a payload: input events travel in one.

use super::policy::Desktop;
use crate::platform::{DesktopArea, Grab, Piece};
use pace_protocol::{
    control::Control,
    monitor::{Monitors, Shown},
};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

/// The largest header and payload either side accepts: a header is a few
/// hundred bytes (a monitor list at most), and a payload at most one
/// 8K screen of pixels.
const MAX_HEADER: u32 = 1 << 20;
const MAX_PAYLOAD: u32 = 1 << 28;

/// A rectangle on the desktop: left, top, width, height.
pub type Area = (i32, i32, u32, u32);

/// One monitor's part of the picture (`crate::platform::Piece`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PieceWire {
    pub area: Area,
    pub key: u32,
    pub within: (u32, u32),
    pub source: (u32, u32),
}

pub fn area_wire(a: DesktopArea) -> Area {
    (a.left, a.top, a.width, a.height)
}

pub fn area_of(a: Area) -> DesktopArea {
    DesktopArea {
        left: a.0,
        top: a.1,
        width: a.2,
        height: a.3,
    }
}

pub fn piece_wire(p: &Piece) -> PieceWire {
    PieceWire {
        area: area_wire(p.area),
        key: p.key,
        within: p.within,
        source: p.source,
    }
}

pub fn piece_of(p: &PieceWire) -> Piece {
    Piece {
        area: area_of(p.area),
        key: p.key,
        within: p.within,
        source: p.source,
    }
}

/// What a capture is and shows, sent whenever it may have changed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureInfo {
    pub describe: String,
    pub width: u32,
    pub height: u32,
    pub area: Area,
    pub monitors: Monitors,
    pub pieces: Vec<PieceWire>,
    pub epoch: u32,
    /// The GPU that shows the screen, when the capture keeps its picture
    /// on it for an encoder there to read in place
    /// (`crate::encode::select::Device::id`).
    #[serde(default)]
    pub gpu: Option<u64>,
}

/// The pointer as the helper's own picture has it (Linux): a desktop's
/// screencast says where it is on a screen made for a viewer, and draws it
/// at that screen's scale, which the computer's pointer plane cannot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HelperPointer {
    /// Where, as fractions of the picture: outside 0 to 1 when it is on
    /// none of what the picture shows. `None` when that did not change.
    pub at: Option<(f64, f64)>,
    /// Its new shape: width, height and hot spot, with its RGBA rows the
    /// payload. `None` when that did not change.
    pub shape: Option<(u16, u16, u16, u16)>,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    /// How the owner's desktop arranges its monitors (Linux).
    Layout,
    // The capture helper.
    /// The computer's own monitors as a capture would name them, without
    /// opening one: answered with `Monitors`, or `Failed`.
    Monitors,
    OpenCapture,
    Wait {
        ms: u32,
    },
    GrabAll,
    GrabChanged,
    Fit {
        width: u32,
        height: u32,
    },
    Resize,
    Show {
        shown: Shown,
    },
    /// The viewer's own screen, which a screen made for it is sized by
    /// (`ScreenCapture::set_viewer`). Answered with `Changed`.
    Viewer {
        width: u32,
        height: u32,
        scale: u32,
    },
    /// How a made screen joins the desktop (`ScreenCapture::set_join`),
    /// and how many milliseconds ago the service last injected a viewer's
    /// input, which this process cannot see. Answered with `Capture`.
    Join {
        how: Option<pace_protocol::monitor::Join>,
        soft: bool,
        private: bool,
        injected_ms: Option<u64>,
        /// How long the computer had been idle before that
        /// (`crate::display::join::waking`).
        #[serde(default)]
        before_ms: Option<u64>,
    },
    /// Whether someone is using the computer
    /// (`ScreenCapture::someone_here`), given how many milliseconds ago
    /// the service last injected a viewer's input. Answered with
    /// `SomeoneHere`.
    SomeoneHere {
        injected_ms: Option<u64>,
        /// How long the computer had been idle before that
        /// (`crate::display::join::waking`).
        #[serde(default)]
        before_ms: Option<u64>,
    },
    // The awake helper: wakes the display when `wake`, and holds it awake
    // from then on, until its input closes (`crate::awake`). Sent again
    // without `wake` now and then, to renew the hold. Answered with
    // `Awake`.
    Awake {
        wake: bool,
    },
    /// The privacy screen, on or off (`ScreenCapture::set_privacy`).
    /// Answered with `Capture`, whose monitors say what came of it.
    Privacy {
        on: bool,
    },
    /// The pointer drawn into the picture, or not
    /// (`ScreenCapture::draw_pointer`), for this capture and every one
    /// opened after it. Answered with `PointerDrawn`.
    DrawPointer {
        on: bool,
    },
    /// One Screen on (with the viewer's pixels when sized) or off
    /// (`ScreenCapture::set_one_screen`). Answered with `Capture`, whose
    /// monitors say what came of it.
    OneScreen {
        on: bool,
        sized: Option<(u32, u32)>,
        keep: Option<String>,
    },
    // The capture helper, as the host of the GPU's encoder: the encoder
    // runs beside the capture so the picture can stay on the GPU, and
    // only coded frames cross to the service. The service says which
    // encoder (`pick`) and with what; the helper decides nothing. `low`
    // names the second encoder, opened beside the first for the devices
    // that cannot keep up with it (`crate::picture::rungs`): it is handed
    // every change the first is.
    OpenEncoder {
        #[serde(default)]
        low: bool,
        pick: crate::encode::Pick,
        codec: pace_protocol::control::Codec,
        chroma: pace_protocol::control::Chroma,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        preset: crate::encode::PresetChoice,
        /// The capture's size, when the encoder scales it down to `width`
        /// by `height`.
        source: Option<(u32, u32)>,
        /// H.264 in Constrained Baseline (`EncoderConfig::h264_baseline`).
        #[serde(default)]
        h264_baseline: bool,
        /// Open it beside those in use, on a thread of the helper's own,
        /// for `UseOpened`: answered with `Opening` at once.
        #[serde(default)]
        beside: bool,
    },
    /// Takes what changed on the screen into the encoders and encodes
    /// the one named. Answered with `Encoded`.
    Encode {
        force_key: bool,
        #[serde(default)]
        low: bool,
    },
    SetBitrate {
        kbps: u32,
        #[serde(default)]
        low: bool,
    },
    /// Makes the named encoder's next frame a recovery frame, one that
    /// refers to none of its frames from `from` on (`Encoder::recover`).
    /// Answered with `Recovering`.
    Recover {
        from: u64,
        #[serde(default)]
        low: bool,
    },
    /// Every viewer decoded the named encoder's frames up to `token`
    /// (`Encoder::acknowledge`). Answered with `Done`.
    Acknowledge {
        token: u64,
        #[serde(default)]
        low: bool,
    },
    /// Whether the encoder opening beside (`OpenEncoder`, for the rung
    /// named) is open: `Opening` while it is not, then `EncoderOpened` with
    /// a blank keyframe of its stream as the payload, or `Failed`.
    Opened {
        low: bool,
    },
    /// The encoder opened beside takes the place of the one in use, which
    /// is closed. Answered with `Done`.
    UseOpened {
        low: bool,
    },
    /// The encoder opened, or opening, beside is of no use anymore.
    /// Answered with `Done`.
    ForgetOpened {
        low: bool,
    },
    /// Closes the encoder named; the first takes the second with it.
    CloseEncoder {
        #[serde(default)]
        low: bool,
    },
    // The input helper. `Inject` carries the events as its payload.
    OpenInput {
        area: Area,
        pieces: Vec<PieceWire>,
    },
    /// `guest`: the events are a guest's, injected only on the user's
    /// own desktop (`policy::guest_may_inject`).
    Inject {
        #[serde(default)]
        guest: bool,
    },
    Release,
    // The pointer helper: answers with `Cursor` until its input closes.
    Watch,
    // The clipboard helper. `ClipSet` carries a PNG as its payload.
    /// Claim the clipboard for content that comes when something pastes.
    /// Answered with `Done`. While a claim stands, any request may be
    /// answered first with `ClipWanted`, which `ClipData` answers.
    ClipClaim {
        text: bool,
        png: bool,
    },
    /// Let go of the claim, if the clipboard still holds it. Answered with
    /// `Done`.
    ClipRelease,
    /// What a `ClipWanted` asked for, as the payload, or `ok` false when
    /// it could not be had. Has no answer of its own: the next message
    /// is the answer to the request that was in progress.
    ClipData {
        ok: bool,
    },
    ClipWait {
        ms: u32,
    },
    ClipRead,
    ClipSet {
        text: Option<String>,
        png: bool,
    },
    // The drag helper: what is being dragged on the person's desktop, by
    // a press held for `held_ms`. Answered with `Dragged`.
    DragLook {
        held_ms: u64,
    },
    // The files helper, for a drag: what a dragged item holds, and its
    // bytes (`crate::drag`). Paths are this system's own, from `Dragged`.
    DragList {
        path: Vec<u8>,
    },
    DragRead {
        path: Vec<u8>,
        offset: u64,
        len: u32,
    },
    // The sound helper.
    OpenSound {
        source: Option<String>,
        frame_samples: usize,
    },
    ReadSound,
    // The microphone helper (Linux): `OpenMicrophone` is answered `Done`
    // once the microphone exists; each `MicrophoneSound` then carries one
    // of the viewer's audio datagrams as its payload, and is not answered.
    OpenMicrophone,
    MicrophoneSound,
    // The files helper. `FileWrite` carries the bytes as its payload.
    FileRoom,
    FileCreate {
        name: String,
        /// The folders inside Downloads it goes in, the outermost first.
        folder: Vec<String>,
    },
    /// Makes a folder inside Downloads; answered `Created`.
    FolderMake {
        folder: Vec<String>,
    },
    FileWrite,
    FileDone,
    FileAbort,
    /// The SSH helper: say which key you serve with. Answered with
    /// `ShellKey`.
    ShellKey,
    // The SSH helper: start serving, with a key of its own. The payload is
    // the host certificate the device key signed for that key: the device
    // key itself never leaves the service.
    SshStart {
        /// The host's device key in the roster, which the helper serves
        /// for.
        host: String,
        port: u16,
        loopback: bool,
        /// Also on the local network, and on every address for a port
        /// opened to the internet (`pace_network::reach`).
        #[serde(default)]
        lan: bool,
        #[serde(default)]
        open: bool,
        fleet_dir: String,
        /// The tailnet the service is on, the only one SSH may use.
        tailnet: pace_network::tailnet::Following,
    },
    /// A newer certificate for the helper's key, as its payload: go on
    /// listening with it. Open sessions are not touched.
    SshRenew,
    /// SSH was turned off: end the kept shells, which a process of the
    /// user's own holds and which outlive this helper otherwise.
    EndShells {
        why: String,
    },
    /// The person chose Disconnect on the connected sign for this login.
    EndLogin {
        id: u64,
    },
}

/// What a device of the fleet did over SSH with its own key, for the
/// service's audit log (`pace_ssh::gate::Recorder::device`). Never
/// answered or refused.
#[derive(Debug, Serialize, Deserialize)]
pub struct Ask {
    pub key: String,
    pub label: String,
    pub action: String,
    pub detail: String,
}

impl Ask {
    /// Writes it to the audit log, which is the service's. The words are
    /// the helper's: plain text, and no longer than a line of the log
    /// should be.
    pub fn record(self, gate: &dyn pace_ssh::gate::Recorder) {
        let line =
            |text: &str, most: usize| pace_protocol::text::shown_within(text, most).into_owned();
        let Ok(key) = self.key.parse() else {
            return;
        };
        gate.device(
            key,
            &pace_ssh::gate::Caller {
                label: line(&self.label, 128),
            },
            &line(&self.action, 64),
            &line(&self.detail, 512),
        );
    }
}

/// One monitor's place as the owner's desktop has it: the connector, its
/// corner and size in the desktop's units, its quarter turns, and whether it
/// is the primary one.
pub type Placed = (String, i32, i32, u32, u32, u8, bool);

// `Capture` is sent once a session, so it is not worth a box.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Serialize, Deserialize)]
pub enum Reply {
    /// Each monitor's connector, place and size in the desktop's units,
    /// its quarter turns and whether it is the primary one: nothing for a
    /// desktop with nothing to add (X11's), and `None` from a job that
    /// cannot read its desktop, which ends after saying so.
    Layout(Option<Vec<Placed>>),
    /// The computer's own monitors (`Request::Monitors`), no screen made
    /// for a viewer among them.
    Monitors(Vec<pace_protocol::monitor::Monitor>),
    /// What is being dragged on the person's desktop.
    Dragged {
        paths: Vec<Vec<u8>>,
        gap: Option<pace_protocol::share::DragGap>,
    },
    /// What a dragged item holds.
    DragListed(Vec<crate::drag::Entry>),
    /// Bytes of a dragged file, as the payload.
    DragBytes,
    /// A program on the desktop pastes what the clipboard claimed: send
    /// this kind with `ClipData`.
    ClipWanted {
        png: bool,
    },
    /// The SSH helper's logins open now, whenever they change.
    Logins {
        open: Vec<pace_ssh::gate::OpenLogin>,
    },
    Capture {
        info: CaptureInfo,
        desktop: Option<Desktop>,
    },
    Waited {
        changed: bool,
        resized: bool,
        epoch: u32,
        desktop: Option<Desktop>,
        /// The pointer in the helper's picture, when that changed.
        #[serde(default)]
        pointer: Option<HelperPointer>,
    },
    /// What came of `Request::Awake`: whether the display was asleep, and
    /// how long the computer had been idle until then.
    Awake {
        was_asleep: bool,
        idle_ms: Option<u64>,
    },
    /// Whether someone is using the computer.
    SomeoneHere(bool),
    /// Whether the picture carries the pointer now.
    PointerDrawn(bool),
    /// The pixels are the payload: packed BGRX rows, `stride` apart.
    Grab {
        rect: (u32, u32, u32, u32),
        stride: usize,
    },
    NoGrab,
    /// The helper's encoder is open: what it calls itself, and whether it
    /// reads the capture's picture where it is, on the GPU.
    EncoderOpened {
        describe: String,
        in_place: bool,
        /// It recovers from long-term references, and is to hear which
        /// frames every viewer decoded (`Request::Acknowledge`).
        #[serde(default)]
        acknowledgments: bool,
    },
    /// An encoder is being opened beside those in use.
    Opening,
    /// A coded frame is the payload: Annex B, or empty when there is no
    /// frame (the screen is between desktops or sizes).
    Encoded {
        keyframe: bool,
        qp: Option<u8>,
        upload_us: u32,
        encode_us: u32,
        /// The encoder's number for the frame, and for a recovery frame the
        /// first it skips (`crate::encode::Encoded`).
        #[serde(default)]
        token: u64,
        #[serde(default)]
        recovers_from: Option<u64>,
    },
    /// Whether the next frame will be a recovery frame (`Recover`).
    Recovering(bool),
    Done {
        desktop: Option<Desktop>,
    },
    /// `ours` is true for trouble on this computer (Windows refused), as
    /// opposed to input Windows would not take just now.
    Failed {
        message: String,
        ours: bool,
    },
    Cursor(Box<Control>),
    /// Where the pointer is now, from the pointer's job, at every move.
    PointerAt(crate::platform::PointerAt),
    /// The focus helper's answer to `Watch`, at every change.
    Focus(crate::focus::Focused),
    Changed(bool),
    /// A PNG, when `png`, is the payload. `withheld`: what the copy also
    /// held and was left out, said to the viewer.
    Clip {
        text: Option<String>,
        png: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        withheld: Option<pace_protocol::share::NotCarried>,
    },
    Sound {
        describe: String,
    },
    /// The samples (little-endian `f32`) are the payload; `None` with an
    /// empty payload when nothing is playing.
    Frame {
        age_us: Option<u64>,
    },
    Room {
        folder: String,
        free: Option<u64>,
    },
    Created {
        path: String,
    },
    /// The SSH helper's own key, as a P-256 point: the service signs a
    /// certificate for it.
    ShellKey {
        point: Vec<u8>,
    },
    /// The SSH helper: serving at this address.
    Serving {
        addr: String,
        user: String,
    },
    Ask(Ask),
}

fn invalid(what: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.into())
}

/// A helper's failure, and whether it came from this machine
/// (`crate::platform::is_local_failure`) rather than the connection.
pub fn failed(e: &anyhow::Error) -> Reply {
    Reply::Failed {
        message: format!("{e:#}"),
        ours: crate::platform::is_local_failure(e),
    }
}

/// Answers a grab: its pixels as the payload, that nothing changed, or
/// why it failed.
pub fn send_grab(
    out: &mut impl Write,
    grab: anyhow::Result<Option<Grab<'_>>>,
) -> anyhow::Result<()> {
    match grab {
        Ok(Some(g)) => send(
            out,
            &Reply::Grab {
                rect: (g.rect.x, g.rect.y, g.rect.width, g.rect.height),
                stride: g.stride,
            },
            g.pixels,
        )?,
        Ok(None) => send(out, &Reply::NoGrab, &[])?,
        Err(e) => send(out, &failed(&e), &[])?,
    }
    Ok(())
}

/// A pointer job's second thread: says where the pointer is whenever it
/// moves, until `stop` is set or the service has gone. `at` asks the
/// system.
pub fn tell_place(
    stop: &std::sync::atomic::AtomicBool,
    out: &std::sync::Mutex<impl Write>,
    mut at: impl FnMut() -> Option<crate::platform::PointerAt>,
) {
    use std::sync::atomic::Ordering;
    let mut told = None;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(16));
        let Some(now) = at() else { continue };
        if told == Some(now) {
            continue;
        }
        told = Some(now);
        let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
        if send(&mut *out, &Reply::PointerAt(now), &[]).is_err() {
            stop.store(true, Ordering::Relaxed);
            return;
        }
    }
}

/// For a job that only writes once its request is in (the pointer, the
/// focus): the service ends it by closing the connection, which only the
/// next write would run into, and on a still screen nothing is written.
/// A thread reads the rest of the connection instead and ends the process
/// the moment it closes.
pub fn end_on_hangup(mut input: impl Read + Send + 'static) {
    std::thread::spawn(move || {
        let mut rest = [0u8; 64];
        loop {
            match input.read(&mut rest) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        std::process::exit(0);
    });
}

/// Writes one message and flushes it.
pub fn send<T: Serialize>(out: &mut impl Write, header: &T, payload: &[u8]) -> io::Result<()> {
    // The whole message is put together first and written at once (with
    // a large payload after it): each write to an unbuffered pipe, which
    // is the service's end, is a system call, and a frame makes several
    // requests.
    let small = payload.len() <= SMALL_PAYLOAD;
    let mut message = Vec::with_capacity(256 + if small { payload.len() } else { 0 });
    message.extend_from_slice(&[0; 8]);
    serde_json::to_writer(&mut message, header).map_err(|e| invalid(e.to_string()))?;
    let json = message.len() - 8;
    if json as u64 > MAX_HEADER as u64 || payload.len() as u64 > MAX_PAYLOAD as u64 {
        return Err(invalid(
            "a message between the service and its helper is too large",
        ));
    }
    message[..4].copy_from_slice(&(json as u32).to_le_bytes());
    message[4..8].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    if small {
        message.extend_from_slice(payload);
        out.write_all(&message)?;
    } else {
        out.write_all(&message)?;
        out.write_all(payload)?;
    }
    out.flush()
}

/// A payload up to this size goes in the same write as its header; a
/// larger one (a screen's pixels) is written by itself rather than copied.
const SMALL_PAYLOAD: usize = 64 * 1024;

/// Reads one message, its payload into `payload` (cleared first). An
/// end of input before a message is `UnexpectedEof`.
pub fn recv<T: for<'de> Deserialize<'de>>(
    input: &mut impl Read,
    payload: &mut Vec<u8>,
) -> io::Result<T> {
    let mut lengths = [0u8; 8];
    input.read_exact(&mut lengths)?;
    let header = u32::from_le_bytes(lengths[..4].try_into().expect("four bytes"));
    let body = u32::from_le_bytes(lengths[4..].try_into().expect("four bytes"));
    if header > MAX_HEADER || body > MAX_PAYLOAD {
        return Err(invalid(
            "a message between the service and its helper is too large",
        ));
    }
    let mut json = vec![0u8; header as usize];
    input.read_exact(&mut json)?;
    payload.clear();
    payload.resize(body as usize, 0);
    input.read_exact(payload)?;
    serde_json::from_slice(&json).map_err(|e| invalid(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_and_its_payload_come_back_as_sent() {
        let mut pipe = Vec::new();
        send(&mut pipe, &Request::Wait { ms: 4 }, &[]).unwrap();
        send(&mut pipe, &Request::Inject { guest: true }, &[1, 2, 3]).unwrap();
        let mut input = pipe.as_slice();
        let mut payload = vec![9];
        assert!(matches!(
            recv::<Request>(&mut input, &mut payload).unwrap(),
            Request::Wait { ms: 4 }
        ));
        assert!(payload.is_empty());
        assert!(matches!(
            recv::<Request>(&mut input, &mut payload).unwrap(),
            Request::Inject { guest: true }
        ));
        assert_eq!(payload, [1, 2, 3]);
        assert_eq!(
            recv::<Request>(&mut input, &mut payload)
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn a_length_past_the_limit_is_refused_before_anything_is_allocated() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&8u32.to_le_bytes());
        bytes.extend_from_slice(&u32::MAX.to_le_bytes());
        bytes.extend_from_slice(b"\"GrabAll\"");
        let mut payload = Vec::new();
        assert_eq!(
            recv::<Request>(&mut bytes.as_slice(), &mut payload)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }
}
