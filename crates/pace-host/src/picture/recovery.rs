//! What the picture keeps to answer a loss: the frames sent lately, for
//! resends, and the state of each recovery a viewer asked for.

use super::*;

/// One encoded frame, cut into datagrams once for every viewer on its
/// rung (`meta.stream`).
pub struct Cut {
    pub meta: FrameMeta,
    /// How many of `packets` are data fragments; parity follows.
    pub count: usize,
    pub packets: Vec<Bytes>,
    /// The encoded frame's size, for statistics.
    pub len: usize,
    pub capture_ms: f32,
    pub encode_ms: f32,
    /// When it was cut and handed to the viewers' queues, Unix micros.
    pub ready_us: u64,
}

impl Cut {
    fn wire_bytes(&self) -> usize {
        self.packets.iter().map(Bytes::len).sum()
    }

    /// The rung it is a frame of.
    pub(super) fn rung(&self) -> u8 {
        self.meta.stream as u8
    }

    /// The datagrams a viewer whose share of the parity is `percent` of
    /// the data is sent: every data fragment, and the last of the parity
    /// fragments, as many as its share. The last, so that the last
    /// fragment the viewer receives is the frame's last, which is how it
    /// knows at once that the rest was lost
    /// (`pace_protocol::video::Reassembler`). Any of a frame's parity
    /// fragments rebuild as well as any other.
    pub fn share(&self, percent: u8) -> impl Iterator<Item = &Bytes> {
        let parity = self.packets.len() - self.count;
        let mine = pace_protocol::video::parity_count(self.count, percent).min(parity);
        self.packets[..self.count]
            .iter()
            .chain(&self.packets[self.packets.len() - mine..])
    }
}

/// One rung's frames sent lately, for its riders' resend requests. The
/// datagrams are the ones that were sent, shared and not copied.
pub(super) struct Store {
    pub(super) frames: VecDeque<Arc<Cut>>,
    pub(super) bytes: usize,
    /// Lists to cut the next frames into, from frames forgotten.
    pub(super) spare: Vec<Vec<Bytes>>,
}

impl Store {
    pub(super) fn new() -> Self {
        Self {
            frames: VecDeque::with_capacity(HISTORY_FRAMES + 1),
            bytes: 0,
            spare: Vec::new(),
        }
    }

    pub(super) fn take_buffer(&mut self) -> Vec<Bytes> {
        self.spare.pop().unwrap_or_default()
    }

    /// Remembers a frame, forgetting the oldest past either bound. The
    /// newest is always kept.
    pub(super) fn record(&mut self, cut: Arc<Cut>) {
        self.bytes += cut.wire_bytes();
        self.frames.push_back(cut);
        while self.frames.len() > 1
            && (self.frames.len() > HISTORY_FRAMES || self.bytes > HISTORY_BYTES)
        {
            let old = self.frames.pop_front().expect("more than one");
            self.bytes -= old.wire_bytes();
            // A viewer far behind may still hold it in its queue; then its
            // list goes with it.
            if let Ok(mut old) = Arc::try_unwrap(old)
                && self.spare.len() < 8
            {
                old.packets.clear();
                self.spare.push(old.packets);
            }
        }
    }

    /// The datagrams a request asks for that are still remembered, into
    /// `out` (cleared first).
    pub(super) fn lookup(&self, req: &ResendRequest, out: &mut Vec<Bytes>) {
        out.clear();
        let Some(sent) = self
            .frames
            .iter()
            .rev()
            .find(|s| s.meta.frame == req.frame && s.meta.stream == req.stream)
        else {
            return;
        };
        if req.indices.is_empty() {
            out.extend(sent.packets[..sent.count].iter().cloned());
        } else {
            out.extend(
                req.indices
                    .iter()
                    .filter_map(|&i| sent.packets.get(i as usize).cloned()),
            );
        }
    }
}

/// Keyframes between the encoder and one viewer. Each one queued for the
/// viewer is counted; its send task, once the last of the keyframe's
/// datagrams has left, gives it a round and a half trip (and 50 ms) to
/// reach the viewer and a request the viewer sent before seeing it to come
/// back.
#[derive(Default)]
pub struct KeyInFlight {
    /// Keyframes queued that the send task has not yet sent or dropped.
    pub(super) queued: AtomicU32,
    /// Until when the newest keyframe sent may still be on its way, Unix
    /// microseconds.
    until_us: AtomicU64,
}

impl KeyInFlight {
    pub(super) fn queued(&self) {
        self.queued.fetch_add(1, Ordering::Relaxed);
    }

    /// A keyframe was sent, with the path's round trip, or not sent. The
    /// wait is set before the count drops, and released with it: whoever
    /// sees the keyframe gone from the queue sees how long it may still
    /// be on its way, never a moment with neither.
    pub fn left(&self, rtt: Option<Duration>) {
        if let Some(rtt) = rtt {
            let wait = rtt * 3 / 2 + Duration::from_millis(50);
            self.until_us
                .store(now_micros() + wait.as_micros() as u64, Ordering::Relaxed);
        }
        let _ = self
            .queued
            .try_update(Ordering::Release, Ordering::Relaxed, |n| n.checked_sub(1));
    }

