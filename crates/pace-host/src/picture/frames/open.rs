//! Opening the picture: the capture and an encoder both ends can use, the
//! plan that picks it, and why one could not be had.

use super::*;

/// What the device that opens the picture said of itself.
pub struct First {
    pub offer: Offer,
    pub display: Option<[u32; 2]>,
    pub scale: u32,
    /// The window or tab it draws the picture in, where smaller.
    pub view: Option<[u32; 2]>,
    pub show: Option<Shown>,
    pub privacy: bool,
    /// How a made screen joins the desktop, and whether that is only what
    /// was remembered.
    pub join: Option<pace_protocol::monitor::Join>,
    pub join_soft: bool,
    /// The device is held upright, so a screen made for it is too.
    pub upright: bool,
    pub metered: bool,
    /// What its last session showed of the path, if recent.
    pub known_kbps: Option<u32>,
    /// The device opening it, whose made screen may have been kept.
    pub device: pace_network::Fingerprint,
    /// The device opening it is a guest: it stays within the host's own
    /// bitrate.
    pub guest: bool,
    /// The device opens it as a second screen: a picture of its own, beside
    /// the one other devices view.
    pub second: bool,
}

/// The screen and the encoder, opened for the first viewer.
pub struct OpenedPicture {
    pub capture: Capture,
    pub encoder: Encoder,
    pub plan: EncoderPlan,
    /// The size the encoder makes.
    pub sent: (u32, u32),
    pub ends: Ends,
    pub band: Band,
    /// Whether the picture is scaled before it is encoded.
    pub scaled: bool,
    /// The most pixels the picture has because its encoder runs on the
    /// CPU.
    pub most_pixels: Option<u64>,
}

