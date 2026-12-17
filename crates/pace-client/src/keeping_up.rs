//! Whether this device's decoder keeps up with the picture, decided once
//! for every app (protocol section 7.8, `finished` and `behind_ms`).
//!
//! A decoder slower than the frames that arrive (software decoding on a
//! busy laptop, an old or throttled phone) used to fall seconds behind
//! with nothing said, and its apps asked for keyframes that made it
//! worse. Here, instead:
//!
//! - **It is measured** ([`Backlog`]): each frame handed toward the
//!   decoder is noted, and each picture it finishes ends the wait of
//!   every frame up to it. The receiver reports carry how many it
//!   finished and how long frames have waited past what a decoder holds,
//!   and the host lowers this device's frame rate, then its size, to what
//!   the decoder shows (`pace-host`'s `rate::decoder`).
//! - **It skips to the present** ([`Skip`]) rather than show a picture
//!   that is seconds old: when a frame has waited [`SKIP_PAST`] for the
//!   decoder to take it, the frame thread drops it and what waits behind
//!   it, and asks the host for a frame that skips them, as it would for a
//!   loss. What is already inside a decoder (four frames at most, on
//!   Android) it cannot skip. Keyframes are asked for only when a frame
//!   fails to decode.
//! - **The person is told** ([`Lagging`]) while it still cannot keep up
//!   with the picture the host reduced for it, as the picture's state
//!   (`crate::picture_state`): a mark beside the Session Bar's Meter,
//!   never a notice over the picture. The session goes on. That the host
//!   reduced it, and for whom, is a state of its own there too.

use pace_protocol::control::RateState;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// A frame that has waited this long for the decoder to take it is
/// dropped, with those behind it, for a frame that skips them: the picture
/// they would show is that old.
pub(crate) const SKIP_PAST: Duration = Duration::from_millis(500);

/// The least time between two skips: the host is given time to lower what
/// it sends, and each skip costs it a recovery frame or a keyframe.
pub(crate) const SKIP_EVERY: Duration = Duration::from_secs(1);

/// The frames remembered as waiting: more than the frame queue and a
/// decoder hold together. Past it the oldest is forgotten.
const WAITING_MOST: usize = 64;

/// A skip after the host reduced the picture for this decoder this long
/// ago, or three skips within [`LAGGING_WINDOW`], mean it still cannot
/// keep up.
const REDUCED_FOR: Duration = Duration::from_secs(2);
const LAGGING_WINDOW: Duration = Duration::from_secs(20);

/// It counts as still behind for this long after the last skip that
/// said so: skips come at most once a second ([`SKIP_EVERY`]).
const BEHIND_FOR: Duration = Duration::from_secs(10);

/// The frames handed toward the decoder and not finished yet, oldest
/// first, and the pictures finished since the last report. Shared by the
/// network task (which hands frames over and reports), the frame thread
/// and the app (which says what it showed).
pub struct Backlog {
    /// Capture time and arrival of each frame waiting.
    waiting: VecDeque<(u64, Instant)>,
    finished: u32,
}

impl Default for Backlog {
    fn default() -> Self {
        Self {
            waiting: VecDeque::with_capacity(WAITING_MOST),
            finished: 0,
        }
    }
}

impl Backlog {
    /// A frame captured at `capture_us` was handed toward the decoder.
    pub(crate) fn arrived(&mut self, capture_us: u64, now: Instant) {
        if self.waiting.len() == WAITING_MOST {
            self.waiting.pop_front();
        }
        self.waiting.push_back((capture_us, now));
    }

    /// The decoder finished the frame captured at `capture_us`: its
    /// picture was shown, or passed over for a later one. Every frame
    /// before it is finished too, as a decoder works in order.
    pub(crate) fn finished(&mut self, capture_us: u64) {
        while self.waiting.front().is_some_and(|&(c, _)| c <= capture_us) {
            self.waiting.pop_front();
            self.finished += 1;
        }
    }

    /// The frame captured at `capture_us` will never come out of the
    /// decoder: it was not taken, or was skipped. Those before it may
    /// still be inside the decoder, and still wait.
    pub(crate) fn dropped(&mut self, capture_us: u64) {
        if let Some(i) = self.waiting.iter().position(|&(c, _)| c == capture_us) {
            self.waiting.remove(i);
        }
    }

    /// A new stream: nothing of the last one waits.
    pub(crate) fn clear(&mut self) {
        self.waiting.clear();
    }

    /// How long frames have waited past what a decoder holds
    /// (`pace_protocol::report::DECODER_HOLDS`): since the frame that many
    /// after the oldest waiting arrived. Zero while no more wait, and on a
    /// still screen, whose last frame a decoder may hold for the next.
    pub(crate) fn behind(&self, now: Instant) -> Duration {
        self.waiting
            .get(pace_protocol::report::DECODER_HOLDS)
            .map_or(Duration::ZERO, |&(_, at)| now.saturating_duration_since(at))
    }

    /// For a receiver report: the pictures finished since the last one,
    /// and how far behind the decoder is now, in milliseconds.
    pub(crate) fn report(&mut self, now: Instant) -> (u32, u32) {
        let behind = self.behind(now).as_millis().min(u32::MAX as u128) as u32;
        (std::mem::take(&mut self.finished), behind)
    }
}

/// The frame thread's side of skipping to the present.
#[derive(Default)]
pub(crate) struct Skip {
    /// Skipping from this frame: everything until a frame that answers a
    /// recovery request from it is dropped.
    pub(crate) from: Option<pace_protocol::video::RecoveryRequest>,
    last: Option<Instant>,
}