    pub fn on_the_way(&self) -> bool {
        self.queued.load(Ordering::Acquire) > 0
            || now_micros() < self.until_us.load(Ordering::Relaxed)
    }
}

/// How long a recovery request waits for the capture thread to answer it
/// before the same request is taken again: it answers within a frame, or
/// makes a keyframe that ends the wait (`Recovering::keyframe`).
pub(super) const RECOVER_ASK_US: u64 = 500_000;

/// Recovery frames between the encoder and one viewer that gave up on a
/// frame (`pace_protocol::video`, "Recovery"). The viewer repeats its
/// request until an answer arrives; this tells the copies sent before it
/// could have from a new loss, as `KeyInFlight` does for keyframes.
#[derive(Default)]
pub struct Recovering {
    /// While the viewer's request has had no frame queued for it that
    /// answers it: [`ASKED`], the frame it is from in the low bits, and
    /// [`KEY_IF_NOT`] unless it was flagged resending. And when it was
    /// taken, Unix micros.
    pub(super) asked: AtomicU64,
    pub(super) asked_us: AtomicU64,
    /// The newest answer queued for it: its frame number, with [`QUEUED`]
    /// until its send task has sent or dropped it. One is followed at a
    /// time, the newest, which answers the latest request: an older one
    /// that leaves after it says nothing of it. And the frame it skips
    /// from, and until when it may still be on its way once sent, Unix
    /// micros.
    pub(super) answer: AtomicU64,
    answered_from: AtomicU32,
    until_us: AtomicU64,
    /// While an answer the encoder is expected to make has not been queued
    /// yet: [`ASKED`] and the frame it skips from. Every frame from there
    /// on that is not itself an answer is stale for this viewer, which
    /// will skip it: it is neither queued, sent on, nor sent again. And
    /// when it began, Unix micros.
    superseding: AtomicU64,
    pub(super) superseding_us: AtomicU64,
}

/// A recovery request is waiting (`Recovering::asked`, the picture's).
pub(super) const ASKED: u64 = 1 << 32;
/// It was not flagged resending: a keyframe answers it where a recovery
/// frame cannot.
pub(super) const KEY_IF_NOT: u64 = 1 << 33;
/// The answer followed is queued, not yet sent or dropped
/// (`Recovering::answer`).
pub(super) const QUEUED: u64 = 1 << 32;

impl Recovering {
    /// Whether a request from `from` on is one already taken, or one a
    /// frame on its way answers. A request flagged resending covers only
    /// another such: the viewer's last word, after it, may need a
    /// keyframe.
    pub(super) fn covers(&self, from: u32, resending: bool) -> bool {
        let now = now_micros();
        // Each flag is read before its time, and released after it
        // (`asked`, `supersede`): a request seen is seen with its own time.
        let asked = self.asked.load(Ordering::Acquire);
        if asked & ASKED != 0
            && (resending || asked & KEY_IF_NOT != 0)
            && !is_before(from, asked as u32)
            && now < self.asked_us.load(Ordering::Relaxed) + RECOVER_ASK_US
        {
            return true;
        }
        self.answering() && !is_before(from, self.answered_from.load(Ordering::Relaxed))
    }

    /// An answer is queued for the viewer, or may still be on its way.
    pub(super) fn answering(&self) -> bool {
        Self::still_answering(self.answer.load(Ordering::Acquire), &self.until_us)
    }

    /// Whether `answer`, as just read, is queued or may still be on its
    /// way. The answer is read first: one seen sent was sent after its
    /// wait was set (`left`), and one seen queued was queued after the
    /// frame it skips from was (`queued`).
    fn still_answering(answer: u64, until_us: &AtomicU64) -> bool {
        answer & QUEUED != 0 || now_micros() < until_us.load(Ordering::Relaxed)
    }

    /// Whether `frame` is one an answer on its way, or one about to be
    /// made, skips: the viewer that takes the answer has no use for it, so
    /// it is not sent, nor sent again.
    pub fn skips(&self, frame: u32) -> bool {
        if self
            .superseded_from()
            .is_some_and(|from| !is_before(frame, from))
        {
            return true;
        }
        // The answer is read once: its frame and what it skips from are
        // of the same answer.
        let answer = self.answer.load(Ordering::Acquire);
        Self::still_answering(answer, &self.until_us)
            && !is_before(frame, self.answered_from.load(Ordering::Relaxed))
            && is_before(frame, answer as u32)
    }

