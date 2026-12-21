//! The low rung: a second encode for the devices on slower links, opened,
//! tended and closed beside the main one.

use super::*;

/// How often the low rung looks for room again when its riders had none
/// for its last frame.
const LOW_POLL: Duration = Duration::from_millis(2);

/// The second encoder is opened again when it has been asked for a
/// keyframe this many frames running and made none. An encoder short of
/// bits may drop the keyframe it is asked for every time (VideoToolbox's
/// low-latency rate control did, at a few hundred kilobits a second on a
/// Retina picture); a fresh one starts with a keyframe.
const LOW_KEY_WAITS: u32 = 8;
/// And it has stopped when it returns nothing for this many frames
/// running, over at least this long. Longer than any encoder holds frames
/// back to pay for a large one: frames dropped for the rate are not a
/// failure.
const LOW_SILENT_FRAMES: u32 = 60;
const LOW_SILENT: Duration = Duration::from_secs(10);
/// A second encoder that stops is opened again once; one that stops again
/// within this long is given up, and its riders share the one picture.
pub(super) const LOW_SECOND_CHANCE: Duration = Duration::from_secs(30);

/// What went wrong with the second encoder.
pub(super) enum LowTrouble {
    /// It will not make the keyframe it is asked for: a fresh one will.
    NoKeyframe(String),
    /// It stopped: an error, or nothing returned for a long while.
    Stopped(String),
}

/// The low rung on the capture thread: the second encoder, and where its
/// own cadence, keyframes and still picture stand. It is handed every
/// change the main encoder is, so its picture is always the screen's, and
/// it encodes when one of its riders has room for a frame: a slow link
/// gets fewer frames, each of the screen as it is then, and never holds
/// the main rung's.
pub(super) struct LowRung {
    pub(super) encoder: Encoder,
    pub(super) format: Format,
    /// The capture's size when it opened, and the size it makes.
    pub(super) source: (u32, u32),
    pub(super) sent: (u32, u32),
    /// What its riders' links last had applied.
    pub(super) applied: Applied,
    pub(super) interval: Duration,
    pub(super) next_slot: Instant,
    /// It was handed a change it has not encoded.
    pub(super) dirty: bool,
    /// Frames still owed to sharpen a still picture, and how many it has
    /// had (as the main rung's).
    pub(super) settle: u32,
    pub(super) still: u32,
    pub(super) sharp_kbps: u32,
    pub(super) force_key: bool,
    pub(super) last_key: Option<Instant>,
    /// A rider waits for a recovery frame, as of this turn; the frames
    /// made since the last keyframe, and when the encoder was last told
    /// what every rider has.
    pub(super) recover_due: bool,
    /// A recovery frame is owed, as on the main rung.
    pub(super) recovering: bool,
    pub(super) chain: Chain,
    pub(super) acked: Instant,
    /// Whether a picture is owed, for the watchdog.
    pub(super) owed: bool,
    /// How many frames running it returned nothing for, and since when;
    /// and how many frames running it was asked for a keyframe and made
    /// none.
    silent: (u32, Option<Instant>),
    key_waits: u32,
    /// Since when no device has been to ride it.
    pub(super) idle: Option<Instant>,
    /// Its riders had no room for its last frame.
    blocked: bool,
    /// A rider's link works, as of this turn.
    pub(super) live: bool,
    /// A device that is to ride it does not decode its format.
    unfit: bool,
    /// The riders' formats as last looked at.
    epoch: u32,
}

impl LowRung {
    /// A rung whose encoder just opened: its first frame is a keyframe, at
    /// `kbps` at most.
    fn new(encoder: Encoder, made: Want, kbps: u32, plan: &EncoderPlan, epoch: u32) -> Self {
        let mut rung = Self {
            encoder,
            format: made.format,
            source: made.source,
            sent: made.size,
            applied: Applied::default(),
            interval: Duration::from_secs_f64(1.0 / plan.fps as f64),
            next_slot: Instant::now(),
            dirty: false,
            settle: SETTLE_FRAMES,
            still: 0,
            sharp_kbps: 0,
            force_key: true,
            last_key: None,
            recover_due: false,
            recovering: false,
            chain: Chain::new(),
            acked: Instant::now(),
            owed: false,
            silent: (0, None),
            key_waits: 0,
            idle: None,
            blocked: false,
            live: false,
            unfit: false,
            epoch,
        };
        if kbps > 0
            && let Err(e) = rung.encoder.set_bitrate(kbps.min(plan.bitrate_kbps))
        {
            tracing::warn!("the second encoder kept its bitrate: {e:#}");
        }
        rung
    }

    /// Whether it is made in H.264.
    pub(super) fn is_h264(&self) -> bool {
        self.format.codec == Codec::H264
    }

