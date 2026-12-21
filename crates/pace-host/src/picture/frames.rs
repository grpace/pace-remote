//! The picture's capture thread: grab, encode, cut each frame into
//! datagrams once, and hand them to every viewer's queue.
//!
//! When the screen changes size, the capture thread lets go of the
//! encoder, follows the screen to its new size, opens the encoder again in
//! the format in use and sends a keyframe; viewers lay themselves out from
//! the decoded picture, so they just show the new size. A change the
//! screen does not force (another format or codec, a size for the network
//! or for a viewer's screen, a second encode) waits for an encoder opened
//! beside the one in use, and costs the stream nothing ([`beside`]).
//! Choosing another
//! monitor is the same: a viewer's `ChooseMonitor` reaches the capture
//! thread, the capture changes its source, and the restart follows; the
//! capture thread then tells every viewer what is shown (`Monitors`), as
//! it does whenever a monitor is plugged in, unplugged or changed. When
//! capture or encoding fails on this machine, the picture ends and every
//! session with it, each viewer told the reason; the host goes on
//! listening.
//!
//! The operating system is reached only through `crate::platform`.

use super::{
    Cut, Ended, KEY_EVERY, Offer, Offered, Picture, QUEUE_ROOM,
    rungs::{self, LOW, MAIN},
};
use crate::{
    encode::{
        self, Encoder, EncoderChoice, EncoderConfig, Format, Opened, Pick, PresetChoice, Report,
        policy::{self, Band, Ends},
        select,
    },
    picture::hands::InputJob,
    platform::{
        Capture, Monitors, ScreenCapture, Shown, ViewerScreen, display_lost, is_local_failure,
    },
    session::{Motion, StreamSettings},
};
use anyhow::{Context, anyhow, bail};
use pace_protocol::{
    control::{Chroma, Codec, Control},
    now_micros,
    video::{FrameMeta, Packetizer},
};
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

mod beside;
mod low;
mod open;

use beside::{Bench, Coming, Look, Open, Prepared, Want};
use low::*;
pub use open::*;

/// How long to keep capturing after the screen goes still, so the encoder
/// can sharpen the last picture: this many frames from an encoder that
/// does not say how sharp its picture is. One that does (its average
/// quantizer, `Encoded::qp`) stops as soon as the picture is sharp
/// (`SHARP_QP`), which on a fast path is sooner, and goes on past this
/// until it is, as long as `SETTLE_MOST`: on a slow path each frame's
/// share of the bitrate is small, and eight of them left text soft for as
/// long as the screen stayed still.
const SETTLE_FRAMES: u32 = 8;
const SETTLE_MOST: u32 = 180;
const SHARP_QP: u8 = 20;

/// Longest wait for a change before checking for other work.
const IDLE_POLL: Duration = Duration::from_millis(4);

/// This many changes running, frame after frame, are motion: the frame
/// after them waits for the next change as far as the slot after its own,
/// before the picture counts as still and is sharpened, and goes as soon as
/// the change comes.
const IN_MOTION: u32 = 3;
/// A change that came this long after the capture began to wait for it
/// came while it waited: one waiting already is answered at once. Where the
/// capture says when its pictures arrive, that is used instead.
const CAME_WHILE_WAITED: Duration = Duration::from_micros(500);
/// In motion, a frame follows its picture at once when that came this share
/// of a slot, in percent, after the picture before it: a screen refreshing
/// at the stream's rate. A faster one keeps to the slots. And never sooner
/// than half a slot after the frame before.
const FOLLOW_AFTER: u32 = 97;

/// A still picture is encoded again when the encoder's bitrate has risen
/// this much since it was last refined, so it sharpens as the rate climbs
/// (at the start of a session above all) rather than at the next change
/// on the screen.
const SHARPEN_AT: f64 = 1.2;

/// The pointer's shape as the cursor watcher last read it, sent at each
/// rung's scale. A viewer draws the image in the stream's pixels, so a
/// picture the encoder scales down (Linux, Windows; the low rung
/// everywhere) carries a pointer scaled the same way, as a Mac's capture
/// draws its own.
#[derive(Default)]
pub struct PointerShape {
    last: std::sync::Mutex<Option<Control>>,
    /// Counts the shapes taken.
    version: AtomicU64,
    /// Each rung's stream pixels per screen pixel, in thousandths; 0 for
    /// one to one.
    milli: [AtomicU32; 2],
}

impl PointerShape {
    /// Keeps a new shape.
    pub fn take(&self, shape: Control) {
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(shape);
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    /// `rung`'s picture is now `sent` from a screen of `size`. Returns
    /// whether that changed its scale: the shape is then sent again.
    pub fn rescale(&self, rung: u8, sent: (u32, u32), size: (u32, u32)) -> bool {
        let milli = match (sent.0 as u64 * 1000 / size.0.max(1) as u64) as u32 {
            m if m >= 999 => 0,
            m => m.max(1),
        };
        self.milli[rung.min(LOW) as usize].swap(milli, Ordering::Relaxed) != milli
    }

    /// What tells one sending of the shape on `rung` from the next: the
    /// shape's count and the rung's scale.
    pub fn key(&self, rung: u8) -> (u64, u32) {
        (
            self.version.load(Ordering::Relaxed),
            self.milli[rung.min(LOW) as usize].load(Ordering::Relaxed),
        )
    }

    /// The shape at `rung`'s scale, once there is one.
    pub fn at(&self, rung: u8) -> Option<Control> {
        let scale = match self.milli[rung.min(LOW) as usize].load(Ordering::Relaxed) {
            0 => 1.0,
            m => m as f64 / 1000.0,
        };
        let last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        last.as_ref().map(|shape| scaled_cursor(shape, scale))
    }
}

/// A pointer image scaled by `k` (at most 1): each pixel the average of
/// those it covers, weighted by their alpha so edges do not darken.
fn scaled_cursor(shape: &Control, k: f64) -> Control {
    let Control::Cursor {
        width,
        height,
        hot_x,
        hot_y,
        rgba,
    } = shape
    else {
        return shape.clone();
    };
    let (w, h) = (*width as usize, *height as usize);
    if k >= 0.999 || w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return shape.clone();
    }
    let nw = ((w as f64 * k).round() as usize).max(1);
    let nh = ((h as f64 * k).round() as usize).max(1);
    let mut out = vec![0u8; nw * nh * 4];
    for oy in 0..nh {
        let (y0, y1) = (oy * h / nh, ((oy + 1) * h / nh).max(oy * h / nh + 1));
        for ox in 0..nw {
            let (x0, x1) = (ox * w / nw, ((ox + 1) * w / nw).max(ox * w / nw + 1));
            let (mut sum, mut alpha) = ([0u32; 3], 0u32);
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = &rgba[(y * w + x) * 4..][..4];
                    let a = p[3] as u32;
                    for c in 0..3 {
                        sum[c] += p[c] as u32 * a;
                    }
                    alpha += a;
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as u32;
            let o = &mut out[(oy * nw + ox) * 4..][..4];
            for c in 0..3 {
                o[c] = (sum[c] + alpha / 2).checked_div(alpha).unwrap_or(0) as u8;
            }
            o[3] = ((alpha + n / 2) / n) as u8;
        }
    }
    let hot = |v: u16, n: usize| ((v as f64 * k) as usize).min(n - 1) as u16;
    Control::Cursor {
        width: nw as u16,
        height: nh as u16,
        hot_x: hot(*hot_x, nw),
        hot_y: hot(*hot_y, nh),
        rgba: out,
    }
}

/// A viewer's latest monitor choice, handed from its session to the
/// capture thread: a flag the capture thread reads once a frame, and the
/// choice behind a lock it takes only when the flag is up.
#[derive(Default)]
pub struct Choice {
    new: AtomicBool,
    wanted: std::sync::Mutex<Option<Shown>>,
}

impl Choice {
    pub fn put(&self, show: Shown) {
        *self.wanted.lock().unwrap_or_else(|e| e.into_inner()) = Some(show);
        self.new.store(true, Ordering::Release);
    }

