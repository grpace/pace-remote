//! Steering a session's rate: the task that runs `crate::rate` about ten
//! times a second, and the pacer the send task leaves through.
//!
//! The steering task reads what the host knows about the path (the
//! viewer's receiver reports, QUIC's round trip and losses, what was sent),
//! asks the controller for a target and the ladder how to spend it, and
//! publishes the answer in [`Knobs`]: plain atomics the viewer's send task
//! reads when it gets to it. Nothing on the frame path waits for it, and
//! it allocates nothing per frame.
//!
//! Every viewer of a computer has a steering task and knobs of its own.
//! The encoder they share follows the slowest of them that rides it:
//! after each tick the picture puts the knobs of each rung's riders
//! together ([`Wants`], `crate::picture`), which is what the capture
//! thread reads, and looks at who rides which rung
//! (`crate::picture::rungs`).

use crate::rate::{
    Controller, Decision, Feedback, Gentle, Ladder, PathState, Probe, Reduced, SendsLess, Shape,
    Spend, Tick,
    decoder::{DecoderGauge, DecoderReport},
    host::HostGauge,
};
use pace_network::{Conn, Fingerprint, RateHandle};
use pace_protocol::{
    control::{GivesUp, RateState},
    report::ReceiverReport,
    video::{FrameMeta, HEADER_LEN, Packetizer},
};
use std::{
    io::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

/// The share of its ceiling under which a stream that the network holds at
/// its full size and frame rate is said to be reduced: above it the picture
/// scores within a point and a half of VMAF of the ceiling's
/// (docs/performance.md, "Bits for Motion"), and a warning would name a
/// difference nobody sees.
const SEEN_REDUCED: f64 = 0.7;

/// How often the controller runs.
const TICK: Duration = Duration::from_millis(100);

/// A receiver report covering longer than this means the viewer was held
/// up: it reports every 100 ms, or 200 when its timer fires a moment early,
/// so anything past 250 ms is a viewer that did not run.
const STALLED_REPORT_US: u64 = 5 * pace_protocol::report::REPORT_EVERY_US / 2;

/// A recent session's rate bounds where a reconnect from the same device
/// starts, for this long after it ended.
const REMEMBER: Duration = Duration::from_secs(300);
/// How many devices' rates are remembered.
const REMEMBERED: usize = 16;

/// Recent sessions' rates, for a reconnect: (device, when, kbps), one per
/// device, the most recent last.
static LAST_RATES: Mutex<Vec<(Fingerprint, Instant, u32)>> = Mutex::new(Vec::new());

/// Notes where a session with `peer` stands, for its reconnect.
fn remember(peer: Fingerprint, kbps: u32) {
    let mut rates = LAST_RATES.lock().unwrap();
    match rates.iter_mut().find(|(p, ..)| *p == peer) {
        Some(entry) => *entry = (peer, Instant::now(), kbps),
        None => {
            if rates.len() >= REMEMBERED {
                // The one heard from longest ago goes.
                if let Some(oldest) = rates
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, (_, at, _))| *at)
                    .map(|(i, _)| i)
                {
                    rates.swap_remove(oldest);
                }
            }
            rates.push((peer, Instant::now(), kbps));
        }
    }
}

/// Where `peer`'s last session stood, and how long ago, if recent.
fn remembered(peer: Fingerprint) -> Option<(u32, Duration)> {
    LAST_RATES
        .lock()
        .unwrap()
        .iter()
        .find(|(p, at, _)| *p == peer && at.elapsed() < REMEMBER)
        .map(|(_, at, kbps)| (*kbps, at.elapsed()))
}

/// What `peer`'s last session ended at, if recent: what its next one can
/// assume of the path before measuring it.
pub fn last_kbps(peer: Fingerprint) -> Option<u32> {
    remembered(peer).map(|(kbps, _)| kbps)
}

/// What one viewer's steering task decided: for its send task to read,
/// and for the picture to put together with every other viewer's.
pub struct Knobs {
    pub encoder_kbps: AtomicU32,
    pub fps: AtomicU32,
    pub scale: AtomicU32,
    pub parity: AtomicU32,
    /// The target for everything sent, kilobits per second.
    pub target_kbps: AtomicU32,
    pub reduced: AtomicBool,
    /// Frames are paced gently (`Pacer::shape`): the network is what holds
    /// the stream down (the path showed a limit, or the frame rate or size
    /// is lower for the bitrate's sake), or the path loses what it is sent
    /// fast (`rate::Gentle`). Not for a decoder or an encoder that cannot
    /// keep up, whose path has room.
    pub gentle: AtomicBool,
    /// The frame rate or size is lower for the viewer's decoder, which did
    /// not keep up with more (`crate::rate::decoder`).
    pub decoder: AtomicBool,
    /// The viewer's decoder has a limit, whether or not it is what holds
    /// the picture down now: what places it on the low rung, so a try at
    /// more is made there rather than on the main rung.
    pub decoder_limited: AtomicBool,
    /// The frame rate or size is lower for this computer's own encoder,
    /// which did not keep up with more (`crate::rate::host`).
    pub host: AtomicBool,
    /// The path has shown a limit below the cap: the rate is the
    /// network's, not what an idle screen or a careful start left it at.
    /// What decides whether a slow device rides the low rung.
    pub limited: AtomicBool,
    queue_ms: AtomicU32,
    loss_permille: AtomicU32,
    /// Video bytes handed to QUIC so far, parity and resends included.
    pub sent_bytes: AtomicU64,
    /// Whether the viewer said its link is metered (`Hello::metered`, or
    /// `Control::Metered` since), for the steering task.
    pub metered: AtomicBool,
    /// The number of the newest frame sent and the stream it is of, for
    /// probes.
    pub newest_frame: AtomicU32,
    pub newest_stream: AtomicU32,
    /// The longest a frame waited, encoded, before it could start leaving,
    /// since the steering task last looked; microseconds.
    pub waited_us: AtomicU32,
    /// What the path carries as far as the controller knows, for the
    /// choice of format: the target, or less when the path was measured
    /// below it.
    pub path_kbps: AtomicU32,
    /// The controller reads the link as out: nothing is getting through.
    pub outage: AtomicBool,
    /// The viewer said its picture is off its screen: it is sent nothing,
    /// so nothing is learned of its path, and the controller holds.
    pub hidden: AtomicBool,
    /// What a picture preset chosen mid-session asks (`Control::Preset`),
    /// until the steering task takes it.
    asked: Mutex<Option<Asked>>,
}

