//! The session's side of the helpers: what `crate::platform` gives a
//! session on Windows. In the user's session (the sign-in task, or
//! `pace share now` by hand) each type is the local one. In the service,
//! each forwards to a helper in the console session, started as the
//! identity `policy::helper_identity` names and started again whenever
//! the console moves to another session or the helper's session ends.
//!
//! Nothing here logs what it forwards.

use super::{
    console::{self, Child, SpawnError},
    policy::{self, Attention, Console, Job, Who},
    wire::{self, CaptureInfo, Reply, Request, area_of, area_wire, piece_of, piece_wire},
};
use crate::{
    encode::{Encoded, EncoderConfig, Format, Link, Pick},
    platform::{
        DesktopArea, FocusWatcher, Grab, InputInjector, Piece, PointerWatcher, Rect, Screen,
        ScreenCapture, SoundCapture, SystemClipboard,
    },
};
use pace_protocol::{
    control::Control,
    input::InputEvent,
    monitor::{Monitors, Shown},
    share::Clip,
};
use std::{
    io::BufReader,
    path::PathBuf,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Set once, at start, when this process is the service.
static SERVICE: OnceLock<PathBuf> = OnceLock::new();

/// Makes every platform type in this process forward to helpers, whose
/// errors go to `log`. Called by the service before it serves anything.
pub fn serve_through_helpers(log: PathBuf) {
    let _ = SERVICE.set(log);
}

/// Whether this process is the service.
pub fn in_service() -> bool {
    SERVICE.get().is_some()
}

/// Trouble with a helper that is this computer's, not the connection's:
/// the viewer is told what happened.
#[derive(Debug)]
pub struct HelperFailure(pub String);

impl std::fmt::Display for HelperFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HelperFailure {}

/// How long a session waits for the console to have a session a helper
/// can start in (a sign-out, a restart of the desktop) before it ends.
const CONSOLE_WAIT: Duration = Duration::from_secs(20);

/// How often a session checks that its helper is in the console session.
const SESSION_CHECK: Duration = Duration::from_millis(500);

/// A helper and the pipes to it.
struct Helper {
    child: Child,
    from: BufReader<std::fs::File>,
    payload: Vec<u8>,
}

impl Helper {
    fn start(job: Job) -> Result<Self, SpawnError> {
        let who = policy::helper_identity(job);
        let child = console::spawn(who, job, SERVICE.get().map(PathBuf::as_path))?;
        let from = BufReader::with_capacity(
            1 << 16,
            child
                .from
                .try_clone()
                .map_err(|e| SpawnError::Other(e.into()))?,
        );
        tracing::debug!(
            "started the {} helper as {} in session {}",
            job.name(),
            match who {
                Who::System => "SYSTEM",
                Who::User => "the signed-in user",
            },
            child.session
        );
        Ok(Self {
            child,
            from,
            payload: Vec::new(),
        })
    }

    fn send(&mut self, request: &Request, payload: &[u8]) -> std::io::Result<()> {
        wire::send(&mut self.child.to, request, payload)
    }

    fn recv(&mut self) -> std::io::Result<Reply> {
        wire::recv(&mut self.from, &mut self.payload)
    }

    fn call(&mut self, request: &Request, payload: &[u8]) -> std::io::Result<Reply> {
        self.send(request, payload)?;
        self.recv()
    }

    /// Whether the console has moved to another session than this
    /// helper's (fast user switching, a Remote Desktop connection).
    fn stranded(&self) -> bool {
        console::active_session().is_some_and(|now| now != self.child.session)
    }
}

/// The computer's own monitors as a capture helper in the console session
/// names them for a picture, without opening one: a helper is started for
/// the question and ends with it.
pub fn list_monitors() -> anyhow::Result<Vec<pace_protocol::monitor::Monitor>> {
    let mut helper = Helper::start(Job::Capture).map_err(|e| match e {
        SpawnError::NobodySignedIn => anyhow::anyhow!(policy::nobody_signed_in("screen")),
        other => anyhow::anyhow!("can't start the capture helper: {other}"),
    })?;
    match helper.call(&Request::Monitors, &[])? {
        Reply::Monitors(monitors) => {
            anyhow::ensure!(
                monitors.len() <= 16,
                "the capture helper named {} monitors",
                monitors.len()
            );
            Ok(monitors)
        }
        Reply::Failed { message, .. } => anyhow::bail!(message),
        other => Err(unexpected(Job::Capture, &other)),
    }
}

/// The awake helper's hold on the display (`crate::awake`): it lets go as
/// the helper ends.
pub struct RemoteAwake(Helper);

impl RemoteAwake {
    pub fn open() -> anyhow::Result<Self> {
        Helper::start(Job::Awake)
            .map(Self)
            .map_err(|e| anyhow::anyhow!("can't start the awake helper: {e}"))
    }

    /// Wakes the display when `wake`, and holds it either way. `None` when
    /// the helper is gone, or the screen is another session's now.
    pub fn ask(&mut self, wake: bool) -> Option<crate::awake::Woken> {
        if self.0.stranded() {
            return None;
        }
        match self.0.call(&Request::Awake { wake }, &[]) {
            Ok(Reply::Awake {
                was_asleep,
                idle_ms,
            }) => Some(crate::awake::told(was_asleep, idle_ms)),
            _ => None,
        }
    }
}

/// The capture helper, which two things talk to in turn from the session's
/// one capture thread: the capture, and the GPU encoder that runs beside
/// it there. A pipe end is written and read through a shared reference,
/// so no lock stands between them; each caller brings the buffer its
/// answer's payload lands in.
struct Shared {
    child: Child,
    /// The helper's answers, read through a buffer: a message's lengths,
    /// header and payload come in one read, not three. Only the capture
    /// thread reads, so the lock is never waited on.
    from: std::sync::Mutex<BufReader<std::fs::File>>,
    /// The picture's own encoder is open in the helper: one opened while
    /// it is, is the second beside it (the low rung's).
    first_open: std::sync::atomic::AtomicBool,
}

impl Shared {
    fn start() -> Result<Self, SpawnError> {
        let who = policy::helper_identity(Job::Capture);
        let child = console::spawn(who, Job::Capture, SERVICE.get().map(PathBuf::as_path))?;
        let from = BufReader::with_capacity(
            1 << 16,
            child
                .from
                .try_clone()
                .map_err(|e| SpawnError::Other(e.into()))?,
        );
        tracing::debug!(
            "started the {} helper as {} in session {}",
            Job::Capture.name(),
            match who {
                Who::System => "SYSTEM",
                Who::User => "the signed-in user",
            },
            child.session
        );
        Ok(Self {
            child,
            from: std::sync::Mutex::new(from),
            first_open: std::sync::atomic::AtomicBool::new(false),
        })
    }

    fn send(&self, request: &Request, payload: &[u8]) -> std::io::Result<()> {
        wire::send(&mut &self.child.to, request, payload)
    }

    fn recv(&self, payload: &mut Vec<u8>) -> std::io::Result<Reply> {
        let mut from = self.from.lock().unwrap_or_else(|e| e.into_inner());
        wire::recv(&mut *from, payload)
    }

    fn call(&self, request: &Request, payload: &mut Vec<u8>) -> std::io::Result<Reply> {
        self.send(request, &[])?;
        self.recv(payload)
    }

    /// Whether the console has moved to another session than this
    /// helper's (fast user switching, a Remote Desktop connection).
    fn stranded(&self) -> bool {
        console::active_session().is_some_and(|now| now != self.child.session)
    }
}

/// Where a GPU's encoder runs when the host is the service: in the
/// capture helper, beside the capture (`crate::encode::Link::Helper`).
pub struct EncoderLink {
    helper: Arc<Shared>,
    /// The GPU that shows the screen, when the capture keeps its picture
    /// there: its encoder reads the picture in place, and is tried first.
    pub gpu: Option<u64>,
}

/// A GPU encoder in the capture helper. The helper takes what changed on
/// the screen into it and encodes; only the coded frame comes back.
pub struct RemoteEncoder {
    helper: Arc<Shared>,
    /// The second encoder there, beside the picture's own.
    low: bool,
    describe: String,
    in_place: bool,
    /// The helper's encoder recovers from long-term references.
    acknowledgments: bool,
    format: Format,
    out: Vec<u8>,
    timings: (u32, u32),
    /// Opened beside those in use, and not in either's place yet.
    waiting: bool,
    /// Another took its place in the helper, which closed it.
    replaced: bool,
}

impl RemoteEncoder {
    /// Has the helper open an encoder beside those in use, to take the
    /// place of the first or, with `low`, the second. It is open once
    /// [`RemoteEncoder::opened`] says so, and takes its place with
    /// [`RemoteEncoder::attach`].
    pub fn open_beside(
        link: &EncoderLink,
        low: bool,
        pick: &Pick,
        config: EncoderConfig,
    ) -> anyhow::Result<Self> {
        let mut out = Vec::new();
        match link
            .helper
            .call(&Self::request(low, true, pick, config), &mut out)
        {
            Ok(Reply::Opening) => Ok(Self {
                helper: link.helper.clone(),
                low,
                describe: String::new(),
                in_place: false,
                acknowledgments: false,
                format: config.format,
                out,
                timings: (0, 0),
                waiting: true,
                replaced: false,
            }),
            Ok(Reply::Failed { message, .. }) => anyhow::bail!(message),
            Ok(other) => Err(unexpected(Job::Capture, &other)),
            Err(e) => anyhow::bail!("the capture helper stopped before the encoder opened ({e})"),
        }
    }

    /// Whether the encoder opening beside is open: a blank keyframe of its
    /// stream, once.
    pub fn opened(&mut self) -> anyhow::Result<Option<Vec<u8>>> {
        let mut start = Vec::new();
        match self
            .helper
            .call(&Request::Opened { low: self.low }, &mut start)
        {
            Ok(Reply::Opening) => Ok(None),
            Ok(Reply::EncoderOpened {
                describe,
                in_place,
                acknowledgments,
            }) => {
                (self.describe, self.in_place) = (describe, in_place);
                self.acknowledgments = acknowledgments;
                Ok(Some(start))
            }
            Ok(Reply::Failed { message, .. }) => anyhow::bail!(message),
            Ok(other) => Err(unexpected(Job::Capture, &other)),
            Err(e) => anyhow::bail!("the capture helper stopped before the encoder opened ({e})"),
        }
    }

    /// It takes its place in the helper, which closes the one there.
    pub fn attach(&mut self) {
        if !std::mem::take(&mut self.waiting) {
            return;
        }
        let mut scratch = Vec::new();
        match self
            .helper
            .call(&Request::UseOpened { low: self.low }, &mut scratch)
        {
            Ok(Reply::Failed { message, .. }) => {
                tracing::warn!("the encoder opened beside was not put in use: {message}");
            }
            // A helper that is gone is noticed by the capture.
            _ => {
                if !self.low {
                    self.helper
                        .first_open
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
    }

    /// Another takes its place (`attach`): there is nothing to close.
    pub fn replaced(&mut self) {
        self.replaced = true;
    }

    fn request(low: bool, beside: bool, pick: &Pick, config: EncoderConfig) -> Request {
        Request::OpenEncoder {
            low,
            pick: pick.clone(),
            codec: config.format.codec,
            chroma: config.format.chroma,
            width: config.width,
            height: config.height,
            fps: config.fps,
            bitrate_kbps: config.bitrate_kbps,
            preset: config.preset,
            source: config.source,
            h264_baseline: config.h264_baseline,
            beside,
        }
    }

    pub fn open(link: &EncoderLink, pick: &Pick, config: EncoderConfig) -> anyhow::Result<Self> {
        use std::sync::atomic::Ordering;
        let mut out = Vec::new();
        // The capture thread opens the picture's own encoder first and
        // closes it last, so one opened while it is open is the second.
        let low = link.helper.first_open.load(Ordering::Relaxed);
        let opened = link
            .helper
            .call(&Self::request(low, false, pick, config), &mut out);
        match opened {
            Ok(Reply::EncoderOpened {
                describe,
                in_place,
                acknowledgments,
            }) => {
                if !low {
                    link.helper.first_open.store(true, Ordering::Relaxed);
                }
                Ok(Self {
                    helper: link.helper.clone(),
                    low,
                    describe,
                    in_place,
                    acknowledgments,
                    format: config.format,
                    out,
                    timings: (0, 0),
                    waiting: false,
                    replaced: false,
                })
            }
            Ok(Reply::Failed { message, .. }) => anyhow::bail!(message),
            Ok(other) => Err(unexpected(Job::Capture, &other)),
            Err(e) => anyhow::bail!("the capture helper stopped before the encoder opened ({e})"),
        }
    }

    pub fn describe(&self) -> String {
        self.describe.clone()
    }

    pub fn format(&self) -> Format {
        self.format
    }

    /// Whether the helper's encoder reads the capture's picture where it
    /// is, on the GPU, rather than by upload from system memory there.
    pub fn in_place(&self) -> bool {
        self.in_place
    }

    pub fn upload(&mut self, _: &[u8], _: usize, _: Rect) -> anyhow::Result<()> {
        anyhow::bail!("an encoder in the capture helper takes its picture there, not by upload")
    }

    /// Has the helper take what changed into the encoder and encode it.
    /// A helper that is gone (its session ended) is not the encoder's
    /// failure: the frame comes back empty, and the capture, which notices
    /// the same thing, has the session open both again.
    pub fn encode(&mut self, force_key: bool) -> anyhow::Result<Encoded<'_>> {
        match self.helper.call(
            &Request::Encode {
                force_key,
                low: self.low,
            },
            &mut self.out,
        ) {
            Ok(Reply::Encoded {
                keyframe,
                qp,
                upload_us,
                encode_us,
                token,
                recovers_from,
            }) => {
                self.timings = (upload_us, encode_us);
                Ok(Encoded {
                    data: &self.out,
                    keyframe,
                    qp,
                    token,
                    recovers_from,
                })
            }
            Ok(Reply::Failed { message, .. }) => anyhow::bail!(message),
            Ok(other) => Err(unexpected(Job::Capture, &other)),
            Err(_) => {
                self.out.clear();
                Ok(Encoded {
                    data: &self.out,
                    keyframe: false,
                    qp: None,
                    token: 0,
                    recovers_from: None,
                })
            }
        }
    }

    pub fn last_timings(&self) -> (u32, u32) {
        self.timings
    }

    /// Has the helper's encoder make its next frame a recovery frame; false
    /// when it cannot, or the helper is gone (`Encoder::recover`).
    pub fn recover(&mut self, from: u64) -> bool {
        let mut scratch = Vec::new();
        matches!(
            self.helper.call(
                &Request::Recover {
                    from,
                    low: self.low,
                },
                &mut scratch,
            ),
            Ok(Reply::Recovering(true))
        )
    }

    /// Every viewer decoded the helper's encoder's frames up to `token`
    /// (`Encoder::acknowledge`).
    pub fn acknowledge(&mut self, token: u64) {
        if !self.acknowledgments {
            return;
        }
        let mut scratch = Vec::new();
        let _ = self.helper.call(
            &Request::Acknowledge {
                token,
                low: self.low,
            },
            &mut scratch,
        );
    }

    pub fn takes_acknowledgments(&self) -> bool {
        self.acknowledgments
    }

    pub fn set_bitrate(&mut self, bitrate_kbps: u32) -> anyhow::Result<()> {
        let mut scratch = Vec::new();
        match self.helper.call(
            &Request::SetBitrate {
                kbps: bitrate_kbps,
                low: self.low,
            },
            &mut scratch,
        ) {
            Ok(Reply::Done { .. }) => Ok(()),
            Ok(Reply::Failed { message, .. }) => anyhow::bail!(message),
            Ok(other) => Err(unexpected(Job::Capture, &other)),
            // The helper is gone; the session is about to open another.
            Err(_) => Ok(()),
        }
    }
}

impl Drop for RemoteEncoder {
    fn drop(&mut self) {
        if self.replaced {
            return;
        }
        if self.waiting {
            let mut scratch = Vec::new();
            let _ = self
                .helper
                .call(&Request::ForgetOpened { low: self.low }, &mut scratch);
            return;
        }
        // The capture goes on in the helper, handing over pixels again
        // once the picture's own encoder is closed.
        let mut scratch = Vec::new();
        let _ = self
            .helper
            .call(&Request::CloseEncoder { low: self.low }, &mut scratch);
        if !self.low {
            self.helper
                .first_open
                .store(false, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

fn failure(text: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(HelperFailure(text.into()))
}

fn unexpected(job: Job, reply: &Reply) -> anyhow::Error {
    // Only the answer's kind: a reply can carry a clipboard's text.
    let kind = format!("{reply:?}");
    let kind = kind.split([' ', '(', '{']).next().unwrap_or_default();
    failure(format!(
        "the {} helper answered out of turn ({kind})",
        job.name()
    ))
}

pub struct RemoteCapture {
    helper: Option<Arc<Shared>>,
    info: CaptureInfo,
    /// The session's encoder is in the helper and takes the picture
    /// there: grabs carry no pixels.
    direct: bool,
    resized: bool,
    /// Since when there has been no helper, and when one was last tried.
    lost: Option<Instant>,
    tried: Instant,
    checked: Instant,
    /// The viewer's choices, given again to every new helper.
    show: Option<Shown>,
    fit: Option<(u32, u32)>,
    /// The viewer's own screen and whether it asked for the privacy
    /// screen, given again likewise.
    viewer: Option<crate::platform::ViewerScreen>,
    private: bool,
    /// Whether the service asked for the pointer in the picture, asked
    /// again of a helper started anew.
    pointer: bool,
    /// How a made screen joins the desktop, given again likewise.
    join: (Option<pace_protocol::monitor::Join>, bool, bool),
    pixels: Vec<u8>,
}

/// How a made screen joins, with how recent the viewer's input is: the
/// helper's idle reading counts that input too.
fn join_request(how: Option<pace_protocol::monitor::Join>, soft: bool, private: bool) -> Request {
    let (injected_ms, before_ms) = crate::display::join::for_helper();
    Request::Join {
        how,
        soft,
        private,
        injected_ms,
        before_ms,
    }
}

impl RemoteCapture {
    /// Starts a helper and opens the screen in it.
    fn open(
        show: Option<&Shown>,
        fit: Option<(u32, u32)>,
        viewer: Option<crate::platform::ViewerScreen>,
        private: bool,
        join: (Option<pace_protocol::monitor::Join>, bool, bool),
    ) -> anyhow::Result<(Arc<Shared>, CaptureInfo)> {
        let helper = Arc::new(Shared::start().map_err(|e| match e {
            SpawnError::NobodySignedIn => failure(policy::nobody_signed_in("screen")),
            other => failure(format!("cannot start the capture helper: {other}")),
        })?);
        let mut none = Vec::new();
        let mut answer = helper.call(&Request::OpenCapture, &mut none)?;
        if let Some(viewer) = viewer
            && matches!(answer, Reply::Capture { .. })
        {
            helper.call(
                &Request::Viewer {
                    width: viewer.width,
                    height: viewer.height,
                    scale: viewer.scale,
                },
                &mut none,
            )?;
        }
        if matches!(answer, Reply::Capture { .. }) {
            helper.call(&join_request(join.0, join.1, join.2), &mut none)?;
        }
        if let Some(shown) = show
            && matches!(answer, Reply::Capture { .. })
        {
            helper.call(
                &Request::Show {
                    shown: shown.clone(),
                },
                &mut none,
            )?;
            answer = helper.call(&Request::Resize, &mut none)?;
        }
        if let Some((width, height)) = fit
            && matches!(answer, Reply::Capture { .. })
        {
            helper.send(&Request::Fit { width, height }, &[])?;
            helper.recv(&mut none)?;
            helper.recv(&mut none)?;
            answer = helper.call(&Request::Resize, &mut none)?;
        }
        if private && matches!(answer, Reply::Capture { .. }) {
            answer = helper.call(&Request::Privacy { on: true }, &mut none)?;
        }
        match answer {
            Reply::Capture { info, desktop } => {
                console::note_desktop(desktop);
                Ok((helper, info))
            }
            Reply::Failed { message, .. } => Err(failure(message)),
            other => Err(unexpected(Job::Capture, &other)),
        }
    }

    /// The helper is gone (its session ended) or in the wrong session.
    fn lose(&mut self) {
        if self.helper.take().is_some() {
            tracing::info!(
                "the capture helper's session ended or left the console; starting one in the \
                 console session"
            );
        }
        self.lost.get_or_insert_with(Instant::now);
    }

    /// Tries to start a helper again. `Ok(false)` while there is none
    /// yet; an error once the wait is over.
    fn regain(&mut self) -> anyhow::Result<bool> {
        if self.helper.is_some() {
            return Ok(true);
        }
        let lost = *self.lost.get_or_insert_with(Instant::now);
        if self.tried.elapsed() < Duration::from_millis(300) {
            return Ok(false);
        }
        self.tried = Instant::now();
        match Self::open(
            self.show.as_ref(),
            self.fit,
            self.viewer,
            self.private,
            self.join,
        ) {
            Ok((helper, info)) => {
                if self.pointer {
                    let _ = helper.call(&Request::DrawPointer { on: true }, &mut Vec::new());
                }
                self.helper = Some(helper);
                self.info = info;
                self.lost = None;
                self.resized = true;
                // A new helper has no encoder: the session opens one.
                self.direct = false;
                Ok(true)
            }
            Err(e) if lost.elapsed() > CONSOLE_WAIT => Err(failure(format!(
                "this computer's screen has been out of reach for {} seconds ({e:#}). The \
                 host is still running: connect again",
                CONSOLE_WAIT.as_secs()
            ))),
            Err(e) => {
                tracing::debug!("no capture helper yet: {e:#}");
                Ok(false)
            }
        }
    }

    /// One request and its answer; a helper that is gone is noted, and
    /// the caller gets `None`.
    fn ask(&mut self, request: &Request) -> Option<Reply> {
        let helper = self.helper.as_ref()?;
        match helper.call(request, &mut self.pixels) {
            Ok(reply) => Some(reply),
            Err(_) => {
                self.lose();
                None
            }
        }
    }

    fn grab(&mut self, request: Request, whole: bool) -> anyhow::Result<Option<Grab<'_>>> {
        if self.direct {
            // The helper takes what changed straight into its encoder when
            // it is asked to encode: nothing is fetched here, and the
            // session is told only that there may be something.
            self.pixels.clear();
            return Ok(Some(Grab {
                rect: Rect {
                    x: 0,
                    y: 0,
                    width: self.info.width,
                    height: self.info.height,
                },
                pixels: &self.pixels,
                stride: 0,
            }));
        }
        match self.ask(&request) {
            Some(Reply::Grab { rect, stride }) => {
                let rect = Rect {
                    x: rect.0,
                    y: rect.1,
                    width: rect.2,
                    height: rect.3,
                };
                // The helper is this program too, but a short buffer
                // must never reach the encoder as a long one.
                let needed = stride
                    .checked_mul(rect.height.saturating_sub(1) as usize)
                    .and_then(|n| n.checked_add(rect.width as usize * 4));
                anyhow::ensure!(
                    stride >= rect.width as usize * 4
                        && needed.is_some_and(|n| n <= self.pixels.len()),
                    HelperFailure("the capture helper sent fewer pixels than it said".to_owned())
                );
                Ok(Some(Grab {
                    rect,
                    pixels: &self.pixels,
                    stride,
                }))
            }
            Some(Reply::Failed { message, .. }) => {
                // The capture in the helper failed: have it opened again.
                tracing::debug!("the capture helper could not grab: {message}");
                self.resized = true;
                self.black(whole)
            }
            Some(Reply::NoGrab) | None => {
                if whole {
                    self.resized = true;
                }
                self.black(whole)
            }
            Some(other) => Err(unexpected(Job::Capture, &other)),
        }
    }

    /// A black picture of the screen's size, for the one frame a session
    /// must have while the screen is between desktops or sessions.
    fn black(&mut self, whole: bool) -> anyhow::Result<Option<Grab<'_>>> {
        if !whole {
            return Ok(None);
        }
        let (width, height) = (self.info.width, self.info.height);
        self.pixels.clear();
        self.pixels.resize(width as usize * height as usize * 4, 0);
        Ok(Some(Grab {
            rect: Rect {
                x: 0,
                y: 0,
                width,
                height,
            },
            pixels: &self.pixels,
            stride: width as usize * 4,
        }))
    }
}

impl ScreenCapture for RemoteCapture {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        let (helper, info) = Self::open(None, None, None, false, (None, false, false))?;
        Ok(Self {
            helper: Some(helper),
            info,
            direct: false,
            resized: false,
            lost: None,
            tried: Instant::now(),
            checked: Instant::now(),
            show: None,
            fit: None,
            viewer: None,
            private: false,
            pointer: false,
            join: (None, false, false),
            pixels: Vec::new(),
        })
    }

    fn describe(&self) -> String {
        format!(
            "{}, through a helper in the console session",
            self.info.describe
        )
    }

    fn width(&self) -> u32 {
        self.info.width
    }

    fn height(&self) -> u32 {
        self.info.height
    }

    fn area(&self) -> DesktopArea {
        area_of(self.info.area)
    }

    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        if self.checked.elapsed() > SESSION_CHECK {
            self.checked = Instant::now();
            if self.helper.as_ref().is_some_and(|h| h.stranded()) {
                self.lose();
            }
        }
        if !self.regain()? {
            std::thread::sleep(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(50)),
            );
            return Ok(false);
        }
        let ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(1000) as u32;
        match self.ask(&Request::Wait { ms }) {
            Some(Reply::Waited {
                changed,
                resized,
                epoch,
                desktop,
                ..
            }) => {
                self.resized |= resized;
                self.info.epoch = epoch;
                console::note_desktop(desktop);
                Ok(changed)
            }
            Some(other) => Err(unexpected(Job::Capture, &other)),
            None => Ok(false),
        }
    }

    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        Ok(self
            .grab(Request::GrabAll, true)?
            .expect("a whole grab is never empty"))
    }

    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        self.grab(Request::GrabChanged, false)
    }

    fn fit_within(&mut self, limit: (u32, u32)) -> anyhow::Result<bool> {
        self.fit = Some(limit);
        let Some(helper) = self.helper.clone() else {
            return Ok(false);
        };
        let scratch = &mut self.pixels;
        let answered = (|| {
            helper.send(
                &Request::Fit {
                    width: limit.0,
                    height: limit.1,
                },
                &[],
            )?;
            let scaled = helper.recv(scratch)?;
            match scaled {
                Reply::Changed(scaled) => Ok((scaled, helper.recv(scratch)?)),
                other => Ok::<_, std::io::Error>((false, other)),
            }
        })();
        match answered {
            Ok((scaled, Reply::Capture { info, .. })) => {
                self.info = info;
                Ok(scaled)
            }
            Ok((_, Reply::Failed { message, .. })) => Err(failure(message)),
            Ok((_, other)) => Err(unexpected(Job::Capture, &other)),
            Err(_) => {
                self.lose();
                Ok(false)
            }
        }
    }

    fn resized(&self) -> bool {
        self.resized
    }

    fn resize(&mut self) -> anyhow::Result<()> {
        // The one place a session waits for the console: it has dropped
        // its encoder and needs the new size to open the next.
        let started = Instant::now();
        loop {
            if self.regain()? {
                match self.ask(&Request::Resize) {
                    Some(Reply::Capture { info, desktop }) => {
                        console::note_desktop(desktop);
                        self.info = info;
                        self.resized = false;
                        return Ok(());
                    }
                    // Not open on the new desktop yet, or gone again.
                    Some(Reply::Failed { message, .. }) => {
                        tracing::debug!("the screen is not ready: {message}");
                    }
                    Some(other) => return Err(unexpected(Job::Capture, &other)),
                    None => {}
                }
            }
            if started.elapsed() > CONSOLE_WAIT {
                return Err(failure(format!(
                    "this computer's screen has been out of reach for {} seconds. The host \
                     is still running: connect again",
                    CONSOLE_WAIT.as_secs()
                )));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn monitors(&self) -> Monitors {
        self.info.monitors.clone()
    }

    fn pieces(&self) -> Vec<Piece> {
        self.info.pieces.iter().map(piece_of).collect()
    }

    fn monitors_epoch(&self) -> u32 {
        self.info.epoch
    }

    fn show(&mut self, wanted: &Shown) -> anyhow::Result<bool> {
        self.show = Some(wanted.clone());
        // The helper decides how a new screen joins the desktop, and needs
        // to know how recent the viewer's own input is.
        if *wanted == Shown::Fitted {
            let (how, soft, private) = self.join;
            let _ = self.ask(&join_request(how, soft, private));
        }
        match self.ask(&Request::Show {
            shown: wanted.clone(),
        }) {
            Some(Reply::Changed(changes)) => {
                self.resized |= changes;
                Ok(changes)
            }
            Some(Reply::Failed { message, .. }) => Err(failure(message)),
            Some(other) => Err(unexpected(Job::Capture, &other)),
            None => Ok(false),
        }
    }

    fn set_viewer(&mut self, viewer: crate::platform::ViewerScreen) -> anyhow::Result<bool> {
        self.viewer = Some(viewer);
        let request = Request::Viewer {
            width: viewer.width,
            height: viewer.height,
            scale: viewer.scale,
        };
        match self.ask(&request) {
            Some(Reply::Changed(changes)) => {
                self.resized |= changes;
                Ok(changes)
            }
            Some(Reply::Failed { message, .. }) => Err(failure(message)),
            Some(other) => Err(unexpected(Job::Capture, &other)),
            None => Ok(false),
        }
    }

    fn draw_pointer(&mut self, on: bool) -> bool {
        self.pointer = on;
        matches!(
            self.ask(&Request::DrawPointer { on }),
            Some(Reply::PointerDrawn(true))
        )
    }

    fn set_privacy(&mut self, on: bool) {
        self.private = on;
        // What came of it is in the monitors the helper sends back.
        if let Some(Reply::Capture { info, .. }) = self.ask(&Request::Privacy { on }) {
            self.info = info;
        }
    }

    fn set_one_screen(&mut self, want: Option<crate::display::one::Want>) {
        let request = Request::OneScreen {
            on: want.is_some(),
            sized: want.as_ref().and_then(|w| w.sized),
            keep: want.and_then(|w| w.keep),
        };
        if let Some(Reply::Capture { info, .. }) = self.ask(&request) {
            self.info = info;
        }
    }

    fn someone_here(&mut self) -> bool {
        let (injected_ms, before_ms) = crate::display::join::for_helper();
        match self.ask(&Request::SomeoneHere {
            injected_ms,
            before_ms,
        }) {
            Some(Reply::SomeoneHere(someone)) => someone,
            _ => true,
        }
    }

    fn set_join(&mut self, how: Option<pace_protocol::monitor::Join>, soft: bool, private: bool) {
        self.join = (how.or(self.join.0), soft, private);
        let request = join_request(how, soft, private);
        if let Some(Reply::Capture { info, .. }) = self.ask(&request) {
            self.info = info;
        }
    }

    fn link(&mut self) -> Link {
        match &self.helper {
            Some(helper) => Link::Helper(Arc::new(EncoderLink {
                helper: helper.clone(),
                gpu: self.info.gpu,
            })),
            None => Link::None,
        }
    }

    fn set_direct(&mut self, direct: bool) -> anyhow::Result<()> {
        self.direct = direct;
        Ok(())
    }
}

/// Windows' secure attention sequence, asked of Windows by the service.
fn attention() {
    match super::sas::send() {
        Ok(()) => tracing::info!("asked Windows for Ctrl+Alt+Del (the secure attention sequence)"),
        Err(e) => tracing::warn!("Ctrl+Alt+Del was not sent: {e:#}"),
    }
}

pub struct RemoteInput {
    helper: Option<Helper>,
    area: DesktopArea,
    pieces: Vec<Piece>,
    /// Events waiting for `flush`, as the wire encodes them.
    queue: Vec<u8>,
    keys: Attention,
    attention: bool,
    /// The events in `queue` are a guest's: the helper injects them only
    /// on the user's own desktop.
    guest: bool,
    checked: Instant,
}

impl RemoteInput {
    fn helper(&mut self) -> anyhow::Result<&mut Helper> {
        if self.checked.elapsed() > SESSION_CHECK {
            self.checked = Instant::now();
            if self.helper.as_ref().is_some_and(Helper::stranded) {
                self.helper = None;
            }
        }
        if self.helper.is_none() {
            let mut helper = Helper::start(Job::Input).map_err(|e| match e {
                SpawnError::NobodySignedIn => anyhow::anyhow!(policy::nobody_signed_in("desktop")),
                other => anyhow::anyhow!("cannot start the input helper: {other}"),
            })?;
            let opened = helper.call(
                &Request::OpenInput {
                    area: area_wire(self.area),
                    pieces: self.pieces.iter().map(piece_wire).collect(),
                },
                &[],
            )?;
            match opened {
                Reply::Done { .. } => {}
                Reply::Failed { message, .. } => anyhow::bail!(message),
                other => return Err(unexpected(Job::Input, &other)),
            }
            self.helper = Some(helper);
        }
        Ok(self.helper.as_mut().expect("started above"))
    }
}

impl InputInjector for RemoteInput {
    fn for_screen(_: &Screen, area: DesktopArea) -> anyhow::Result<Self> {
        let mut input = Self {
            helper: None,
            area,
            pieces: vec![Piece::whole(area)],
            queue: Vec::with_capacity(256),
            keys: Attention::default(),
            attention: false,
            guest: false,
            checked: Instant::now(),
        };
        input.helper()?;
        Ok(input)
    }

    fn apply(&mut self, event: &InputEvent) -> anyhow::Result<()> {
        // Ctrl+Alt+Del from a person's viewer is Windows' own to act on:
        // the Delete is not passed on.
        if let InputEvent::Key { usage, down } = *event
            && self.keys.is_delete_of_sequence(usage, down)
        {
            self.attention |= down;
            return Ok(());
        }
        event.encode(&mut self.queue);
        Ok(())
    }

    fn flush(&mut self) -> anyhow::Result<()> {
        // Ctrl+Alt+Del is asked of Windows for one of the owner's devices,
        // never for a guest: it opens a screen a guest has no part in.
        if std::mem::take(&mut self.attention) && !self.guest {
            attention();
        }
        if self.queue.is_empty() {
            return Ok(());
        }
        let mut queue = std::mem::take(&mut self.queue);
        let guest = self.guest;
        let sent = self.helper().and_then(|helper| {
            helper
                .call(&Request::Inject { guest }, &queue)
                .map_err(anyhow::Error::from)
        });
        // What was typed is not kept.
        queue.iter_mut().for_each(|b| *b = 0);
        queue.clear();
        self.queue = queue;
        match sent {
            Ok(Reply::Done { desktop }) => {
                console::note_desktop(desktop);
                Ok(())
            }
            Ok(Reply::Failed { message, .. }) => anyhow::bail!(message),
            Ok(other) => Err(unexpected(Job::Input, &other)),
            Err(e) => {
                // The helper's session ended: the next flush starts one in
                // the console session.
                self.helper = None;
                Err(e.context("the input helper stopped; the next input starts another"))
            }
        }
    }

    fn set_area(&mut self, area: DesktopArea, pieces: Vec<Piece>) {
        (self.area, self.pieces) = (area, pieces);
        // A new helper is opened with the new area.
        self.helper = None;
    }

    fn for_guest(&mut self, guest: bool) -> anyhow::Result<()> {
        if guest == self.guest {
            return Ok(());
        }
        // One request holds one person's events: what is queued goes
        // first, as whoever's it was.
        let flushed = self.flush();
        self.guest = guest;
        flushed
    }

    fn release_all(&mut self) {
        self.queue.clear();
        self.keys.clear();
        if let Some(helper) = &mut self.helper
            && helper.call(&Request::Release, &[]).is_err()
        {
            self.helper = None;
        }
    }
}

impl Drop for RemoteInput {
    fn drop(&mut self) {
        self.release_all();
    }
}

pub struct RemotePointer;

impl PointerWatcher for RemotePointer {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        Ok(Self)
    }

    fn watch(self, stop: &AtomicBool, mut send: impl FnMut(Control) -> bool) -> anyhow::Result<()> {
        // The pointer's job travels on the control channel, and so does
        // the one other thing a viewer of this host needs to hear: which
        // screen it is looking at (`Control::Showing`), told at the start
        // and whenever it changes.
        // A screen Windows cannot name closes the gate to guests
        // (`picture::gate`), and after any close the screen is told again,
        // which is the only way it opens.
        let (mut told, mut closes) = (None, crate::picture::gate::closes());
        let mut tell = |send: &mut dyn FnMut(Control) -> bool| {
            let seen = crate::picture::gate::closes();
            let now = console::console().for_viewer();
            if now.is_none() {
                crate::picture::gate::close();
                return true;
            }
            if now == told && seen == closes {
                return true;
            }
            (told, closes) = (now, seen);
            send(Control::Showing {
                screen: now.expect("checked above"),
                // Windows has no token for a user who has not signed in:
                // shells and files wait.
                shells: false,
                // The service reads every screen as SYSTEM; one out of
                // reach for too long ends the session with the reason.
                unreadable: None,
                untypeable: None,
            })
        };
        // A reader thread per helper, so this one can look at `stop`
        // while the helper has nothing to say.
        while !stop.load(Ordering::Relaxed) {
            // Told whether or not a pointer helper starts: guests wait for
            // this word.
            if !tell(&mut send) {
                return Ok(());
            }
            let Ok(mut helper) = Helper::start(Job::Pointer) else {
                std::thread::sleep(Duration::from_millis(500));
                continue;
            };
            if helper.send(&Request::Watch, &[]).is_err() {
                continue;
            }
            let Helper {
                child, mut from, ..
            } = helper;
            let (tx, rx) = std::sync::mpsc::channel();
            let reader = std::thread::Builder::new()
                .name("pointer-helper".into())
                .spawn(move || {
                    let mut payload = Vec::new();
                    loop {
                        match wire::recv(&mut from, &mut payload) {
                            Ok(Reply::Cursor(cursor)) => {
                                if tx.send(*cursor).is_err() {
                                    break;
                                }
                            }
                            Ok(Reply::PointerAt(at)) => crate::platform::told::say(Some(at)),
                            _ => break,
                        }
                    }
                    crate::platform::told::say(None);
                })?;
            let mut checked = Instant::now();
            loop {
                match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(cursor) => {
                        if !send(cursor) {
                            drop(child);
                            let _ = reader.join();
                            return Ok(());
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if !tell(&mut send) {
                    drop(child);
                    let _ = reader.join();
                    return Ok(());
                }
                if checked.elapsed() > SESSION_CHECK {
                    checked = Instant::now();
                    if console::active_session().is_some_and(|now| now != child.session) {
                        break;
                    }
                }
            }
            // Ending the helper closes its pipe, which ends the reader.
            drop(child);
            let _ = reader.join();
            if !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        Ok(())
    }
}

const CLIP_JOB: Job = Job::Clipboard;

/// The signed-in user's clipboard, while the screen is their desktop.
pub struct RemoteClipboard {
    /// What the clipboard claims, for the helper to ask for on a paste.
    claim: Option<std::sync::Arc<pace_clipboard::Promised>>,
    helper: Option<Helper>,
    /// The last time a helper was started, if one has been.
    tried: Option<Instant>,
}

impl RemoteClipboard {
    /// The helper, when the clipboard is shared right now.
    fn helper(&mut self) -> Option<&mut Helper> {
        if !policy::clipboard_shared(console::console()) {
            return None;
        }
        if self.helper.as_ref().is_some_and(Helper::stranded) {
            self.helper = None;
        }
        if self.helper.is_none()
            && self
                .tried
                .is_none_or(|t| t.elapsed() > Duration::from_secs(1))
        {
            self.tried = Some(Instant::now());
            self.helper = Helper::start(Job::Clipboard).ok();
        }
        self.helper.as_mut()
    }
}

impl SystemClipboard for RemoteClipboard {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        Ok(Self {
            claim: None,
            helper: None,
            tried: None,
        })
    }
}

impl pace_clipboard::Board for RemoteClipboard {
    fn wait_for_change(&mut self, timeout: Duration) -> anyhow::Result<bool> {
        let ms = timeout.as_millis().min(1000) as u32;
        let claim = self.claim.clone();
        let Some(helper) = self.helper() else {
            std::thread::sleep(timeout);
            return Ok(false);
        };
        match crate::clipboard::call_serving(
            claim.as_ref(),
            |request, payload| helper.call(request, payload),
            &Request::ClipWait { ms },
            &[],
        ) {
            Ok(Reply::Changed(changed)) => Ok(changed),
            Ok(_) => Ok(false),
            Err(_) => {
                self.helper = None;
                Ok(false)
            }
        }
    }

    fn read(&mut self) -> anyhow::Result<Clip> {
        let claim = self.claim.clone();
        let Some(helper) = self.helper() else {
            return Ok(Clip::default());
        };
        match crate::clipboard::call_serving(
            claim.as_ref(),
            |request, payload| helper.call(request, payload),
            &Request::ClipRead,
            &[],
        ) {
            Ok(Reply::Clip {
                text,
                png,
                withheld,
            }) => Ok(Clip {
                text,
                png: png.then(|| std::mem::take(&mut helper.payload)),
                withheld,
            }),
            Ok(Reply::Failed { message, .. }) => anyhow::bail!(message),
            Ok(other) => Err(unexpected(Job::Clipboard, &other)),
            Err(e) => {
                self.helper = None;
                Err(e.into())
            }
        }
    }

    fn set(&mut self, clip: Clip) -> anyhow::Result<()> {
        let showing = console::console();
        let Some(helper) = self.helper() else {
            anyhow::bail!(
                "the clipboard is shared only while this computer shows the signed-in user's \
                 desktop, and it is showing {}",
                showing.words()
            );
        };
        let png = clip.png.unwrap_or_default();
        match helper.call(
            &Request::ClipSet {
                text: clip.text,
                png: !png.is_empty(),
            },
            &png,
        ) {
            Ok(Reply::Done { .. }) => Ok(()),
            Ok(Reply::Failed { message, .. }) => anyhow::bail!(message),
            Ok(other) => Err(unexpected(Job::Clipboard, &other)),
            Err(e) => {
                self.helper = None;
                Err(e.into())
            }
        }
    }
    fn claim(&mut self, promised: std::sync::Arc<pace_clipboard::Promised>) -> anyhow::Result<()> {
        use pace_protocol::share::ClipKind;
        let request = Request::ClipClaim {
            text: promised.has(ClipKind::Text),
            png: promised.has(ClipKind::Png),
        };
        let held = self.claim.clone();
        let Some(helper) = self.helper() else {
            anyhow::bail!(
                "the clipboard is shared only while this computer shows the signed-in user's desktop"
            );
        };
        match crate::clipboard::call_serving(
            held.as_ref(),
            |request, payload| helper.call(request, payload),
            &request,
            &[],
        ) {
            Ok(Reply::Done { .. }) => {
                self.claim = Some(promised);
                Ok(())
            }
            Ok(Reply::Failed { message, .. }) => anyhow::bail!(message),
            Ok(other) => Err(unexpected(CLIP_JOB, &other)),
            Err(e) => {
                self.helper = None;
                Err(e.into())
            }
        }
    }

    fn holds(&self, promised: &std::sync::Arc<pace_clipboard::Promised>) -> bool {
        self.claim
            .as_ref()
            .is_some_and(|c| std::sync::Arc::ptr_eq(c, promised))
    }

    fn release(
        &mut self,
        promised: &std::sync::Arc<pace_clipboard::Promised>,
    ) -> anyhow::Result<()> {
        if !self.holds(promised) {
            return Ok(());
        }
        let held = self.claim.take();
        if let Some(helper) = self.helper() {
            let _ = crate::clipboard::call_serving(
                held.as_ref(),
                |request, payload| helper.call(request, payload),
                &Request::ClipRelease,
                &[],
            );
        }
        Ok(())
    }
}

/// What is being dragged on the signed-in user's desktop, through a
/// helper in their session (`crate::drag`).
pub struct DragHelper {
    helper: Option<Helper>,
    tried: Instant,
}

impl DragHelper {
    pub fn new() -> Self {
        Self {
            helper: Helper::start(Job::Drag).ok(),
            tried: Instant::now(),
        }
    }

    pub fn look(&mut self, held: Duration) -> crate::drag::Look {
        use crate::drag::{Look, path_from};
        use pace_protocol::share::DragGap;
        if !policy::clipboard_shared(console::console()) {
            return Look::Gap(DragGap::NoDesktop);
        }
        if self.helper.as_ref().is_some_and(Helper::stranded) {
            self.helper = None;
        }
        if self.helper.is_none() && self.tried.elapsed() > Duration::from_secs(1) {
            self.tried = Instant::now();
            self.helper = Helper::start(Job::Drag).ok();
        }
        let Some(helper) = self.helper.as_mut() else {
            return Look::Gap(DragGap::NoDesktop);
        };
        let held_ms = held.as_millis() as u64;
        match helper.call(&Request::DragLook { held_ms }, &[]) {
            Ok(Reply::Dragged { gap: Some(gap), .. }) => Look::Gap(gap),
            Ok(Reply::Dragged { paths, .. }) if !paths.is_empty() => {
                Look::Files(paths.iter().map(|p| path_from(p)).collect())
            }
            Ok(_) => Look::Nothing,
            Err(_) => {
                self.helper = None;
                Look::Gap(DragGap::NoDesktop)
            }
        }
    }
}

/// Reads what a viewer dragged out, as the signed-in user.
pub struct DragFiles(Helper);

impl DragFiles {
    pub fn open() -> anyhow::Result<Self> {
        Ok(Self(Helper::start(Job::Files).map_err(|e| {
            anyhow::anyhow!("the signed-in user's files cannot be reached: {e}")
        })?))
    }

    pub fn entries(&mut self, path: &std::path::Path) -> anyhow::Result<Vec<crate::drag::Entry>> {
        let path = crate::drag::path_bytes(path);
        match self.0.call(&Request::DragList { path }, &[])? {
            Reply::DragListed(entries) => Ok(entries),
            Reply::Failed { message, .. } => anyhow::bail!(message),
            other => Err(unexpected(Job::Files, &other)),
        }
    }

    pub fn read(
        &mut self,
        path: &std::path::Path,
        offset: u64,
        len: usize,
    ) -> anyhow::Result<Vec<u8>> {
        let path = crate::drag::path_bytes(path);
        let len = len as u32;
        match self.0.call(&Request::DragRead { path, offset, len }, &[])? {
            Reply::DragBytes => Ok(std::mem::take(&mut self.0.payload)),
            Reply::Failed { message, .. } => anyhow::bail!(message),
            other => Err(unexpected(Job::Files, &other)),
        }
    }
}

/// What the signed-in user's speakers play, recorded in their session.
/// Silent while nobody is signed in.
pub struct RemoteSound {
    source: Option<String>,
    frame_samples: usize,
    helper: Option<Helper>,
    /// The last time a helper was started, if one has been.
    tried: Option<Instant>,
}

impl SoundCapture for RemoteSound {
    fn open(source: Option<&str>, frame_samples: usize) -> anyhow::Result<Self> {
        Ok(Self {
            source: source.map(str::to_owned),
            frame_samples,
            helper: None,
            tried: None,
        })
    }

    fn describe(&self) -> String {
        "the signed-in user's sound, through a helper in their session".to_owned()
    }

    fn read(&mut self, out: &mut [f32]) -> anyhow::Result<Option<Duration>> {
        if self.helper.as_ref().is_some_and(Helper::stranded) {
            self.helper = None;
        }
        if self.helper.is_none() {
            if self
                .tried
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
            {
                std::thread::sleep(Duration::from_millis(100));
                return Ok(None);
            }
            self.tried = Some(Instant::now());
            let Ok(mut helper) = Helper::start(Job::Sound) else {
                return Ok(None);
            };
            let opened = helper.call(
                &Request::OpenSound {
                    source: self.source.clone(),
                    frame_samples: self.frame_samples,
                },
                &[],
            );
            match opened {
                Ok(Reply::Sound { describe }) => {
                    tracing::info!("capturing {describe}, in the signed-in user's session");
                    self.helper = Some(helper);
                }
                Ok(Reply::Failed { message, .. }) => {
                    tracing::debug!("sound is not available yet: {message}");
                    return Ok(None);
                }
                _ => return Ok(None),
            }
        }
        let helper = self.helper.as_mut().expect("started above");
        match helper.call(&Request::ReadSound, &[]) {
            Ok(Reply::Frame { age_us: Some(age) }) if helper.payload.len() == out.len() * 4 => {
                for (sample, bytes) in out.iter_mut().zip(helper.payload.as_chunks::<4>().0) {
                    *sample = f32::from_le_bytes(*bytes);
                }
                Ok(Some(Duration::from_micros(age)))
            }
            Ok(Reply::Frame { .. }) => Ok(None),
            Ok(_) | Err(_) => {
                self.helper = None;
                Ok(None)
            }
        }
    }
}

/// A file being saved in the signed-in user's Downloads, by a helper
/// running as that user. Dropping it unfinished removes what was written.
pub struct RemoteFile {
    helper: Helper,
    done: bool,
}

/// Where a dropped file would go and how much room is there: the
/// signed-in user's Downloads. An error, in words for the viewer, when
/// nobody is signed in.
pub fn file_room() -> anyhow::Result<(FileRoom, Option<u64>)> {
    policy::user_work(
        Console::of(console::signed_in_user().is_some(), None, None),
        "Downloads folder to put a file in",
    )
    .map_err(|why| anyhow::anyhow!(why))?;
    let mut helper = Helper::start(Job::Files).map_err(|e| match e {
        SpawnError::NobodySignedIn => {
            anyhow::anyhow!(policy::nobody_signed_in(
                "Downloads folder to put a file in"
            ))
        }
        other => anyhow::anyhow!("cannot start the files helper: {other}"),
    })?;
    match helper.call(&Request::FileRoom, &[])? {
        Reply::Room { free, .. } => Ok((FileRoom(helper), free)),
        Reply::Failed { message, .. } => anyhow::bail!(message),
        other => Err(unexpected(Job::Files, &other)),
    }
}

/// A files helper, between asking for room and creating the file.
pub struct FileRoom(Helper);

impl FileRoom {
    /// Makes `folder` inside Downloads, with what leads to it.
    pub fn make_folder(mut self, folder: &[String]) -> anyhow::Result<PathBuf> {
        match self.0.call(
            &Request::FolderMake {
                folder: folder.to_vec(),
            },
            &[],
        )? {
            Reply::Created { path } => Ok(PathBuf::from(path)),
            Reply::Failed { message, .. } => anyhow::bail!(message),
            other => Err(unexpected(Job::Files, &other)),
        }
    }

    /// Creates `name` (or a numbered name that is free) in `folder` inside
    /// Downloads, and returns the file and where it is.
    pub fn create(
        mut self,
        name: &str,
        folder: &[String],
    ) -> anyhow::Result<(RemoteFile, PathBuf)> {
        match self.0.call(
            &Request::FileCreate {
                name: name.to_owned(),
                folder: folder.to_vec(),
            },
            &[],
        )? {
            Reply::Created { path } => Ok((
                RemoteFile {
                    helper: self.0,
                    done: false,
                },
                PathBuf::from(path),
            )),
            Reply::Failed { message, .. } => anyhow::bail!(message),
            other => Err(unexpected(Job::Files, &other)),
        }
    }
}

impl RemoteFile {
    pub fn write(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        match self.helper.call(&Request::FileWrite, bytes)? {
            Reply::Done { .. } => Ok(()),
            Reply::Failed { message, .. } => anyhow::bail!(message),
            other => Err(unexpected(Job::Files, &other)),
        }
    }

    pub fn finish(mut self) -> anyhow::Result<()> {
        match self.helper.call(&Request::FileDone, &[])? {
            Reply::Done { .. } => {
                self.done = true;
                Ok(())
            }
            Reply::Failed { message, .. } => anyhow::bail!(message),
            other => Err(unexpected(Job::Files, &other)),
        }
    }
}

impl Drop for RemoteFile {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.helper.call(&Request::FileAbort, &[]);
        }
    }
}

/// Generates a type that is the local implementation in the user's
/// session and the remote one in the service.
macro_rules! either {
    ($name:ident, $local:ty, $remote:ty) => {
        pub enum $name {
            Local(Box<$local>),
            Remote(Box<$remote>),
        }
    };
}

either!(Capture, super::capture::WinCapture, RemoteCapture);
either!(Input, super::input::WinInput, RemoteInput);
either!(Pointer, super::cursor::CursorWatcher, RemotePointer);
either!(
    Clipboard,
    pace_clipboard::windows::WinClipboard,
    RemoteClipboard
);
either!(Sound, super::audio::WasapiLoopback, RemoteSound);

macro_rules! both {
    ($self:ident, $c:ident => $e:expr) => {
        match $self {
            Self::Local($c) => $e,
            Self::Remote($c) => $e,
        }
    };
}

impl ScreenCapture for Capture {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        Ok(if in_service() {
            Self::Remote(Box::new(RemoteCapture::for_screen(screen)?))
        } else {
            Self::Local(Box::new(super::capture::WinCapture::for_screen(screen)?))
        })
    }
    fn describe(&self) -> String {
        both!(self, c => c.describe())
    }
    fn width(&self) -> u32 {
        both!(self, c => c.width())
    }
    fn height(&self) -> u32 {
        both!(self, c => c.height())
    }
    fn area(&self) -> DesktopArea {
        both!(self, c => c.area())
    }
    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        both!(self, c => c.wait_for_change(deadline))
    }
    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        both!(self, c => c.grab_all())
    }
    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        both!(self, c => c.grab_changed())
    }
    fn pinnable_memory(&self) -> Option<(*mut u8, usize)> {
        both!(self, c => c.pinnable_memory())
    }
    fn fit_within(&mut self, limit: (u32, u32)) -> anyhow::Result<bool> {
        both!(self, c => c.fit_within(limit))
    }
    fn resized(&self) -> bool {
        both!(self, c => c.resized())
    }
    fn resize(&mut self) -> anyhow::Result<()> {
        both!(self, c => c.resize())
    }
    fn monitors(&self) -> Monitors {
        both!(self, c => c.monitors())
    }
    fn pieces(&self) -> Vec<Piece> {
        both!(self, c => c.pieces())
    }
    fn monitors_epoch(&self) -> u32 {
        both!(self, c => c.monitors_epoch())
    }
    fn show(&mut self, wanted: &Shown) -> anyhow::Result<bool> {
        both!(self, c => c.show(wanted))
    }
    fn set_viewer(&mut self, viewer: crate::platform::ViewerScreen) -> anyhow::Result<bool> {
        both!(self, c => c.set_viewer(viewer))
    }
    fn set_privacy(&mut self, on: bool) {
        both!(self, c => c.set_privacy(on))
    }
    fn draw_pointer(&mut self, on: bool) -> bool {
        both!(self, c => c.draw_pointer(on))
    }
    fn set_one_screen(&mut self, want: Option<crate::display::one::Want>) {
        both!(self, c => c.set_one_screen(want))
    }
    fn someone_here(&mut self) -> bool {
        both!(self, c => c.someone_here())
    }
    fn made_id(&self) -> Option<String> {
        both!(self, c => c.made_id())
    }

    fn set_join(&mut self, how: Option<pace_protocol::monitor::Join>, soft: bool, private: bool) {
        both!(self, c => c.set_join(how, soft, private))
    }
    fn link(&mut self) -> Link {
        both!(self, c => c.link())
    }
    fn set_direct(&mut self, direct: bool) -> anyhow::Result<()> {
        both!(self, c => c.set_direct(direct))
    }
}