/// Opens the screen and the first encoder that starts, best format first.
/// Blocks.
pub fn open(settings: &StreamSettings, first: First) -> anyhow::Result<OpenedPicture> {
    let First {
        offer,
        display,
        scale,
        view,
        show,
        privacy,
        join,
        join_soft,
        upright,
        metered,
        known_kbps,
        device,
        guest,
        second,
    } = first;
    let choice = settings.encoder;
    let preset = settings.preset;
    let (codec_choice, chroma_choice) = (settings.codec, settings.chroma);
    let fps = offer.max_fps.clamp(1, settings.max_fps);
    let ceiling = |(w, h): (u32, u32)| {
        settings.cap_for(
            offer.bitrate_kbps,
            guest,
            Motion {
                pixels: w as u64 * h as u64,
                fps,
            },
        )
    };
    // A screen made for this device before its connection dropped, or
    // else the screen as it is. Another device's kept screen gives way to
    // the computer's own picture (what it holds is what that is about to
    // open); a second screen's waits for its device whatever opens.
    let kept = crate::display::kept::take(device);
    if kept.is_none() && !second {
        crate::display::kept::clear_own();
    }
    let mut capture = match kept {
        Some(capture) => capture,
        None => Capture::for_screen(&settings.screen).context("cannot open the screen")?,
    };
    // The viewer's own screen, which a screen made for it is sized by.
    if let Some([width, height]) = display {
        let (width, height) = if upright {
            (width.min(height), width.max(height))
        } else {
            (width, height)
        };
        capture.set_viewer(ViewerScreen {
            width,
            height,
            scale,
        })?;
    }
    // How a screen made for it joins the desktop, before one is.
    capture.set_join(join, join_soft, privacy);
    // What was chosen, or plain remote desktop of the computer's own
    // monitors. A made screen is never the default.
    let first = show.or_else(|| capture.monitors().standard(display, scale));
    if let Some(first) = first
        && capture.show(&first)?
    {
        capture.resize()?;
    }
    // The privacy screen, for a viewer that remembers wanting it here:
    // after the choice above, since a screen made for the viewer is never
    // blanked.
    if privacy {
        capture.set_privacy(true);
    }
    // No more pixels than the viewer's screen shows, nor, above 60 frames
    // a second, than a 1080p picture has (`size_limit`), where scaling is
    // free; the viewer asks for none of this with --full-resolution.
    let made = capture.monitors().shown == Shown::Fitted;
    let screen = display
        .map(|d| facing(&capture, within(d, view, made)))
        .map(|[w, h]| (w, h));
    let fit = size_limit((capture.width(), capture.height()), screen, fps, None);
    if fit != screen
        && let Some((w, h)) = fit
    {
        tracing::info!("held to {w}x{h} for {fps} frames a second");
    }
    let Fitted {
        source,
        mut sent,
        mut scaled,
    } = fit_capture(&mut capture, fit)?;
    // What can be encoded depends on where the picture is: a GPU's encoder
    // reads it where the capture keeps it, when it can. Asking may start
    // an encode session the first time, so it happens here, off the async
    // threads.
    let link = capture.link();
    let encodable = encode::formats(choice, &link, codec_choice);
    let ends = policy::Ends {
        offered: offer.codecs.clone(),
        offered_444: offer.codecs_444.clone(),
        decoded_hw: offer.codecs_hw.clone(),
        encoded_hw: encode::hardware_formats(choice, &link, codec_choice),
        encodable: encodable.clone(),
        only: codec_choice.only(),
        asked: None,
        chroma: chroma_choice,
        h264_first: encode::h264_first(
            codec_choice,
            scaled,
            sent.0 as u64 * sent.1 as u64,
            offer.scaled_hevc,
        ),
        motion: fps > SMOOTH_FPS || offer.gives_up == pace_protocol::control::GivesUp::Size,
    }
    .asking(offer.asked);
    let band = policy::first_band(
        known_kbps.filter(|_| !metered),
        metered,
        sent.0 as u64 * sent.1 as u64,
        fps,
    );
    let candidates = policy::rank(&ends, band);
    if candidates.is_empty() {
        // An encoder named by hand that this computer does not have makes
        // nothing at all: that is the reason, not the codecs.
        let why = match encode::makes_nothing(choice, &link) {
            Some(why) if encodable.is_empty() => why,
            _ => no_common_format(&offer.codecs, &encodable, codec_choice.only()),
        };
        return Err(anyhow::Error::new(NoCommonFormat(why)));
    }
    let (width, height) = sent;
    let mut opened = open_encoder(choice, &candidates, &link, |format| EncoderConfig {
        width,
        height,
        fps,
        bitrate_kbps: ceiling(sent),
        format,
        preset,
        source: (sent != source).then_some(source),
        h264_baseline: offer.h264_baseline,
    })?;
    // The first encoder that started runs on the CPU: the picture is held
    // to the size such an encoder keeps up with (`encode::software_pixels`),
    // and opened again at that when what was asked is larger. Known only
    // now: a GPU's encoder that is listed may still not have started.
    let most_pixels = encode::software_pixels(&opened.pick);
    let mut band = band;
    if let Some(most) = most_pixels.filter(|&most| sent.0 as u64 * sent.1 as u64 > most) {
        let asked = sent;
        let fit = size_limit((capture.width(), capture.height()), screen, fps, Some(most));
        let again = fit_capture(&mut capture, fit)?;
        let config = EncoderConfig {
            width: again.sent.0,
            height: again.sent.1,
            fps,
            bitrate_kbps: ceiling(again.sent),
            format: opened.encoder.format(),
            preset,
            source: (again.sent != again.source).then_some(again.source),
            h264_baseline: offer.h264_baseline,
        };
        let (encoder, _) =
            select::open_one(&opened.pick, config, &capture.link(), select::Mode::Session)?;
        opened.encoder = encoder;
        sent = again.sent;
        scaled |= again.scaled;
        band = policy::first_band(
            known_kbps.filter(|_| !metered),
            metered,
            sent.0 as u64 * sent.1 as u64,
            fps,
        );
        tracing::info!(
            "held to {}x{}, where {}x{} was asked: this computer encodes on its processor, \
             which keeps up with no larger a picture",
            sent.0,
            sent.1,
            asked.0,
            asked.1
        );
    }
    capture.set_direct(opened.encoder.direct())?;
    let format = opened.encoder.format();
    let why = policy::why(&ends, format, band, known_kbps);

    // Which encoder, and which were tried and passed over on the way. A
    // computer with no GPU encoder to try says that too, and what it has
    // instead: a host encoding in software always says why.
    let mut chosen = opened.report.line();
    let gpu_tried = opened.report.attempts.iter().any(|a| a.pick.kind.tried());
    if choice == EncoderChoice::Auto && !gpu_tried {
        chosen = format!(
            "{chosen}. Nothing was tried first: {}",
            encode::none_found()
        );
    }
    if opened.encoder.on_gpu() {
        chosen.push_str(". The picture stays on the GPU from capture to encoder");
    }
    tracing::info!("{chosen}");
    // A system service says it where its owner can read it too: its
    // account is not theirs, and neither is what a GPU does for it.
    #[cfg(unix)]
    crate::system::note_encoder(&chosen);
    tracing::info!("chose {format}: {why}");
    let Opened {
        mut encoder, pick, ..
    } = opened;
    // The capture's thread takes it from here.
    encoder.rest();
    Ok(OpenedPicture {
        capture,
        encoder,
        plan: EncoderPlan {
            pick,
            choice,
            preset,
            format,
            fps,
            bitrate_kbps: ceiling(sent),
            h264_baseline: offer.h264_baseline,
            named: choice != EncoderChoice::Auto,
            test_empty: test_empty_encoder(),
            test_stops: test_encoder_stops(),
            test_low_fails: test_low_fails(),
        },
        sent,
        ends,
        band,
        scaled,
        most_pixels,
    })
}