/// What a viewer asks of the picture after a new picture preset: the
/// steering's frame rate, cap and floor, and what gives way first.
#[derive(Debug, Clone, Copy)]
pub struct Asked {
    pub cap_kbps: u32,
    pub floor_kbps: u32,
    pub max_fps: u32,
    pub gives_up: GivesUp,
    pub delay_first: bool,
}

/// What the capture thread reads of one rung: its riders' knobs put
/// together (`crate::picture`), and what it says back.
#[derive(Default)]
pub struct Wants {
    /// The encoder's bitrate, the frame rate and the picture's size in
    /// percent: the lowest any of the rung's riders' links calls for.
    pub encoder_kbps: AtomicU32,
    pub fps: AtomicU32,
    pub scale: AtomicU32,
    /// The picture's full size in pixels, kept by the capture thread
    /// (the main rung's `Wants` only: both rungs are of one picture).
    pub pixels: AtomicU64,
    /// What the capture thread is doing about the picture it owes, for the
    /// watchdog (`crate::session`) to say what is producing nothing.
    pub picture: PictureWatch,
    /// The format the links now call for (`policy::pack`), 0 for no
    /// change: the capture thread takes it at its next frame.
    pub format_wanted: AtomicU8,
    /// A format the capture thread could not open.
    pub format_refused: AtomicU8,
    /// A device viewing the picture shows H.264 at once only in
    /// Constrained Baseline (`Hello::h264_baseline`), so H.264 is made in
    /// it on both rungs (the main rung's `Wants` only).
    pub h264_baseline: AtomicBool,
    /// The number of the viewer whose link sets the three above lower
    /// than another viewer's would; 0 while none does.
    pub holder: AtomicU32,
}

/// Since when the host has owed the viewer a picture, and what the capture
/// thread got done meanwhile. Written by the capture thread (a store when a
/// picture becomes owed or goes out, an increment per grab and encode),
/// read by the watchdog.
#[derive(Default)]
pub struct PictureWatch {
    /// Unix microseconds when a picture became owed (the session started,
    /// a keyframe was asked for, the encoder restarted); 0 while none is.
    pub owed_since_us: AtomicU64,
    /// Since then: grabs the capture finished, encodes the encoder
    /// finished, and encodes that returned nothing.
    pub grabs: AtomicU64,
    pub encodes: AtomicU64,
    pub empty: AtomicU64,
    /// The size being encoded, width in the high 32 bits.
    pub size: AtomicU64,
    /// What a frame of a changing screen takes the capture thread, from
    /// the grab to the cut into datagrams, smoothed, in microseconds; and
    /// how many such frames it has made (wrapping). Written by the capture
    /// thread, a store each a frame; read by each viewer's steering
    /// (`crate::rate::host`).
    pub busy_us: AtomicU32,
    pub busy_frames: AtomicU32,
}

/// What the capture thread says of the frames one viewer is sent, read
/// once a tick ([`PictureWatch`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Made {
    /// The rung it rides.
    pub rung: u8,
    /// The pixels of each frame; 0 before the first.
    pub pixels: u64,
    pub busy_us: u32,
    pub busy_frames: u32,
}

impl PictureWatch {
    /// A picture is owed from now; the counts start again.
    pub fn owe(&self) {
        self.grabs.store(0, Ordering::Relaxed);
        self.encodes.store(0, Ordering::Relaxed);
        self.empty.store(0, Ordering::Relaxed);
        self.owed_since_us
            .store(pace_protocol::now_micros().max(1), Ordering::Relaxed);
    }

    /// The owed picture went out.
    pub fn paid(&self) {
        self.owed_since_us.store(0, Ordering::Relaxed);
    }

    pub fn set_size(&self, width: u32, height: u32) {
        self.size
            .store((width as u64) << 32 | height as u64, Ordering::Relaxed);
    }

    /// The pixels of each frame being encoded; 0 before the first.
    pub fn pixels(&self) -> u64 {
        let size = self.size.load(Ordering::Relaxed);
        (size >> 32) * (size & 0xffff_ffff)
    }
}

impl Knobs {
    pub fn new(spend: Spend, target_kbps: u32) -> Self {
        Self {
            encoder_kbps: AtomicU32::new(spend.encoder_kbps),
            fps: AtomicU32::new(spend.fps),
            scale: AtomicU32::new(spend.scale as u32),
            parity: AtomicU32::new(spend.parity as u32),
            target_kbps: AtomicU32::new(target_kbps),
            reduced: AtomicBool::new(false),
            gentle: AtomicBool::new(false),
            decoder: AtomicBool::new(false),
            decoder_limited: AtomicBool::new(false),
            host: AtomicBool::new(false),
            limited: AtomicBool::new(false),
            queue_ms: AtomicU32::new(0),
            loss_permille: AtomicU32::new(0),
            sent_bytes: AtomicU64::new(0),
            metered: AtomicBool::new(false),
            newest_frame: AtomicU32::new(0),
            newest_stream: AtomicU32::new(0),
            waited_us: AtomicU32::new(0),
            path_kbps: AtomicU32::new(target_kbps),
            outage: AtomicBool::new(false),
            hidden: AtomicBool::new(false),
            asked: Mutex::new(None),
        }
    }

    /// The viewer chose another picture preset: the steering task steers
    /// to it from its next tick.
    pub fn ask(&self, asked: Asked) {
        *self.asked.lock().unwrap_or_else(|e| e.into_inner()) = Some(asked);
    }