impl InputInjector for Input {
    fn for_screen(screen: &Screen, area: DesktopArea) -> anyhow::Result<Self> {
        Ok(if in_service() {
            Self::Remote(Box::new(RemoteInput::for_screen(screen, area)?))
        } else {
            Self::Local(Box::new(super::input::WinInput::for_screen(screen, area)?))
        })
    }
    fn apply(&mut self, event: &InputEvent) -> anyhow::Result<()> {
        both!(self, i => i.apply(event))
    }
    fn flush(&mut self) -> anyhow::Result<()> {
        both!(self, i => i.flush())
    }
    fn set_area(&mut self, area: DesktopArea, pieces: Vec<Piece>) {
        both!(self, i => i.set_area(area, pieces))
    }
    fn release_all(&mut self) {
        both!(self, i => i.release_all())
    }
    fn for_guest(&mut self, guest: bool) -> anyhow::Result<()> {
        both!(self, i => i.for_guest(guest))
    }
}

impl PointerWatcher for Pointer {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        Ok(if in_service() {
            Self::Remote(Box::new(RemotePointer::for_screen(screen)?))
        } else {
            Self::Local(Box::new(super::cursor::CursorWatcher::for_screen(screen)?))
        })
    }
    fn watch(self, stop: &AtomicBool, send: impl FnMut(Control) -> bool) -> anyhow::Result<()> {
        match self {
            Self::Local(p) => p.watch(stop, send),
            Self::Remote(p) => p.watch(stop, send),
        }
    }
}

