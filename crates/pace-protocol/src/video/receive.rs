//! The receiving side: reassembling frames from datagrams, rebuilding lost
//! ones from parity, and deciding when to ask again or give up.

use super::*;

/// A frame put back together: what its datagrams said, and its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub meta: FrameMeta,
    pub data: Vec<u8>,
}

/// What the reassembler hands on.
#[derive(Debug, PartialEq, Eq)]
pub enum Assembled {
    /// A whole frame the decoder can take, in order.
    Frame(Frame),
    /// Nothing can be decoded until the next keyframe, so the caller should
    /// ask the host for one. Repeats while the stream stays broken; the
    /// caller limits how often it asks.
    NeedKeyframe,
    /// Fragments to ask the host for again.
    Resend(ResendRequest),
    /// A frame was given up on: send the host this, now. Repeated, every
    /// [`Timing::recover_again`], until a frame that answers it arrives.
    Recover(RecoveryRequest),
}

/// What recovery did, since the reassembler was made.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryStats {
    /// Frames completed by rebuilding lost fragments from parity.
    pub frames_rebuilt: u64,
    /// Fragments that arrived after being asked for again.
    pub fragments_resent: u64,
    /// Resend requests made.
    pub resend_requests: u64,
    /// Frames that could not be recovered in time, each ending in a
    /// recovery request (or a keyframe request, before the first keyframe).
    pub frames_given_up: u64,
    /// Times the chain started again at a recovery frame, with the
    /// pictures this viewer had, rather than at a keyframe.
    pub recovered: u64,
}

/// What recovery waits on. Both change during a session, so the caller
/// refreshes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// Smoothed round-trip time.
    pub rtt: Duration,
    /// Shortest time between two frames: one over the frame-rate cap.
    pub frame_interval: Duration,
}

/// Rounds of resend requests for one frame before giving up on it. The
/// second round covers a lost request or a lost resend; after that a
/// keyframe, which costs about one round trip and one frame, is the
/// better bet than holding the picture longer.
pub const RESEND_ROUNDS: u8 = 2;

/// The finest timer worth setting. RFC 9002 (section 6.1.2) uses the same
/// floor for the same reason: timers and scheduling are not more precise.
pub const TIMER_GRANULARITY: Duration = Duration::from_millis(1);

impl Timing {
    /// How long a hole may be reordering rather than loss, after the frame
    /// should have been whole: an eighth of a round trip, as QUIC's own
    /// loss detection allows (RFC 9002 section 6.1.2), and no less than
    /// the timer granularity.
    pub fn reorder_window(&self) -> Duration {
        (self.rtt / 8).max(TIMER_GRANULARITY)
    }

    /// How long a resend may take before it is presumed lost. The host
    /// serves resends ahead of anything else it is sending, so this is one
    /// round trip plus the reorder window.
    pub fn resend_timeout(&self) -> Duration {
        self.rtt + self.reorder_window()
    }

    /// From noticing a loss to giving up on the frame: the reorder window,
    /// then [`RESEND_ROUNDS`] requests that each get a resend timeout to be
    /// answered (one, while the present comes first:
    /// [`Reassembler::set_present_first`]). Frames after it are held this
    /// long at most, plus the frame interval it can take to notice a loss
    /// when nothing follows the frame.
    /// Each step counts from when it actually ran, so a timer that fires
    /// late never costs a request round.
    pub fn give_up_after(&self) -> Duration {
        self.reorder_window() + self.resend_timeout() * RESEND_ROUNDS as u32
    }

    /// How often a recovery request goes again while nothing answers it:
    /// a quarter of a round trip, at least [`RECOVER_AGAIN_LEAST`]. Each is
    /// eight bytes, the host takes the ones that cross after its answer
    /// for what they are, and the first to cross after an outage is how
    /// the host learns of the loss.
    pub fn recover_again(&self) -> Duration {
        (self.rtt / 4).max(RECOVER_AGAIN_LEAST)
    }
}

/// Frames lost whole, at a loss's first resend round, from which a viewer
/// also asks for a recovery frame at once (flagged resending).
pub const HEDGE_LOST_WHOLE: usize = 2;

/// Rounds of resend requests for one frame while the present comes first
/// ([`Reassembler::set_present_first`]): a recovery frame was asked for
/// beside the first, so a second round would only hold the picture a
/// round trip longer for a frame the answer skips.
pub const PRESENT_FIRST_ROUNDS: u8 = 1;