    fn take_asked(&self) -> Option<Asked> {
        self.asked.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// The share of packets lost lately, as the controller reads it.
    pub fn loss(&self) -> f32 {
        self.loss_permille.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// The stream and number of the newest frame sent: a probe is made
    /// to look like a frame long past of that stream.
    pub fn newest(&self) -> (u16, u32) {
        (
            self.newest_stream.load(Ordering::Relaxed) as u16,
            self.newest_frame.load(Ordering::Relaxed),
        )
    }

    /// For `HostStats`.
    pub fn state(&self) -> RateState {
        RateState {
            target_kbps: self.target_kbps.load(Ordering::Relaxed),
            fps: self.fps.load(Ordering::Relaxed),
            reduced: self.reduced.load(Ordering::Relaxed),
            decoder: self.decoder.load(Ordering::Relaxed),
            encoder: self.host.load(Ordering::Relaxed),
            queue_ms: self.queue_ms.load(Ordering::Relaxed) as f32,
            loss_percent: self.loss_permille.load(Ordering::Relaxed) as f32 / 10.0,
            scale_percent: self.scale.load(Ordering::Relaxed) as u8,
        }
    }

    fn publish(&self, d: &Decision, s: &Spend, reduced: bool) {
        self.encoder_kbps.store(s.encoder_kbps, Ordering::Relaxed);
        self.fps.store(s.fps, Ordering::Relaxed);
        self.scale.store(s.scale as u32, Ordering::Relaxed);
        self.parity.store(s.parity as u32, Ordering::Relaxed);
        self.target_kbps.store(d.target_kbps, Ordering::Relaxed);
        self.limited.store(d.limited, Ordering::Relaxed);
        self.reduced.store(reduced, Ordering::Relaxed);
        self.decoder.store(s.decoder, Ordering::Relaxed);
        self.host.store(s.host, Ordering::Relaxed);
        self.queue_ms
            .store(d.queue_ms.clamp(0.0, 1e6).round() as u32, Ordering::Relaxed);
        self.loss_permille
            .store((d.loss * 1000.0).round() as u32, Ordering::Relaxed);
    }
}

/// What a session's steering starts from.
pub struct Plan {
    pub peer: Fingerprint,
    pub cap_kbps: u32,
    pub floor_kbps: u32,
    pub adaptive: bool,
    pub shape: Shape,
    /// The viewer would rather have each frame sooner than all of its detail
    /// (Games).
    pub delay_first: bool,
    /// The viewer's `Hello` said its link is metered.
    pub metered: bool,
    /// What the start probe read of the path, if it was probed and the
    /// reading came in time ([`StartProbe`]).
    pub probed: Option<StartReading>,
}

/// The controller and ladder for a new session, and what they start at.
///
/// A session starts at `START_KBPS` and climbs quickly while the path
/// shows no queue. A reconnect from a device whose last session ended
/// lower (a slow path, minutes ago) starts there instead, so the same slow
/// path does not get a burst it has to drain; it climbs as quickly, in
/// case the device is on a better network now. Never higher than the
/// start: a phone that was on Wi-Fi may come back on a cellular link. A
/// viewer whose link is metered starts lower still, and is not probed.
pub fn start(plan: &Plan) -> (Controller, Ladder, Knobs) {
    let mut start_kbps = if plan.metered {
        crate::rate::METERED_START_KBPS
    } else {
        crate::rate::START_KBPS
    };
    // The start is a rate measured for this path, not a guess.
    let mut measured = false;
    if let Some((kbps, ago)) = remembered(plan.peer)
        && kbps < start_kbps
    {
        tracing::info!(
            "starting at {kbps} kbps, where this viewer's last session was {:.0} s ago",
            ago.as_secs_f64()
        );
        start_kbps = kbps;
        measured = true;
    }
    let mut controller = Controller::new(plan.cap_kbps, plan.floor_kbps, start_kbps, plan.adaptive);
    controller.set_metered(plan.metered);
    // A path the start probe showed slower than the start: the first
    // keyframe goes at its rate, not in a burst it has to queue.
    if let Some(probed) = plan.probed
        && probed.shows_a_limit(start_kbps)
    {
        tracing::info!(
            "the start probe crossed the path at {} kb/s, slower than the {start_kbps} a \
             session starts at: starting just under it",
            probed.train_kbps
        );
        controller.start_at_limit(probed.train_kbps);
        measured = true;
    }
    let mut ladder = Ladder::new(plan.shape);
    if measured {
        ladder.fit_at_once();
    }
    let first = Decision {
        target_kbps: controller.target_kbps(),
        state: PathState::Startup,
        ..Decision::default()
    };
    let spend = ladder.update(Duration::ZERO, &first);
    let knobs = Knobs::new(spend, first.target_kbps);
    knobs.metered.store(plan.metered, Ordering::Relaxed);
    (controller, ladder, knobs)
}

/// Runs the controller until the session ends. Never returns on its own.
/// `wants` is the picture's: its size is read from there. `merge` is
/// called after every tick, once this viewer's knobs say what its link
/// calls for now, to put them together with the other viewers'; it
/// returns what the capture thread says of the frames this viewer is
/// sent: their size (0 before the first), which is what its decoder's
/// reports are read against, and how long each takes to make.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    conn: Conn,
    rate: RateHandle,
    knobs: &Knobs,
    wants: &Wants,
    mut reports: mpsc::Receiver<ReceiverReport>,
    plan: Plan,
    mut controller: Controller,
    mut ladder: Ladder,
    merge: impl Fn() -> Made,
) {
    let started = Instant::now();
    let mut trace = trace_file();
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let (mut sent_bytes, mut sent_packets, mut lost_packets) = (0u64, 0u64, 0u64);
    let mut spells = rate.outage_spells();
    let mut acked = rate.acked_mark();
    let mut last_at = Instant::now();
    let mut shown: Option<(u32, u8, bool, bool)> = None;
    let mut pixels = plan.shape.pixels;
    let mut probing: Option<(Instant, u32)> = None;
    // What the last probe task sent, in kbps, once it is done.
    let mut probe_sent: Option<Arc<AtomicU32>> = None;
    // A burst was sent whose reading has not come.
    let mut burst_out = false;
    let mut metered = plan.metered;
    // Whether the stream is said to be reduced (`rate::Reduced`); and what
    // the pacer goes by: whether the network is why, and whether the path
    // loses what it is sent fast.
    let mut said = Reduced::default();
    let mut bound = Reduced::default();
    let mut lossy = Gentle::default();
    // Whether a viewer that puts the delay first is sent less for that loss.
    let mut lesser = SendsLess::default();
    // The frame rate agreed, until a new picture preset changes it.
    let mut max_fps = plan.shape.max_fps;
    let mut gives_up = plan.shape.gives_up;
    let mut delay_first = plan.delay_first;
    let mut cap_kbps = plan.cap_kbps;
    let mut fixed = Spend {
        encoder_kbps: knobs.encoder_kbps.load(Ordering::Relaxed),
        fps: knobs.fps.load(Ordering::Relaxed),
        parity: knobs.parity.load(Ordering::Relaxed) as u8,
        scale: 100,
        decoder: false,
        host: false,
    };
    // What the viewer's decoder shows, from its reports; each tick's, in
    // a list kept from tick to tick.
    let mut gauge = DecoderGauge::default();
    // What this computer's own encoder makes, from the capture thread's
    // word on the frames this viewer is sent.
    let mut host = HostGauge::default();
    let mut made = Made::default();
    let mut sent_pixels = 0u64;
    let mut decoding: Vec<DecoderReport> = Vec::with_capacity(8);
    rate.set_kbps(controller.target_kbps());
    loop {
        tick.tick().await;
        let now = Instant::now();
        let secs = (now - last_at).as_secs_f64().max(0.001);
        last_at = now;

        // The viewer's reports since the last tick, as one.
        let (mut bytes, mut interval_us, mut delay, mut any) = (0u64, 0u64, None::<i64>, false);
        let (mut peak_kbps, mut stalled, mut rated) = (0, false, false);
        // The slower reading when two reports came in one tick.
        let mut train: Option<u32> = None;
        decoding.clear();
        let mut burst_kbps = None;
        while let Ok(r) = reports.try_recv() {
            any = true;
            let at_once = (r.interval_us as u64) < pace_protocol::report::REPORT_EVERY_US * 9 / 10;
            // Sent at once for a burst: its train, and no frame's.
            if at_once && r.train_kbps > 0 && burst_out {
                burst_out = false;
                burst_kbps = Some(r.train_kbps);
                continue;
            }
            // Every report that covers an interval says how the decoder
            // kept up in it, the start probe's at-once report aside.
            if r.interval_us > 0 {
                decoding.push(DecoderReport {
                    arrived: r.samples,
                    finished: r.finished,
                    stream: r.stream,
                    behind_ms: r.behind_ms,
                    interval_us: r.interval_us,
                });
            }
            if r.train_kbps > 0 {
                train = Some(train.map_or(r.train_kbps, |t| t.min(r.train_kbps)));
            }
            stalled |= r.interval_us as u64 > STALLED_REPORT_US;
            // A report sent at once for the start probe covers a moment,
            // not a tenth of a second: its rate says how fast a burst
            // crossed, which the probe's train says, not what the path
            // carries. Nor do its bytes belong in a rate: beside the
            // reports from before the session's first frame, they made
            // the first tick read a few hundred kilobits a second.
            if at_once {
                continue;
            }
            rated = true;
            peak_kbps = peak_kbps.max(r.kbps());
            bytes += r.bytes as u64;
            interval_us += r.interval_us as u64;
            if r.samples > 0 {
                delay = Some(delay.map_or(r.delay_us, |d| d.min(r.delay_us)));
            }
        }
        let report = any.then(|| Feedback {
            received_kbps: (bytes * 8_000 / interval_us.max(1)) as u32,
            peak_kbps,
            delay_us: delay,
            stalled,
            train_kbps: train,
            burst_kbps,
            unrated: !rated,
        });

        let stats = conn.stats();
        let sent_now = knobs.sent_bytes.load(Ordering::Relaxed);
        let target = controller.target_kbps().max(1);
        let queued = pace_network::DATAGRAM_SEND_BUFFER
            .saturating_sub(conn.datagram_send_buffer_space()) as f64;
        let in_quic = Duration::from_secs_f64(queued * 8.0 / 1000.0 / target as f64);
        let waited = Duration::from_micros(knobs.waited_us.swap(0, Ordering::Relaxed) as u64);
        let t = Tick {
            t: now - started,
            report,
            rtt: stats.path.rtt,
            min_rtt: stats.path.min_rtt,
            sent_kbps: ((sent_now - sent_bytes) as f64 * 8.0 / 1000.0 / secs) as u32,
            sent_packets: stats.path.sent_packets - sent_packets,
            lost_packets: stats.path.lost_packets - lost_packets,
            backlog: in_quic.max(waited),
            silent: rate.silent_for().unwrap_or_default(),
            outage_ended: rate.outage_spells() != spells,
            quiet: rate.quiet(),
            acked: rate.acked_mark() != acked,
        };
        spells = rate.outage_spells();
        acked = rate.acked_mark();
        (sent_bytes, sent_packets, lost_packets) =
            (sent_now, stats.path.sent_packets, stats.path.lost_packets);
        // Sent nothing on purpose: a quiet path here says nothing about
        // the network, and must not bring the rate down for when the
        // picture is shown again.
        if knobs.hidden.load(Ordering::Relaxed) {
            continue;
        }

        let size = wants.pixels.load(Ordering::Relaxed);
        if size != pixels {
            pixels = size;
            ladder.set_pixels(size);
        }
        let now_metered = knobs.metered.load(Ordering::Relaxed);
        if now_metered != metered {
            metered = now_metered;
            tracing::info!(
                "the viewer's link is {}metered{}",
                if metered { "" } else { "no longer " },
                if metered { ": no probes" } else { "" }
            );
            controller.set_metered(metered);
        }
        // A new picture preset: a new cap, frame rate and rungs, taken at
        // once from what the path carries now.
        let asked = knobs.take_asked();
        let reshaped = asked.filter(|a| a.max_fps != max_fps || a.gives_up != gives_up);
        if let Some(a) = asked {
            cap_kbps = a.cap_kbps;
            delay_first = a.delay_first;
            controller.set_cap(a.cap_kbps, a.floor_kbps);
            if reshaped.is_none() {
                tracing::debug!("up to {} kb/s from here", a.cap_kbps);
            }
        }
        if let Some(a) = reshaped {
            max_fps = a.max_fps;
            gives_up = a.gives_up;
            ladder.set_shape(a.max_fps, a.gives_up);
        }
        let d = controller.update(&t);
        // What the path carries, whatever is sent of it below.
        let carries_kbps = d.target_kbps;
        let lossy = lossy.update(t.t, d.loss);
        let d = Decision {
            target_kbps: match lesser.update(t.t, lossy && delay_first && plan.adaptive, d.loss) {
                true => d.target_kbps.min(SendsLess::most_kbps(cap_kbps)),
                false => d.target_kbps,
            },
            ..d
        };
        // With `adaptive` off, the fixed spend is what the new preset asks.
        if asked.is_some() && !plan.adaptive {
            fixed = Spend {
                scale: 100,
                decoder: false,
                host: false,
                ..ladder.update(t.t, &d)
            };
        }
        // What the decoder shows, at the size it is sent now: its rung's,
        // or before the first frame what its own steering asks. A rung
        // that sends less than this viewer's steering asks (a second
        // encode in software) sends no more at any scale.
        let scale = knobs.scale.load(Ordering::Relaxed) as f64 / 100.0;
        let asked = pixels as f64 * scale * scale;
        let (framed, frame_most) = match sent_pixels as f64 {
            0.0 => (asked, f64::INFINITY),
            sent if sent < asked * 0.95 => (sent, sent),
            sent => (sent, f64::INFINITY),
        };
        let limit = gauge.update(t.t, &decoding, framed, pixels as f64 * max_fps as f64);
        ladder.set_decoder(limit, frame_most);
        knobs
            .decoder_limited
            .store(limit.is_some(), Ordering::Relaxed);
        // For the trace: a probe's rate and what the host sent of it.
        let mut probe_done = None;
        if let Some(sent) = probe_sent
            .as_ref()
            .map(|s| s.load(Ordering::Relaxed))
            .filter(|&s| s != u32::MAX)
        {
            controller.probe_sent(sent);
            probe_sent = None;
            probe_done = probing.map(|(_, asked)| (asked, sent));
        }
        // A probe while the screen sends little; QUIC's window opens to
        // its rate while it lasts.
        if let Some(p) = controller.probe(t.t) {
            probing = Some((now + p.len, p.kbps));
            let sent = Arc::new(AtomicU32::new(u32::MAX));
            probe_sent = Some(sent.clone());
            tokio::spawn(send_probe(conn.clone(), p, knobs.newest(), sent));
        }
        let burst = controller.burst(t.t);
        let wire_kbps = match (probing, burst) {
            // Out as fast as QUIC lets it, or its own pace would be what
            // the viewer reads.
            (_, Some(_)) => d.target_kbps.max(BURST_PACE_KBPS),
            (Some((until, kbps)), _) if now < until => d.target_kbps.max(kbps),
            _ => d.target_kbps,
        };
        // With `adaptive` off, the bitrate, parity and frame rate stay
        // where they started; the path is still measured and reported.
        let s = if plan.adaptive {
            ladder.update(t.t, &d)
        } else {
            ladder.within_both(fixed)
        };
        // Said at once, and unsaid only once it has lasted
        // (`rate::Reduced`).
        let lower = s.fps < max_fps || s.scale < 100;
        let less = d.limited && (d.target_kbps as f64) < SEEN_REDUCED * cap_kbps as f64;
        let reduced = said.update(t.t, less || lower);
        knobs.publish(&d, &s, reduced);
        // A decoder or an encoder that cannot keep up lowers the frame
        // rate over a path with room: nothing queues there, and gentle
        // pacing would only make each frame later.
        let bound = bound.update(t.t, d.limited || (lower && !s.decoder && !s.host));
        if lossy && !knobs.gentle.load(Ordering::Relaxed) {
            tracing::info!(
                "the path lost {:.1}% of what it was sent with {:.0} ms of queue: pacing each \
                 frame gently, in case it drops what arrives at once",
                d.loss * 100.0,
                d.queue_ms
            );
        }
        knobs.gentle.store(bound || lossy, Ordering::Relaxed);
        // An outage says nothing about the path that comes back: what the
        // path carried before it stands.
        knobs
            .outage
            .store(d.state == PathState::Outage, Ordering::Relaxed);
        if d.state != PathState::Outage {
            let kbps = match d.path_kbps {
                0 => d.target_kbps,
                path => path.min(d.target_kbps),
            };
            knobs.path_kbps.store(kbps, Ordering::Relaxed);
        }
        // What the capture thread made of it since the last tick, for the
        // next tick's spend. A viewer moved to the other rung rides
        // another encoder, which is measured afresh.
        let now_made = merge();
        if now_made.rung != made.rung {
            host = HostGauge::default();
        }
        let frames = now_made.busy_frames.wrapping_sub(made.busy_frames);
        made = now_made;
        sent_pixels = made.pixels;
        ladder.set_host(host.update(frames, made.busy_us, max_fps, Duration::from_secs_f64(secs)));
        rate.set_kbps(wire_kbps);
        rate.set_burst(match burst {
            Some(_) => START_PROBE_BURST,
            None => Pacer::loose_burst(knobs),
        });
        if let Some(kbps) = burst {
            burst_out = send_train(&conn, knobs.newest(), burst_datagrams(kbps));
        }
        // A target held near what an idle screen uses says nothing about
        // the path, so the next connection does not start from it.
        if d.state != PathState::Outage && !d.held {
            remember(plan.peer, carries_kbps);
        }

        // Said once per change, not per tick.
        let reduced = knobs.reduced.load(Ordering::Relaxed);
        let now_shown = (s.fps, s.scale, reduced, s.host);
        if shown != Some(now_shown) {
            if shown.is_some() {
                tracing::info!(
                    "stream {}: {} kbps, {} fps, size {}%, queue {:.0} ms, loss {:.1}%",
                    match (reduced, s.decoder, s.host) {
                        (_, true, _) => "reduced for the viewer's decoder",
                        (_, false, true) => "reduced for this computer's encoder",
                        (true, false, false) => "reduced for the network",
                        (false, false, false) => "at full quality",
                    },
                    d.target_kbps,
                    s.fps,
                    s.scale,
                    d.queue_ms,
                    d.loss * 100.0
                );
            }
            shown = Some(now_shown);
        }
        if let Some(file) = trace.as_mut() {
            let _ = writeln!(
                file,
                "{} {:.1} {:?} target={} sent={} recv={} queue={:.1} loss={:.3} rtt={:.1} backlog={:.0} enc={} fps={} parity={} scale={} pq={:.1} light={} train={} path={} behind={} done={} busy={:.1} host={} gentle={}{}{}",
                pace_protocol::now_micros() / 1000,
                t.t.as_secs_f64(),
                d.state,
                d.target_kbps,
                t.sent_kbps,
                report.map_or(-1, |r| r.received_kbps as i64),
                d.queue_ms,
                d.loss,
                stats.path.rtt.as_secs_f64() * 1000.0,
                t.backlog.as_secs_f64() * 1000.0,
                s.encoder_kbps,
                s.fps,
                s.parity,
                s.scale,
                d.persistent_ms,
                d.light as u8,
                train.map_or(-1, |t| t as i64),
                d.path_kbps,
                decoding.iter().map(|r| r.behind_ms).max().unwrap_or(0),
                decoding.iter().map(|r| r.finished as u32).sum::<u32>(),
                made.busy_us as f64 / 1000.0,
                s.host as u8,
                knobs.gentle.load(Ordering::Relaxed) as u8,
                match (probe_done, burst, burst_kbps) {
                    (Some((asked, sent)), ..) => format!(" probe={asked}/{sent}"),
                    (_, Some(kbps), _) => format!(" burst={kbps}"),
                    (_, _, Some(kbps)) => format!(" crossed={kbps}"),
                    _ => String::new(),
                },
                if report.is_some_and(|r| r.stalled) {
                    " stalled"
                } else {
                    ""
                }
            );
        }
    }
}

/// `$PACE_RATE_TRACE` names a file to write each tick's inputs and
/// decisions to, for measurements.
fn trace_file() -> Option<std::io::BufWriter<std::fs::File>> {
    let path = std::env::var_os("PACE_RATE_TRACE").filter(|p| !p.is_empty())?;
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        Ok(file) => Some(std::io::BufWriter::new(file)),
        Err(e) => {
            tracing::warn!("cannot write the rate trace: {e}");
            None
        }
    }
}