    /// Whether it has a frame to make: a keyframe owed, a change not yet
    /// encoded, or a still picture to sharpen.
    fn pending(&self) -> bool {
        self.live
            && (self.force_key
                || self.recover_due
                || self.recovering
                || self.dirty
                || self.settle > 0)
    }

    /// When it next has a frame to make, if it has one. A keyframe does
    /// not wait for its slot: a device is waiting to move at it.
    pub(super) fn due_at(&self) -> Option<Instant> {
        self.pending().then(|| {
            if self.blocked {
                Instant::now() + LOW_POLL
            } else if self.force_key || self.recover_due || self.recovering {
                Instant::now()
            } else {
                self.next_slot
            }
        })
    }

    pub(super) fn due(&self, now: Instant) -> bool {
        self.pending()
            && (self.force_key || self.recover_due || self.recovering || now >= self.next_slot)
    }

    /// When its next frame is due, whether or not its riders have room
    /// for it, if it has one to make.
    pub(super) fn next_at(&self) -> Option<Instant> {
        self.pending().then(|| {
            if self.force_key || self.recover_due || self.recovering {
                Instant::now()
            } else {
                self.next_slot
            }
        })
    }
}

/// Opens the low rung when a device is to ride it, opens it again when
/// its size or format must change, and closes it a while after the last
/// device left. One atomic read a frame while there is none. Each is
/// prepared beside the encoders in use (`beside`), so neither rung waits
/// for it; one opened for another size or format goes on until then.
/// Returns whether it was opened just now: the next grab is then the whole
/// screen, for both encoders. `limit` is the size a picture scaled to a
/// percent of the full one must fit.
#[allow(clippy::too_many_arguments)]
pub(super) fn tend_low(
    low: &mut Option<LowRung>,
    coming: &mut Coming,
    bench: &mut Bench,
    capture: &mut Capture,
    plan: &EncoderPlan,
    main: &Encoder,
    picture: &Picture,
    limit: &dyn Fn(u32) -> Option<(u32, u32)>,
) -> anyhow::Result<bool> {
    let shared = &picture.low;
    let wanted = shared.wanted.load(Ordering::Relaxed);
    if !wanted {
        coming.forget(bench);
    }
    if low.is_none() && !wanted {
        return Ok(false);
    }
    let source = (capture.width(), capture.height());
    // The picture's size, less when its riders' links call for less; and
    // a quarter of the pixels at most where it is encoded on the CPU, so
    // it costs the main rung little.
    let mut scale = picture.wanted(LOW).scale;
    if !plan.pick.kind.hardware() {
        scale = scale.min(rungs::SOFTWARE_MOST);
    }
    let size = fitted(source, limit(scale));
    let epoch = shared.formats_epoch.load(Ordering::Relaxed);
    if let Some(open) = low.as_mut() {
        if !wanted {
            if open.idle.get_or_insert_with(Instant::now).elapsed() >= rungs::LINGER {
                tracing::info!("no device needs the second encode anymore: closed");
                shut_low(low, bench, picture);
            }
            return Ok(false);
        }
        open.idle = None;
        if epoch != open.epoch {
            open.epoch = epoch;
            open.unfit = !shared.formats().contains(&open.format);
        }
        if !open.unfit && (open.source, open.sent) == (source, size) {
            coming.forget(bench);
            return Ok(false);
        }
    }
    // The best format every device that is to ride it decodes, as the
    // first encoder's kind makes it.
    let best = shared
        .formats()
        .into_iter()
        .find(|&format| encode::makes(&plan.pick, format));
    let look = match best {
        Some(format) if !plan.test_low_fails => {
            let want = Want::new(format, plan.h264_baseline, source, size);
            coming.look(bench, picture, LOW, want, true, || {
                plan.beside(capture, want)
            })
        }
        _ => Look::Now(None),
    };
    let opened = match look {
        Look::Wait | Look::Refused => return Ok(false),
        Look::Now(Some(prepared)) => {
            shut_low(low, bench, picture);
            let Prepared {
                want, mut encoder, ..
            } = *prepared;
            encoder.attach();
            #[cfg(target_os = "macos")]
            encoder.follow(&capture.link());
            // Both are handed the picture the same way: uploaded, or read
            // where the capture keeps it.
            if encoder.direct() == main.direct() {
                let kbps = picture.wanted(LOW).kbps;
                Ok(LowRung::new(encoder, want, kbps, plan, epoch))
            } else {
                bench.close(encoder);
                Err(anyhow!(
                    "{} would take the picture another way than the first encoder",
                    want.format
                ))
            }
        }
        // As the first encoder's change is made where none opens beside.
        Look::Now(None) => {
            shut_low(low, bench, picture);
            bench.settle();
            picture.forget_upcoming(LOW);
            open_low(capture, plan, main, picture, source, size)
        }
    };
    // Whatever came of it, the capture goes on handing its picture as the
    // first encoder takes it.
    capture.set_direct(main.direct())?;
    match opened {
        Ok(opened) => {
            tracing::info!(
                "a second encode for the devices the first does not suit: {} at \
                 {}x{}, {}",
                opened.format,
                opened.sent.0,
                opened.sent.1,
                opened.encoder.describe()
            );
            if picture.shape.rescale(LOW, opened.sent, source) {
                picture.cursor.send_modify(|n| *n += 1);
            }
            shared.wants.picture.set_size(opened.sent.0, opened.sent.1);
            // Its first frame is the keyframe anyone waiting asked for.
            shared.want_key.store(false, Ordering::Relaxed);
            shared.opened();
            shared
                .made
                .store(policy::pack(opened.format), Ordering::Relaxed);
            *low = Some(opened);
            Ok(true)
        }
        Err(e) => {
            picture.low_refused(&format!("{e:#}"));
            Ok(false)
        }
    }
}