/// A resend that takes more than this many frame intervals to come puts
/// the present first, for a viewer that asked for it: sooner than that,
/// the frame sent again is whole before the picture is seen to stop.
pub const PRESENT_FIRST_FRAMES: u32 = 2;

/// The shortest wait between two copies of a recovery request.
pub const RECOVER_AGAIN_LEAST: Duration = Duration::from_millis(10);

/// How long a viewer waits for a recovery frame before it also asks for a
/// keyframe on the control stream, in case the host never answers.
pub const RECOVER_PATIENCE: Duration = Duration::from_secs(1);

pub(super) struct Partial {
    pub(super) meta: FrameMeta,
    /// False for a frame known only because a later one arrived.
    known: bool,
    pub(super) count: usize,
    pub(super) parity: usize,
    pub(super) chunk: usize,
    pub(super) frame_len: usize,
    pub(super) have: Vec<bool>,
    pub(super) asked: Vec<bool>,
    data_have: usize,
    parity_have: usize,
    /// `count * chunk` bytes, so the last shard's padding is already zero.
    pub(super) data: Vec<u8>,
    parity_data: Vec<u8>,
    complete: bool,
    last_arrival: Instant,
    /// The longest wait between two of this frame's fragments so far. A
    /// frame cut into many datagrams on a slow path arrives over many
    /// frame intervals, paced in bursts, and a pause like those already
    /// seen is not the end of its sending.
    longest_gap: Duration,
    /// When the frame should have been whole and was not.
    noticed: Option<Instant>,
    asked_at: Option<Instant>,
    pub(super) rounds: u8,
    /// The host is done sending it: its last fragment arrived, or a later
    /// frame did. Whatever of it arrives after is sent again or late, and
    /// says nothing of how long its sending takes.
    pub(super) over: bool,
}

impl Partial {
    /// A frame of `stream` known only because a later one arrived: its
    /// sending is over.
    fn placeholder(stream: u16, frame: u32, now: Instant) -> Self {
        Self {
            meta: FrameMeta {
                stream,
                frame,
                keyframe: false,
                reduced: false,
                format: Format::H264_420,
                capture_us: 0,
                host_us: 0,
                recovers_from: None,
            },
            known: false,
            count: 0,
            parity: 0,
            chunk: 0,
            frame_len: 0,
            have: Vec::new(),
            asked: Vec::new(),
            data_have: 0,
            parity_have: 0,
            data: Vec::new(),
            parity_data: Vec::new(),
            complete: false,
            last_arrival: now,
            longest_gap: Duration::ZERO,
            noticed: Some(now),
            asked_at: None,
            rounds: 0,
            over: true,
        }
    }

    fn learn(&mut self, h: &Header, spare: &mut Spare) {
        let total = h.count + h.parity;
        self.meta = h.meta;
        self.known = true;
        self.count = h.count;
        self.parity = h.parity;
        self.chunk = h.chunk;
        self.frame_len = h.frame_len;
        self.have = spare.flags(total);
        // A request made before anything arrived asked for every piece.
        self.asked = spare.flags(total);
        if self.asked_at.is_some() {
            self.asked[..h.count].fill(true);
        }
        self.data = spare.bytes(h.count * h.chunk);
    }

    fn fits(&self, h: &Header) -> bool {
        self.count == h.count
            && self.parity == h.parity
            && self.chunk == h.chunk
            && self.frame_len == h.frame_len
            && self.meta.format == h.meta.format
            && self.meta.recovers_from == h.meta.recovers_from
    }

    /// How long nothing more must arrive before the frame's sending is
    /// taken to be over: a frame interval, or twice the longest pause
    /// between its fragments so far, up to a round trip.
    fn quiet(&self, timing: &Timing) -> Duration {
        timing
            .frame_interval
            .max((self.longest_gap * 2).min(timing.rtt))
    }

    /// When this frame next needs attention, if it is incomplete.
    fn deadline(&self, timing: &Timing) -> Option<Instant> {
        if self.complete {
            return None;
        }
        Some(match (self.noticed, self.asked_at) {
            (None, _) => self.last_arrival + self.quiet(timing),
            (Some(noticed), None) => noticed + timing.reorder_window(),
            // The next round, or giving up once the rounds are spent.
            (Some(_), Some(asked)) => asked + timing.resend_timeout(),
        })
    }
}

