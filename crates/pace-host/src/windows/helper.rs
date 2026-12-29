//! `pace-host helper <job>`: one job the service cannot do from session
//! 0, done in the console session and answered over standard input and
//! output (`wire`). Started only by the service (`console::spawn`); run by
//! hand it waits on its input and does nothing.
//!
//! A helper reads requests until its input closes, which is how the
//! service ends it. It never logs what a request carried.
//!
//! The capture helper also hosts the GPU's encoder, when the service asks
//! for one (`Request::OpenEncoder`): beside the capture, so the picture
//! Desktop Duplication hands over can stay on the GPU, and only coded
//! frames cross the pipe. The service names the encoder and its settings,
//! tries it, and watches it; the helper decides nothing, and never
//! encodes in software.

use super::{
    capture::WinCapture,
    cursor::CursorWatcher,
    desktop::follow,
    input::WinInput,
    wire::{
        self, CaptureInfo, Reply, Request, area_of, area_wire, failed, piece_of, piece_wire,
        send_grab,
    },
};
use crate::{
    encode::{self, Encoder, EncoderConfig, Format},
    platform::{FocusWatcher, InputInjector, PointerWatcher, Screen, ScreenCapture, SoundCapture},
};
use anyhow::Context;
use pace_protocol::{input::InputDecoder, monitor::Shown};
use std::{
    io::{BufWriter, Read, Write},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// The jobs a helper does, as the command line names them.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum HelperJob {
    Capture,
    Input,
    Pointer,
    Clipboard,
    Sound,
    Files,
    Ssh,
    Focus,
    Sign,
    Drag,
    Awake,
}

type Out = BufWriter<std::io::Stdout>;

pub fn run(job: HelperJob) -> anyhow::Result<()> {
    let mut input = std::io::stdin();
    let mut out = BufWriter::with_capacity(1 << 16, std::io::stdout());
    use pace_network::frame_path::{Work, raise};
    match job {
        HelperJob::Capture | HelperJob::Input => raise(Work::Picture),
        HelperJob::Sound => raise(Work::Sound),
        _ => {}
    }
    let served = match job {
        HelperJob::Capture => capture(&mut input, &mut out),
        HelperJob::Input => inject(&mut input, &mut out),
        HelperJob::Pointer => pointer(input, out),
        HelperJob::Clipboard => clipboard(&mut input, &mut out),
        HelperJob::Sound => sound(&mut input, &mut out),
        HelperJob::Files => files(&mut input, &mut out),
        HelperJob::Ssh => super::ssh_helper::run(input, out),
        HelperJob::Focus => focus(input, out),
        HelperJob::Sign => crate::sign::run(false),
        HelperJob::Drag => crate::drag::helper_job(&mut input, &mut out, &Screen::default()),
        HelperJob::Awake => crate::awake::helper_job(&mut input, &mut out, &Screen::default()),
    };
    match served {
        // The service closed the pipe: the ordinary end.
        Err(e)
            if e.downcast_ref::<std::io::Error>().is_some_and(|io| {
                matches!(
                    io.kind(),
                    std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::BrokenPipe
                )
            }) =>
        {
            Ok(())
        }
        other => other,
    }
}

/// The screen, opened on the desktop that has the keyboard, and opened
/// again whenever that changes.
struct Screens {
    capture: Option<WinCapture>,
    /// The capture was opened again since the service last asked: its
    /// size and monitors may differ, and the next grab must be whole.
    reopened: bool,
    /// The viewer's choices, applied again to every new capture.
    show: Option<Shown>,
    fit: Option<(u32, u32)>,
    /// The viewer's own screen, and whether it asked for the privacy
    /// screen, applied again likewise.
    viewer: Option<crate::platform::ViewerScreen>,
    private: bool,
    /// Whether the service asked for the pointer in the picture, applied
    /// again likewise.
    draws_pointer: bool,
    /// How a made screen joins the desktop, as last told, applied again
    /// likewise.
    join: (Option<pace_protocol::monitor::Join>, bool, bool),
    desktop: Option<super::policy::Desktop>,
    /// When opening last failed, so a screen that will not open is not
    /// tried in a tight loop.
    tried: Option<Instant>,
    /// The GPU encoder the service opened here, if any, and whether its
    /// next frame takes the whole screen. It reads this capture's
    /// picture, so it goes whenever the capture does.
    encoder: Option<Encoder>,
    whole: bool,
    /// The second encoder beside it, for the devices that cannot keep up
    /// with the first (`crate::picture::rungs`): handed every change the
    /// first is, and gone whenever the first goes.
    low: Option<Encoder>,
    /// Encoders being opened beside these two (the first's and the
    /// second's), each to take the other's place, and those that are open.
    coming: [Coming; 2],
    /// A change was taken into the encoders for the second's frame, which
    /// the first has not encoded: the next wait says the screen changed,
    /// so the session's main rung encodes it too, as when the change was
    /// seen while waiting.
    unseen: bool,
    /// When the keyboard's desktop was last looked for.
    followed: Option<Instant>,
}