    /// The choice, once, if one came since the last call.
    fn take(&self) -> Option<Shown> {
        if !self.new.load(Ordering::Relaxed) {
            return None;
        }
        self.new.store(false, Ordering::Relaxed);
        self.wanted.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// What is shown, in words for the log.
pub fn shown_words(shown: &Shown) -> String {
    match shown {
        Shown::All => "every monitor".to_owned(),
        Shown::Monitor(id) => format!("monitor {id}"),
        Shown::Fitted => "a screen its own size".to_owned(),
    }
}

/// The monitors, in words for the log.
pub fn describe_monitors(list: &Monitors) -> String {
    let each: Vec<String> = list
        .monitors
        .iter()
        .map(|m| {
            format!(
                "{} {}x{} at {},{}{}",
                m.name,
                m.width,
                m.height,
                m.x,
                m.y,
                if m.primary { " (primary)" } else { "" }
            )
        })
        .collect();
    format!(
        "monitors: {}; showing {}",
        each.join(", "),
        shown_words(&list.shown)
    )
}

/// The rate, frame rate and size the encoder and capture were last set to.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Applied {
    kbps: u32,
    fps: u32,
    scale: u32,
}

impl Applied {
    /// Whether the bitrate `wanted` is far enough from the one the encoder
    /// was last told to tell it again: a thirty-second of it. Near a
    /// path's limit the target moves a little at every tick, and each
    /// telling reconfigures the encoder (NVENC, VideoToolbox, AMF and
    /// Media Foundation alike; OpenH264 starts its rate accounting again):
    /// ten a second on a 5 Mb/s link, 338 of 426 in 45 seconds for a
    /// change too small to show.
    fn rate_moved(&self, wanted: u32) -> bool {
        wanted.abs_diff(self.kbps) * 32 > self.kbps
    }
}

/// Whether the main rung's next frame has someone to go to.
#[derive(PartialEq, Eq)]
enum Room {
    /// A rider whose link works has room for it.
    Made,
    /// No rider's link works, and the low rung's riders are not to wait
    /// for one that does.
    Nobody,
    /// The low rung's next frame is due and one of its riders has room
    /// for it: its turn comes first.
    Later,
    /// The picture stopped.
    Stopped,
}

impl Picture {
    /// What the links of `rung`'s riders call for together, read between
    /// frames.
    fn wanted(&self, rung: u8) -> Applied {
        let w = self.wants_of(rung);
        Applied {
            kbps: w.encoder_kbps.load(Ordering::Relaxed),
            fps: w
                .fps
                .load(Ordering::Relaxed)
                .clamp(1, self.settings.max_fps),
            // Nothing put together yet reads as the full size.
            scale: match w.scale.load(Ordering::Relaxed) {
                0 => 100,
                scale => scale.clamp(10, 100),
            },
        }
    }

    /// Whether a rider of `rung` whose link works has room for the next
    /// frame. A viewer on its way to the rung has: it starts there with
    /// nothing waiting.
    fn has_room(&self, rung: u8) -> bool {
        self.lock_viewers().iter().any(|v| {
            !v.down.load(Ordering::Relaxed)
                && if v.rung() == rung {
                    v.lock_queue().len() < QUEUE_ROOM && !v.link_quiet()
                } else {
                    v.aim() == rung
                }
        })
    }

    /// Whether a rider of `rung` would have room for the next frame but
    /// for its link being quiet.
    fn quiet_holds(&self, rung: u8) -> bool {
        self.lock_viewers().iter().any(|v| {
            !v.down.load(Ordering::Relaxed)
                && v.rung() == rung
                && v.lock_queue().len() < QUEUE_ROOM
                && v.link_quiet()
        })
    }

    /// Whether anyone whose link works rides `rung`, or is on its way
    /// there.
    fn live(&self, rung: u8) -> bool {
        self.lock_viewers()
            .iter()
            .any(|v| !v.down.load(Ordering::Relaxed) && (v.rung() == rung || v.aim() == rung))
    }

    /// Waits until a rider of the main rung whose link works has room for
    /// the next frame: a slow network slows capture instead of building a
    /// queue, and the fastest viewer sets the pace. While the low rung is
    /// open (`second`) nobody waits for a main rung with no rider whose
    /// link works, and the low rung's next frame, due at `low_at`, is not
    /// waited through once one of its riders has room for it
    /// (`Room::Later`). Also says how long the riders' full queues held
    /// the capture, not counting a quiet link, for the frame trace.
    fn wait_for_room(&self, second: bool, low_at: Option<Instant>) -> (Room, Duration) {
        let mut held = Duration::ZERO;
        let low_turn = || low_at.is_some_and(|at| Instant::now() >= at) && self.has_room(LOW);
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return (Room::Stopped, held);
            }
            if self.has_room(MAIN) {
                return (Room::Made, held);
            }
            // Nobody views the picture anymore (it is kept for a device
            // that may come back): the frame goes to nobody.
            if (second && !self.live(MAIN)) || self.nobody_viewing() {
                return (Room::Nobody, held);
            }
            if low_turn() {
                return (Room::Later, held);
            }
            // A link that is only quiet says nothing when it is heard
            // again: it is looked at often.
            let quiet = self.quiet_holds(MAIN);
            let now = Instant::now();
            let mut wait = if quiet {
                QUIET_POLL
            } else {
                Duration::from_millis(50)
            };
            if let Some(at) = low_at.filter(|&at| at > now) {
                wait = wait.min(at - now);
            }
            self.room.waiting.store(true, Ordering::Release);
            let lock = self.room.lock.lock().unwrap_or_else(|e| e.into_inner());
            // Looked at again with the lock held: a viewer that took a
            // frame since the look above is waiting for this lock to say
            // so, or took it before `waiting` was up.
            if !self.has_room(MAIN) && !low_turn() && !self.stop.load(Ordering::Relaxed) {
                let _ = self.room.freed.wait_timeout(lock, wait);
            }
            self.room.waiting.store(false, Ordering::Release);
            if !quiet {
                held += now.elapsed();
            }
        }
    }

    /// Cuts an encoded frame of `rung` into datagrams, once for every
    /// viewer that rides it: no larger than the smallest any of their
    /// connections takes, with as much parity as the one that needs the
    /// most. Remembers it for resends and hands it to each one's queue.
    /// `leaving`: the low rung is making a keyframe of this same moment,
    /// which a viewer on its way there waits for (`Viewer::offer`).
    fn hand_out(
        &self,
        rung: u8,
        cutter: &mut Packetizer,
        mut meta: FrameMeta,
        frame: &Timed<'_>,
        leaving: bool,
    ) {
        let (max, parity) = {
            let viewers = self.lock_viewers();
            let riders = || {
                viewers
                    .iter()
                    .filter(|v| v.rung() == rung || v.aim() == rung)
            };
            (
                riders()
                    .map(|v| v.max_datagram.load(Ordering::Relaxed) as usize)
                    .min()
                    .unwrap_or(1100),
                riders()
                    .map(|v| v.knobs.parity.load(Ordering::Relaxed))
                    .max()
                    .unwrap_or(self.settings.fec_percent as u32),
            )
        };
        let store = &self.store[rung.min(LOW) as usize];
        let mut packets = store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take_buffer();
        meta.host_us = now_micros().saturating_sub(meta.capture_us) as u32;
        cutter.set_fec_percent(parity.min(100) as u8);
        let count = cutter.packetize(meta, frame.data, max, &mut packets);
        let cut = Arc::new(Cut {
            meta,
            count,
            packets,
            len: frame.data.len(),
            capture_ms: frame.capture_ms,
            encode_ms: frame.encode_ms,
            ready_us: now_micros(),
        });
        store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record(cut.clone());
        let blind = self.blind.load(Ordering::Relaxed);
        // A guest whose screens the owner just changed is judged before
        // this frame reaches it.
        self.judge_rescoped();
        let mut moved = false;
        for viewer in self.lock_viewers().iter() {
            match viewer.offer(&cut, blind, leaving) {
                Offered::Nothing => {}
                // A viewer that fell too far behind lost its queue, and
                // starts again at a keyframe.
                Offered::FellBehind => self.needs_key(viewer),
                Offered::Moved => {
                    moved = true;
                    tracing::debug!(
                        "{} moved to the {} rung at frame {}",
                        super::shown_name(&viewer.name),
                        if rung == LOW { "low" } else { "main" },
                        meta.frame
                    );
                }
            }
        }
        // The pointer's shape goes to a viewer at its rung's scale.
        if moved {
            self.cursor.send_modify(|n| *n += 1);
        }
    }

    fn note_made(&self, format: Format, sent: (u32, u32), source: (u32, u32), encoder: &Encoder) {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        (made.format, made.sent, made.source) = (format, sent, source);
        made.encoder = encoder.describe();
    }
}

/// What a frame of a changing screen takes the capture thread, from the
/// grab to the cut into datagrams, smoothed over about eight frames: what
/// this computer makes, whatever it was asked for. An encoder that keeps
/// up takes a fraction of a frame's slot; one that does not sets the
/// stream's real frame rate, which the encoder's bitrate is then spread
/// over (`capture_frames`) and the viewers' steering holds the capture to
/// (`crate::rate::host`).
#[derive(Default)]
struct Busy {
    us: u32,
    size: (u32, u32),
}