/// The buffers of frames done with, for the frames after them: without
/// these, each frame made three or four of its own and let them go a
/// moment later, sixty to a hundred and twenty times a second. A frame
/// delivered takes its data with it; the rest stays.
#[derive(Default)]
pub(super) struct Spare {
    pub(super) flags: Vec<Vec<bool>>,
    pub(super) bytes: Vec<Vec<u8>>,
}

impl Spare {
    /// More than a frame or two needs only after a loss or an outage.
    const MOST: usize = 8;

    /// `len` flags, all false.
    pub(super) fn flags(&mut self, len: usize) -> Vec<bool> {
        let mut v = self.flags.pop().unwrap_or_default();
        v.clear();
        v.resize(len, false);
        v
    }

    /// `len` bytes, reusing any existing initialized capacity without
    /// zeroing the whole buffer; the last data shard's trailing padding is
    /// zeroed when it arrives (`Reassembler::push`).
    pub(super) fn bytes(&mut self, len: usize) -> Vec<u8> {
        let mut v = self.bytes.pop().unwrap_or_default();
        if v.len() < len {
            v.resize(len, 0);
        } else {
            v.truncate(len);
        }
        v
    }

    fn keep_flags(&mut self, v: Vec<bool>) {
        if v.capacity() > 0 && self.flags.len() < Self::MOST {
            self.flags.push(v);
        }
    }

    fn keep_bytes(&mut self, v: Vec<u8>) {
        if v.capacity() > 0 && self.bytes.len() < Self::MOST {
            self.bytes.push(v);
        }
    }

    /// What a frame dropped or delivered leaves.
    pub(super) fn keep(&mut self, p: Partial) {
        self.keep_flags(p.have);
        self.keep_flags(p.asked);
        self.keep_bytes(p.parity_data);
        self.keep_bytes(p.data);
    }
}

/// Frames held at once: incomplete ones, and whole ones waiting on an
/// earlier frame. Past this the stream is given up on. At 120 fps this is
/// half a second, more than [`Timing::give_up_after`] on any link worth
/// streaming over.
pub(super) const MAX_PARTIAL: usize = 64;

/// What the chain waits for before anything more is delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Waiting {
    /// Nothing: frames go to the decoder in order.
    No,
    /// A keyframe: the session's first, or the first of a stream it was
    /// moved to.
    Keyframe,
    /// A frame that answers a recovery request: a recovery frame that
    /// skips everything from `from` on, or a keyframe. `asked` is when the
    /// request last went, `since` when the frame was given up on.
    Recovery {
        from: u32,
        since: Instant,
        asked: Instant,
    },
}

/// Rebuilds frames from datagrams and guards the decoder's reference chain.
///
/// Frames are delivered strictly in order. A frame missing fragments is
/// rebuilt from parity when enough arrived; otherwise the missing ones are
/// asked for again ([`Assembled::Resend`]) and the frames after it are held
/// until it completes. Without loss nothing is held: each frame is handed
/// over the moment its last data fragment arrives. When recovery fails
/// within [`Timing::give_up_after`], everything up to a frame that can
/// start the chain again is dropped, and [`Assembled::Recover`] asks for
/// one: a recovery frame that refers only to frames already delivered, or
/// a keyframe. A recovery frame that skips the frames a viewer lacks ends
/// a wait for them as a keyframe does.
///
/// One stream is followed at a time. When the host moves the viewer to
/// its other stream (a datagram of that stream, captured later than
/// anything seen of this one), what is held of the stream it left is
/// dropped and the chain starts again at the new stream's keyframe; late
/// datagrams of the stream it left are ignored from then on.
///
/// Time is passed in, so the logic runs the same under test as live.
pub struct Reassembler {
    /// The stream followed.
    pub(super) stream: u16,
    /// The latest capture time among the frames seen of it, Unix micros.
    newest_us: u64,
    /// Ordered oldest first, by frame number allowing for wrap.
    pub(super) partial: Vec<Partial>,
    /// The frame to deliver next; meaningless while waiting for a keyframe.
    pub(super) next: Option<u32>,
    /// The newest frame number seen.
    pub(super) newest: Option<u32>,
    pub(super) waiting: Waiting,
    /// The frame a recovery request flagged resending last named: one is
    /// sent once a loss.
    hedged: Option<u32>,
    /// Whether the decoder takes an H.264 recovery frame, whose
    /// `frame_num` skips the frames it lacks
    /// ([`Reassembler::set_h264_recovery`]).
    pub(super) h264_recovery: bool,
    /// The viewer would rather see the present than every frame
    /// ([`Reassembler::set_present_first`]).
    present_first: bool,
    /// The followed stream's codec, as its latest datagram said.
    pub(super) codec: Option<Codec>,
    pub(super) timing: Timing,
    pub(super) decoder: Option<ReedSolomonDecoder>,
    pub(super) out: VecDeque<Assembled>,
    pub(super) stats: RecoveryStats,
    pub(super) spare: Spare,
}