/// Where the encoder being opened, and its blank keyframe, come from.
type Opening = std::sync::mpsc::Receiver<anyhow::Result<(Encoder, Vec<u8>)>>;

/// An encoder opened beside one in use (`Request::OpenEncoder`).
#[derive(Default)]
struct Coming {
    opening: Option<Opening>,
    open: Option<Encoder>,
}

/// How often the helper looks whether the keyboard's desktop moved (a
/// lock, a UAC prompt, a sign-in): soon enough that a viewer sees the new
/// desktop at once, without three Win32 desktop calls on each of the 250
/// waits a second an idle session makes.
const FOLLOW_EVERY: Duration = Duration::from_millis(100);

impl Screens {
    fn open(&mut self) -> anyhow::Result<()> {
        let mut capture = WinCapture::open()?;
        if let Some(viewer) = self.viewer {
            capture.set_viewer(viewer)?;
        }
        capture.set_join(self.join.0, self.join.1, self.join.2);
        if let Some(shown) = &self.show {
            capture.show(shown)?;
        }
        if self.private {
            capture.set_privacy(true);
        }
        if self.draws_pointer {
            capture.draw_pointer(true);
        }
        if let Some(limit) = self.fit {
            capture.fit_within(limit)?;
        }
        if capture.resized() {
            capture.resize()?;
        }
        whole(&capture)?;
        (self.encoder, self.low) = (None, None);
        self.capture = Some(capture);
        Ok(())
    }

    /// Lets go of the screen, and first of the encoders that read it.
    fn close(&mut self) {
        (self.encoder, self.low) = (None, None);
        self.capture = None;
    }

    /// Opens the encoder the service named, on this capture's picture:
    /// the picture's own, or with `low` the second beside it.
    fn open_encoder(
        &mut self,
        low: bool,
        pick: &encode::Pick,
        config: EncoderConfig,
    ) -> anyhow::Result<(String, bool, bool)> {
        if low {
            return self.open_second(pick, config);
        }
        (self.encoder, self.low) = (None, None);
        let capture = self
            .capture
            .as_mut()
            .context("the screen is not open on this desktop yet")?;
        capture.set_direct(false)?;
        anyhow::ensure!(
            pick.kind.tried(),
            "the capture helper encodes on the GPU only"
        );
        let source = config.source.unwrap_or((config.width, config.height));
        anyhow::ensure!(
            (capture.width(), capture.height()) == source,
            "the screen is {}x{} now, not {}x{}",
            capture.width(),
            capture.height(),
            source.0,
            source.1
        );
        let link = capture.link();
        let encoder = encode::open_pick(pick, config, &link)?;
        capture.set_direct(encoder.direct())?;
        let describe = encoder.describe();
        tracing::info!(
            "encoding beside the capture with {describe}{}",
            if encoder.direct() {
                ": the picture stays on the GPU"
            } else {
                ": the picture is uploaded from system memory"
            }
        );
        let in_place = encoder.direct();
        let acknowledgments = encoder.takes_acknowledgments();
        self.encoder = Some(encoder);
        self.whole = true;
        Ok((describe, in_place, acknowledgments))
    }

    /// Starts opening an encoder beside those in use, on a thread of its
    /// own, while they go on.
    fn open_beside(
        &mut self,
        low: bool,
        pick: encode::Pick,
        config: EncoderConfig,
    ) -> anyhow::Result<()> {
        self.coming[low as usize] = Coming::default();
        let link = self
            .capture
            .as_mut()
            .context("the screen is not open on this desktop yet")?
            .link()
            .beside()
            .context("this capture's encoders open in its place only")?;
        anyhow::ensure!(
            pick.kind.tried(),
            "the capture helper encodes on the GPU only"
        );
        let (done, opening) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("encoders".into())
            .spawn(move || {
                let opened = encode::ahead(&[pick], true, config, &link)
                    .map(|ahead| (ahead.encoder, ahead.start));
                let _ = done.send(opened);
            })?;
        self.coming[low as usize].opening = Some(opening);
        Ok(())
    }