/// Spreads a frame's datagrams over time, and keeps the datagrams waiting
/// inside QUIC few, so neither a burst nor a backlog builds a queue. A
/// few datagrams leave at once ([`BURST_MOST`] at most, and what a
/// millisecond at the pace comes to, as timers tick in milliseconds), and
/// the rest of a frame at eight times the target, so a frame of average
/// size is out within an eighth of its interval. Gently, at twice the
/// target, while the network holds the stream down (a cut, or probes,
/// found the path's limit) or loses what it is sent fast
/// (`Knobs::gentle`): there more at once only queues, or is dropped. What
/// may leave at once, and what may wait in QUIC, scale with the target on
/// a slow path, so neither is half a second of video at 300 kb/s. Resends
/// leave through it too, ahead of the frame being sent. Sound sends its
/// own datagrams and never waits here.
///
/// A path can be fast and still hold little: a tunnel's relay, a phone's
/// radio or a router with a short queue takes a few dozen packets and
/// drops the rest. Handed two frames' worth at once, 64 KiB at least
/// (some fifty-five datagrams back to back), whatever it loses, a
/// 50 Mb/s path that holds 32 packets drops a tenth of a 20 Mb/s
/// stream's datagrams with a queue of a millisecond (measured), which no
/// cut of the rate mends.
pub struct Pacer {
    tokens: f64,
    last: Instant,
    /// The connection's window, which says when the link is quiet.
    rate: RateHandle,
}