impl Reassembler {
    /// A reassembler that waits and asks again as `timing` says.
    pub fn new(timing: Timing) -> Self {
        Self {
            stream: STREAM_MAIN,
            newest_us: 0,
            partial: Vec::new(),
            next: None,
            newest: None,
            waiting: Waiting::Keyframe,
            hedged: None,
            h264_recovery: false,
            present_first: false,
            codec: None,
            timing,
            decoder: None,
            out: VecDeque::new(),
            stats: RecoveryStats::default(),
            spare: Spare::default(),
        }
    }

    /// Lets go of the first `upto` frames held, keeping their buffers.
    fn forget(&mut self, upto: usize) {
        let spare = &mut self.spare;
        for p in self.partial.drain(..upto) {
            spare.keep(p);
        }
    }

    /// Lets go of every frame held, keeping their buffers.
    fn forget_all(&mut self) {
        self.forget(self.partial.len());
    }

    /// Waits and asks again as `timing` says from now on: the link's round
    /// trip changed.
    pub fn set_timing(&mut self, timing: Timing) {
        self.timing = timing;
    }

    /// Whether this viewer's decoder takes an H.264 recovery frame, as its
    /// `Hello::h264_recovery` says: one that refers back past the frames
    /// it lacks, so that the stream's `frame_num` skips them. Without it,
    /// which is the default, an H.264 recovery frame starts no chain again
    /// (only a keyframe does), and no recovery request flagged resending
    /// is sent for an H.264 stream, since its host answers it with
    /// nothing. HEVC and AV1 recovery frames are taken either way.
    pub fn set_h264_recovery(&mut self, takes: bool) {
        self.h264_recovery = takes;
    }

    /// Whether this viewer would rather see the present than every frame:
    /// a game, where a picture shown late is worth less than the next one
    /// (a picture preset that gives up the picture's size before its
    /// frame rate). Off, which is the default, a frame that parity cannot
    /// rebuild is asked for again in [`RESEND_ROUNDS`] rounds, and frames
    /// after it are held up to [`Timing::give_up_after`]: nothing is
    /// skipped, and what is shown after a loss is up to two round trips
    /// old. On, and only where a resend takes longer than
    /// [`PRESENT_FIRST_FRAMES`] frames to come, the first round also asks
    /// for a recovery frame (flagged resending), from any loss, and is the
    /// only round: a host that can make one sends it in place of the
    /// resends, and the next picture shown is the present, about a round
    /// trip and a frame after the loss. A host that cannot goes on
    /// resending, and one round that fails ends in a keyframe. On a short
    /// path nothing changes: a resend is back before the next frame or
    /// two, and skips nothing.
    pub fn set_present_first(&mut self, present_first: bool) {
        self.present_first = present_first;
    }

    /// Whether a loss is answered now by asking for the present
    /// ([`Reassembler::set_present_first`]): asked for, a resend is slow
    /// to come, and this decoder takes the stream's recovery frames.
    fn present_first_now(&self) -> bool {
        self.present_first
            && self.timing.resend_timeout() > self.timing.frame_interval * PRESENT_FIRST_FRAMES
            && self.takes_recovery_frames()
    }

    /// Whether this decoder takes a recovery frame of the stream's codec
    /// in place of the frames it lacks.
    fn takes_recovery_frames(&self) -> bool {
        self.codec
            .is_none_or(|codec| codec != Codec::H264 || self.h264_recovery)
    }

    /// Whether a frame starts the chain again in place of every frame
    /// from `skips.from` on: [`RecoveryRequest::answered_by`], for a
    /// decoder that takes the frame's kind of recovery frame.
    pub(super) fn answers(&self, skips: &RecoveryRequest, meta: &FrameMeta) -> bool {
        answers(self.h264_recovery, skips, meta)
    }

    /// What it recovered and lost so far.
    pub fn stats(&self) -> RecoveryStats {
        self.stats
    }

