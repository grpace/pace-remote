//! The host's sound, on the receiving side: audio datagrams
//! (`pace_protocol::audio`) filed by sequence number, decoded from Opus in
//! order, and handed to whatever plays them (SDL on the desktop,
//! AVAudioEngine on an iPhone or iPad, an `AudioTrack` on Android) through
//! a small adaptive buffer. Every player plays what it is handed as it
//! is, at 48 kHz: the speed changes below are made here, the same way for
//! all of them ([`resample`]).
//!
//! - `target` is slack: what is buffered beyond the samples the device
//!   takes at a time. It is what the link has shown it needs: how far
//!   apart the travel times of the frames that came in the last 30
//!   seconds spread, plus 5 ms, between 10 and 150 ms. Before a session's
//!   sound first plays, 100 ms of packets are watched arriving for it.
//!   Playback starts once that much is waiting, from the newest frames,
//!   so neither the wait nor a backlog is played late. A Wi-Fi link that
//!   stalls for 80 ms now and then keeps 85 ms after its first stall, and
//!   so plays through the next ones; one that calms down gives the delay
//!   back once the stall has been out of sight for 30 seconds.
//! - A frame that is missing while a later one is here is lost: it is
//!   rebuilt from the copy the next datagram carries, or from Opus's
//!   in-band FEC, or else concealed by Opus. Playback never waits for it.
//! - A frame that is missing with nothing after it is late: Opus conceals
//!   one frame in its place (which adds a frame of delay). Underruns the
//!   link's spread did not foresee (a device that asks unevenly) also grow
//!   `target`, from a floor of their own: 20 ms the first time, 10 ms after
//!   that, given back an eighth at a time after each calm 10 seconds.
//!   After 100 ms of nothing, playback stops and starts afresh when sound
//!   comes back, faded in rather than started mid-wave; the frames that
//!   come late after such an outage say nothing of the link's jitter.
//! - Unless the device caused it as it started: in the first second of
//!   playback, one that asks for two periods or more at once, or again
//!   within a quarter of a period, is filling its own buffer, and a frame
//!   missing then says nothing of the link. It is concealed, and `target`
//!   stays. SDL's device did this on a heavily loaded machine, which took
//!   `target` to 30 or 40 ms for the whole session. Later, a device that
//!   pulls ahead is catching up after it stalled, which the buffer must
//!   absorb like any other jitter.
//! - Every two seconds, the least slack in that time is compared with
//!   `target`. Too much and the sound plays a little faster (0.5% at
//!   most, too little to hear as pitch, and glided into over half a
//!   second); too little and a little slower. That takes up clock drift
//!   between the two machines and gives back delay after a burst, a few
//!   samples at a time. Only when more than 60 ms too much is waiting (a
//!   backlog) is sound taken out at once: crossfaded over 5 ms where the
//!   sound before and after the cut match best, never a jump.
//!
//! Moved here from the desktop viewer so the phone apps play by the same
//! rules.

mod resample;
mod tap;

use opusic_c::{Channels, Decoder, SampleRate};
use pace_protocol::{
    audio::{AudioPacket, CHANNELS, SAMPLE_RATE},
    now_micros,
};
use resample::Resampler;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};

const MIN_TARGET_US: u64 = 10_000;
const MAX_TARGET_US: u64 = 150_000;
/// Tighter ceiling for Games: keeps audio tight to video rather than
/// lingering at 150 ms after a brief Wi-Fi spike.
const LOW_LATENCY_MAX_TARGET_US: u64 = 50_000;
/// How much an underrun the link's spread did not foresee grows the
/// floor `target` keeps, the session's first time and each time after.
const FIRST_GROW_US: u64 = 20_000;
const GROW_US: u64 = 10_000;
const LOW_LATENCY_FIRST_GROW_US: u64 = 10_000;
const LOW_LATENCY_GROW_US: u64 = 5_000;
/// The least the floor shrinks after `CALM` without an underrun; it gives
/// back an eighth of what it has grown above `MIN_TARGET_US` when that is
/// more.
const SHRINK_US: u64 = 2_000;
const SHRINK_SHARE: u64 = 8;
const CALM: Duration = Duration::from_secs(10);
const LOW_LATENCY_CALM: Duration = Duration::from_secs(5);
/// How long a session's first packets are watched arriving before its
/// sound plays, and what `target` keeps beyond their travel times' spread.
const OBSERVE: Duration = Duration::from_millis(100);
const SPREAD_MARGIN_US: u64 = 5_000;
/// How long the spread of travel times is remembered: 15 spells of the
/// time between adaptations (5 spells / 10 s in low-latency mode).
const SPREAD_SPELLS: usize = 15;
const LOW_LATENCY_SPREAD_SPELLS: usize = 5;
/// How long after playback starts a device may still be filling its own
/// buffer.
const DEVICE_START: Duration = Duration::from_secs(1);
/// How long to conceal while nothing arrives before playback stops and
/// waits to start afresh.
const MAX_STRETCH_US: u64 = 100_000;
/// Frames kept waiting at most: two seconds of 5 ms frames.
const MAX_WAITING: usize = 400;
/// How far from `target` the buffer may wander before speed changes.
const DEADBAND_US: i64 = 4_000;
/// The largest change in playback speed, as a fraction.
const MAX_SPEED_CHANGE: f64 = 0.005;
const LOW_LATENCY_MAX_SPEED_CHANGE: f64 = 0.010;
/// How often the buffer is compared with `target`.
const ADAPT_EVERY: Duration = Duration::from_secs(2);
/// Buffered beyond `target` that is cut rather than played faster: a
/// device that stalls, or a backlog, must not turn into lasting delay.
const MAX_EXCESS_US: u64 = 60_000;
const LOW_LATENCY_MAX_EXCESS_US: u64 = 25_000;
/// Delays kept for the summary.
const DELAYS_KEPT: usize = 8192;