/// The capture fitted within a limit, and what its encoder is to make of
/// it.
struct Fitted {
    /// The capture's own size.
    source: (u32, u32),
    /// The size the encoder makes.
    sent: (u32, u32),
    /// Whether the picture is scaled on the way, by either.
    scaled: bool,
}

/// Fits `capture` within `fit`: a capture that scales itself does, and
/// one that cannot (Linux, Windows) is scaled by its encoder, on the GPU
/// where it has one.
fn fit_capture(capture: &mut Capture, fit: Option<(u32, u32)>) -> anyhow::Result<Fitted> {
    let mut scaled = false;
    if let Some((w, h)) = fit
        && capture.fit_within((w, h))?
    {
        scaled = true;
        tracing::info!(
            "scaled to {}x{} to fit {w}x{h}",
            capture.width(),
            capture.height()
        );
    }
    // A capture that scales on the CPU (every monitor as one picture,
    // fitted to the viewer's screen) changes its memory at a resize, which
    // is safe now, before the encoder opens.
    if capture.resized() {
        capture.resize()?;
    }
    let source = (capture.width(), capture.height());
    let sent = fitted(source, fit);
    if let (true, Some((w, h))) = (sent != source, fit) {
        scaled = true;
        tracing::info!(
            "scaled from {}x{} to {}x{} before encoding, to fit {w}x{h}",
            source.0,
            source.1,
            sent.0,
            sent.1
        );
    }
    Ok(Fitted {
        source,
        sent,
        scaled,
    })
}

/// The viewer and this host's encoders have no format in common: the
/// reason, as the viewer is told it.
#[derive(Debug)]
pub struct NoCommonFormat(pub String);

impl std::fmt::Display for NoCommonFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NoCommonFormat {}

/// The encoder the picture was using stopped working: the reason, as the
/// viewers are told it when their connections are closed for them to come
/// back.
#[derive(Debug)]
struct EncoderGaveOut(String);

impl std::fmt::Display for EncoderGaveOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EncoderGaveOut {}

/// How the picture ends for an error of its capture thread or its input.
pub fn ended_for(e: anyhow::Error) -> Ended {
    // The encoder in use stopped. The capture thread has said so in the
    // log already, and nothing failed that the host has not handled.
    if let Some(gave) = e.chain().find_map(|c| c.downcast_ref::<EncoderGaveOut>()) {
        return Ended::EncoderGaveOut(gave.0.clone());
    }
    let reason = if display_lost(&e) {
        "the computer's screen went away (its display server stopped or restarted). The host is \
         still running: connect again once the display is back"
            .to_owned()
    } else {
        format!("the computer stopped sharing its screen: {e:#}")
    };
    if is_local_failure(&e) {
        tracing::error!("the picture ended: {e:#}");
    } else {
        tracing::error!("the picture ended on an error of its own: {e:#}");
    }
    Ended::Failed { reason }
}