    /// Whether the encoder opening beside is open, as `Request::Opened`
    /// answers, with the payload.
    fn opened(&mut self, low: bool) -> (Reply, Vec<u8>) {
        use std::sync::mpsc::TryRecvError;
        let coming = &mut self.coming[low as usize];
        let opened = match coming.opening.as_ref().map(|o| o.try_recv()) {
            Some(Err(TryRecvError::Empty)) => return (Reply::Opening, Vec::new()),
            Some(Ok(opened)) => opened,
            Some(Err(TryRecvError::Disconnected)) | None => {
                Err(anyhow::anyhow!("no encoder is being opened"))
            }
        };
        coming.opening = None;
        match opened {
            Ok((encoder, start)) => {
                let reply = Reply::EncoderOpened {
                    describe: encoder.describe(),
                    in_place: encoder.direct(),
                    acknowledgments: encoder.takes_acknowledgments(),
                };
                coming.open = Some(encoder);
                (reply, start)
            }
            Err(e) => (failed(&e), Vec::new()),
        }
    }

    /// Puts the encoder opened beside in its place.
    fn use_opened(&mut self, low: bool) -> anyhow::Result<()> {
        let mut encoder = self.coming[low as usize]
            .open
            .take()
            .context("no encoder was opened beside")?;
        encoder.attach();
        if low {
            let first = self.encoder.as_ref().context("the first is not open")?;
            anyhow::ensure!(
                encoder.direct() == first.direct(),
                "it would take the picture another way than the first encoder"
            );
        } else if let Some(capture) = &mut self.capture {
            capture.set_direct(encoder.direct())?;
        }
        let place = if low {
            &mut self.low
        } else {
            &mut self.encoder
        };
        close_apart(place.replace(encoder));
        // The new one has none of the picture yet.
        self.whole = true;
        Ok(())
    }

    /// Opens the second encoder beside the picture's own, which must be
    /// open: it reads the same picture the same way (in place on the GPU,
    /// or by the same uploads), or it is refused.
    fn open_second(
        &mut self,
        pick: &encode::Pick,
        config: EncoderConfig,
    ) -> anyhow::Result<(String, bool, bool)> {
        self.low = None;
        let capture = self
            .capture
            .as_mut()
            .context("the screen is not open on this desktop yet")?;
        let first = self
            .encoder
            .as_ref()
            .context("the picture's own encoder is not open here")?;
        anyhow::ensure!(
            pick.kind.tried(),
            "the capture helper encodes on the GPU only"
        );
        let source = config.source.unwrap_or((config.width, config.height));
        anyhow::ensure!(
            (capture.width(), capture.height()) == source,
            "the screen is {}x{} now, not {}x{}",
            capture.width(),
            capture.height(),
            source.0,
            source.1
        );
        let link = capture.link();
        let opened = encode::open_pick(pick, config, &link);
        // The capture goes on handing its picture as the first takes it.
        capture.set_direct(first.direct())?;
        let encoder = opened?;
        anyhow::ensure!(
            encoder.direct() == first.direct(),
            "it would take the picture another way than the first encoder"
        );
        let (describe, in_place) = (encoder.describe(), encoder.direct());
        let acknowledgments = encoder.takes_acknowledgments();
        tracing::info!("a second encode beside the capture, with {describe}");
        self.low = Some(encoder);
        // Both are handed the whole screen next: a trial leaves its own
        // picture in an encoder that is handed pixels.
        self.whole = true;
        Ok((describe, in_place, acknowledgments))
    }