    /// True while frames are being discarded until a keyframe arrives.
    pub fn waiting_for_keyframe(&self) -> bool {
        self.waiting == Waiting::Keyframe
    }

    /// The recovery request this viewer is waiting on an answer to, if it
    /// gave up on a frame and none has come.
    pub fn waiting_for_recovery(&self) -> Option<RecoveryRequest> {
        match self.waiting {
            Waiting::Recovery { from, .. } => Some(RecoveryRequest {
                stream: self.stream,
                from,
                resending: false,
            }),
            _ => None,
        }
    }

    /// Whether a frame starts the chain again in the present wait.
    fn starts_again(&self, meta: &FrameMeta) -> bool {
        match self.waiting {
            Waiting::No => false,
            Waiting::Keyframe => meta.keyframe,
            Waiting::Recovery { from, .. } => self.answers(
                &RecoveryRequest {
                    stream: self.stream,
                    from,
                    resending: false,
                },
                meta,
            ),
        }
    }

    /// The stream being followed: the one the host last moved this viewer
    /// to.
    pub fn stream(&self) -> u16 {
        self.stream
    }

    /// Feeds one datagram that arrived at `now`; results come from
    /// [`Reassembler::poll`]. Malformed packets are ignored: datagrams are
    /// authenticated by QUIC, so garbage means a version mismatch, not an
    /// attack, and the session survives it.
    pub fn push(&mut self, pkt: &[u8], now: Instant) {
        let Some((h, payload)) = parse(pkt) else {
            return;
        };
        // A probe (no capture time) is no part of any frame: only the
        // receiver reports count it (`crate::report`).
        if h.meta.capture_us == 0 {
            return;
        }
        if h.meta.stream != self.stream {
            // Of the stream this viewer was moved off, late; or a probe,
            // which carries no capture time.
            if h.meta.capture_us <= self.newest_us {
                return;
            }
            // The host moved this viewer to its other stream, whose frames
            // are numbered apart: nothing held of the one it left is of
            // use, and the chain starts again at a keyframe.
            self.stream = h.meta.stream;
            self.forget_all();
            self.next = None;
            self.newest = None;
            self.waiting = Waiting::Keyframe;
            self.hedged = None;
        }
        self.newest_us = self.newest_us.max(h.meta.capture_us);
        self.codec = Some(h.meta.format.codec);
        let f = h.meta.frame;
        if self.waiting != Waiting::No {
            if !self.starts_again(&h.meta) {
                // The stream goes on without a picture to build on. Ask
                // again for a keyframe (the caller limits how often), once
                // per new frame; a recovery request goes again on its own
                // timer.
                if self.waiting == Waiting::Keyframe && self.newest.is_none_or(|n| is_before(n, f))
                {
                    self.newest = Some(f);
                    self.out.push_back(Assembled::NeedKeyframe);
                }
                return;
            }
            if self.next.is_some_and(|next| is_before(f, next)) {
                return;
            }
            // A keyframe, or a recovery frame that skips what this viewer
            // lacks, starts the chain again, even before it is whole: it
            // can be recovered like any other frame.
            if !h.meta.keyframe {
                self.stats.recovered += 1;
            }
            self.waiting = Waiting::No;
            self.next = Some(f);
            self.newest = Some(f);
            self.forget_all();
        }
        let next = self.next.expect("set whenever not waiting");
        if is_before(f, next) {
            return; // late copy of something delivered or given up on
        }

        // Frames between the newest seen and this one were lost whole.
        // Track them so they can be asked for, and notice the loss in every
        // earlier frame still missing pieces: its sending is over.
        if self.newest.is_none_or(|n| is_before(n, f)) {
            let from = self.newest.map_or(next, |n| n.wrapping_add(1));
            if f.wrapping_sub(from) as usize > MAX_PARTIAL {
                self.give_up(self.partial.len(), now);
                self.push(pkt, now);
                return;
            }
            for p in &mut self.partial {
                p.over = true;
                if !p.complete && p.noticed.is_none() {
                    p.noticed = Some(now);
                }
            }
            let mut g = from;
            while g != f {
                self.partial.push(Partial::placeholder(self.stream, g, now));
                g = g.wrapping_add(1);
            }
            self.newest = Some(f);
        }

        let at = match self
            .partial
            .iter()
            .rposition(|p| !is_before(f, p.meta.frame))
        {
            Some(i) if self.partial[i].meta.frame == f => i,
            pos => {
                let i = pos.map_or(0, |i| i + 1);
                let mut p = Partial::placeholder(self.stream, f, now);
                p.noticed = None;
                p.over = false;
                self.partial.insert(i, p);
                i
            }
        };
        let p = &mut self.partial[at];
        if !p.known {
            p.learn(&h, &mut self.spare);
        } else if p.complete || !p.fits(&h) || p.have[h.index] {
            return; // late parity, duplicate, or inconsistent
        }
        p.have[h.index] = true;
        // The pauses in its sending, while it is being sent: a resend
        // arrives a round trip after the frame went quiet, which is no
        // pause of the host's.
        if !p.over && p.data_have + p.parity_have > 0 {
            p.longest_gap = p
                .longest_gap
                .max(now.saturating_duration_since(p.last_arrival));
        }
        p.last_arrival = now;
        let last = h.index + 1 == p.count + p.parity;
        p.over |= last;
        if p.asked[h.index] {
            self.stats.fragments_resent += 1;
        }
        if h.index < p.count {
            let dst = &mut p.data[h.index * p.chunk..][..p.chunk];
            dst[..payload.len()].copy_from_slice(payload);
            if payload.len() < p.chunk {
                dst[payload.len()..].fill(0);
            }
            p.data_have += 1;
        } else {
            if p.parity_data.is_empty() {
                p.parity_data = self.spare.bytes(p.parity * p.chunk);
            }
            p.parity_data[(h.index - p.count) * p.chunk..][..p.chunk].copy_from_slice(payload);
            p.parity_have += 1;
        }

        if p.data_have == p.count {
            p.complete = true;
        } else if p.data_have + p.parity_have >= p.count {
            if rebuild(&mut self.decoder, p) {
                p.complete = true;
                self.stats.frames_rebuilt += 1;
            }
        } else if last && p.noticed.is_none() {
            // The last fragment the host sends arrived: the rest is lost.
            p.noticed = Some(now);
        }
        if p.complete {
            let parity = std::mem::take(&mut p.parity_data);
            self.spare.keep_bytes(parity);
            self.advance();
        }
        if self.partial.len() > MAX_PARTIAL {
            self.give_up(0, now);
        }
    }