/// Chooses the picture's encoder: for each of `candidates`, best first,
/// the first of this computer's encoders that starts and passes its trial
/// (`encode::select`). So a format the GPU claims but cannot make right
/// now falls back to the next encoder, and then to the next format.
fn open_encoder(
    choice: EncoderChoice,
    candidates: &[Format],
    link: &encode::Link,
    config: impl Fn(Format) -> EncoderConfig,
) -> anyhow::Result<Opened> {
    let mut report = Report::default();
    let mut failed = Vec::new();
    for &format in candidates {
        match encode::open(choice, config(format), link, select::Mode::Session) {
            Ok(mut opened) => {
                report.extend(std::mem::take(&mut opened.report));
                opened.report = report;
                return Ok(opened);
            }
            Err((e, tried)) => {
                report.extend(tried);
                failed.push((format, e));
            }
        }
    }
    match failed.len() {
        // One format, one reason, which says what to do about it.
        1 => Err(failed.remove(0).1),
        _ => bail!(
            "no encoder would start: {}",
            failed
                .iter()
                .map(|(format, e)| format!("{format} would not start ({e:#})"))
                .collect::<Vec<_>>()
                .join("; ")
        ),
    }
}

/// Why a viewer and this host share no format, in words for the viewer.
fn no_common_format(offered: &[Codec], encodable: &[Format], only: Option<Codec>) -> String {
    let list = |codecs: &mut dyn Iterator<Item = Codec>| {
        let mut names: Vec<&str> = codecs.map(Codec::label).collect();
        names.dedup();
        if names.is_empty() {
            "nothing".to_owned()
        } else {
            names.join(", ")
        }
    };
    match only {
        Some(codec) if !offered.contains(&codec) => format!(
            "this host streams {} only (--codec), which the viewer cannot decode",
            codec.label()
        ),
        Some(codec) => format!(
            "this host streams {} only (--codec), which its encoder cannot make",
            codec.label()
        ),
        None => format!(
            "the viewer decodes {} and this host's encoder makes {}",
            list(&mut offered.iter().copied()),
            list(
                &mut encodable
                    .iter()
                    .filter(|f| f.chroma == Chroma::Yuv420)
                    .map(|f| f.codec)
            )
        ),
    }
}

/// An encoder, and the size it makes.
pub(super) type Made = (Encoder, (u32, u32));

/// What the capture thread needs to open the encoder again when the
/// screen changes size, or when the links call for another format.
pub struct EncoderPlan {
    pub(super) pick: Pick,
    /// The owner's encoder setting: what a change of format chooses from.
    pub(super) choice: EncoderChoice,
    pub(super) preset: PresetChoice,
    pub(super) format: Format,
    /// The frame rate the encoder is opened at: the first viewer's.
    pub(super) fps: u32,
    /// The most any viewer is sent: what an encoder is opened at.
    pub(in crate::picture) bitrate_kbps: u32,
    /// H.264 is made in Constrained Baseline, for a device that shows no
    /// other profile at once (`EncoderConfig::h264_baseline`).
    pub(super) h264_baseline: bool,
    /// The owner named this encoder (`encoder nvenc`), so nothing stands
    /// in for it.
    named: bool,
    /// `PACE_TEST_EMPTY_ENCODER`: every encoded frame is thrown away, as
    /// if the encoder returned nothing, to see what both ends say.
    pub(super) test_empty: bool,
    /// `PACE_TEST_ENCODER_STOPS`: a GPU's encoder is taken to have
    /// stopped after this many frames, to see the host pass it over and
    /// the viewer come back to the next one.
    pub(super) test_stops: Option<u32>,
    /// `PACE_TEST_LOW_RUNG_FAILS`: the second encoder is taken to
    /// refuse to open, as a GPU with no encode session left does, to see
    /// every device share the one picture.
    pub(super) test_low_fails: bool,
}