/// How far apart the travel times of recent frames spread: arrival here
/// less capture there, so with the clocks' offset in all of them, which
/// the spread takes out. Kept as the least and most of each spell of
/// `ADAPT_EVERY`, the newest last.
#[derive(Default)]
struct Spread {
    spells: VecDeque<(i64, i64)>,
    /// When the newest spell began, and when the first frame was seen.
    spell_start: Option<Instant>,
    first: Option<Instant>,
    last: Option<Instant>,
}

impl Spread {
    fn note(&mut self, travel_us: i64, at: Instant, max_spells: usize) {
        self.first.get_or_insert(at);
        self.last = Some(at);
        match (self.spells.back_mut(), self.spell_start) {
            (Some((least, most)), Some(start))
                if at.saturating_duration_since(start) < ADAPT_EVERY =>
            {
                *least = (*least).min(travel_us);
                *most = (*most).max(travel_us);
            }
            _ => {
                while self.spells.len() >= max_spells {
                    self.spells.pop_front();
                }
                self.spells.push_back((travel_us, travel_us));
                self.spell_start = Some(at);
            }
        }
    }

    fn trim(&mut self, max_spells: usize) {
        while self.spells.len() > max_spells {
            self.spells.pop_front();
        }
    }

    /// How long frames have been seen arriving for.
    fn watched(&self) -> Duration {
        match (self.first, self.last) {
            (Some(first), Some(last)) => last.saturating_duration_since(first),
            _ => Duration::ZERO,
        }
    }

    /// The slack the spread asks for.
    fn need_us(&self) -> u64 {
        let least = self.spells.iter().map(|s| s.0).min();
        let most = self.spells.iter().map(|s| s.1).max();
        match (least, most) {
            (Some(least), Some(most)) => (most - least).max(0) as u64 + SPREAD_MARGIN_US,
            _ => MIN_TARGET_US,
        }
    }
}

/// A frame waiting to be played.
struct Slot {
    opus: Vec<u8>,
    capture_us: u64,
    /// Filed from the copy in the next frame's datagram.
    copy: bool,
}

/// What happened to the frames so far.
#[derive(Debug, Default, Clone, Copy)]
pub struct Counts {
    pub frames: u64,
    pub from_copy: u64,
    /// Lost with the next frame here: rebuilt from its FEC where Opus put
    /// some in, concealed otherwise.
    pub lost: u64,
    pub concealed: u64,
    pub late: u64,
    /// Frames' worth of sound cut because far too much was waiting.
    pub skipped: u64,
    pub underruns: u64,
    /// Of those, the ones the device caused as it started, filling its
    /// own buffer.
    pub device_underruns: u64,
    pub restarts: u64,
}