impl Busy {
    /// A frame of `size` took `took`: kept, and told to the steering.
    fn frame(&mut self, watch: &crate::steer::PictureWatch, size: (u32, u32), took: Duration) {
        let us = took.as_micros().clamp(1, 1_000_000) as u32;
        // A picture of another size takes another time: measured afresh.
        self.us = if self.us == 0 || size != self.size {
            us
        } else {
            ((self.us as u64 * 7 + us as u64) / 8) as u32
        };
        self.size = size;
        watch.busy_us.store(self.us, Ordering::Relaxed);
        watch.busy_frames.fetch_add(1, Ordering::Relaxed);
    }

    /// The frame rate the encoder's bitrate is spread over: `wanted`, or
    /// fewer when this computer makes fewer or the screen's own pictures
    /// come less often (`source`), and `told` again while the two are
    /// within a tenth of each other, so the encoder is not told a new
    /// bitrate for every frame that took a little longer. Never under a
    /// quarter of `wanted`: a stall is not a frame rate.
    fn spread(&self, wanted: u32, told: u32, source: Option<u32>) -> u32 {
        let able = match self.us {
            0 => u32::MAX,
            us => 1_000_000 / us,
        };
        let over = wanted
            .min(able)
            .min(source.unwrap_or(u32::MAX))
            .max(wanted / 4)
            .max(1);
        let near = over.abs_diff(told) * 10 < told;
        if near && over != wanted { told } else { over }
    }
}

/// The pace of a screen whose pictures come less often than the stream's
/// slots while it moves: a 60 Hz monitor, or a game at 60 frames a second,
/// under a stream of 120. Left to the slots, the frame after each picture
/// was the same picture encoded again: half the encoder's work, and half
/// the bitrate's frames, spent on what the viewer already had (58.8 of
/// 117.6 frames a second, 3.4 ms each in OpenH264). The stream keeps the
/// screen's pace instead: it waits for the next picture when one is due,
/// and spreads the bitrate over the pictures that come.
#[derive(Default)]
struct Cadence {
    /// Microseconds between pictures, smoothed, and how many running came
    /// that far apart.
    us: u32,
    run: u8,
}

/// Pictures running that must come at a pace before it is taken for one.
/// Told a pace slower than its frames really come, the encoder gives each
/// more than its share and the stream sends more than its target: one
/// late picture among fast ones did that, on a link that had no room.
const PACED_AFTER: u8 = 6;

impl Cadence {
    /// A picture came `after` the one before it, where a slot is `slot`
    /// long. Nearer than a slot and a quarter, the screen keeps up with
    /// the stream; further than four, it paused: neither is a pace.
    fn came(&mut self, after: Duration, slot: Duration) {
        if after * 4 < slot * 5 || after > slot * 4 {
            self.still();
            return;
        }
        let us = after.as_micros() as u32;
        self.us = match self.us {
            0 => us,
            was => (was * 3 + us) / 4,
        };
        self.run = self.run.saturating_add(1);
    }

    /// The screen went still, or kept up: no pace until it has one again.
    fn still(&mut self) {
        (self.us, self.run) = (0, 0);
    }

    fn paced(&self) -> bool {
        self.run >= PACED_AFTER
    }

    /// Pictures a second, to the nearest, while there is a pace.
    fn fps(&self) -> Option<u32> {
        self.paced()
            .then(|| ((1_000_000 + self.us / 2) / self.us).max(1))
    }

    /// Until when the next picture is waited for, given when the last
    /// came: half as long again as they come apart.
    fn due(&self, last: Option<Instant>) -> Option<Instant> {
        self.paced()
            .then_some(last? + Duration::from_micros(self.us as u64 * 3 / 2))
    }
}

/// An encoded frame and how long it took to make.
struct Timed<'a> {
    data: &'a [u8],
    capture_ms: f32,
    encode_ms: f32,
}

/// How often the capture looks again while a rider's link is quiet: the
/// first acknowledgment after an outage ends it, and nothing wakes the
/// capture for that.
const QUIET_POLL: Duration = Duration::from_millis(2);

/// Frames a rung remembers for recovery: more than any encoder keeps to
/// refer back to.
const CHAIN_FRAMES: usize = 128;

/// How often the frames every viewer has are told to an encoder that
/// refers back to acknowledged frames: about as often as reports come.
const ACK_EVERY: Duration = Duration::from_millis(50);

/// The frames a rung's encoder made since its last keyframe, by the
/// numbers its viewers know them by and the encoder's own (`Encoded::token`),
/// for a recovery frame to refer back past a loss (`Encoder::recover`).
/// Newest last; at most [`CHAIN_FRAMES`], allocated once.
struct Chain {
    frames: VecDeque<(u32, u64)>,
    /// The oldest kept is the keyframe the chain began at, which nothing
    /// can be recovered from before.
    from_key: bool,
}

impl Chain {
    fn new() -> Self {
        Self {
            frames: VecDeque::with_capacity(CHAIN_FRAMES),
            from_key: false,
        }
    }

    /// A frame was handed out.
    fn made(&mut self, frame: u32, token: u64, keyframe: bool) {
        if keyframe {
            self.frames.clear();
            self.from_key = true;
        } else if self.frames.len() == CHAIN_FRAMES {
            self.frames.pop_front();
            self.from_key = false;
        }
        self.frames.push_back((frame, token));
    }

    /// The encoder's token of frame `from`, from which a recovery frame
    /// would skip: one made since the keyframe the chain began at, or the
    /// next to be made (a viewer that lacks nothing yet: the frame skips
    /// nothing).
    fn skip_from(&self, from: u32) -> Option<u64> {
        let first = usize::from(self.from_key);
        if let Some(&(newest, token)) = self.frames.back()
            && newest.wrapping_add(1) == from
        {
            return Some(token + 1);
        }
        self.frames
            .iter()
            .skip(first)
            .find(|&&(frame, _)| frame == from)
            .map(|&(_, token)| token)
    }

    /// The number of the first frame a recovery frame skips, given as the
    /// encoder's token: one of the chain's, or the recovery frame itself
    /// (`frame`, made as `token`) when it skips nothing.
    fn skipped_from(&self, skip: u64, frame: u32, token: u64) -> Option<u32> {
        if skip == token {
            return Some(frame);
        }
        self.frame_of(skip)
    }

    /// The encoder's token of a frame, the keyframe included.
    fn token_of(&self, frame: u32) -> Option<u64> {
        self.frames
            .iter()
            .find(|&&(f, _)| f == frame)
            .map(|&(_, token)| token)
    }

    /// The frame number of one of the encoder's tokens.
    fn frame_of(&self, token: u64) -> Option<u32> {
        self.frames
            .iter()
            .find(|&&(_, t)| t == token)
            .map(|&(frame, _)| frame)
    }
}

/// A rider of `rung` gave up on a frame: arranges for the encoder's next
/// frame to refer only to the frames before it (`Encoder::recover`).
/// False when the encoder cannot, and a keyframe must answer instead.
fn arrange_recovery(encoder: &mut Encoder, chain: &Chain, from: u32) -> bool {
    let newest = chain.frames.back().map_or(0, |&(frame, _)| frame);
    let Some(token) = chain.skip_from(from) else {
        tracing::debug!(
            "frame {from} is not one a recovery frame can skip from (the newest is {newest}): a keyframe"
        );
        return false;
    };
    let can = encoder.recover(token);
    tracing::debug!(
        "a recovery frame skipping {} frames from frame {from}: {}",
        newest.wrapping_sub(from) + 1,
        if can {
            "made"
        } else {
            "the encoder no longer has a frame before them, so a keyframe"
        }
    );
    can
}

/// Tells an encoder that refers back to acknowledged frames which frame
/// every rider of `rung` has, at most every [`ACK_EVERY`].
fn acknowledge(
    encoder: &mut Encoder,
    chain: &Chain,
    picture: &Picture,
    rung: u8,
    last: &mut Instant,
) {
    if last.elapsed() < ACK_EVERY || !encoder.takes_acknowledgments() {
        return;
    }
    *last = Instant::now();
    if let Some(token) = picture
        .decoded_by_all(rung)
        .and_then(|frame| chain.token_of(frame))
    {
        encoder.acknowledge(token);
    }
}

/// A line for each frame the main rung's encoder makes, when
/// `PACE_FRAME_TRACE` names a file: for measuring. Off, it costs one
/// branch a frame.
struct FrameTrace(Option<std::io::BufWriter<std::fs::File>>, u32);