/// Whether `$PACE_TEST_ENCODER_STOPS` asks for a GPU encoder that
/// "stops" after that many frames (docs/development.md).
fn test_encoder_stops() -> Option<u32> {
    let frames = std::env::var("PACE_TEST_ENCODER_STOPS")
        .ok()?
        .trim()
        .parse()
        .ok()?;
    tracing::warn!(
        "PACE_TEST_ENCODER_STOPS is set: a GPU encoder is treated as stopped after {frames} \
         frames"
    );
    Some(frames)
}

/// Whether `$PACE_TEST_LOW_RUNG_FAILS` asks for a second encoder that
/// will not open (docs/development.md). Off unless set to something.
pub(super) fn test_low_fails() -> bool {
    let on = std::env::var_os("PACE_TEST_LOW_RUNG_FAILS").is_some_and(|v| !v.is_empty());
    if on {
        tracing::warn!(
            "PACE_TEST_LOW_RUNG_FAILS is set: no second encode for slower devices will open"
        );
    }
    on
}

/// Whether `$PACE_TEST_EMPTY_ENCODER` asks for an encoder that returns
/// nothing (docs/development.md). Off unless set to something.
fn test_empty_encoder() -> bool {
    let on = std::env::var_os("PACE_TEST_EMPTY_ENCODER").is_some_and(|v| !v.is_empty());
    if on {
        tracing::warn!("PACE_TEST_EMPTY_ENCODER is set: no picture will be sent");
    }
    on
}

impl EncoderPlan {
    /// Opens the picture's encoder for a screen of the capture's size,
    /// tells the capture whether that encoder reads the picture in place,
    /// and page-locks the capture's memory for one that does not.
    ///
    /// The encoder makes a picture that fits `limit` (the largest
    /// viewer's screen, or less for the network): one the capture already
    /// scaled to fit (a Mac's) is encoded at its size; a larger one is
    /// scaled down by the encoder. Returns the encoder and the size it
    /// makes.
    pub(super) fn open(
        &self,
        capture: &mut Capture,
        limit: Option<(u32, u32)>,
    ) -> anyhow::Result<(Encoder, (u32, u32))> {
        let source = (capture.width(), capture.height());
        let (width, height) = fitted(source, limit);
        let link = capture.link();
        let config = EncoderConfig {
            width,
            height,
            fps: self.fps,
            bitrate_kbps: self.bitrate_kbps,
            format: self.format,
            preset: self.preset,
            source: ((width, height) != source).then_some(source),
            h264_baseline: self.h264_baseline,
        };
        let gave_out = |e: anyhow::Error, (width, height): (u32, u32)| {
            self.gave_out(e.context(format!(
                "it would not start at the new size, {width}x{height}"
            )))
        };
        let (mut encoder, made) =
            match select::open_one(&self.pick, config, &link, select::Mode::Session) {
                Ok((encoder, _)) => (encoder, (width, height)),
                // A size fitted to the viewers' screens that the encoder
                // refuses says nothing of the encoder itself: it is not
                // passed over for it, and makes the screen's own size,
                // which the viewers scale down. Only a refusal of that
                // marks it failed.
                Err(e) if config.source.is_some() => {
                    tracing::warn!(
                        "the encoder ({}) would not start at {width}x{height}, fitted to the \
                         viewers' screens, so it makes the screen's own size, {}x{}: {e:#}",
                        self.pick.name(),
                        source.0,
                        source.1
                    );
                    let whole = EncoderConfig {
                        width: source.0,
                        height: source.1,
                        source: None,
                        ..config
                    };
                    let opened = select::open_one(&self.pick, whole, &link, select::Mode::Session)
                        .map_err(|e| gave_out(e, source))?;
                    (opened.0, source)
                }
                Err(e) => return Err(gave_out(e, (width, height))),
            };
        capture.set_direct(encoder.direct())?;
        pin(capture, &mut encoder);
        Ok((encoder, made))
    }