/// The buffer between the network and the device.
pub struct Jitter {
    decoder: Decoder,
    /// Samples per channel in a frame; 0 before the first packet.
    frame: usize,
    waiting: BTreeMap<u64, Slot>,
    /// The last sequence number seen, extended past 32 bits.
    last_seq: Option<u64>,
    /// The next frame to decode; `None` while not playing.
    next: Option<u64>,
    /// Decoded samples, interleaved, which `resampler` reads the device's
    /// from (and keeps a few of already read, for its kernel).
    out: VecDeque<f32>,
    resampler: Resampler,
    /// Host clock at the end of the last sample in `out`.
    out_end_us: u64,
    /// Frames concealed in a row while waiting for `next`.
    stretch: u32,
    /// The stretch's underrun, counted once a frame ends it: one that
    /// ends because the stream stopped was no underrun. `Some(true)` when
    /// the device caused it.
    unproven: Option<bool>,
    /// The floor of `target` that underruns grow.
    floor_us: u64,
    /// The link's recent travel times.
    spread: Spread,
    /// What the device asked for last time, in microseconds.
    request_us: u64,
    /// Whether the floor has grown this session.
    grown: bool,
    /// What the first underrun added beyond `GROW_US`, given back after
    /// the first calm spell unless another underrun came first.
    provisional_us: u64,
    /// When the device asked last.
    last_fill: Option<Instant>,
    /// When playback first started this session.
    started_at: Option<Instant>,
    /// What arrival times are counted from.
    epoch: Instant,
    window_start: Instant,
    window_min_us: u64,
    last_underrun: Instant,
    scratch: Vec<f32>,
    counts: Counts,
    /// Capture to playback, in milliseconds, newest last.
    delays: VecDeque<f32>,
    /// Their median and 95th percentile as of the last adaptation, worked
    /// out on the device's thread into `sorted` (kept, so nothing is
    /// allocated), so asking for them holds the buffer no longer.
    sorted: Vec<f32>,
    delay_p50: f32,
    delay_p95: f32,
    last_log: Instant,
    /// The list [`Jitter::take`] emptied last, to swap for the next.
    arrived: Vec<Arrived>,
    /// A copy of what the device is handed, when measuring.
    tap: Option<tap::Tap>,
    /// Tighter target cap and faster recovery for Games.
    low_latency: bool,
}

impl Jitter {
    pub fn new() -> Result<Self, String> {
        let decoder = Decoder::new(Channels::Stereo, SampleRate::Hz48000)
            .map_err(|e| format!("cannot start the Opus decoder: {e:?}"))?;
        Ok(Self {
            decoder,
            frame: 0,
            waiting: BTreeMap::new(),
            last_seq: None,
            next: None,
            out: VecDeque::new(),
            resampler: Resampler::new(),
            out_end_us: 0,
            stretch: 0,
            unproven: None,
            floor_us: MIN_TARGET_US,
            spread: Spread::default(),
            request_us: 0,
            grown: false,
            provisional_us: 0,
            last_fill: None,
            started_at: None,
            epoch: Instant::now(),
            window_start: Instant::now(),
            window_min_us: u64::MAX,
            last_underrun: Instant::now(),
            scratch: Vec::new(),
            counts: Counts::default(),
            delays: VecDeque::new(),
            sorted: Vec::with_capacity(DELAYS_KEPT),
            delay_p50: 0.0,
            delay_p95: 0.0,
            last_log: Instant::now(),
            arrived: Vec::new(),
            tap: tap::Tap::from_env(),
            low_latency: false,
        })
    }

    /// Switches between normal and low-latency (Games) jitter bounds.
    pub fn set_low_latency(&mut self, on: bool) {
        if self.low_latency == on {
            return;
        }
        self.low_latency = on;
        self.floor_us = self.floor_us.min(self.max_target_us());
        self.spread.trim(self.spread_spells());
    }

    fn max_target_us(&self) -> u64 {
        if self.low_latency {
            LOW_LATENCY_MAX_TARGET_US
        } else {
            MAX_TARGET_US
        }
    }

    fn spread_spells(&self) -> usize {
        if self.low_latency {
            LOW_LATENCY_SPREAD_SPELLS
        } else {
            SPREAD_SPELLS
        }
    }

    fn max_excess_us(&self) -> u64 {
        if self.low_latency {
            LOW_LATENCY_MAX_EXCESS_US
        } else {
            MAX_EXCESS_US
        }
    }

    fn max_speed_change(&self) -> f64 {
        if self.low_latency {
            LOW_LATENCY_MAX_SPEED_CHANGE
        } else {
            MAX_SPEED_CHANGE
        }
    }

    fn calm_duration(&self) -> Duration {
        if self.low_latency {
            LOW_LATENCY_CALM
        } else {
            CALM
        }
    }

    /// Forgets the stream, for a new session.
    pub fn reset(&mut self) {
        self.waiting.clear();
        self.last_seq = None;
        self.next = None;
        self.out.clear();
        self.resampler = Resampler::new();
        self.stretch = 0;
        self.unproven = None;
        self.floor_us = MIN_TARGET_US;
        self.spread = Spread::default();
        self.request_us = 0;
        self.grown = false;
        self.provisional_us = 0;
        self.last_fill = None;
        self.started_at = None;
        let _ = self.decoder.reset();
    }

    fn frame_us(&self) -> u64 {
        self.frame as u64 * 1_000_000 / SAMPLE_RATE as u64
    }

    /// The slack wanted now: what the link's spread asks for, or the
    /// floor underruns have grown, whichever is more.
    fn target_us(&self) -> u64 {
        self.spread
            .need_us()
            .max(self.floor_us)
            .clamp(MIN_TARGET_US, self.max_target_us())
    }