    /// Takes what changed on the screen into the encoders and encodes the
    /// one asked for (`low`: the second), sending the coded frame. A
    /// screen between desktops or sizes sends an empty frame: the service
    /// sees the change at its next wait and opens both again.
    fn encode(&mut self, force_key: bool, low: bool, out: &mut Out) -> anyhow::Result<()> {
        let empty = Reply::Encoded {
            keyframe: false,
            qp: None,
            upload_us: 0,
            encode_us: 0,
            token: 0,
            recovers_from: None,
        };
        let (Some(capture), Some(encoder)) = (&mut self.capture, &mut self.encoder) else {
            return Ok(wire::send(out, &empty, &[])?);
        };
        if capture.resized() || (low && self.low.is_none()) {
            return Ok(wire::send(out, &empty, &[])?);
        }
        let size = (capture.width(), capture.height());
        let started = Instant::now();
        let grabbed = if self.whole {
            capture.grab_all().map(Some)
        } else {
            capture.grab_changed()
        };
        let coded = (|| {
            if let Some(grab) = grabbed? {
                let r = grab.rect;
                if r.x + r.width > size.0 || r.y + r.height > size.1 {
                    return Ok(None);
                }
                if !grab.in_place() {
                    encoder.upload(grab.pixels, grab.stride, grab.rect)?;
                    // A second encoder that will not take the picture is
                    // closed: the service finds it gone at its next frame.
                    if let Some(second) = &mut self.low
                        && let Err(e) = second.upload(grab.pixels, grab.stride, grab.rect)
                    {
                        tracing::warn!("the second encoder stopped: {e:#}");
                        self.low = None;
                    }
                } else {
                    encoder.touched();
                    if let Some(second) = &mut self.low {
                        second.touched();
                    }
                }
                self.unseen |= low && !self.whole;
                self.whole = false;
            }
            let uploaded = Instant::now();
            let frame = match (low, &mut self.low) {
                (false, _) => encoder.encode(force_key)?,
                (true, Some(second)) => second.encode(force_key)?,
                (true, None) => return Ok(None),
            };
            let us = |d: Duration| d.as_micros().min(u32::MAX as u128) as u32;
            let timings = (us(uploaded - started), us(uploaded.elapsed()));
            Ok(Some((frame, timings)))
        })();
        match coded {
            Ok(Some((frame, (upload_us, encode_us)))) => {
                let reply = Reply::Encoded {
                    keyframe: frame.keyframe,
                    qp: frame.qp,
                    upload_us,
                    encode_us,
                    token: frame.token,
                    recovers_from: frame.recovers_from,
                };
                wire::send(out, &reply, frame.data)?;
            }
            Ok(None) => wire::send(out, &empty, &[])?,
            Err(e) => wire::send(out, &failed(&e), &[])?,
        }
        Ok(())
    }

    /// Follows the keyboard's desktop, and opens the screen again when it
    /// moved or the capture was lost.
    fn keep_up(&mut self) {
        if self.capture.is_none() || self.followed.is_none_or(|at| at.elapsed() >= FOLLOW_EVERY) {
            self.followed = Some(Instant::now());
            let followed = follow();
            self.desktop = followed.desktop;
            if followed.switched {
                self.close();
                self.tried = None;
            }
        }
        if self.capture.is_none()
            && self
                .tried
                .is_none_or(|t| t.elapsed() > Duration::from_millis(200))
        {
            match self.open() {
                Ok(()) => {
                    self.reopened = true;
                    self.tried = None;
                }
                Err(e) => {
                    tracing::debug!("the screen will not open yet: {e:#}");
                    self.tried = Some(Instant::now());
                }
            }
        }
    }

    fn info(&self) -> anyhow::Result<CaptureInfo> {
        let c = self
            .capture
            .as_ref()
            .context("the screen is not open on this desktop yet")?;
        Ok(CaptureInfo {
            describe: c.describe(),
            width: c.width(),
            height: c.height(),
            area: area_wire(c.area()),
            monitors: c.monitors(),
            pieces: c.pieces().iter().map(piece_wire).collect(),
            epoch: c.monitors_epoch(),
            gpu: c.gpu(),
        })
    }

    fn told(&self) -> Reply {
        match self.info() {
            Ok(info) => Reply::Capture {
                info,
                desktop: self.desktop,
            },
            Err(e) => failed(&e),
        }
    }
}

/// Refuses a capture of a screen that is not there: while a session is
/// ending, or before its display is up, Windows lists no monitor and the
/// capture is of nothing. The helper tries again, or ends with its
/// session, and the service starts one in the session that follows.
fn whole(capture: &WinCapture) -> anyhow::Result<()> {
    let (width, height) = (capture.width(), capture.height());
    anyhow::ensure!(
        width >= 64 && height >= 64,
        "Windows shows no screen in this session just now ({width}x{height})"
    );
    Ok(())
}

/// Closes an encoder on a thread of its own: a GPU takes tens of
/// milliseconds over it, and frames are waited for here.
fn close_apart(old: Option<Encoder>) {
    if let Some(mut old) = old {
        old.rest();
        let _ = std::thread::Builder::new()
            .name("encoders".into())
            .spawn(move || drop(old));
    }
}