/// What waiting for a datagram's turn came to (`Pacer::admit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admitted {
    /// It may leave now.
    Go,
    /// The link went silent.
    Down,
    /// The frame it is part of is of no use to the viewer anymore.
    Stale,
}

impl Pacer {
    pub fn new(rate: RateHandle) -> Self {
        Self {
            tokens: 0.0,
            last: Instant::now(),
            rate,
        }
    }

    /// The target and the rate to pace at, in bytes a second, and the
    /// burst allowed, in bytes.
    fn shape(knobs: &Knobs) -> (f64, f64, f64) {
        let target = knobs.target_kbps.load(Ordering::Relaxed).max(1) as f64 * 125.0;
        let fps = knobs.fps.load(Ordering::Relaxed).max(1) as f64;
        // At once: a frame, and at least 50 ms at the target between 3
        // and 10 packets (10 at 2 Mb/s and above; 3 at 500 kb/s), but
        // never more than a short queue holds.
        let floor = (target * 0.05).clamp(3.0 * 1200.0, 10.0 * 1200.0);
        let burst = (target / fps).max(floor).min(BURST_MOST);
        let pace = if knobs.gentle.load(Ordering::Relaxed) {
            GENTLE_PACE
        } else {
            LOOSE_PACE
        };
        (target, target * pace, burst)
    }