/// Opens the second encoder: the same kind as the first, on the same
/// device, in the best format every device that is to ride it decodes.
/// Only that kind: another beside it would take the picture another way
/// (off the GPU, or onto the CPU), and a GPU that has no encode session
/// left for it says so here.
fn open_low(
    capture: &mut Capture,
    plan: &EncoderPlan,
    main: &Encoder,
    picture: &Picture,
    source: (u32, u32),
    (width, height): (u32, u32),
) -> anyhow::Result<LowRung> {
    if plan.test_low_fails {
        bail!("PACE_TEST_LOW_RUNG_FAILS is set");
    }
    let shared = &picture.low;
    let epoch = shared.formats_epoch.load(Ordering::Relaxed);
    let wanted = picture.wanted(LOW);
    let link = capture.link();
    let mut passed = Vec::new();
    for format in shared.formats() {
        if !encode::makes(&plan.pick, format) {
            continue;
        }
        let config = EncoderConfig {
            width,
            height,
            fps: plan.fps,
            bitrate_kbps: match wanted.kbps {
                0 => plan.bitrate_kbps,
                kbps => kbps.min(plan.bitrate_kbps),
            },
            format,
            preset: plan.preset,
            source: ((width, height) != source).then_some(source),
            h264_baseline: plan.h264_baseline,
        };
        let encoder = match select::open_one(&plan.pick, config, &link, select::Mode::Session) {
            Ok((encoder, _)) => encoder,
            Err(e) => {
                passed.push(format!("{format} would not start: {e:#}"));
                continue;
            }
        };
        // Both are handed the picture the same way: uploaded, or read
        // where the capture keeps it.
        if encoder.direct() != main.direct() {
            passed.push(format!(
                "{format} would take the picture another way than the first encoder"
            ));
            continue;
        }
        let want = Want::new(format, plan.h264_baseline, source, (width, height));
        return Ok(LowRung::new(encoder, want, wanted.kbps, plan, epoch));
    }
    if passed.is_empty() {
        let wanted: Vec<String> = shared.formats().iter().map(|f| f.to_string()).collect();
        bail!(
            "{} makes none of what its devices take ({})",
            plan.pick.name(),
            wanted.join(", ")
        );
    }
    bail!("{}: {}", plan.pick.name(), passed.join("; "))
}

/// Closes the second encoder, and with it the watch on the picture it
/// owed its riders: whoever rode it is owed one elsewhere, or by the
/// encoder opened in its place.
pub(super) fn shut_low(low: &mut Option<LowRung>, bench: &mut Bench, picture: &Picture) {
    let Some(rung) = low.take() else {
        return;
    };
    bench.close(rung.encoder);
    picture.low.made.store(0, Ordering::Relaxed);
    picture.low.wants.picture.paid();
}

/// Closes the low rung because what the two read changes with the first
/// encoder (the screen's size, the way the capture hands it over): it is
/// opened again beside the new one.
pub(super) fn close_low(low: &mut Option<LowRung>, bench: &mut Bench, picture: &Picture) {
    if low.is_some() {
        tracing::debug!("the second encode restarts with the first");
        shut_low(low, bench, picture);
    }
}

/// What the low rung's turn takes from the frame the capture thread just
/// made.
pub(super) struct LowTurn {
    pub(super) capture_us: u64,
    pub(super) capture_ms: f32,
    /// The picture's size at full scale.
    pub(super) full: (u32, u32),
}