    /// The next result already queued by [`Reassembler::push`], without
    /// scanning recovery timers. Call [`Reassembler::poll`] when the armed
    /// deadline passes.
    pub fn pop(&mut self) -> Option<Assembled> {
        self.out.pop_front()
    }

    /// The next result, after acting on any timer due at `now`. Call until
    /// it returns `None` after each push, and when
    /// [`Reassembler::next_deadline`] passes.
    pub fn poll(&mut self, now: Instant) -> Option<Assembled> {
        if self.out.is_empty() {
            self.on_timer(now);
        }
        self.out.pop_front()
    }

    /// When [`Reassembler::poll`] next has timed work to do.
    pub fn next_deadline(&self) -> Option<Instant> {
        let again = match self.waiting {
            Waiting::Recovery { asked, .. } => Some(asked + self.timing.recover_again()),
            _ => None,
        };
        self.partial
            .iter()
            .filter_map(|p| p.deadline(&self.timing))
            .chain(again)
            .min()
    }

    fn on_timer(&mut self, now: Instant) {
        let timing = self.timing;
        // A recovery request unanswered goes again; one unanswered for long
        // is backed by a keyframe request, in case the host never will.
        if let Waiting::Recovery { from, since, asked } = self.waiting
            && now >= asked + timing.recover_again()
        {
            self.waiting = Waiting::Recovery {
                from,
                since,
                asked: now,
            };
            self.out.push_back(Assembled::Recover(RecoveryRequest {
                stream: self.stream,
                from,
                resending: false,
            }));
            if now >= since + RECOVER_PATIENCE {
                self.out.push_back(Assembled::NeedKeyframe);
            }
        }
        // Frames lost whole: more than one is an outage or a long burst,
        // which a recovery frame mends sooner than resends do.
        let lost_whole = self
            .partial
            .iter()
            .filter(|p| !p.known && !p.complete)
            .count();
        let present_first = self.present_first_now();
        let rounds = if present_first {
            PRESENT_FIRST_ROUNDS
        } else {
            RESEND_ROUNDS
        };
        let mut hedge = false;
        let mut failed = None;
        // Where this round's requests begin: a recovery request it makes
        // goes ahead of them.
        let round = self.out.len();
        for (at, p) in self.partial.iter_mut().enumerate() {
            if p.complete {
                continue;
            }
            let quiet = p.quiet(&timing);
            if p.noticed.is_none() && now >= p.last_arrival + quiet {
                // Nothing more came for a whole frame interval, or for
                // longer than the frame's own pauses.
                p.noticed = Some(p.last_arrival + quiet);
            }
            match p.deadline(&timing) {
                Some(due) if now >= due && p.noticed.is_some() => {}
                _ => continue,
            }
            // Pieces arrived since the last request while the host may
            // still be sending the frame: it is still coming (a large one
            // on a slow path takes longer than the resend rounds), so its
            // rounds start over once it goes quiet again rather than being
            // spent while it arrives. Once its sending is over, what came
            // was sent again: a round that brought some of what it asked
            // for is a round spent, and the next asks for the rest a
            // resend timeout after it, not a round trip after that.
            if !p.over && p.asked_at.is_some_and(|asked| p.last_arrival > asked) {
                p.noticed = None;
                p.asked_at = None;
                p.rounds = 0;
                if now < p.last_arrival + quiet {
                    continue;
                }
                p.noticed = Some(p.last_arrival + quiet);
                if now < p.last_arrival + quiet + timing.reorder_window() {
                    continue;
                }
            }
            if p.rounds >= rounds {
                failed = Some(at);
                break;
            }
            // Ask for just enough to rebuild: the missing data fragments,
            // as many as parity cannot cover.
            let mut indices = Vec::new();
            if p.known {
                let need = p.count - (p.data_have + p.parity_have).min(p.count);
                if need <= ResendRequest::MAX_INDICES {
                    indices.extend(
                        (0..p.count)
                            .filter(|&i| !p.have[i])
                            .take(need)
                            .map(|i| i as u16),
                    );
                }
                let whole = indices.is_empty();
                for i in 0..p.count {
                    if whole && !p.have[i] {
                        p.asked[i] = true;
                    }
                }
                for &i in &indices {
                    p.asked[i as usize] = true;
                }
            }
            hedge |= p.rounds == 0 && (present_first || lost_whole >= HEDGE_LOST_WHOLE);
            p.asked_at = Some(now);
            p.rounds += 1;
            self.stats.resend_requests += 1;
            self.out.push_back(Assembled::Resend(ResendRequest {
                stream: p.meta.stream,
                frame: p.meta.frame,
                indices,
            }));
        }
        // Asked once a loss, as early as its first resend round, from the
        // first frame not yet delivered: what the decoder lacks. It goes
        // ahead of the resend requests, so a host that will answer it
        // learns so first and sends nothing the answer skips.
        if hedge
            && self.waiting == Waiting::No
            && self.takes_recovery_frames()
            && let Some(next) = self.next
            && self.hedged != Some(next)
        {
            self.hedged = Some(next);
            self.out.insert(
                round,
                Assembled::Recover(RecoveryRequest {
                    stream: self.stream,
                    from: next,
                    resending: true,
                }),
            );
        }
        if let Some(at) = failed {
            self.give_up(at, now);
        }
    }