    /// What may leave at once while the path is not the limit, in bytes,
    /// for QUIC's window (`RateHandle::set_burst`), so that QUIC's own
    /// pacing lets it through on a long round trip; 0 while it is, when
    /// QUIC's own pacing stays as tight as it is.
    pub fn loose_burst(knobs: &Knobs) -> u64 {
        if knobs.gentle.load(Ordering::Relaxed) {
            return 0;
        }
        Self::shape(knobs).2 as u64
    }

    /// Takes `bytes` from what may leave and waits until they may.
    async fn turn(&mut self, rate: f64, depth: f64, bytes: usize) {
        let now = Instant::now();
        self.tokens = (self.tokens + rate * (now - self.last).as_secs_f64()).min(depth);
        self.last = now;
        // Debt is bounded by one burst: when the target falls (a path that
        // just got slower), what was owed at the old rate must not become
        // seconds of silence at the new one.
        self.tokens = (self.tokens - bytes as f64).max(-depth);
        // Timers tick in milliseconds: a debt under one is carried, so the
        // average rate holds without sleeping for each packet.
        let debt = -self.tokens / rate;
        if debt > 0.001 {
            tokio::time::sleep(Duration::from_secs_f64(debt)).await;
        }
    }

    /// Waits until `bytes` may leave, unless the link went silent meanwhile
    /// (`down`: nothing has been acknowledged for longer than a live path
    /// leaves it, and what waits here would only be stale), or what they
    /// are part of became of no use to the viewer (`stale`).
    pub async fn admit(
        &mut self,
        conn: &Conn,
        knobs: &Knobs,
        bytes: usize,
        down: impl Fn() -> bool,
        stale: impl Fn() -> bool,
    ) -> Admitted {
        let (target, rate, depth) = Self::shape(knobs);
        self.turn(rate, depth, bytes).await;
        // Whatever QUIC already holds unsent waits ahead of this: keep that
        // to a few frames' worth at the target, so a slow path slows
        // capture instead of building a queue in the host, and a path that
        // suddenly gets slower has little stale video left to drain.
        while !self.room(conn, target) && conn.close_reason().is_none() {
            if down() {
                return Admitted::Down;
            }
            if stale() {
                return Admitted::Stale;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        if down() {
            Admitted::Down
        } else if stale() {
            Admitted::Stale
        } else {
            Admitted::Go
        }
    }

    /// Whether QUIC holds less unsent than a few frames' worth at the
    /// target: 30 ms, and at least 65 ms but between 4 packets and 16 KiB
    /// (16 KiB from 2 Mb/s up, as before; 4 packets, 128 ms, at 300 kb/s).
    /// While the link is quiet, 4 packets: QUIC then lets out only a probe
    /// now and then, and what waited behind its window would cross after
    /// the outage ahead of the picture the viewer asks for then, where
    /// what waits here can still be dropped (`Admitted::Stale`). (Not
    /// none: a link taken for quiet while its window is open, behind a
    /// late acknowledgment, sends what it is handed at once, and is not
    /// to be slowed to a packet a check.)
    fn room(&self, conn: &Conn, target: f64) -> bool {
        let unsent =
            pace_network::DATAGRAM_SEND_BUFFER.saturating_sub(conn.datagram_send_buffer_space());
        if self.rate.quiet() {
            return unsent <= 4 * 1200;
        }
        let floor = (target * 0.065).clamp(4.0 * 1200.0, 16.0 * 1024.0);
        let limit = (target * 0.03).max(floor) as usize;
        unsent <= limit
    }

    /// Waits until a resend of `bytes` may leave, or returns false when it
    /// may not: QUIC already holds as much unsent as it should. Resends
    /// take their turn at the pacer's rate like the frames they are sent
    /// ahead of (a whole frame asked for again is as many datagrams back to
    /// back as it was the first time, into the same path that lost them),
    /// but never wait for room: on a path that just got slower, resends of
    /// frames lost at the old rate would queue seconds of stale video.
    /// Refused, the viewer gives up on the frame and asks for one that
    /// skips it instead.
    pub async fn admit_resend(&mut self, conn: &Conn, knobs: &Knobs, bytes: usize) -> bool {
        let (target, rate, depth) = Self::shape(knobs);
        if !self.room(conn, target) {
            return false;
        }
        self.turn(rate, depth, bytes).await;
        true
    }
}

/// The most that leaves at once, in bytes: thirteen datagrams, which a
/// queue of a few dozen packets takes with room for what else crosses it.
const BURST_MOST: f64 = 16.0 * 1024.0;
/// How many times the target a frame is paced at once its burst is spent:
/// while the path has room, and gently (`Knobs::gentle`).
const LOOSE_PACE: f64 = 8.0;
const GENTLE_PACE: f64 = 2.0;

/// A datagram no viewer shows: a fragment of a video frame numbered far
/// behind the newest of the stream the viewer follows, with `payload`
/// bytes of zeros. Its reassembly drops it as a late copy and its receiver
/// reports count it. It carries no capture time, so one that crosses a
/// move to the host's other stream is never taken for a frame of the
/// stream the viewer left (`pace_protocol::video`, "Streams").
pub fn filler(
    conn: &Conn,
    (stream, newest_frame): (u16, u32),
    payload: usize,
) -> Option<bytes::Bytes> {
    let max = conn.max_datagram_size().unwrap_or(1100);
    let meta = FrameMeta {
        stream,
        // Half the frame numbers behind: before anything a viewer still
        // waits for, however long the session has run.
        frame: newest_frame.wrapping_sub(1 << 30),
        keyframe: false,
        reduced: false,
        format: pace_protocol::control::Format::H264_420,
        capture_us: 0,
        host_us: 0,
        recovers_from: None,
    };
    let payload = vec![0u8; payload.min(max.saturating_sub(HEADER_LEN)).max(2) & !1];
    let mut packets = Vec::with_capacity(1);
    Packetizer::new(0).packetize(meta, &payload, max, &mut packets);
    packets.into_iter().next()
}

/// Waits out an outage: returns when the peer is heard again (something
/// was acknowledged), or the connection ends. Meanwhile it keeps a small
/// datagram ready for QUIC to send whenever its window lets one out
/// (`pace_network`'s `pace`: every 20 ms at first), so the first moment the
/// link carries anything is noticed a round trip later. `down` is the
/// session's test for the silence.
pub async fn link_back(conn: &Conn, knobs: &Knobs, down: impl Fn() -> bool) {
    let probe = filler(conn, knobs.newest(), 2);
    let mut last = Instant::now()
        .checked_sub(LINK_PROBE)
        .unwrap_or_else(Instant::now);
    while down() && conn.close_reason().is_none() {
        // Handing QUIC a datagram is also what makes it look at its window
        // again, which grows with time during the silence, not with any
        // event it would wake for.
        if let Some(probe) = &probe
            && last.elapsed() >= LINK_PROBE
        {
            last = Instant::now();
            let _ = conn.send_datagram(probe.clone());
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

/// The start probe's size: what 50 ms at the start rate comes to, some
/// twenty datagrams, a train long enough to read.
const START_PROBE_LEN: Duration = Duration::from_millis(50);

/// How long after the start probe began a picture being opened for its
/// viewer waits for the reading, at most: then it starts without it.
const START_PROBE_PATIENCE: Duration = Duration::from_millis(250);

/// A reading under this share of the start rate is the path's own rate,
/// slower than the start: sent as one burst, the probe crosses any path
/// that keeps up with the start well above it.
const START_PROBE_SHORT: f64 = 0.75;

/// What the start probe read: the rate its datagrams crossed the path at,
/// kilobits per second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartReading {
    pub train_kbps: u32,
}

impl StartReading {
    /// The path is slower than a session starting at `start_kbps` sends.
    fn shows_a_limit(&self, start_kbps: u32) -> bool {
        (self.train_kbps as f64) < START_PROBE_SHORT * start_kbps as f64
    }
}

/// Where a session waits for its start probe's reading.
#[derive(Clone)]
pub struct Probed {
    reading: tokio::sync::watch::Receiver<Option<StartReading>>,
    began: Instant,
}

impl Probed {
    /// The reading, if it came.
    pub fn now(&self) -> Option<StartReading> {
        *self.reading.borrow()
    }

    /// The reading, waited for until the probe has had its time.
    pub async fn wait(&self) -> Option<StartReading> {
        let mut reading = self.reading.clone();
        let deadline = tokio::time::Instant::from_std(self.began + START_PROBE_PATIENCE);
        let _ = tokio::time::timeout_at(deadline, reading.wait_for(Option::is_some)).await;
        self.now()
    }
}

/// The start probe (protocol section 7.8, "Probes"): while the picture
/// opens for a device whose path this host knows nothing of, one burst of
/// datagrams no viewer shows, as a frame's would be, as many as 50 ms at
/// the start rate. A path slower than the start spreads them out, and the
/// viewer's report of their train says so before the first keyframe is
/// sent into it. It reads the viewer's datagrams until then, and must be
/// ended before the session's own reader starts.
pub struct StartProbe {
    probed: Probed,
    task: tokio::task::JoinHandle<()>,
}

/// What may leave at once while the start probe crosses: QUIC's window is
/// widened to let this much go as one burst (`RateHandle::set_burst`).
/// Two probes' worth, at the start rate. The one burst a session sends on
/// purpose, some twenty datagrams: a train is read by how a path spreads
/// its datagrams out.
const START_PROBE_BURST: u64 = 64 * 1024;

impl StartProbe {
    /// Sends the probe on `conn`, whose window `rate` leads. The window is
    /// set to the start rate first: left to QUIC's own controller, its
    /// first window held about half the probe, and the rest left a round
    /// trip later, so a 5 Mb/s path read as 2.4 (the host's own wait,
    /// taken for the path's rate). The steering task takes the window over
    /// once the session runs.
    pub fn begin(conn: Conn, rate: &RateHandle, start_kbps: u32) -> Self {
        rate.set_kbps(start_kbps);
        rate.set_burst(START_PROBE_BURST);
        let (tx, reading) = tokio::sync::watch::channel(None);
        let began = Instant::now();
        let task = tokio::spawn(async move {
            if !send_start_probe(&conn, start_kbps) {
                return;
            }
            loop {
                let Ok(datagram) = conn.read_datagram().await else {
                    return;
                };
                if let Some(report) = ReceiverReport::parse(&datagram)
                    && report.train_kbps > 0
                {
                    tracing::debug!(
                        "the start probe crossed the path at {} kb/s",
                        report.train_kbps
                    );
                    let _ = tx.send(Some(StartReading {
                        train_kbps: report.train_kbps,
                    }));
                    return;
                }
            }
        });
        Self {
            probed: Probed { reading, began },
            task,
        }
    }

    pub fn probed(&self) -> Probed {
        self.probed.clone()
    }

    /// Stops reading the viewer's datagrams, for the session's reader.
    pub async fn end(self) {
        self.task.abort();
        let _ = self.task.await;
    }
}

/// The rate QUIC's window is opened to for the tick that sends a burst.
const BURST_PACE_KBPS: u32 = 100_000;

/// How many datagrams a burst sized by `kbps` is (`rate::BURST_LEN`).
fn burst_datagrams(kbps: u32) -> usize {
    let bytes = kbps as f64 * 125.0 * crate::rate::BURST_LEN.as_secs_f64();
    let (least, most) = crate::rate::BURST_DATAGRAMS;
    ((bytes / 1200.0).ceil() as u32).clamp(least, most) as usize
}

/// Sends the start probe: `START_PROBE_LEN` at the start rate.
fn send_start_probe(conn: &Conn, start_kbps: u32) -> bool {
    let max = conn.max_datagram_size().unwrap_or(1100);
    let count =
        ((start_kbps as f64 * 125.0 * START_PROBE_LEN.as_secs_f64()) / max as f64).ceil() as usize;
    send_train(conn, (0, 0), count.max(8))
}

/// Sends `count` datagrams cut from one payload as a frame's are, numbered
/// far behind any frame, with no capture time, handed to QUIC at once: the
/// viewer reads how fast they crossed.
fn send_train(conn: &Conn, (stream, newest_frame): (u16, u32), count: usize) -> bool {
    let max = conn.max_datagram_size().unwrap_or(1100);
    let Some(payload) = max.checked_sub(HEADER_LEN) else {
        return false;
    };
    let meta = FrameMeta {
        stream,
        frame: newest_frame.wrapping_sub(1 << 30),
        keyframe: false,
        reduced: false,
        format: pace_protocol::control::Format::H264_420,
        capture_us: 0,
        host_us: 0,
        recovers_from: None,
    };
    let mut packets = Vec::with_capacity(count);
    Packetizer::new(0).packetize(meta, &vec![0u8; count * payload], max, &mut packets);
    packets
        .into_iter()
        .all(|packet| conn.send_datagram(packet).is_ok())
}

/// How often `link_back` hands QUIC a probe: as often as its window lets
/// one out at first (`pace_network`'s `pace`).
const LINK_PROBE: Duration = Duration::from_millis(10);

/// The most a probe leaves unsent in QUIC's buffer: four datagrams.
const PROBE_UNSENT: usize = 4 * 1200;

/// Sends a probe: datagrams of a video frame the viewer passed long ago,
/// which its reassembly drops as a late copy and its receiver reports
/// count, paced at the probe's rate. Every viewer reads them that way, so
/// none needs to know about probes. Video goes on beside it: a probe never
/// takes a frame's place in QUIC's send buffer, and nothing waits for it.
///
/// What it managed to send, in kbps, goes to `result` when it is done:
/// less than asked on a busy host, and the probe is judged by that.
async fn send_probe(conn: Conn, probe: Probe, newest: (u16, u32), result: Arc<AtomicU32>) {
    let Some(packet) = filler(&conn, newest, usize::MAX) else {
        result.store(0, Ordering::Relaxed);
        return;
    };
    let rate = probe.kbps.max(1) as f64 * 125.0;
    let started = Instant::now();
    let mut sent = 0.0;
    while started.elapsed() < probe.len && conn.close_reason().is_none() {
        let due = rate * started.elapsed().as_secs_f64();
        // Only into a nearly empty send buffer, so a frame that comes
        // meanwhile waits behind a few packets at most.
        while sent < due
            && pace_network::DATAGRAM_SEND_BUFFER.saturating_sub(conn.datagram_send_buffer_space())
                <= PROBE_UNSENT
        {
            if conn.send_datagram(packet.clone()).is_err() {
                result.store(0, Ordering::Relaxed);
                return;
            }
            sent += packet.len() as f64;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let kbps = sent * 8.0 / 1000.0 / probe.len.as_secs_f64();
    result.store((kbps.round() as u32).min(u32::MAX - 1), Ordering::Relaxed);
    tracing::debug!(
        "probe at {} kbps: {kbps:.0} kbps sent over {:?}",
        probe.kbps,
        started.elapsed()
    );
}