/// Encodes the low rung's picture as it stands and hands the frame to
/// its riders, when one of them has room for it. Returns what is wrong
/// with the second encoder, when something is.
pub(super) fn low_turn(
    low: &mut LowRung,
    picture: &Picture,
    cutter: &mut Packetizer,
    frame: &mut u32,
    turn: LowTurn,
) -> Option<LowTrouble> {
    // Its riders' queues are full: their links are slower than the
    // picture. It is tried again shortly, with whatever has changed by
    // then in the one frame.
    if !picture.has_room(LOW) {
        low.blocked = true;
        return None;
    }
    low.blocked = false;
    let watch = &picture.low.wants.picture;
    if low.force_key && !low.owed {
        low.owed = true;
        watch.owe();
        watch.set_size(low.sent.0, low.sent.1);
    }
    let started = Instant::now();
    let on_cadence = low.next_slot + low.interval;
    low.next_slot = if on_cadence + low.interval < started {
        started + low.interval
    } else {
        on_cadence.max(started)
    };
    let changed = std::mem::take(&mut low.dirty);
    if changed {
        (low.settle, low.still, low.sharp_kbps) = (SETTLE_FRAMES, 0, low.applied.kbps);
    } else if low.settle > 0 {
        low.settle -= 1;
    }
    if low.owed {
        watch.grabs.fetch_add(1, Ordering::Relaxed);
    }
    // A rider gave up on a frame: as on the main rung.
    if let Some((from, key_if_not)) = picture.take_recovery(LOW)
        && !low.force_key
    {
        let arranged = arrange_recovery(&mut low.encoder, &low.chain, from);
        low.recovering |= arranged;
        if !arranged && key_if_not {
            picture.low.want_key.store(true, Ordering::Relaxed);
        }
        picture.recovery_taken(LOW, arranged, key_if_not);
    }
    low.recover_due = false;
    acknowledge(&mut low.encoder, &low.chain, picture, LOW, &mut low.acked);
    let encoded = match low.encoder.encode(low.force_key) {
        Ok(encoded) => encoded,
        Err(e) => return Some(LowTrouble::Stopped(format!("{e:#}"))),
    };
    // A keyframe that was asked for and does not come: asked again, and
    // then had from a fresh encoder.
    if low.force_key && !(encoded.keyframe && !encoded.data.is_empty()) {
        low.key_waits += 1;
        if low.key_waits >= LOW_KEY_WAITS {
            return Some(LowTrouble::NoKeyframe(format!(
                "it made no keyframe in the {LOW_KEY_WAITS} frames it was asked for one"
            )));
        }
    } else {
        low.key_waits = 0;
    }
    if !encoded.data.is_empty() {
        low.silent = (0, None);
    } else {
        low.silent.0 += 1;
        let since = *low.silent.1.get_or_insert(started);
        if low.silent.0 >= LOW_SILENT_FRAMES && since.elapsed() >= LOW_SILENT {
            return Some(LowTrouble::Stopped(format!(
                "it returned nothing for {} frames, over {:.0} s",
                low.silent.0,
                since.elapsed().as_secs_f32()
            )));
        }
    }
    if low.owed {
        watch.encodes.fetch_add(1, Ordering::Relaxed);
        if encoded.data.is_empty() {
            watch.empty.fetch_add(1, Ordering::Relaxed);
        }
    }
    if encoded.data.is_empty() {
        // Skipped: what changed is still to be sent.
        low.dirty |= changed;
        return None;
    }
    if !changed {
        low.still += 1;
        match encoded.qp {
            Some(qp) if qp <= SHARP_QP => low.settle = 0,
            Some(_) if low.settle == 0 && low.still < SETTLE_MOST => low.settle = 1,
            _ => {}
        }
    }
    if !low.force_key || encoded.keyframe {
        low.force_key = false;
        if low.owed {
            low.owed = false;
            watch.paid();
        }
    }
    if encoded.keyframe {
        low.last_key = Some(Instant::now());
    }
    let recovers_from = encoded
        .recovers_from
        .and_then(|skip| low.chain.skipped_from(skip, *frame, encoded.token));
    if low.recovering && !encoded.keyframe && recovers_from.is_none() {
        picture.low.want_key.store(true, Ordering::Relaxed);
    }
    low.recovering = false;
    let token = encoded.token;
    let meta = FrameMeta {
        stream: LOW as u16,
        frame: *frame,
        keyframe: encoded.keyframe,
        // Its viewers show it where the full picture would be.
        reduced: low.sent != turn.full,
        format: low.format,
        capture_us: turn.capture_us,
        host_us: 0,
        recovers_from,
    };
    let timed = Timed {
        data: encoded.data,
        capture_ms: turn.capture_ms,
        encode_ms: started.elapsed().as_secs_f32() * 1000.0,
    };
    picture.hand_out(LOW, cutter, meta, &timed, false);
    low.chain.made(*frame, token, meta.keyframe);
    *frame = frame.wrapping_add(1);
    None
}