    /// A frame [`Reassembler::poll`] handed over could not be passed on to
    /// the decoder (its queue was full): the decoder lacks it and every
    /// frame after it. Frames handed over after it are taken back, up to
    /// one that starts the chain again without it; failing that, the
    /// chain waits for a recovery frame that skips from it, or a keyframe,
    /// as if it had been given up on.
    pub fn not_taken(&mut self, meta: &FrameMeta, now: Instant) {
        if meta.stream != self.stream {
            return;
        }
        let skips = RecoveryRequest {
            stream: self.stream,
            from: meta.frame,
            resending: false,
        };
        let mut answered = false;
        let h264 = self.h264_recovery;
        self.out.retain(|a| match a {
            Assembled::Frame(f) if !answered => {
                answered = answers(h264, &skips, &f.meta);
                answered
            }
            _ => true,
        });
        if answered {
            return;
        }
        self.stats.frames_given_up += 1;
        match self.waiting {
            // Any keyframe answers.
            Waiting::Keyframe => {}
            Waiting::Recovery { from, since, .. } => {
                if is_before(meta.frame, from) {
                    self.waiting = Waiting::Recovery {
                        from: meta.frame,
                        since,
                        asked: now,
                    };
                    self.out.push_back(Assembled::Recover(skips));
                }
            }
            Waiting::No => match self
                .partial
                .iter()
                .position(|p| p.known && self.answers(&skips, &p.meta))
            {
                Some(k) => {
                    self.forget(k);
                    if !self.partial[0].meta.keyframe {
                        self.stats.recovered += 1;
                    }
                    self.next = Some(self.partial[0].meta.frame);
                    self.advance();
                }
                None => {
                    self.forget_all();
                    self.waiting = Waiting::Recovery {
                        from: meta.frame,
                        since: now,
                        asked: now,
                    };
                    self.out.push_back(Assembled::Recover(skips));
                }
            },
        }
    }