    /// Files a packet's frame, and the copy of the one before it, for a
    /// packet that arrived at `arrived`: what the link is measured by.
    pub fn push_at(&mut self, packet: &AudioPacket, arrived: Instant) {
        let frame = packet.frame_samples as usize;
        if frame != self.frame {
            if self.frame != 0 {
                self.reset();
            }
            self.frame = frame;
        }
        // Before the first start, and while playing: frames that come
        // after an outage stopped playback say nothing of the jitter.
        if self.started_at.is_none() || self.next.is_some() {
            let travel = arrived.saturating_duration_since(self.epoch).as_micros() as i64
                - packet.capture_us as i64;
            let spells = self.spread_spells();
            self.spread.note(travel, arrived, spells);
        }
        // Sequence numbers wrap; extend them so order is plain. The first
        // one starts high enough that the frame before it has a number.
        let seq = match self.last_seq {
            None => (1u64 << 32) + packet.seq as u64,
            Some(last) => {
                let step = packet.seq.wrapping_sub(last as u32) as i32;
                last.saturating_add_signed(step as i64)
            }
        };
        if self.last_seq.is_none_or(|last| seq > last) {
            self.last_seq = Some(seq);
        }
        let playable = |s: u64| self.next.is_none_or(|next| s >= next);
        if !playable(seq) {
            self.counts.late += 1;
            return;
        }
        self.waiting.insert(
            seq,
            Slot {
                opus: packet.frame.to_vec(),
                capture_us: packet.capture_us,
                copy: false,
            },
        );
        if let Some(prev) = packet.prev
            && playable(seq - 1)
            && !self.waiting.contains_key(&(seq - 1))
        {
            self.waiting.insert(
                seq - 1,
                Slot {
                    opus: prev.to_vec(),
                    capture_us: packet.capture_us.saturating_sub(self.frame_us()),
                    copy: true,
                },
            );
        }
        while self.waiting.len() > MAX_WAITING {
            self.waiting.pop_first();
        }
    }

    /// Fills `buf` with the next samples, silence where there are none.
    /// `ahead_us` is how much is already queued ahead of them, and `offset`
    /// the host clock less this one.
    pub fn fill(&mut self, buf: &mut [f32], ahead_us: u64, offset: i64) {
        self.fill_at(buf, ahead_us, offset, Instant::now());
    }

    /// [`Jitter::fill`], with the device asking at `now`.
    fn fill_at(&mut self, buf: &mut [f32], ahead_us: u64, offset: i64, now: Instant) {
        if self.frame == 0 {
            buf.fill(0.0);
            return;
        }
        self.scratch.resize(self.frame * CHANNELS, 0.0);

        // The device takes `request_us` at a time, so that much must be
        // here on every call; `target` is slack beyond it. Two periods or
        // more at once, or again too soon, as it starts, is the device
        // filling its own buffer.
        let request_us = buf.len() as u64 / CHANNELS as u64 * 1_000_000 / SAMPLE_RATE as u64;
        let device_ahead = self
            .started_at
            .is_some_and(|at| now.saturating_duration_since(at) < DEVICE_START)
            && self.request_us > 0
            && (request_us >= 2 * self.request_us
                || self.last_fill.is_some_and(|at| {
                    now.saturating_duration_since(at) < Duration::from_micros(self.request_us / 4)
                }));
        self.request_us = request_us;
        self.last_fill = Some(now);
        if self.next.is_some() {
            let slack_us = self.depth_us().saturating_sub(self.request_us);
            self.window_min_us = self.window_min_us.min(slack_us);
            if slack_us > self.target_us() + self.max_excess_us() {
                self.cut(slack_us - self.target_us());
            }
        }

        let frames = buf.len() / CHANNELS;
        let mut written = 0;
        loop {
            written += self
                .resampler
                .read(&mut self.out, &mut buf[written * CHANNELS..]);
            if written == frames || !self.decode(now, device_ahead, true) {
                break;
            }
        }

        // The first sample handed over now plays after `ahead_us`.
        if written > 0 && self.next.is_some() {
            let held_us =
                (self.resampler.ahead(&self.out) * 1e6 / SAMPLE_RATE as f64).max(0.0) as u64;
            let captured = self.out_end_us.saturating_sub(held_us) as i64;
            let now_host = now_micros() as i64 + offset;
            let delay = (now_host - captured) as f32 / 1000.0 + ahead_us as f32 / 1000.0;
            if self.delays.len() == DELAYS_KEPT {
                self.delays.pop_front();
            }
            self.delays.push_back(delay);
        }
        buf[written * CHANNELS..].fill(0.0);
        if let Some(tap) = &self.tap {
            tap.send(buf);
        }

        if self.window_start.elapsed() >= ADAPT_EVERY {
            self.adapt();
        }
        if self.last_log.elapsed() >= Duration::from_secs(10) {
            self.last_log = Instant::now();
            tracing::info!("{}", self.summary());
        }
    }