    /// The frame from which every frame that does not answer the viewer's
    /// request is stale, while the answer the encoder is expected to make
    /// has not been queued for it.
    pub fn superseded_from(&self) -> Option<u32> {
        let held = self.superseding.load(Ordering::Acquire);
        (held & ASKED != 0
            && now_micros() < self.superseding_us.load(Ordering::Relaxed) + RECOVER_ASK_US)
            .then_some(held as u32)
    }

    /// Whether a frame, not yet sent, is stale for this viewer: one the
    /// answer about to be made skips, and not an answer itself.
    pub fn stale(&self, meta: &FrameMeta) -> bool {
        self.superseded_from().is_some_and(|from| {
            !is_before(meta.frame, from)
                && !RecoveryRequest {
                    stream: meta.stream,
                    from,
                    resending: false,
                }
                .answered_by(meta)
        })
    }

    /// An answer to the viewer's request from `from` on is expected of the
    /// encoder: from now until it is queued, nothing it skips is sent. An
    /// earlier one still expected is kept; one past its time is not, or a
    /// request long gone would hold every later one to its frame.
    pub(super) fn supersede(&self, from: u32) {
        let now = now_micros();
        let live = now < self.superseding_us.load(Ordering::Relaxed) + RECOVER_ASK_US;
        // The time first, then the request, released with it: a request
        // seen new is never paired with an old time and taken as expired.
        self.superseding_us.store(now, Ordering::Relaxed);
        let _ = self
            .superseding
            .try_update(Ordering::Release, Ordering::Relaxed, |held| {
                let earlier = live && held & ASKED != 0 && is_before(held as u32, from);
                Some(ASKED | if earlier { held as u32 } else { from } as u64)
            });
    }

    /// No answer is expected anymore: one was queued, or the encoder
    /// could not make it.
    pub(super) fn superseded(&self) {
        self.superseding.store(0, Ordering::Relaxed);
    }

    /// The viewer's request from `from` on was taken. One taken before
    /// it and still waiting, from an earlier frame, is kept with it; one
    /// past its time ([`RECOVER_ASK_US`]) is gone.
    pub(super) fn asked(&self, from: u32, resending: bool) {
        let key = if resending { 0 } else { KEY_IF_NOT };
        let now = now_micros();
        let live = now < self.asked_us.load(Ordering::Relaxed) + RECOVER_ASK_US;
        // The time first, then the request, as in `supersede`.
        self.asked_us.store(now, Ordering::Relaxed);
        let _ = self
            .asked
            .try_update(Ordering::Release, Ordering::Relaxed, |held| {
                let held = if live { held } else { 0 };
                let earlier = held & ASKED != 0 && is_before(held as u32, from);
                let start = if earlier { held as u32 } else { from };
                Some(ASKED | (held & KEY_IF_NOT) | key | start as u64)
            });
    }

    /// The encoder could not answer a request flagged resending, and no
    /// keyframe answers it: such a request no longer waits.
    pub(super) fn unanswered(&self) {
        let _ = self
            .asked
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |held| {
                (held & KEY_IF_NOT == 0).then_some(0)
            });
    }

    /// A recovery frame, `at`, that skips from `skip` was queued for the
    /// viewer: counted when it answers what the viewer asked.
    pub(super) fn queued(&self, skip: u32, at: u32) {
        if self
            .superseded_from()
            .is_some_and(|from| !is_before(from, skip))
        {
            self.superseded();
        }
        let asked = self.asked.load(Ordering::Relaxed);
        if asked & ASKED == 0 || is_before(asked as u32, skip) {
            return;
        }
        self.asked.store(0, Ordering::Relaxed);
        // What it skips from, then the answer, released with it: a send
        // task that sees this answer sees its own frame to skip from,
        // also on a host whose memory orders less (an Apple Silicon Mac).
        self.answered_from.store(skip, Ordering::Relaxed);
        self.answer.store(QUEUED | at as u64, Ordering::Release);
    }

    /// A keyframe was queued for the viewer: it answers anything asked.
    pub(super) fn keyframe(&self) {
        self.asked.store(0, Ordering::Relaxed);
        self.superseded();
    }

    /// Recovery frame `at` was sent, with the path's round trip, or not
    /// sent. Of note only when it is the answer followed.
    pub fn left(&self, at: u32, rtt: Option<Duration>) {
        let queued = QUEUED | at as u64;
        if self.answer.load(Ordering::Relaxed) != queued {
            return;
        }
        // The wait is set before the answer reads as gone, and released
        // with it, as for a keyframe (`KeyInFlight::left`). Should a newer
        // answer be queued in between, this one's wait is only longer
        // than needed.
        if let Some(rtt) = rtt {
            let wait = rtt * 3 / 2 + Duration::from_millis(50);
            self.until_us
                .store(now_micros() + wait.as_micros() as u64, Ordering::Relaxed);
        }
        let _ =
            self.answer
                .compare_exchange(queued, at as u64, Ordering::Release, Ordering::Relaxed);
    }
}