impl FrameTrace {
    fn open() -> Self {
        let file = std::env::var_os("PACE_FRAME_TRACE")
            .filter(|p| !p.is_empty())
            .and_then(|p| std::fs::File::create(p).ok());
        if let Some(file) = &file {
            let _ = std::io::Write::write_all(
                &mut &*file,
                b"unix_ms frame bytes key qp changed kbps fps held_ms encode_ms\n",
            );
        }
        Self(file.map(std::io::BufWriter::new), 0)
    }

    #[allow(clippy::too_many_arguments)]
    fn frame(
        &mut self,
        frame: u32,
        bytes: usize,
        key: bool,
        qp: Option<u8>,
        changed: bool,
        applied: Applied,
        held: Duration,
        encode_ms: f32,
    ) {
        let Some(w) = self.0.as_mut() else {
            return;
        };
        let _ = std::io::Write::write_fmt(
            w,
            format_args!(
                "{} {frame} {bytes} {} {} {} {} {} {:.1} {encode_ms:.2}\n",
                now_micros() / 1000,
                key as u8,
                qp.map_or(-1, i32::from),
                changed as u8,
                applied.kbps,
                applied.fps,
                held.as_secs_f32() * 1000.0
            ),
        );
        self.1 += 1;
        if self.1.is_multiple_of(32) {
            let _ = std::io::Write::flush(w);
        }
    }
}

pub fn capture_loop(
    mut capture: Capture,
    mut encoder: Encoder,
    mut plan: EncoderPlan,
    picture: &Picture,
) -> anyhow::Result<()> {
    // Encoding in software is a processor's whole work, which the game on
    // this computer has as much right to.
    if plan.pick.kind.hardware() {
        pace_network::frame_path::raise(pace_network::frame_path::Work::Picture);
    } else {
        pace_network::frame_path::prompt();
    }
    pin(&capture, &mut encoder);
    let mut encoder = Some(encoder);
    let mut low = None;
    let mut bench = Bench::default();
    let result = capture_frames(
        &mut capture,
        &mut encoder,
        &mut low,
        &mut plan,
        &mut bench,
        picture,
    );
    drop(low);
    drop(encoder);
    // And those being opened, or closed: none outlives the capture.
    drop(bench);
    // The last viewer's connection dropped: a screen made for it waits a
    // moment for it to come back.
    match (result.is_ok(), picture.lost_device()) {
        (true, Some(device)) => {
            crate::display::kept::keep(capture, device, picture.second.is_some(), picture.key)
        }
        _ => {
            drop(capture);
            crate::display::made::set(picture.key, None);
        }
    }
    result
}