/// Where the pointer is: asked of Windows in the user's own session, and
/// for the service, which runs outside any desktop, by its pointer helper
/// in the console session.
pub enum Place {
    Local,
    Helper,
}

impl crate::platform::PointerPlace for Place {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        Ok(if in_service() {
            Self::Helper
        } else {
            Self::Local
        })
    }
    fn at(&mut self) -> Option<crate::platform::PointerAt> {
        match self {
            Self::Local => super::cursor::pointer_position()
                .ok()
                .map(|(x, y)| crate::platform::PointerAt::Desktop(x, y)),
            Self::Helper => crate::platform::told::read(),
        }
    }
}

/// Where the keyboard's focus is: read here in the user's session, or by
/// a helper running as them for the service. While nobody is signed in
/// there is no helper, and no hints.
pub enum Focus {
    Local(super::focus::WinFocus),
    Remote,
}

impl FocusWatcher for Focus {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        Ok(if in_service() {
            Self::Remote
        } else {
            Self::Local(super::focus::WinFocus::for_screen(screen)?)
        })
    }

    fn watch(
        self,
        stop: &AtomicBool,
        mut send: impl FnMut(crate::focus::Focused) -> bool,
    ) -> anyhow::Result<()> {
        let Self::Remote = self else {
            let Self::Local(watcher) = self else {
                unreachable!("matched above")
            };
            return watcher.watch(stop, send);
        };
        // At the sign-in and lock screens no helper can read the focus.
        let waiting = || {
            matches!(
                console::console(),
                super::policy::Console::SignIn | super::policy::Console::Locked
            )
        };
        let mut hint = crate::focus::SignInHint::default();
        while !stop.load(Ordering::Relaxed) {
            if !hint.see(waiting(), &mut send) {
                return Ok(());
            }
            let Ok(mut helper) = Helper::start(Job::Focus) else {
                std::thread::sleep(Duration::from_millis(500));
                continue;
            };
            if helper.send(&Request::Watch, &[]).is_err() {
                continue;
            }
            let Helper {
                child, mut from, ..
            } = helper;
            let (tx, rx) = std::sync::mpsc::channel();
            let reader = std::thread::Builder::new()
                .name("focus-helper".into())
                .spawn(move || {
                    let mut payload = Vec::new();
                    while let Ok(Reply::Focus(focused)) = wire::recv(&mut from, &mut payload) {
                        if tx.send(focused).is_err() {
                            break;
                        }
                    }
                })?;
            let mut checked = Instant::now();
            let mut going = true;
            while going && !stop.load(Ordering::Relaxed) {
                going = hint.see(waiting(), &mut send);
                match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(focused) if !hint.standing() => going = going && send(focused),
                    Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
                if checked.elapsed() > SESSION_CHECK {
                    checked = Instant::now();
                    if console::active_session().is_some_and(|now| now != child.session) {
                        break;
                    }
                }
            }
            // Ending the helper closes its pipe, which ends the reader.
            drop(child);
            let _ = reader.join();
            if !going {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(())
    }
}

impl SystemClipboard for Clipboard {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        Ok(if in_service() {
            Self::Remote(Box::new(RemoteClipboard::for_screen(screen)?))
        } else {
            Self::Local(Box::new(pace_clipboard::windows::WinClipboard::open()?))
        })
    }
}