    /// What is buffered beyond what the device already holds: decoded and
    /// not yet read, and the frames waiting.
    fn depth_us(&self) -> u64 {
        let decoded = (self.resampler.ahead(&self.out) * 1e6 / SAMPLE_RATE as f64).max(0.0) as u64;
        decoded
            + match (self.next, self.waiting.last_key_value()) {
                (Some(next), Some((&last, _))) if last >= next => {
                    (last + 1 - next) * self.frame_us()
                }
                _ => 0,
            }
    }

    /// Decodes the next frame into `out`: the frame itself, its copy or
    /// FEC when it was lost, or (with `conceal`) Opus's concealment when
    /// it is late. Starts playing first when it is not. Returns whether
    /// anything was decoded.
    fn decode(&mut self, now: Instant, device_ahead: bool, conceal: bool) -> bool {
        if self.next.is_none() && !self.start() {
            return false;
        }
        self.started_at.get_or_insert(now);
        let Some(next) = self.next else { return false };
        let frame_us = self.frame_us();
        let opus: Option<(Vec<u8>, bool)>;
        if let Some(slot) = self.waiting.remove(&next) {
            self.counts.from_copy += slot.copy as u64;
            self.out_end_us = slot.capture_us + frame_us;
            self.stretch = 0;
            self.prove_underrun();
            self.next = Some(next + 1);
            opus = Some((slot.opus, false));
        } else if self.waiting.range(next + 1..).next().is_some() {
            // Lost: something later is here, so it is not coming.
            opus = self
                .waiting
                .get(&(next + 1))
                .map(|s| (s.opus.clone(), true));
            self.counts.lost += 1;
            self.out_end_us += frame_us;
            self.stretch = 0;
            self.prove_underrun();
            self.next = Some(next + 1);
        } else if !conceal {
            return false;
        } else {
            // Nothing after it yet: late, or the sound stopped.
            if self.stretch as u64 * frame_us >= MAX_STRETCH_US {
                self.next = None;
                self.unproven = None;
                self.counts.restarts += 1;
                return false;
            }
            if self.stretch == 0 && device_ahead {
                self.unproven = Some(true);
            } else if self.stretch == 0 {
                self.unproven = Some(false);
                let (first_grow, later_grow) = if self.low_latency {
                    (LOW_LATENCY_FIRST_GROW_US, LOW_LATENCY_GROW_US)
                } else {
                    (FIRST_GROW_US, GROW_US)
                };
                let grow = if self.grown { later_grow } else { first_grow };
                self.provisional_us = if self.grown {
                    0
                } else {
                    first_grow - later_grow
                };
                self.grown = true;
                self.floor_us = (self.floor_us + grow).min(self.max_target_us());
                self.last_underrun = Instant::now();
            }
            self.stretch += 1;
            self.counts.concealed += 1;
            opus = None;
        }
        // An empty packet asks Opus to conceal; with `fec` it rebuilds
        // the frame before the one given, from its in-band FEC if it
        // has any, and conceals it otherwise.
        let (data, fec) = opus
            .as_ref()
            .map_or((&[][..], false), |(d, f)| (&d[..], *f));
        let n = self
            .decoder
            .decode_float_to_slice(data, &mut self.scratch, fec)
            .unwrap_or(0);
        if n == 0 {
            self.scratch.fill(0.0);
        }
        let samples = if n == 0 { self.frame } else { n } * CHANNELS;
        self.resampler.push(&mut self.out, &self.scratch[..samples]);
        self.counts.frames += 1;
        true
    }

    /// A frame ended a stretch of concealment: the stream went on, so the
    /// stretch was an underrun.
    fn prove_underrun(&mut self) {
        if let Some(device) = self.unproven.take() {
            self.counts.underruns += 1;
            self.counts.device_underruns += device as u64;
        }
    }

    /// Starts playing, if enough is waiting. Returns whether it did.
    fn start(&mut self) -> bool {
        let (Some(&first), Some(&last)) = (self.waiting.keys().next(), self.waiting.keys().last())
        else {
            return false;
        };
        // The session's first start: as much slack as the link's first
        // 100 ms showed it needs.
        if self.started_at.is_none() && self.spread.watched() < OBSERVE {
            return false;
        }
        let frame_us = self.frame_us().max(1);
        let wanted = self.target_us() + self.request_us;
        if (last + 1 - first) * frame_us < wanted {
            return false;
        }
        // Keep the newest `target` worth; older frames would only add delay.
        let keep = wanted.div_ceil(frame_us).max(1);
        let start = (last + 1).saturating_sub(keep).max(first);
        self.waiting = self.waiting.split_off(&start);
        self.next = Some(start);
        self.stretch = 0;
        self.resampler.restart(&mut self.out);
        self.window_start = Instant::now();
        self.window_min_us = u64::MAX;
        true
    }