fn capture_frames(
    capture: &mut Capture,
    encoder: &mut Option<Encoder>,
    low: &mut Option<LowRung>,
    plan: &mut EncoderPlan,
    bench: &mut Bench,
    picture: &Picture,
) -> anyhow::Result<()> {
    let stop = &picture.stop;
    // The change of the first encoder being prepared, and the format the
    // links or the viewers last called for, until it is made.
    let mut coming = Coming::default();
    let mut format_due: Option<Format> = None;
    let mut low_coming = Coming::default();
    // The pointer's shape at a new scale, sent again.
    let rescale = |sent: (u32, u32), size: (u32, u32)| {
        if picture.shape.rescale(MAIN, sent, size) {
            picture.cursor.send_modify(|n| *n += 1);
        }
    };
    let mut interval = Duration::from_secs_f64(1.0 / plan.fps as f64);
    // What the viewers' links last had applied; the opened encoder has
    // none.
    let mut applied = Applied {
        scale: 100,
        ..Applied::default()
    };
    let mut size = (capture.width(), capture.height());
    // What the encoder makes of it: the same, or scaled down.
    let mut sent = picture.made().sent;
    // The picture's size at full scale, which scaling for the network is a
    // share of.
    let mut full = sent;
    // The largest viewer's screen, which the picture fits; it changes as
    // viewers join, leave and say their screens changed.
    let mut display = picture
        .lock_planning()
        .fit
        .map(|(w, h)| facing(capture, [w, h]));
    // As it was when the picture was last fitted to it.
    let mut fitted_to = display;
    // What the picture must fit: that screen, and the share of the full
    // size the network allows.
    let limit = |display: Option<[u32; 2]>, full: (u32, u32), scale: u32| {
        let screen = display.map(|[w, h]| (w, h));
        if scale >= 100 {
            return screen;
        }
        let share = (
            (full.0 * scale / 100).max(16),
            (full.1 * scale / 100).max(16),
        );
        Some(screen.map_or(share, |s| (share.0.min(s.0), share.1.min(s.1))))
    };
    // The earliest moment the next frame may be captured.
    let mut next_slot = Instant::now();
    // Frames still owed after the last change, so a still picture sharpens,
    // and how many it has had.
    let mut settle = SETTLE_FRAMES;
    let mut still = 0u32;
    // Whether the frame before this one was the still picture again: such
    // a frame gives way to a change (below).
    let mut last_still = false;
    // Frames running that were changes: the screen is in motion. And when
    // the main rung's last frame began.
    let mut moving = 0u32;
    let mut last_main: Option<Instant> = None;
    // When the last picture came that was waited for.
    let mut last_came: Option<Instant> = None;
    let mut force_key = true;
    // When the last keyframe was made, for the least time between two
    // that viewers ask for.
    let mut last_key: Option<Instant> = None;
    // The next grab must be the whole screen: the first frame, and the
    // first after the screen changes size.
    let mut whole = true;
    // Each rung's next frame number. The low rung's goes on when its
    // encoder is opened again: its riders count from where they were.
    let mut frame = 0u32;
    let mut low_frame = 0u32;
    // The capture time stamped on the last frame: each is later than the
    // one before, whatever the clock does, which is how a viewer tells a
    // move to the other rung from a late datagram.
    let mut stamped = 0u64;
    // The encoder's bitrate the still picture was last refined at.
    let mut sharp_kbps = 0u32;
    // Whether a picture is owed: the watchdog reads since when.
    let watch = &picture.wants.picture;
    // The first picture is owed from the start: a capture that never
    // finishes its first look is a stall the viewer is told of, as one
    // that stops later is.
    let mut owed = true;
    watch.owe();
    watch.set_size(sent.0, sent.1);
    // The monitors as the viewers last heard of them, and whether they
    // are owed word of them (an answer to a choice, or a change), and the
    // screens made for devices as last told (another picture's moves its
    // name in this one's list).
    let mut told_epoch = capture.monitors_epoch();
    // A screen made as the picture opened is the other pictures' to know
    // of before their next look at the monitors.
    picture.note_made_screen(capture.made_id());
    let mut told_made = crate::display::made::epoch();
    let mut tell_due = false;
    // One Screen as last asked, and how many monitors it left listed.
    let mut one_want: Option<crate::display::one::Want> = None;
    let mut one_kept: Option<usize> = None;
    // The names told while every monitor was listed (One Screen keeps them).
    let mut named = super::order::Named::default();
    // A GPU's encoder is watched for frames that never come out.
    let mut vigil = select::Watch::default();
    // When the second encoder last stopped and was opened again.
    let mut low_stopped: Option<Instant> = None;
    // Cuts every frame into datagrams, with its parity; one for each
    // rung, each with its own working space.
    let mut cutter = Packetizer::new(picture.settings.fec_percent);
    // The main rung's frames since its last keyframe, for recovery, and
    // when its encoder was last told what every viewer has.
    let mut chain = Chain::new();
    let mut acked = Instant::now();
    // A recovery frame is owed: the encoder was told to make one, and has
    // not yet made a frame (VideoToolbox may drop one on a still screen).
    let mut recovering = false;
    let mut low_cutter = Packetizer::new(picture.settings.fec_percent);
    // The main rung's frame waited for room while the low rung took its
    // turn: what changed is still to be encoded, and how long it has
    // waited so far.
    let mut held_change = false;
    let mut held = Duration::ZERO;
    let mut trace = FrameTrace::open();
    // What a frame takes this thread, the pace of a screen slower than
    // the stream, and the frame rate the encoder was last told its bitrate
    // is for.
    let mut busy = Busy::default();
    let mut cadence = Cadence::default();
    let mut spread = 0u32;
    // The viewers' wish for the pointer in the picture, as last looked at.
    let mut pointer_seen = 0u32;

    while !stop.load(Ordering::Relaxed) {
        // What an encoder opened from here on may be told.
        plan.bitrate_kbps = picture.ceiling_kbps.load(Ordering::Relaxed);
        // One load a turn; a viewer changes it rarely.
        if let Some(wanted) = picture.pointer_wanted(&mut pointer_seen) {
            let drawn = capture.draw_pointer(wanted);
            tracing::info!(
                "the pointer is {} the picture",
                match (wanted, drawn) {
                    (_, true) => "drawn into",
                    (true, false) => "asked for in, but this capture cannot draw it into",
                    (false, false) => "not drawn into",
                }
            );
            picture.pointer_drawn(wanted && drawn);
        }
        // A screen made for a viewer follows that viewer's screen: its
        // new size is told before a choice that shows it, and the resize
        // at the top of the next turn picks it up.
        let screen_news = picture.new_screen.load(Ordering::Relaxed) != 0;
        // The size limit, read first so a restart just below fits it.
        let fit_news = picture.new_fit.load(Ordering::Relaxed) != 0;
        if fit_news {
            display = match picture.new_fit.swap(0, Ordering::Relaxed) {
                ANY_SIZE => None,
                packed => {
                    let v = unpack_display(packed);
                    Some(facing(capture, [v.width, v.height]))
                }
            };
        }
        if screen_news {
            let viewer = unpack_display(picture.new_screen.swap(0, Ordering::Relaxed));
            if capture.set_viewer(viewer)? {
                tell_due = true;
            }
        }
        // Rare, and a viewer waits on the answer.
        if picture.someone_asked.swap(false, Ordering::Relaxed) {
            let someone = capture.someone_here();
            let asks = std::mem::take(
                &mut *picture
                    .someone_asks
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()),
            );
            for ask in asks {
                let _ = ask.send(someone);
            }
        }
        // How a made screen joins comes before the choice that makes it,
        // so a screen asked for as the main one never lands beside first.
        if picture.new_join.load(Ordering::Relaxed) != 0 {
            let how = match picture.new_join.swap(0, Ordering::Relaxed) {
                1 => pace_protocol::monitor::Join::Main,
                _ => pace_protocol::monitor::Join::Beside,
            };
            capture.set_join(Some(how), false, false);
            tell_due = true;
        }
        // A new choice changes the capture's source at the next resize,
        // just below; one that changes nothing is still answered.
        if let Some(wanted) = picture.choice.take() {
            capture.show(&wanted)?;
            tell_due = true;
        }
        // One load a frame; a viewer flips the switch rarely. What came
        // of it goes back with the monitors.
        if picture.new_privacy.load(Ordering::Relaxed) != 0 {
            capture.set_privacy(picture.new_privacy.swap(0, Ordering::Relaxed) == 1);
            tell_due = true;
        }
        if let Some(mut want) = picture.take_one() {
            // The names the monitors have now, among them all: the one kept
            // keeps its own.
            let listed = named.tidy(capture.monitors());
            // The monitor shown now is the one kept, whichever capture
            // ends up keeping it.
            if let (Some(w), Shown::Monitor(id)) = (&mut want, listed.shown) {
                w.keep = Some(id);
            }
            one_want = want.clone();
            capture.set_one_screen(want);
            one_kept = None;
            tell_due = true;
        }
        // With a second encode open and no rider of the main rung whose
        // link works, the main rung makes nothing (below): neither its
        // keyframe owed nor its still picture hurries the wait, and the
        // loop keeps the low rung's pace.
        let main_live = low.is_none() || picture.live(MAIN);
        // In motion the next frame waits for its slot whatever the screen
        // does (a change after a change keeps to the cadence, below), so it
        // waits before looking, not after: what it takes is the screen at
        // the slot, read once. Desktop Duplication read a frame on the look
        // and copied again on the grab. A full queue is waited out as
        // before, alongside the slot. Without a main rung the low rung's
        // frame, owed for a change, waits likewise for its own slot. A
        // change to a still screen is not waited for: the wait below wakes
        // at once.
        let low_at = low.as_ref().and_then(LowRung::due_at);
        // In motion the change is waited for instead, as it comes, and the
        // frame follows it (below), where the grab reads the screen as it is
        // then: a capture handed its pictures keeps to the slots, and looks
        // at each, as before.
        let in_motion = moving >= IN_MOTION && capture.grabs_now();
        let wait_until = if !main_live {
            low_at
        } else if !last_still && !in_motion && picture.has_room(MAIN) {
            Some(low_at.map_or(next_slot, |at| at.min(next_slot)))
        } else {
            None
        };
        if let Some(until) = wait_until {
            let now = Instant::now();
            if until > now {
                std::thread::sleep(until - now);
            }
        }
        // While a keyframe is owed, only peek for changes; when idle, sleep
        // in the wait so a change is captured the moment it happens; and
        // while the still picture is being sharpened, wait for a change as
        // far as the next frame's slot. The low rung's next frame, when it
        // has one to make, is not slept through either.
        let mut sharpen_at = next_slot;
        let mut deadline = if !main_live {
            Instant::now() + IDLE_POLL
        } else if force_key || recovering || held_change || picture.recovery_wanted(MAIN) {
            Instant::now()
        } else if settle > 0 {
            // In motion the next change is on its way, if a little after
            // the slot: the two clocks, the screen's and the stream's, are
            // not in step. The old picture encoded in its place would take
            // its slot, and the change would be shown a frame late, or
            // never.
            sharpen_at = if moving >= IN_MOTION {
                next_slot + interval
            } else {
                next_slot
            };
            // Nor before a slower screen's next picture is due.
            if let Some(due) = cadence.due(last_came) {
                sharpen_at = sharpen_at.max(due);
            }
            sharpen_at.max(Instant::now())
        } else {
            Instant::now() + IDLE_POLL
        };
        if let Some(at) = low.as_ref().and_then(LowRung::due_at) {
            deadline = deadline.min(at.max(Instant::now()));
        }
        let looked = Instant::now();
        let changed = capture.wait_for_change(deadline)?;
        // The picture came while it was waited for: the source sets the
        // pace, not the stream's rate.
        let came = changed && looked.elapsed() >= CAME_WHILE_WAITED;
        // When the change arrived, where the capture says (it may have come
        // while the last frame was encoded), and how long after the one
        // before it: a slot's worth for a screen that refreshes at the
        // stream's rate.
        let came_at = capture
            .arrived()
            .filter(|_| changed)
            .or_else(|| came.then(Instant::now));
        let came_after = came_at.map(|now| {
            last_came
                .replace(now)
                .map(|at| now.saturating_duration_since(at))
        });
        if let Some(after) = came_after.flatten() {
            cadence.came(after, interval);
        }
        let changed = changed | std::mem::take(&mut held_change);
        // Another monitor of the same size, read into the same memory: the
        // encoders go on, from a keyframe of it, with no pause to open new
        // ones (half a second for NVENC).
        if capture.resized() && encoder.is_some() && capture.retarget()? {
            let _ = picture
                .input
                .send(InputJob::Area(capture.area(), capture.pieces()));
            let _ = picture.input.send(InputJob::Withheld(capture.withheld()));
            *picture.lock_area() = capture.area();
            if let Some(low) = low.as_mut() {
                low.force_key = true;
            }
            tell_due = true;
            tracing::info!(
                "the screen is another one of the same size, {}x{}: the encoder goes on",
                size.0,
                size.1
            );
            (whole, force_key, settle) = (true, true, SETTLE_FRAMES);
            continue;
        }
        if capture.resized() {
            // The old encoders go first: one may hold the capture's memory
            // page-locked, and resizing frees that memory.
            close_low(low, bench, picture);
            if let Some(old) = encoder.take() {
                bench.close(old);
            }
            capture.resize()?;
            // A screen made for the viewer may stand the other way now.
            display = display.map(|d| facing(capture, d));
            let fit = limit(display, full, applied.scale);
            // One opened ahead of this (every monitor as one picture,
            // scaled for the network) is of the new size already.
            let source = (capture.width(), capture.height());
            let want = Want::new(
                format_due.unwrap_or(plan.format),
                plan.h264_baseline,
                source,
                fitted(source, fit),
            );
            let opened = match coming.take(want) {
                Some(prepared) => {
                    format_due = None;
                    plan.install(capture, *prepared)?
                }
                None => {
                    coming.forget(bench);
                    picture.forget_upcoming(MAIN);
                    plan.open_alone(bench, capture, fit)?
                }
            };
            (size, sent) = ((capture.width(), capture.height()), opened.1);
            picture.note_made(plan.format, sent, size, &opened.0);
            *encoder = Some(opened.0);
            rescale(sent, size);
            if applied.scale == 100 {
                full = sent;
            }
            fitted_to = display;
            picture
                .wants
                .pixels
                .store(full.0 as u64 * full.1 as u64, Ordering::Relaxed);
            applied.kbps = 0; // the new encoder starts at the cap
            let _ = picture
                .input
                .send(InputJob::Area(capture.area(), capture.pieces()));
            let _ = picture.input.send(InputJob::Withheld(capture.withheld()));
            *picture.lock_area() = capture.area();
            // What it shows may be another screen now: the viewers are
            // told, and each guest judged, before its first frame.
            tell_due = true;
            tracing::info!(
                "the screen is now {}x{}; the encoder restarted at {}x{}",
                size.0,
                size.1,
                sent.0,
                sent.1
            );
            (whole, force_key, settle) = (true, true, SETTLE_FRAMES);
            continue;
        }
        // One read a frame; a change, rare, allocates the list once.
        if capture.monitors_epoch() != told_epoch
            || tell_due
            || crate::display::made::epoch() != told_made
        {
            told_epoch = capture.monitors_epoch();
            tell_due = false;
            // The screen this capture made, if any, is known to the other
            // pictures before they are told of the change it made.
            picture.note_made_screen(capture.made_id());
            told_made = crate::display::made::epoch();
            let mut list = named.tidy(capture.monitors());
            // A monitor plugged in, or turned on, while One Screen is on
            // goes off too, with the rest: put back as they were when it
            // ends. Asked again only when the list grew, so a desktop that
            // will not turn one off is not asked forever.
            if one_want.is_some() && list.one_screen_on() {
                let count = list.monitors.len();
                if count > 1 && one_kept.is_some_and(|kept| count > kept) {
                    tracing::info!("a monitor came on while One Screen is on: turning it off too");
                    capture.set_one_screen(one_want.clone());
                    list = named.tidy(capture.monitors());
                }
                one_kept = Some(list.monitors.len());
            }
            let list = picture.listed(list);
            tracing::info!("{}", describe_monitors(&list));
            picture.tell_sign(&list);
            // The main monitor is named for invites that see it alone,
            // and the list kept for the owner's choice: the computer's own
            // picture's, never a second screen's.
            if picture.second.is_none() {
                crate::guests::saw(&list);
            }
            picture.monitors.send_replace(list);
            // Before any frame of what it shows now is handed out.
            picture.judge_guests();
        }
        // Nobody views the picture: it is kept a moment for a device that
        // may come back (`Hub::leave`), with nothing grabbed or encoded
        // meanwhile, and what the monitors are now (the privacy screen
        // ended, say) told above, so a device that comes back is judged
        // against that. Whoever comes next starts at a keyframe of the
        // whole screen as it is then.
        if picture.nobody_viewing() {
            close_low(low, bench, picture);
            coming.forget(bench);
            low_coming.forget(bench);
            if owed {
                owed = false;
                watch.paid();
            }
            picture.wait_for_viewer();
            (whole, force_key, settle) = (true, true, SETTLE_FRAMES);
            continue;
        }
        // The links' latest numbers, applied between frames: a new bitrate
        // and frame rate need no keyframe; a new size restarts the
        // encoder, which does.
        let wanted = picture.wanted(MAIN);
        // The links call for another format, or a viewer joined that does
        // not decode this one.
        if picture.wants.format_wanted.load(Ordering::Relaxed) != 0
            && let Some(to) = policy::unpack(picture.wants.format_wanted.swap(0, Ordering::Relaxed))
        {
            format_due = (to != plan.format).then_some(to);
        }
        // A device that shows H.264 at once only in Constrained Baseline
        // came or went: H.264 is made again in the profile its viewers
        // now call for.
        let baseline = picture.wants.h264_baseline.load(Ordering::Relaxed);
        if format_due.is_some()
            || baseline != plan.h264_baseline
            || wanted.scale != applied.scale
            || display != fitted_to
        {
            let format = format_due.unwrap_or(plan.format);
            // The picture at full scale for the viewers' screens, and the
            // share of it the network allows.
            let screen = limit(display, full, 100).unwrap_or((ANY_SIDE, ANY_SIDE));
            let whole_size = fitted(capture.sized_for(screen), Some(screen));
            let fit = limit(display, whole_size, wanted.scale);
            let bound = fit.unwrap_or((ANY_SIDE, ANY_SIDE));
            let source = capture.sized_for(bound);
            let want = Want::new(format, baseline, source, fitted(source, fit));
            let is = Want::new(plan.format, plan.h264_baseline, size, sent);
            // A second encode in H.264 is made in the new profile too.
            if baseline != plan.h264_baseline && low.as_ref().is_some_and(LowRung::is_h264) {
                close_low(low, bench, picture);
            }
            let look = if want == is {
                // Nothing the encoder makes changes with it.
                coming.forget(bench);
                capture.fit_within(bound)?;
                plan.h264_baseline = baseline;
                (applied.scale, full, fitted_to) = (wanted.scale, whole_size, display);
                Look::Wait
            } else {
                coming.look(
                    bench,
                    picture,
                    MAIN,
                    want,
                    // Finer color is worth no pause; everything else is
                    // what the link, or a viewer, cannot do without.
                    format.chroma == Chroma::Yuv420 || format == plan.format,
                    || plan.beside(capture, want),
                )
            };
            match look {
                Look::Wait => {}
                Look::Refused => {
                    format_due = None;
                    picture
                        .wants
                        .format_refused
                        .store(policy::pack(format), Ordering::Relaxed);
                }
                Look::Now(prepared) => {
                    let from = plan.format;
                    let scaled = wanted.scale != applied.scale;
                    // The old one lets go of the capture's memory, which
                    // fitting the capture may move.
                    let mut old = encoder.take();
                    if let Some(old) = old.as_mut() {
                        old.unpin();
                    }
                    capture.fit_within(bound)?;
                    plan.h264_baseline = baseline;
                    (applied.scale, full, fitted_to) = (wanted.scale, whole_size, display);
                    applied.kbps = 0; // the new encoder starts at the cap
                    (whole, force_key, settle) = (true, true, SETTLE_FRAMES);
                    picture
                        .wants
                        .pixels
                        .store(full.0 as u64 * full.1 as u64, Ordering::Relaxed);
                    if capture.resized() {
                        // Put together at another size: the top of the next
                        // turn follows it, with the encoder opened for it.
                        *encoder = old;
                        if let Some(prepared) = prepared {
                            coming.keep(prepared);
                        }
                        continue;
                    }
                    let now = (capture.width(), capture.height());
                    let opened = match prepared {
                        Some(prepared) if prepared.want.source == now => {
                            let opened = plan.install(capture, *prepared)?;
                            if let Some(mut old) = old {
                                old.replaced();
                                bench.close(old);
                            }
                            opened
                        }
                        other => {
                            // Closed before one is opened in its place.
                            if let Some(old) = old {
                                bench.close(old);
                            }
                            if let Some(wrong) = other {
                                tracing::debug!(
                                    "the capture is {}x{}, not the {}x{} an encoder was opened \
                                     for",
                                    now.0,
                                    now.1,
                                    wrong.want.source.0,
                                    wrong.want.source.1
                                );
                                bench.close(wrong.encoder);
                            }
                            picture.forget_upcoming(MAIN);
                            let (opened, changed) =
                                plan.change_alone(bench, capture, format, fit)?;
                            if !changed {
                                picture
                                    .wants
                                    .format_refused
                                    .store(policy::pack(format), Ordering::Relaxed);
                            }
                            opened
                        }
                    };
                    (size, sent) = (now, opened.1);
                    format_due = None;
                    if applied.scale == 100 {
                        full = sent;
                    }
                    picture.note_made(plan.format, sent, size, &opened.0);
                    // The second encoder goes on beside the new first, which
                    // takes the same picture the same way.
                    if low.as_ref().is_some_and(|low| {
                        low.source != size || low.encoder.direct() != opened.0.direct()
                    }) {
                        close_low(low, bench, picture);
                    }
                    *encoder = Some(opened.0);
                    rescale(sent, size);
                    if plan.format != from {
                        tracing::info!("the stream changed from {from} to {}", plan.format);
                    }
                    tracing::info!(
                        "the picture is {}x{} from here ({}% of {}x{}{})",
                        sent.0,
                        sent.1,
                        applied.scale,
                        full.0,
                        full.1,
                        if scaled { ", for the network" } else { "" }
                    );
                }
            }
        } else if coming.any() {
            // What it was for is no longer wanted.
            coming.forget(bench);
        }
        let encoder = encoder
            .as_mut()
            .expect("an encoder is open between resizes");
        // The low rung, beside it: opened, opened again or closed as the
        // devices that are to ride it come, change and go.
        if (low.is_some() || picture.low.wanted.load(Ordering::Relaxed))
            && tend_low(
                low,
                &mut low_coming,
                bench,
                capture,
                plan,
                encoder,
                picture,
                &|scale| limit(display, full, scale),
            )?
        {
            whole = true;
        }
        // The encoder's bitrate is for the frames it is really handed: as
        // many a second as the links call for, or as this computer makes
        // when that is fewer. Told the frame rate it was asked for while
        // each frame took three slots, it gave each a slot's share, and the
        // stream sent a third of its bitrate.
        let over = busy.spread(wanted.fps, spread, cadence.fps());
        if applied.rate_moved(wanted.kbps) || wanted.fps != applied.fps || over != spread {
            if wanted.fps != applied.fps {
                interval = Duration::from_secs_f64(1.0 / wanted.fps as f64);
                capture.pace(wanted.fps);
            }
            if let Err(e) = encoder.set_rate(wanted.kbps, over, plan.fps) {
                tracing::warn!("the encoder kept its bitrate: {e:#}");
            }
            (applied.kbps, applied.fps) = (wanted.kbps, wanted.fps);
            spread = over;
        }
        // A viewer gave up on a frame: the next frame refers only to the
        // frames before it, which every viewer that asked has, and it
        // answers them all. Where the encoder cannot, a keyframe does, as
        // one already owed does.
        if let Some((from, key_if_not)) = picture.take_recovery(MAIN)
            && !force_key
        {
            let arranged = arrange_recovery(encoder, &chain, from);
            recovering |= arranged;
            if !arranged && key_if_not {
                picture.want_key.store(true, Ordering::Relaxed);
            }
            picture.recovery_taken(MAIN, arranged, key_if_not);
        }
        acknowledge(encoder, &chain, picture, MAIN, &mut acked);
        // A keyframe viewers asked for serves all of them, and the next
        // one waits its turn: several devices that each lost a frame, or
        // joined, in the same moment get one keyframe, not one each.
        if picture.want_key.load(Ordering::Relaxed)
            && last_key.is_none_or(|at| at.elapsed() >= KEY_EVERY)
        {
            picture.want_key.store(false, Ordering::Relaxed);
            force_key = true;
        }
        // The low rung's rate and keyframes likewise, and whether anyone
        // is there to take its frames.
        if let Some(low) = low.as_mut() {
            let wanted = picture.wanted(LOW);
            if low.applied.rate_moved(wanted.kbps) || wanted.fps != low.applied.fps {
                low.interval = Duration::from_secs_f64(1.0 / wanted.fps as f64);
                if let Err(e) = low.encoder.set_rate(wanted.kbps, wanted.fps, plan.fps) {
                    tracing::warn!("the second encoder kept its bitrate: {e:#}");
                }
                (low.applied.kbps, low.applied.fps) = (wanted.kbps, wanted.fps);
            }
            if picture.low.want_key.load(Ordering::Relaxed)
                && low.last_key.is_none_or(|at| at.elapsed() >= KEY_EVERY)
            {
                picture.low.want_key.store(false, Ordering::Relaxed);
                low.force_key = true;
            }
            if low.applied.kbps as f64 >= SHARPEN_AT * low.sharp_kbps as f64 && low.settle == 0 {
                (low.settle, low.still, low.sharp_kbps) = (SETTLE_FRAMES, 0, low.applied.kbps);
            }
            low.live = picture.live(LOW);
            low.recover_due = picture.recovery_wanted(LOW);
        }
        // With a second encode open, the first is not made for nobody:
        // while no rider of the main rung has a link that works, its
        // frames are skipped, and it starts again at a keyframe.
        let main_live = low.is_none() || picture.live(MAIN);
        let sharper = applied.kbps > 0 && applied.kbps as f64 >= SHARPEN_AT * sharp_kbps as f64;
        let mut main_due = true;
        // This frame only sharpens the still picture: one of those owed.
        let mut settling = false;
        if changed || sharper {
            settle = SETTLE_FRAMES;
            still = 0;
            sharp_kbps = applied.kbps;
        } else if settle > 0
            && (force_key || recovering || moving < IN_MOTION || Instant::now() >= sharpen_at)
        {
            settle -= 1;
            settling = true;
        } else if !force_key && !recovering {
            main_due = false;
        }
        if !main_live {
            // What it misses is made up by the keyframe its riders ask
            // for when a link is back; no picture is owed to nobody
            // meanwhile. A change goes to the low rung at its turn.
            main_due = false;
            force_key = true;
            if owed {
                owed = false;
                watch.paid();
            }
            if let Some(low) = low.as_mut() {
                low.dirty |= changed;
            }
        }
        if !main_due && !whole && !low.as_ref().is_some_and(|low| low.due(Instant::now())) {
            continue;
        }

        // The frame waits for room before it is captured, not after it is
        // encoded: a slow network slows capture instead of building a
        // queue, and the frame that goes when there is room is of the
        // screen as it is then. The low rung's turn is not waited
        // through.
        let mut held_over = false;
        if main_due && main_live {
            let low_at = low.as_ref().and_then(LowRung::next_at);
            let (room, waited) = picture.wait_for_room(low.is_some(), low_at);
            held += waited;
            match room {
                Room::Made => {}
                Room::Stopped => return Ok(()),
                Room::Nobody => {
                    // Its last rider's link went out: the next frame that
                    // goes anywhere is a keyframe.
                    force_key = true;
                    main_due = false;
                }
                Room::Later => {
                    main_due = false;
                    held_over = true;
                    held_change = changed;
                    // A frame that was only to sharpen the still picture is
                    // still owed: it was not made.
                    if settling {
                        settle += 1;
                    }
                }
            }
        }
        // A picture is owed from when the frame that pays it may be made:
        // waiting for room is the network's, not the capture's or the
        // encoder's.
        if force_key && !owed && main_live && !held_over {
            owed = true;
            watch.owe();
            watch.set_size(sent.0, sent.1);
        }

        // A change does not wait for the slot when the frame before it only
        // sharpened the still picture: that frame was there to fill the
        // time, and typing must not queue behind it (at 30 frames a second
        // on a slow path the wait averaged 16 ms). The slot after is then a
        // whole interval later, so no more frames are sent than the rate
        // allows. Motion, one change after another, keeps to its slots,
        // unless a frame follows its picture (above).
        // In motion a picture goes as soon as it is there, as long as it
        // came a slot after the picture before it and the frame before is
        // half a slot gone, and the slots start again from it: the screen's refresh
        // and the stream's slots are two clocks that drift against each
        // other, and a picture that landed before its slot waited there,
        // 8 ms on average at 60 frames a second. A source faster than the
        // stream brings pictures more often, and keeps to the slots.
        let follows = in_motion
            && main_due
            && came_after
                .flatten()
                .is_some_and(|after| after >= interval * FOLLOW_AFTER / 100)
            && last_main.is_none_or(|at| at.elapsed() >= interval / 2);
        if main_due && !follows {
            let now = Instant::now();
            if now < next_slot && !(changed && last_still) {
                std::thread::sleep(next_slot - now);
            }
            last_still = !changed;
            moving = if changed { moving.saturating_add(1) } else { 0 };
            if !changed {
                cadence.still();
            }
        }
        let started = Instant::now();
        let capture_us = now_micros().max(stamped + 1);
        stamped = capture_us;
        // Slots stay on a fixed cadence, so time spent in the loop does not
        // lower the frame rate. After a long pause the cadence restarts,
        // and for a frame that followed its picture.
        if main_due {
            last_main = Some(started);
        }
        if follows {
            // From when the picture came: what it waited is not the next
            // one's to make up.
            next_slot = came_at.unwrap_or(started).max(started - interval / 2) + interval;
        } else if main_due {
            let on_cadence = next_slot + interval;
            next_slot = if on_cadence + interval < started {
                started + interval
            } else {
                on_cadence.max(started)
            };
        }

        // The encoder keeps the picture between frames, so only what
        // changed is grabbed and handed to it. The first frame needs all of
        // it; a frame with no change needs none, and encoding it again
        // sharpens it. The second encoder is handed the same: without a
        // main rung, at its own turn (the only way here).
        let grab = if whole {
            Some(capture.grab_all()?)
        } else if main_due || held_over || !main_live {
            capture.grab_changed()?
        } else {
            None
        };
        let grabbed = Instant::now();
        if owed {
            watch.grabs.fetch_add(1, Ordering::Relaxed);
        }
        let mut low_trouble = None;
        if let Some(grab) = grab {
            let r = grab.rect;
            if r.x + r.width > size.0 || r.y + r.height > size.1 {
                // The screen changed size during the grab: the next wait
                // sees it and starts again at the new size.
                whole = true;
                continue;
            }
            // An encoder that reads the picture where the capture keeps it
            // is handed no pixels, only told it changed.
            if !grab.in_place() {
                encoder
                    .upload(grab.pixels, grab.stride, grab.rect)
                    .map_err(|e| plan.gave_out(e))?;
                if let Some(low) = low.as_mut()
                    && let Err(e) = low.encoder.upload(grab.pixels, grab.stride, grab.rect)
                {
                    low_trouble = Some(LowTrouble::Stopped(format!("{e:#}")));
                }
            } else {
                encoder.touched();
                if let Some(low) = low.as_mut() {
                    low.encoder.touched();
                }
            }
            if let Some(low) = low.as_mut() {
                low.dirty = true;
            }
            whole = false;
        }
        let uploaded = Instant::now();

        // The low rung is about to make a keyframe of this same moment: a
        // viewer on its way there takes that, not the main rung's frame.
        let leaving = low
            .as_ref()
            .is_some_and(|low| low.force_key && low.due(uploaded));
        'main: {
            if !main_due {
                break 'main;
            }
            let encoded = encoder.encode(force_key).map_err(|e| plan.gave_out(e))?;
            let done = Instant::now();
            trace.frame(
                frame,
                encoded.data.len(),
                encoded.keyframe,
                encoded.qp,
                changed,
                applied,
                held,
                (done - grabbed).as_secs_f32() * 1000.0,
            );
            if plan.pick.kind.tried()
                && let Some(why) = vigil.frame(encoded.data.is_empty(), force_key, encoded.keyframe)
            {
                return Err(plan.gave_out(anyhow!(why)));
            }
            // A still picture, encoded again: sharp yet?
            if !changed && !encoded.data.is_empty() {
                still += 1;
                match encoded.qp {
                    Some(qp) if qp <= SHARP_QP => settle = 0,
                    Some(_) if settle == 0 && still < SETTLE_MOST => settle = 1,
                    _ => {}
                }
            }
            if plan.pick.kind.tried() && plan.test_stops.is_some_and(|n| frame >= n) {
                return Err(plan.gave_out(anyhow!(
                    "PACE_TEST_ENCODER_STOPS: treated as stopped after {frame} frames"
                )));
            }
            let empty = encoded.data.is_empty() || plan.test_empty;
            if owed {
                watch.encodes.fetch_add(1, Ordering::Relaxed);
                if empty {
                    watch.empty.fetch_add(1, Ordering::Relaxed);
                }
            }
            if empty {
                // The encoder skipped the frame; a requested keyframe, or
                // recovery frame, is still owed.
                break 'main;
            }
            if capture.resized() {
                // What was grabbed may be stale; the keyframe at the new
                // size comes next.
                break 'main;
            }
            // A keyframe that was asked for is owed until one comes: an
            // encoder that answers with an ordinary frame is asked again.
            if !force_key || encoded.keyframe {
                force_key = false;
                if owed {
                    owed = false;
                    watch.paid();
                }
            }
            if encoded.keyframe {
                last_key = Some(Instant::now());
            }
            // A recovery frame says from which frame on it skips, by the
            // number the viewers know. One the encoder did not make (or
            // made skipping from a frame no longer known) is answered by
            // a keyframe.
            let recovers_from = encoded
                .recovers_from
                .and_then(|skip| chain.skipped_from(skip, frame, encoded.token));
            if recovering && !encoded.keyframe && recovers_from.is_none() {
                picture.want_key.store(true, Ordering::Relaxed);
            }
            recovering = false;
            let token = encoded.token;

            // It is cut once, for everyone.
            let meta = FrameMeta {
                stream: MAIN as u16,
                frame,
                keyframe: encoded.keyframe,
                reduced: applied.scale < 100,
                format: plan.format,
                capture_us,
                host_us: 0,
                recovers_from,
            };
            let timed = Timed {
                data: encoded.data,
                capture_ms: (grabbed - started).as_secs_f32() * 1000.0,
                encode_ms: (done - grabbed).as_secs_f32() * 1000.0,
            };
            picture.hand_out(MAIN, &mut cutter, meta, &timed, leaving);
            chain.made(frame, token, meta.keyframe);
            frame = frame.wrapping_add(1);
            // What this frame took, while the screen changes: a still
            // picture encoded again, and a keyframe, say nothing of what a
            // moving one costs.
            if changed && !meta.keyframe {
                busy.frame(watch, sent, started.elapsed());
            }
        }

        if !held_over {
            held = Duration::ZERO;
        }

        // The low rung's turn, after the main rung's frame has left: the
        // same picture, at its own rate, when one of its riders has room.
        let Some(rung) = low.as_mut() else {
            continue;
        };
        if low_trouble.is_none() && rung.due(Instant::now()) && !capture.resized() {
            low_trouble = low_turn(
                rung,
                picture,
                &mut low_cutter,
                &mut low_frame,
                LowTurn {
                    capture_us,
                    capture_ms: (grabbed - started).as_secs_f32() * 1000.0,
                    full,
                },
            );
        }
        // Trouble with the second encoder never touches the first, or the
        // picture. It is opened again at the next frame, which is how a
        // keyframe it would not make is had; one that stops twice in a
        // row is given up, and its riders share the one picture.
        match low_trouble {
            None => {}
            Some(LowTrouble::NoKeyframe(why)) => {
                tracing::debug!("the second encoder is opened again: {why}");
                shut_low(low, bench, picture);
            }
            Some(LowTrouble::Stopped(why)) => {
                shut_low(low, bench, picture);
                if low_stopped.is_some_and(|at| at.elapsed() < LOW_SECOND_CHANCE) {
                    picture.low_refused(&why);
                } else {
                    tracing::warn!("the second encoder stopped ({why}): opening it again");
                    low_stopped = Some(Instant::now());
                }
            }
        }
    }
    Ok(())
}