    /// What opens the encoder `want` describes beside the one in use;
    /// `None` where the capture's encoders can only be opened in place.
    pub(super) fn beside(&self, capture: &mut Capture, want: Want) -> Option<Open> {
        let link = match capture.link() {
            // Opened there, by the helper.
            #[cfg(windows)]
            link @ encode::Link::Helper(_) => link,
            link => link.beside()?,
        };
        // The same encoder, so the change is of the picture alone, unless
        // it does not make the format.
        let picks = if encode::makes(&self.pick, want.format) {
            vec![self.pick.clone()]
        } else {
            encode::candidates(self.choice, &link)
        };
        Some(Open {
            picks,
            explicit: self.choice != EncoderChoice::Auto,
            config: EncoderConfig {
                width: want.size.0,
                height: want.size.1,
                fps: self.fps,
                bitrate_kbps: self.bitrate_kbps,
                format: want.format,
                preset: self.preset,
                source: (want.size != want.source).then_some(want.source),
                h264_baseline: want.baseline,
            },
            link,
        })
    }

    /// Puts an encoder opened beside the last in its place: the capture
    /// hands it its picture from here on. Returns it and the size it makes.
    pub(super) fn install(
        &mut self,
        capture: &mut Capture,
        prepared: Prepared,
    ) -> anyhow::Result<(Encoder, (u32, u32))> {
        let Prepared {
            want,
            mut encoder,
            pick,
            words,
            ..
        } = prepared;
        encoder.attach();
        #[cfg(target_os = "macos")]
        encoder.follow(&capture.link());
        capture.set_direct(encoder.direct())?;
        pin(capture, &mut encoder);
        tracing::info!("{words}");
        (self.format, self.pick) = (want.format, pick);
        Ok((encoder, want.size))
    }

    /// `open`, once nothing that was given to the bench holds an encode
    /// session or the GPU's memory anymore.
    pub(super) fn open_alone(
        &self,
        bench: &mut Bench,
        capture: &mut Capture,
        limit: Option<(u32, u32)>,
    ) -> anyhow::Result<(Encoder, (u32, u32))> {
        bench.settle();
        self.open(capture, limit)
    }

    /// Opens an encoder for `to`, which may be another of this computer's,
    /// with none in use. Returns it, the size it makes, and whether it is
    /// for that format: one that will not open leaves the picture in the
    /// format it had.
    pub(super) fn change_alone(
        &mut self,
        bench: &mut Bench,
        capture: &mut Capture,
        to: Format,
        limit: Option<(u32, u32)>,
    ) -> anyhow::Result<(Made, bool)> {
        bench.settle();
        if to == self.format {
            return Ok((self.open(capture, limit)?, true));
        }
        let source = (capture.width(), capture.height());
        let (width, height) = fitted(source, limit);
        let link = capture.link();
        let config = EncoderConfig {
            width,
            height,
            fps: self.fps,
            bitrate_kbps: self.bitrate_kbps,
            format: to,
            preset: self.preset,
            source: ((width, height) != source).then_some(source),
            h264_baseline: self.h264_baseline,
        };
        match encode::open(self.choice, config, &link, select::Mode::Session) {
            Ok(opened) => {
                tracing::info!("{}", opened.report.line());
                (self.format, self.pick) = (to, opened.pick);
                let mut new = opened.encoder;
                capture.set_direct(new.direct())?;
                pin(capture, &mut new);
                Ok(((new, (width, height)), true))
            }
            Err((e, _)) => {
                tracing::warn!("staying on {}: {to} would not start: {e:#}", self.format);
                Ok((self.open(capture, limit)?, false))
            }
        }
    }

    /// The picture's encoder failed. A GPU's encoder is marked failed, so
    /// it is passed over for a while, and the error returned ends the
    /// picture in a way that makes its viewers connect again, which
    /// chooses among the encoders that still work. The software encoder
    /// has nothing behind it: its error is returned as it is, and the
    /// viewers are told.
    pub(super) fn gave_out(&self, e: anyhow::Error) -> anyhow::Error {
        if !self.pick.kind.tried() {
            return e;
        }
        let (name, why) = (self.pick.name(), format!("{e:#}"));
        select::fail(&self.pick, None, &why);
        tracing::warn!(
            "the encoder in use ({name}) stopped: {why}. {}",
            if self.named {
                "The viewers are made to connect again, and this host is set to that encoder \
                 alone (its encoder setting), so the same one is started again"
            } else {
                "It is passed over for a while, and the viewers are made to connect again, \
                 which chooses the next encoder"
            }
        );
        anyhow::Error::new(EncoderGaveOut(format!(
            "its video encoder ({name}) stopped: {why}"
        )))
    }
}