fn capture(input: &mut impl Read, out: &mut Out) -> anyhow::Result<()> {
    let mut screens = Screens {
        capture: None,
        reopened: false,
        show: None,
        fit: None,
        viewer: None,
        private: false,
        draws_pointer: false,
        join: (None, false, false),
        desktop: None,
        tried: None,
        encoder: None,
        whole: true,
        low: None,
        coming: Default::default(),
        unseen: false,
        followed: None,
    };
    let mut payload = Vec::new();
    loop {
        match wire::recv::<Request>(input, &mut payload)? {
            Request::Monitors => {
                let reply = match crate::display::list_monitors(&Screen::default()) {
                    Ok(monitors) => Reply::Monitors(monitors),
                    Err(e) => failed(&e),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::OpenCapture => {
                screens.desktop = follow().desktop;
                let reply = match screens.open() {
                    Ok(()) => screens.told(),
                    Err(e) => failed(&e),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::Wait { ms } => {
                screens.keep_up();
                let deadline = Instant::now() + Duration::from_millis(ms.into());
                let mut changed = false;
                match &mut screens.capture {
                    Some(c) => match c.wait_for_change(deadline) {
                        Ok(did) => changed = did,
                        Err(e) => {
                            // Lost for good on this desktop (the driver
                            // went, the session is ending): open again.
                            tracing::debug!("the screen was lost: {e:#}");
                            screens.close();
                        }
                    },
                    None => std::thread::sleep(
                        deadline
                            .saturating_duration_since(Instant::now())
                            .min(Duration::from_millis(50)),
                    ),
                }
                let reply = Reply::Waited {
                    changed: changed || std::mem::take(&mut screens.unseen),
                    resized: screens.reopened
                        || screens.capture.as_ref().is_some_and(|c| c.resized()),
                    epoch: screens.capture.as_ref().map_or(0, |c| c.monitors_epoch()),
                    desktop: screens.desktop,
                    pointer: None,
                };
                wire::send(out, &reply, &[])?;
            }
            Request::Resize => {
                screens.keep_up();
                // The encoders read the picture at its old size and place.
                if screens.capture.as_ref().is_some_and(|c| c.resized()) {
                    (screens.encoder, screens.low) = (None, None);
                }
                let resized = match &mut screens.capture {
                    Some(c) if c.resized() => c
                        .set_direct(false)
                        .and_then(|()| c.resize())
                        .and_then(|()| whole(c)),
                    _ => Ok(()),
                };
                let reply = match resized {
                    Ok(()) => {
                        let told = screens.told();
                        if matches!(told, Reply::Capture { .. }) {
                            screens.reopened = false;
                        }
                        told
                    }
                    Err(e) => {
                        screens.close();
                        failed(&e)
                    }
                };
                wire::send(out, &reply, &[])?;
            }
            Request::OpenEncoder {
                low,
                pick,
                codec,
                chroma,
                width,
                height,
                fps,
                bitrate_kbps,
                preset,
                source,
                h264_baseline,
                beside,
            } => {
                let config = EncoderConfig {
                    width,
                    height,
                    fps,
                    bitrate_kbps,
                    format: Format::new(codec, chroma),
                    preset,
                    source,
                    h264_baseline,
                };
                if beside {
                    let reply = match screens.open_beside(low, pick, config) {
                        Ok(()) => Reply::Opening,
                        Err(e) => failed(&e),
                    };
                    wire::send(out, &reply, &[])?;
                    continue;
                }
                let reply = match screens.open_encoder(low, &pick, config) {
                    Ok((describe, in_place, acknowledgments)) => Reply::EncoderOpened {
                        describe,
                        in_place,
                        acknowledgments,
                    },
                    Err(e) => failed(&e),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::Encode { force_key, low } => screens.encode(force_key, low, out)?,
            Request::Recover { from, low } => {
                let encoder = if low {
                    &mut screens.low
                } else {
                    &mut screens.encoder
                };
                let can = encoder.as_mut().is_some_and(|e| e.recover(from));
                wire::send(out, &Reply::Recovering(can), &[])?;
            }
            Request::Acknowledge { token, low } => {
                let encoder = if low {
                    &mut screens.low
                } else {
                    &mut screens.encoder
                };
                if let Some(encoder) = encoder {
                    encoder.acknowledge(token);
                }
                wire::send(out, &Reply::Done { desktop: None }, &[])?;
            }
            Request::SetBitrate { kbps, low } => {
                let encoder = if low {
                    &mut screens.low
                } else {
                    &mut screens.encoder
                };
                let reply = match encoder {
                    Some(encoder) => match encoder.set_bitrate(kbps) {
                        Ok(()) => Reply::Done { desktop: None },
                        Err(e) => failed(&e),
                    },
                    None => Reply::Done { desktop: None },
                };
                wire::send(out, &reply, &[])?;
            }
            Request::Opened { low } => {
                let (reply, start) = screens.opened(low);
                wire::send(out, &reply, &start)?;
            }
            Request::UseOpened { low } => {
                let reply = match screens.use_opened(low) {
                    Ok(()) => Reply::Done { desktop: None },
                    Err(e) => failed(&e),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::ForgetOpened { low } => {
                let forgotten = std::mem::take(&mut screens.coming[low as usize]);
                close_apart(forgotten.open);
                wire::send(out, &Reply::Done { desktop: None }, &[])?;
            }
            Request::CloseEncoder { low: true } => {
                close_apart(screens.low.take());
                wire::send(out, &Reply::Done { desktop: None }, &[])?;
            }
            Request::CloseEncoder { low: false } => {
                (screens.encoder, screens.low) = (None, None);
                if let Some(c) = &mut screens.capture {
                    let _ = c.set_direct(false);
                }
                screens.whole = true;
                wire::send(out, &Reply::Done { desktop: None }, &[])?;
            }
            Request::GrabAll => match &mut screens.capture {
                Some(c) => send_grab(out, c.grab_all().map(Some))?,
                None => wire::send(out, &Reply::NoGrab, &[])?,
            },
            Request::GrabChanged => match &mut screens.capture {
                Some(c) => send_grab(out, c.grab_changed())?,
                None => wire::send(out, &Reply::NoGrab, &[])?,
            },
            Request::Fit { width, height } => {
                screens.fit = Some((width, height));
                let fitted = match &mut screens.capture {
                    Some(c) => c.fit_within((width, height)),
                    None => Ok(false),
                };
                let reply = match fitted {
                    Ok(scaled) => match screens.told() {
                        Reply::Capture { info, desktop } => {
                            wire::send(out, &Reply::Changed(scaled), &[])?;
                            Reply::Capture { info, desktop }
                        }
                        other => other,
                    },
                    Err(e) => failed(&e),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::Show { shown } => {
                let changes = match &mut screens.capture {
                    Some(c) => c.show(&shown),
                    None => Ok(true),
                };
                screens.show = Some(shown);
                let reply = match changes {
                    Ok(changes) => Reply::Changed(changes),
                    Err(e) => failed(&e),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::Viewer {
                width,
                height,
                scale,
            } => {
                let viewer = crate::platform::ViewerScreen {
                    width,
                    height,
                    scale,
                };
                screens.viewer = Some(viewer);
                let changes = match &mut screens.capture {
                    Some(c) => c.set_viewer(viewer),
                    None => Ok(false),
                };
                let reply = match changes {
                    Ok(changes) => Reply::Changed(changes),
                    Err(e) => failed(&e),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::Join {
                how,
                soft,
                private,
                injected_ms,
                before_ms,
            } => {
                let ms = |ms: Option<u64>| ms.map(std::time::Duration::from_millis);
                crate::display::join::told_input(ms(injected_ms), ms(before_ms));
                // A later word keeps what was said before it.
                screens.join = (how.or(screens.join.0), soft, private);
                if let Some(c) = &mut screens.capture {
                    c.set_join(how, soft, private);
                }
                wire::send(out, &screens.told(), &[])?;
            }
            Request::SomeoneHere {
                injected_ms,
                before_ms,
            } => {
                let ms = |ms: Option<u64>| ms.map(std::time::Duration::from_millis);
                crate::display::join::told_input(ms(injected_ms), ms(before_ms));
                let someone = screens.capture.as_mut().is_none_or(|c| c.someone_here());
                wire::send(out, &Reply::SomeoneHere(someone), &[])?;
            }
            Request::DrawPointer { on } => {
                screens.draws_pointer = on;
                let drawn = screens.capture.as_mut().is_some_and(|c| c.draw_pointer(on));
                wire::send(out, &Reply::PointerDrawn(drawn), &[])?;
            }
            Request::Privacy { on } => {
                screens.private = on;
                if let Some(c) = &mut screens.capture {
                    c.set_privacy(on);
                }
                wire::send(out, &screens.told(), &[])?;
            }
            Request::OneScreen { on, sized, keep } => {
                if let Some(c) = &mut screens.capture {
                    c.set_one_screen(on.then_some(crate::display::one::Want { sized, keep }));
                }
                wire::send(out, &screens.told(), &[])?;
            }
            other => anyhow::bail!("the capture helper was asked for {other:?}"),
        }
    }
}

fn inject(input: &mut impl Read, out: &mut Out) -> anyhow::Result<()> {
    let mut injector: Option<WinInput> = None;
    let mut payload = Vec::new();
    loop {
        // The request's name is all that is ever logged or reported: an
        // `Inject` payload is what the viewer typed.
        let reply = match wire::recv::<Request>(input, &mut payload)? {
            Request::OpenInput { area, pieces } => {
                let desktop = follow().desktop;
                match WinInput::open(area_of(area)) {
                    Ok(mut opened) => {
                        opened.set_area(area_of(area), pieces.iter().map(piece_of).collect());
                        injector = Some(opened);
                        Reply::Done { desktop }
                    }
                    Err(e) => failed(&e),
                }
            }
            Request::Inject { guest } => {
                let desktop = follow().desktop;
                // A guest's events land on the user's own desktop or
                // nowhere: read here, as they are about to be injected.
                // (Should the secure desktop take the keyboard after this,
                // Windows refuses input from this thread's desktop, as
                // below.)
                if guest && !super::policy::guest_may_inject(desktop) {
                    payload.iter_mut().for_each(|b| *b = 0);
                    wire::send(out, &Reply::Done { desktop }, &[])?;
                    continue;
                }
                let injected = (|| {
                    let injector = injector.as_mut().context("the injector is not open")?;
                    let mut decoder = InputDecoder::default();
                    decoder.push(&payload);
                    while let Some(event) = decoder.next_event().map_err(|_| {
                        anyhow::anyhow!("the service sent input that does not parse")
                    })? {
                        injector.apply(&event)?;
                    }
                    injector.flush()
                })();
                // Nothing typed stays in this process's memory longer
                // than the injection took.
                payload.iter_mut().for_each(|b| *b = 0);
                match injected {
                    Ok(()) => Reply::Done { desktop },
                    // Windows refuses input while the secure desktop has
                    // the keyboard: answered with that desktop rather than
                    // Windows' count of refused events.
                    Err(e) if desktop == Some(super::policy::Desktop::Secure) => {
                        tracing::debug!("input refused on the secure desktop: {e:#}");
                        Reply::Done { desktop }
                    }
                    Err(e) => failed(&e),
                }
            }
            Request::Release => {
                follow();
                if let Some(injector) = &mut injector {
                    injector.release_all();
                }
                Reply::Done { desktop: None }
            }
            other => anyhow::bail!("the input helper was asked for {other:?}"),
        };
        wire::send(out, &reply, &[])?;
    }
}

fn pointer(mut input: impl Read + Send + 'static, out: Out) -> anyhow::Result<()> {
    let mut payload = Vec::new();
    match wire::recv::<Request>(&mut input, &mut payload)? {
        Request::Watch => {}
        other => anyhow::bail!("the pointer helper was asked for {other:?}"),
    }
    // The service ends the watch by ending this process (`Child::drop`),
    // or by closing the pipe.
    wire::end_on_hangup(input);
    let stop = AtomicBool::new(false);
    follow();
    let watcher = CursorWatcher::for_screen(&Screen::default())?;
    let out = std::sync::Mutex::new(out);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            // A thread reads the pointer on its own desktop, and the
            // keyboard's desktop changes at a lock or a UAC prompt.
            let mut turn = 0u32;
            wire::tell_place(&stop, &out, || {
                if turn.is_multiple_of(16) {
                    follow();
                }
                turn = turn.wrapping_add(1);
                super::cursor::pointer_position()
                    .ok()
                    .map(|(x, y)| crate::platform::PointerAt::Desktop(x, y))
            });
        });
        let watched = watcher.watch(&stop, |cursor| {
            let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
            let sent = wire::send(&mut *out, &Reply::Cursor(Box::new(cursor)), &[]).is_ok();
            if !sent {
                stop.store(true, Ordering::Relaxed);
            }
            sent
        });
        stop.store(true, Ordering::Relaxed);
        watched
    })
}

/// Sends where the signed-in user's focus is until the pipe closes.
fn focus(mut input: impl Read + Send + 'static, mut out: Out) -> anyhow::Result<()> {
    let mut payload = Vec::new();
    match wire::recv::<Request>(&mut input, &mut payload)? {
        Request::Watch => {}
        other => anyhow::bail!("the focus helper was asked for {other:?}"),
    }
    wire::end_on_hangup(input);
    let stop = AtomicBool::new(false);
    let watcher = super::focus::WinFocus::for_screen(&Screen::default())?;
    watcher.watch(&stop, |focused| {
        let sent = wire::send(&mut out, &Reply::Focus(focused), &[]).is_ok();
        if !sent {
            stop.store(true, Ordering::Relaxed);
        }
        sent
    })
}

fn clipboard(input: &mut (impl Read + Send), out: &mut Out) -> anyhow::Result<()> {
    crate::clipboard::helper_job(input, out, pace_clipboard::windows::WinClipboard::open)
}

fn sound(input: &mut impl Read, out: &mut Out) -> anyhow::Result<()> {
    let mut capture: Option<(super::audio::WasapiLoopback, Vec<f32>)> = None;
    let mut payload = Vec::new();
    let mut bytes = Vec::new();
    loop {
        match wire::recv::<Request>(input, &mut payload)? {
            Request::OpenSound {
                source,
                frame_samples,
            } => {
                let reply =
                    match super::audio::WasapiLoopback::open(source.as_deref(), frame_samples) {
                        Ok(opened) => {
                            let describe = opened.describe();
                            capture = Some((opened, vec![0.0; frame_samples * 2]));
                            Reply::Sound { describe }
                        }
                        Err(e) => failed(&e),
                    };
                wire::send(out, &reply, &[])?;
            }
            Request::ReadSound => {
                let Some((capture, frame)) = &mut capture else {
                    wire::send(out, &Reply::Frame { age_us: None }, &[])?;
                    continue;
                };
                match capture.read(frame) {
                    Ok(Some(age)) => {
                        bytes.clear();
                        bytes.extend(frame.iter().flat_map(|s| s.to_le_bytes()));
                        wire::send(
                            out,
                            &Reply::Frame {
                                age_us: Some(age.as_micros() as u64),
                            },
                            &bytes,
                        )?;
                    }
                    Ok(None) => wire::send(out, &Reply::Frame { age_us: None }, &[])?,
                    Err(e) => wire::send(out, &failed(&e), &[])?,
                }
            }
            other => anyhow::bail!("the sound helper was asked for {other:?}"),
        }
    }
}

/// Saves one dropped file in the signed-in user's Downloads, as that
/// user. The service has already checked the name and the size.
fn files(input: &mut impl Read, out: &mut Out) -> anyhow::Result<()> {
    let mut open: Option<(std::path::PathBuf, std::fs::File)> = None;
    let mut payload = Vec::new();
    loop {
        let request = wire::recv::<Request>(input, &mut payload)?;
        // A viewer fetching what it dragged out of the picture.
        if let Some((reply, bytes)) = crate::drag::answer(&request) {
            wire::send(out, &reply, &bytes)?;
            continue;
        }
        let reply = match request {
            Request::FileRoom => match crate::files::downloads_dir() {
                Some(dir) => Reply::Room {
                    free: crate::files::free_space_of(&dir),
                    folder: dir.display().to_string(),
                },
                None => Reply::Failed {
                    message: "this host has no Downloads folder".to_owned(),
                    ours: false,
                },
            },
            Request::FolderMake { folder } => match crate::files::make_in_downloads(&folder) {
                Ok(path) => Reply::Created {
                    path: path.display().to_string(),
                },
                Err(e) => failed(&e),
            },
            Request::FileCreate { name, folder } => {
                // The service checked the name and folders; they are
                // checked here too, where the file is made.
                let created = crate::files::create_in_downloads(&name, &folder);
                match created {
                    Ok((path, file)) => {
                        let told = path.display().to_string();
                        open = Some((path, file));
                        Reply::Created { path: told }
                    }
                    Err(e) => failed(&e),
                }
            }
            Request::FileWrite => match &mut open {
                Some((_, file)) => match file.write_all(&payload) {
                    Ok(()) => Reply::Done { desktop: None },
                    Err(e) => failed(&anyhow::Error::from(e).context("cannot write the file")),
                },
                None => Reply::Failed {
                    message: "no file is open".to_owned(),
                    ours: false,
                },
            },
            Request::FileDone => {
                let flushed = open.take().map(|(_, file)| file.sync_all());
                match flushed {
                    Some(Err(e)) => {
                        failed(&anyhow::Error::from(e).context("cannot write the file"))
                    }
                    _ => Reply::Done { desktop: None },
                }
            }
            Request::FileAbort => {
                // Nothing half-written is left behind.
                if let Some((path, file)) = open.take() {
                    drop(file);
                    let _ = std::fs::remove_file(path);
                }
                Reply::Done { desktop: None }
            }
            other => anyhow::bail!("the files helper was asked for {other:?}"),
        };
        wire::send(out, &reply, &[])?;
    }
}