    /// Takes about `excess_us` of sound out of what waits, by a crossfade
    /// (`Resampler::cut`), decoding what waits as far as that needs.
    fn cut(&mut self, excess_us: u64) {
        let want = (excess_us * SAMPLE_RATE as u64 / 1_000_000) as usize;
        // The cut, a crossfade, and a little to search for the best place.
        let needed = (want + SAMPLE_RATE as usize / 50) as f64;
        while self.resampler.ahead(&self.out) < needed && self.decode(Instant::now(), false, false)
        {
        }
        let taken = self.resampler.cut(&mut self.out, want);
        self.counts.skipped += (taken / self.frame.max(1)) as u64;
    }

    /// Every `ADAPT_EVERY`: speed up or slow down a little to bring the buffer
    /// back to `target`, and lower the floor after a calm spell.
    fn adapt(&mut self) {
        self.sorted.clear();
        self.sorted.extend(&self.delays);
        self.sorted.sort_unstable_by(f32::total_cmp);
        let at = |q: f32| {
            self.sorted
                .get(((self.sorted.len() as f32 - 1.0) * q).round() as usize)
                .copied()
                .unwrap_or(0.0)
        };
        (self.delay_p50, self.delay_p95) = (at(0.5), at(0.95));
        let least = self.window_min_us;
        self.window_start = Instant::now();
        self.window_min_us = u64::MAX;
        if least == u64::MAX {
            self.resampler.wanted = 1.0;
            return;
        }
        // Work off the difference over about five seconds, a few samples
        // in a thousand at most: below what an ear notices in pitch, and
        // far more than any two clocks drift apart.
        let target = self.target_us();
        let excess = least as i64 - target as i64;
        let max_speed = self.max_speed_change();
        self.resampler.wanted = if excess.abs() < DEADBAND_US {
            1.0
        } else {
            1.0 + (excess as f64 / 5e6).clamp(-max_speed, max_speed)
        };
        tracing::debug!(
            "sound buffer: least {} us, target {} us, speed {}",
            least,
            target,
            self.resampler.wanted
        );
        if self.last_underrun.elapsed() >= self.calm_duration() && self.floor_us > MIN_TARGET_US {
            let shrink = ((self.floor_us - MIN_TARGET_US) / SHRINK_SHARE).max(SHRINK_US)
                + std::mem::take(&mut self.provisional_us);
            self.floor_us = self.floor_us.saturating_sub(shrink).max(MIN_TARGET_US);
            self.last_underrun = Instant::now();
        }
    }

    /// How sound went, in a line for the log: the delay as of the last
    /// adaptation, two seconds ago at most.
    pub fn summary(&self) -> String {
        let c = &self.counts;
        if c.frames == 0 {
            return "sound: nothing played this session".to_owned();
        }
        format!(
            "sound: delay p50 {:.1} ms, p95 {:.1} ms (buffer target {} ms); {} frames played, \
             {} rebuilt from the copy, {} lost (FEC or concealed), {} concealed while late, \
             {} arrived too late, {} cut, {} underruns ({} the device's), {} restarts",
            self.delay_p50,
            self.delay_p95,
            self.target_us() / 1000,
            c.frames,
            c.from_copy,
            c.lost,
            c.concealed,
            c.late,
            c.skipped,
            c.underruns,
            c.device_underruns,
            c.restarts
        )
    }
}

/// What the network has for a [`Jitter`], until the device's thread
/// takes it ([`Jitter::take`]).
///
/// A buffer is filled from the device's thread, which decodes Opus as it
/// goes, and fed from the thread a session's connection runs on, which
/// must wait for nothing. So the two do not share the buffer: the
/// network leaves each packet here, holding this lock for as long as
/// that takes, and the device's thread takes them all at once before it
/// fills.
#[derive(Default)]
pub struct Inbox(Mutex<Vec<Arrived>>);

/// Packets an [`Inbox`] keeps for a device that is not taking them
/// (about five seconds of sound): past that it starts again.
const MAX_ARRIVED: usize = 512;

enum Arrived {
    /// A new session: forget the stream.
    Reset,
    Packet {
        arrived: Instant,
        frame_samples: u16,
        seq: u32,
        capture_us: u64,
        frame: Vec<u8>,
        prev: Option<Vec<u8>>,
    },
}

impl Inbox {
    fn leave(&self, arrived: Arrived) {
        let mut waiting = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if waiting.len() >= MAX_ARRIVED {
            waiting.clear();
        }
        waiting.push(arrived);
    }

    /// One packet from the network.
    pub fn push(&self, packet: &AudioPacket) {
        self.leave(Arrived::Packet {
            arrived: Instant::now(),
            frame_samples: packet.frame_samples,
            seq: packet.seq,
            capture_us: packet.capture_us,
            frame: packet.frame.to_vec(),
            prev: packet.prev.map(<[u8]>::to_vec),
        });
    }