impl Skip {
    /// Whether to skip at this frame, which `waited` since it arrived for
    /// the decoder to take it: once that is [`SKIP_PAST`], and not again
    /// within [`SKIP_EVERY`]. A keyframe is never skipped: it starts the
    /// chain again, and the decoder takes it as soon as it can.
    pub(crate) fn now(&mut self, waited: Duration, keyframe: bool, now: Instant) -> bool {
        if keyframe
            || waited < SKIP_PAST
            || self
                .last
                .is_some_and(|at| now.duration_since(at) < SKIP_EVERY)
        {
            return false;
        }
        self.last = Some(now);
        true
    }
}

/// Whether this device still can't keep up with the picture.
#[derive(Default)]
pub struct Lagging {
    /// The last skips.
    skips: VecDeque<Instant>,
    /// Since when the host has said it reduced the picture for this
    /// decoder.
    reduced_since: Option<Instant>,
    /// When a skip last said it still can't keep up.
    behind_at: Option<Instant>,
}

impl Lagging {
    /// What the host last said of its rate.
    pub(crate) fn rate(&mut self, rate: Option<RateState>, now: Instant) {
        if rate.is_some_and(|r| r.decoder) {
            self.reduced_since.get_or_insert(now);
        } else {
            self.reduced_since = None;
        }
    }

    /// The frame thread skipped.
    pub(crate) fn skipped(&mut self, now: Instant) {
        while self
            .skips
            .front()
            .is_some_and(|&at| now.duration_since(at) > LAGGING_WINDOW)
        {
            self.skips.pop_front();
        }
        self.skips.push_back(now);
        let reduced = self
            .reduced_since
            .is_some_and(|since| now.duration_since(since) >= REDUCED_FOR);
        if reduced || self.skips.len() >= 3 {
            self.behind_at = Some(now);
        }
    }

    /// Whether it still can't keep up, as of `now`.
    pub(crate) fn behind(&self, now: Instant) -> bool {
        self.behind_at
            .is_some_and(|at| now.saturating_duration_since(at) < BEHIND_FOR)
    }
}

/// A bitrate for people: "18.4 Mb/s", "850 kb/s".
pub fn bitrate(kbps: u32) -> String {
    if kbps >= 1000 {
        format!("{:.1} Mb/s", kbps as f32 / 1000.0)
    } else {
        format!("{kbps} kb/s")
    }
}

/// What the picture was reduced for, as the statistics say it while it
/// lasts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReducedWords {
    /// "Reduced to fit the connection: 2.1 Mb/s, 30 fps".
    pub line: String,
    /// A second line, or empty: "Set by tablet's connection".
    pub held: String,
}

/// What the picture was reduced for, when the host reduced it: "Reduced
/// to fit the connection: 2.1 Mb/s, 30 fps" (what it carries, which says
/// more than "slow": the delay beside it may be low), or for a decoder,
/// "Reduced so this device keeps up: 12 fps, 75% size", or for the
/// computer's own encoder, "Reduced so the computer's encoder keeps up:
/// 34 fps". With `held_by`, the device whose link or decoder holds it
/// there: "Reduced so tablet keeps up: …", or the connection's second
/// line, "Set by tablet's connection". `None` while it is not reduced.
pub fn reduced_words(rate: Option<RateState>, held_by: Option<&str>) -> Option<ReducedWords> {
    let r = rate.filter(|r| r.reduced)?;
    let held_by = held_by.filter(|by| !by.is_empty());
    let size = if r.scale_percent < 100 {
        format!(", {}% size", r.scale_percent)
    } else {
        String::new()
    };
    Some(if r.encoder && !r.decoder {
        // The computer's own limit, whichever device's steering said it.
        ReducedWords {
            line: format!(
                "Reduced so the computer's encoder keeps up: {} fps{size}",
                r.fps
            ),
            held: String::new(),
        }
    } else if r.decoder {
        ReducedWords {
            line: format!(
                "Reduced so {} keeps up: {} fps{size}",
                held_by.unwrap_or("this device"),
                r.fps
            ),
            held: String::new(),
        }
    } else {
        ReducedWords {
            line: format!(
                "Reduced to fit the connection: {}, {} fps{size}",
                bitrate(r.target_kbps),
                r.fps
            ),
            held: held_by
                .map(|by| format!("Set by {by}'s connection"))
                .unwrap_or_default(),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a receiver report says of the decoder (protocol section 7.8):
    /// frames a decoder holds for later ones are not "behind", a still
    /// screen's last frame is not, a picture shown finishes every frame
    /// before it, and frames never decoded wait no more.
    #[test]
    fn behind_counts_only_what_a_decoder_should_have_finished() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut b = Backlog::default();
        // Two frames held for later ones: not behind, however long.
        b.arrived(1, ms(0));
        b.arrived(2, ms(16));
        assert_eq!(b.behind(ms(5_000)), Duration::ZERO);
        // A third arrives and nothing comes out: behind from then on.
        b.arrived(3, ms(33));
        assert_eq!(b.behind(ms(233)), Duration::from_millis(200));
        // The second picture shown finishes the first as well.
        b.finished(2);
        assert_eq!(b.report(ms(240)), (2, 0));
        // A frame dropped (skipped, or refused by the decoder) waits no
        // more and is not finished; those before it may be inside the
        // decoder, and still wait.
        for (c, at) in [(4, 50), (5, 66), (6, 83), (7, 100)] {
            b.arrived(c, ms(at));
        }
        b.dropped(7);
        assert_eq!(b.report(ms(1_066)), (0, 1_000));
        b.finished(6);
        assert_eq!(b.report(ms(1_100)), (4, 0));
    }
}