/// `size` scaled down to fit `limit`, keeping its shape (`fit_within`),
/// or itself when there is no limit.
/// A viewer's screen (`display`) as what `capture`'s picture fits: turned
/// to stand as a screen made for that viewer stands. A made screen has the
/// shape of the viewer's screen as the device is held, but a device held
/// upright names its screen lying down (`Hello::upright`), and fitted to
/// that, the made screen would be sent at less than half its size.
pub(super) fn facing(capture: &Capture, display: [u32; 2]) -> [u32; 2] {
    let [w, h] = display;
    if capture.monitors().shown != crate::platform::Shown::Fitted
        || (capture.height() > capture.width()) == (h > w)
    {
        return display;
    }
    [h, w]
}

pub(super) fn fitted(size: (u32, u32), limit: Option<(u32, u32)>) -> (u32, u32) {
    limit.map_or(size, |limit| crate::platform::fit_within(size, limit))
}

/// The most pixels a picture has above 60 frames a second: a 1080p-class
/// picture. A viewer that asks for more than 60 asked for motion (a game,
/// a phone held for one), and 1080p at 120 is half the pixels a second of
/// 4K at 60: on a phone's screen the frames count for more than the
/// pixels. At 60 or fewer, the picture is as large as the viewer's screen
/// shows (4K and more).
pub const SMOOTH_PIXELS: u64 = 1920 * 1080;

/// The frame rate above which a picture is held to [`SMOOTH_PIXELS`].
pub const SMOOTH_FPS: u32 = 60;

/// What a picture of `source`'s shape is fitted within for a viewer whose
/// screen is `screen` (`None`: any size) and that is sent `fps` frames a
/// second: that screen, or, above [`SMOOTH_FPS`], a box of the same shape
/// no larger than [`SMOOTH_PIXELS`], or than `most` pixels where the
/// encoder runs on the CPU (`encode::software_pixels`). Decided here, for
/// every viewer. Only
/// the source's shape counts: a capture that scales itself may be smaller
/// already, and is fitted again from its own size.
pub(crate) fn size_limit(
    source: (u32, u32),
    screen: Option<(u32, u32)>,
    fps: u32,
    most: Option<u64>,
) -> Option<(u32, u32)> {
    let smooth = (fps > SMOOTH_FPS).then_some(SMOOTH_PIXELS);
    let Some(pixels) = smooth.into_iter().chain(most).min() else {
        return screen;
    };
    let fitted = fitted(largest(source), screen);
    if fitted.0 as u64 * fitted.1 as u64 <= pixels {
        return screen;
    }
    // The source's shape at that many pixels: 1920x1080 for 16:9.
    let shape = source.0.max(1) as f64 / source.1.max(1) as f64;
    let width = (pixels as f64 * shape).sqrt().round() as u32;
    let height = (pixels as f64 / shape).sqrt().round() as u32;
    Some((width.min(fitted.0), height.min(fitted.1)))
}

/// A picture of `source`'s shape larger than any screen, to fit into one:
/// what fits is then the most that screen shows of that shape, whatever
/// size the capture is now.
pub(crate) fn largest(source: (u32, u32)) -> (u32, u32) {
    (
        source.0.max(1).saturating_mul(16),
        source.1.max(1).saturating_mul(16),
    )
}

/// Page-locks the capture's memory for an encoder that uploads to a GPU.
pub(super) fn pin(capture: &Capture, encoder: &mut Encoder) {
    if let Some((addr, len)) = capture.pinnable_memory() {
        // SAFETY: the memory belongs to `capture`, and every path drops
        // the encoder, or has it let go of the memory (`Bench::close`),
        // before the capture is dropped or resized (which is when the
        // memory goes): `capture_loop` drops it first at the end, and
        // `capture_frames` before calling `resize`.
        if unsafe { encoder.pin_source(addr, len) } == Some(false) {
            tracing::debug!("could not page-lock the capture buffer; uploads will be slower");
        }
    }
}