    /// A new session begins: what the buffer holds of the last is
    /// forgotten when it next takes from here.
    pub fn reset(&self) {
        self.leave(Arrived::Reset);
    }
}

impl Jitter {
    /// Files everything `inbox` holds, in the order it arrived. Called
    /// by the device's thread before [`Jitter::fill`].
    pub fn take(&mut self, inbox: &Inbox) {
        // Swapped for the list emptied last time, so the lock is held
        // for no longer than that and nothing is allocated here.
        let mut arrived = std::mem::take(&mut self.arrived);
        std::mem::swap(
            &mut arrived,
            &mut *inbox.0.lock().unwrap_or_else(|e| e.into_inner()),
        );
        for one in arrived.drain(..) {
            match one {
                Arrived::Reset => self.reset(),
                Arrived::Packet {
                    arrived,
                    frame_samples,
                    seq,
                    capture_us,
                    frame,
                    prev,
                } => self.push_at(
                    &AudioPacket {
                        frame_samples,
                        seq,
                        capture_us,
                        frame: &frame,
                        prev: prev.as_deref(),
                    },
                    arrived,
                ),
            }
        }
        self.arrived = arrived;
    }

    /// The counts so far.
    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// Capture to playback, in milliseconds: median of the recent frames
    /// as of the last adaptation, or 0 before any were played.
    pub fn delay_p50_ms(&self) -> f32 {
        self.delay_p50
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opusic_c::{Application, Encoder};

    /// A host sending 5 ms frames of a quiet tone, and a device playing
    /// them, on a clock of the test's own.
    struct Sim {
        j: Jitter,
        encoder: Encoder,
        seq: u32,
        /// Milliseconds since the start; the host's clock matches it.
        now: u64,
        start: Instant,
        /// How late each frame arrives, in turn, in milliseconds.
        late: Vec<u64>,
        /// Frames made but not yet arrived: sequence, arrival, packet.
        sent: VecDeque<(u32, u64, Vec<u8>)>,
        last_arrival: u64,
    }

    impl Sim {
        fn new(late: Vec<u64>) -> Self {
            let encoder = Encoder::new(Channels::Stereo, SampleRate::Hz48000, Application::Audio)
                .expect("encoder");
            Self {
                j: Jitter::new().unwrap(),
                encoder,
                seq: 0,
                now: 0,
                start: Instant::now(),
                late,
                sent: VecDeque::new(),
                last_arrival: 0,
            }
        }

        /// The host makes a frame now; it arrives after its lateness, and
        /// never before the one sent before it.
        fn send(&mut self) {
            let pcm: Vec<f32> = (0..240 * CHANNELS)
                .map(|i| ((i as f32) * 0.05).sin() * 0.01)
                .collect();
            let mut out = vec![0u8; 1500];
            let n = self
                .encoder
                .encode_float_to_slice(&pcm, &mut out)
                .expect("encode");
            out.truncate(n);
            let late = self
                .late
                .get(self.seq as usize % self.late.len().max(1))
                .copied()
                .unwrap_or(0);
            self.seq += 1;
            let arrival = (self.now + late).max(self.last_arrival);
            self.last_arrival = arrival;
            self.sent.push_back((self.seq, arrival, out));
        }

        /// Delivers what has arrived by now.
        fn deliver(&mut self) {
            while self.sent.front().is_some_and(|(_, at, _)| *at <= self.now) {
                let (seq, at, frame) = self.sent.pop_front().unwrap();
                let packet = AudioPacket {
                    frame_samples: 240,
                    seq,
                    capture_us: self.j.epoch.duration_since(self.start).as_micros() as u64
                        + seq as u64 * 5_000,
                    frame: &frame,
                    prev: None,
                };
                self.j
                    .push_at(&packet, self.start + Duration::from_millis(at));
            }
        }

        /// 10 ms pass: the host sends two frames, and the device asks for
        /// `ask` ms (none for 0) at the end of them.
        fn tick(&mut self, ask: u64) {
            for _ in 0..2 {
                self.send();
                self.now += 5;
                self.deliver();
            }
            if ask > 0 {
                self.ask(ask, 0);
            }
        }

        /// The device asks for `ms` worth, `after` ms from now.
        fn ask(&mut self, ms: u64, after: u64) {
            self.now += after;
            self.deliver();
            let mut buf = vec![0.0; 48 * ms as usize * CHANNELS];
            let at = self.start + Duration::from_millis(self.now);
            self.j.fill_at(&mut buf, 0, 0, at);
        }

        /// The host stops sending for `ms`, while the device asks on.
        fn stall(&mut self, ms: u64) {
            for _ in 0..ms / 10 {
                self.now += 10;
                self.ask(10, 0);
            }
            // What it held back arrives at once.
            for _ in 0..ms / 5 {
                self.send();
            }
            self.deliver();
        }
    }

    /// Two seconds of a steady link, playing.
    fn playing(late: Vec<u64>) -> Sim {
        let mut sim = Sim::new(late);
        for _ in 0..200 {
            sim.tick(10);
        }
        assert!(sim.j.next.is_some(), "playing");
        assert_eq!(sim.j.counts.underruns, 0);
        sim
    }

    /// A clean link starts with the least slack; a jittery one with as
    /// much as its first packets showed it needs, and no underrun.
    #[test]
    fn the_start_follows_the_link() {
        let clean = playing(vec![0]);
        assert_eq!(clean.j.target_us(), MIN_TARGET_US);
        let jittery = playing(vec![0, 12, 3, 15, 7, 1, 14, 9]);
        assert!(
            jittery.j.target_us() >= 15_000 + SPREAD_MARGIN_US,
            "{}",
            jittery.j.target_us()
        );
        assert_eq!(jittery.j.counts.underruns, 0);
    }

    /// A link that stalls: the first stall is an underrun, and then
    /// `target` covers stalls that long, so the next is none. Nothing is
    /// lost, only late.
    #[test]
    fn a_stalled_link_is_covered_after_its_first_stall() {
        let mut sim = playing(vec![0]);
        sim.stall(60);
        for _ in 0..20 {
            sim.tick(10);
        }
        assert_eq!(sim.j.counts.underruns, 1);
        assert_eq!(sim.j.counts.lost, 0);
        assert!(sim.j.target_us() >= 60_000, "{}", sim.j.target_us());
        for _ in 0..300 {
            sim.tick(10);
        }
        sim.stall(60);
        for _ in 0..20 {
            sim.tick(10);
        }
        assert_eq!(sim.j.counts.underruns, 1);
        assert_eq!(sim.j.counts.device_underruns, 0);
    }

    /// A lost frame, with a later one here, is rebuilt or concealed: no
    /// underrun, and `target` stays where it was.
    #[test]
    fn a_lost_frame_does_not_grow_target() {
        let mut sim = playing(vec![0]);
        sim.send();
        sim.sent.pop_back();
        for _ in 0..20 {
            sim.tick(10);
        }
        assert_eq!(sim.j.counts.lost, 1);
        assert_eq!(sim.j.counts.underruns, 0);
        assert_eq!(sim.j.target_us(), MIN_TARGET_US);
    }

    /// A device filling its own buffer as it starts, asking for three
    /// periods twice in a moment, runs the buffer dry: that is concealed,
    /// but says nothing of the link, so `target` stays. Later, the same
    /// from a device catching up is jitter like any other.
    #[test]
    fn a_device_filling_its_buffer_as_it_starts_does_not_grow_target() {
        let mut sim = Sim::new(vec![0]);
        while sim.j.next.is_none() {
            sim.tick(10);
        }
        sim.ask(30, 0);
        sim.ask(30, 0);
        assert_eq!(sim.j.target_us(), MIN_TARGET_US);
        for _ in 0..200 {
            sim.tick(10);
        }
        assert_eq!(sim.j.counts.underruns, 1);
        assert_eq!(sim.j.counts.device_underruns, 1);
        assert_eq!(sim.j.target_us(), MIN_TARGET_US);
        sim.ask(30, 0);
        sim.ask(30, 0);
        sim.tick(10);
        assert_eq!(sim.j.counts.device_underruns, 1);
        assert_eq!(sim.j.counts.underruns, 2);
        assert!(sim.j.target_us() > MIN_TARGET_US);
    }

    /// The stream ending is no underrun: the device asks on until it is
    /// closed, and playback stops when nothing more comes.
    #[test]
    fn a_stream_that_ends_is_no_underrun() {
        let mut sim = playing(vec![0]);
        for _ in 0..20 {
            sim.now += 10;
            sim.ask(10, 0);
        }
        assert!(sim.j.next.is_none(), "stopped");
        assert_eq!(sim.j.counts.underruns, 0);
        assert_eq!(sim.j.counts.restarts, 1);
    }

    /// Low-latency (Games) mode caps the jitter target at 50 ms even after a
    /// large stall and forgets the spike after 10 s instead of 30 s.
    #[test]
    fn low_latency_caps_target_and_recovers_faster() {
        let mut sim = playing(vec![0]);
        sim.j.set_low_latency(true);
        sim.stall(90);
        for _ in 0..20 {
            sim.tick(10);
        }
        assert_eq!(sim.j.target_us(), LOW_LATENCY_MAX_TARGET_US);
        // After 12 seconds of calm delivery (> 5 spells of 2 s), the spike
        // ages out of the spread window.
        for _ in 0..1200 {
            sim.tick(10);
        }
        assert!(
            sim.j.target_us() < LOW_LATENCY_MAX_TARGET_US,
            "target should recover below cap, got {}",
            sim.j.target_us()
        );
    }
}