impl pace_clipboard::Board for Clipboard {
    fn wait_for_change(&mut self, timeout: Duration) -> anyhow::Result<bool> {
        both!(self, c => c.wait_for_change(timeout))
    }
    fn read(&mut self) -> anyhow::Result<Clip> {
        both!(self, c => c.read())
    }
    fn set(&mut self, clip: Clip) -> anyhow::Result<()> {
        both!(self, c => c.set(clip))
    }
    fn claim(&mut self, promised: Arc<pace_clipboard::Promised>) -> anyhow::Result<()> {
        both!(self, c => c.claim(promised))
    }
    fn holds(&self, promised: &Arc<pace_clipboard::Promised>) -> bool {
        both!(self, c => c.holds(promised))
    }
    fn release(&mut self, promised: &Arc<pace_clipboard::Promised>) -> anyhow::Result<()> {
        both!(self, c => c.release(promised))
    }
}

impl SoundCapture for Sound {
    fn open(source: Option<&str>, frame_samples: usize) -> anyhow::Result<Self> {
        Ok(if in_service() {
            Self::Remote(Box::new(RemoteSound::open(source, frame_samples)?))
        } else {
            Self::Local(Box::new(super::audio::WasapiLoopback::open(
                source,
                frame_samples,
            )?))
        })
    }
    fn describe(&self) -> String {
        both!(self, s => s.describe())
    }
    fn read(&mut self, out: &mut [f32]) -> anyhow::Result<Option<Duration>> {
        both!(self, s => s.read(out))
    }
}