/// A side no screen has: the size limit that means none.
const ANY_SIDE: u32 = (1 << 24) - 1;
/// "The picture may be any size", as `Picture::new_fit` holds it.
pub const ANY_SIZE: u64 = u64::MAX;

/// A viewer's screen in one word, for the capture thread: its scale in
/// the top 16 bits, then 24 bits each of width and height. Never zero,
/// which reads as "no news", nor [`ANY_SIZE`]. A side is at least
/// [`SMALLEST_SCREEN`]: no real screen is smaller, and a picture fitted
/// to less would be too small to use.
/// The most a viewer shows of the picture: its screen (`display`), within
/// the window or tab it draws the picture in (`view`) side by side, so the
/// picture is not made larger only to be drawn smaller. A screen made for
/// the viewer (`made`) is its screen's size, and is sent so.
///
/// The view is widened by the steps a fitted picture's size takes
/// (`platform::fit_within`: 16 pixels across, 8 down): a window that
/// follows the picture says the picture's own size back, which fitted
/// again must give the same size, not one a step smaller, and smaller
/// again at each turn.
pub fn within(display: [u32; 2], view: Option<[u32; 2]>, made: bool) -> [u32; 2] {
    match view {
        Some([w, h]) if !made && w > 0 && h > 0 => [display[0].min(w + 15), display[1].min(h + 7)],
        _ => display,
    }
}

/// A viewer's window or tab (`Hello::view`) in one word, 0 for none.
pub fn pack_view(view: Option<[u32; 2]>) -> u64 {
    match view {
        Some([w, h]) if w > 0 && h > 0 => (w as u64) << 32 | h as u64,
        _ => 0,
    }
}

pub fn unpack_view(packed: u64) -> Option<[u32; 2]> {
    (packed != 0).then_some([(packed >> 32) as u32, packed as u32])
}

pub fn pack_display(width: u32, height: u32, scale: u32) -> u64 {
    const SIDE: u32 = (1 << 24) - 1;
    (u64::from(scale.clamp(1, 0xFFFE)) << 48)
        | (u64::from(width.clamp(SMALLEST_SCREEN, SIDE)) << 24)
        | u64::from(height.clamp(SMALLEST_SCREEN, SIDE))
}

/// The smallest side a viewer's screen is taken to have.
pub const SMALLEST_SCREEN: u32 = 64;

pub fn unpack_display(packed: u64) -> ViewerScreen {
    const SIDE: u64 = (1 << 24) - 1;
    ViewerScreen {
        width: ((packed >> 24) & SIDE) as u32,
        height: (packed & SIDE) as u32,
        scale: (packed >> 48) as u32,
    }
}