    /// Hands over every frame that can go, in order.
    fn advance(&mut self) {
        while self.waiting == Waiting::No {
            let next = self.next.expect("set whenever not waiting");
            let ready = match self.partial.first() {
                Some(p) if p.meta.frame == next && p.complete => 0,
                // Stuck behind an incomplete frame: a whole keyframe after
                // it makes the wait pointless, and so does a whole
                // recovery frame that skips every frame from it on.
                _ => {
                    let skips = RecoveryRequest {
                        stream: self.stream,
                        from: next,
                        resending: false,
                    };
                    match self
                        .partial
                        .iter()
                        .position(|p| p.complete && self.answers(&skips, &p.meta))
                    {
                        Some(i) => {
                            if !self.partial[i].meta.keyframe {
                                self.stats.recovered += 1;
                            }
                            i
                        }
                        None => return,
                    }
                }
            };
            self.forget(ready);
            let mut p = self.partial.remove(0);
            self.next = Some(p.meta.frame.wrapping_add(1));
            let mut data = std::mem::take(&mut p.data);
            data.truncate(p.frame_len);
            let meta = p.meta;
            self.spare.keep(p);
            self.out.push_back(Assembled::Frame(Frame { meta, data }));
        }
    }

    /// Recovery failed for the frame at `failed` in the held list: drop it,
    /// everything before it, and every frame after it that depends on it.
    /// The decoder has every frame before the first undelivered one, so a
    /// recovery frame that skips from there, or a keyframe, already on its
    /// way restarts the chain; otherwise ask for one.
    pub(super) fn give_up(&mut self, failed: usize, now: Instant) {
        self.stats.frames_given_up += 1;
        let from = self.next.expect("set whenever not waiting");
        let skips = RecoveryRequest {
            stream: self.stream,
            from,
            resending: false,
        };
        self.forget((failed + 1).min(self.partial.len()));
        match self
            .partial
            .iter()
            .position(|p| p.known && self.answers(&skips, &p.meta))
        {
            Some(k) => {
                self.forget(k);
                if !self.partial[0].meta.keyframe {
                    self.stats.recovered += 1;
                }
                self.next = Some(self.partial[0].meta.frame);
                self.advance();
            }
            None => {
                self.forget_all();
                self.waiting = Waiting::Recovery {
                    from,
                    since: now,
                    asked: now,
                };
                self.out.push_back(Assembled::Recover(skips));
            }
        }
    }
}

/// Rebuilds a frame's missing data fragments from the ones that arrived and
/// its parity. False if the decoder refuses, which only a malformed stream
/// causes; the frame then stays incomplete and is eventually given up on.
pub(super) fn rebuild(decoder: &mut Option<ReedSolomonDecoder>, p: &mut Partial) -> bool {
    let (count, parity, chunk) = (p.count, p.parity, p.chunk);
    let decoder = match decoder {
        Some(d) => match d.reset(count, parity, chunk) {
            Ok(()) => d,
            Err(_) => return false,
        },
        None => match ReedSolomonDecoder::new(count, parity, chunk) {
            Ok(d) => decoder.insert(d),
            Err(_) => return false,
        },
    };
    for i in (0..count).filter(|&i| p.have[i]) {
        if decoder
            .add_original_shard(i, &p.data[i * chunk..][..chunk])
            .is_err()
        {
            return false;
        }
    }
    for j in (0..parity).filter(|&j| p.have[count + j]) {
        if decoder
            .add_recovery_shard(j, &p.parity_data[j * chunk..][..chunk])
            .is_err()
        {
            return false;
        }
    }
    let Ok(result) = decoder.decode() else {
        return false;
    };
    for (i, shard) in result.restored_original_iter() {
        p.data[i * chunk..][..chunk].copy_from_slice(shard);
    }
    true
}
