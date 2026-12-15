//! A viewer whose decoder does not keep up: what its receiver reports say
//! of it (`finished` and `behind_ms`, protocol section 7.8), turned into
//! the most it shows, in pixels a second, for the ladder to spend within.
//!
//! The network has nothing to do with it: a path that carries the stream
//! whole to a phone decoding in software, or a laptop busy elsewhere,
//! still leaves frames waiting for the decoder, and more of them each
//! second. So frames wait (`behind_ms` stays up) and fewer are finished
//! than arrive: what it finishes then, at the size it was sent, is what
//! it can do. The ladder sends it a little less than that, by frame rate
//! first, so the backlog drains, and tries more after a while of keeping
//! up, waiting longer each time the try fails.

use std::{collections::VecDeque, time::Duration};

/// Frames waiting this long past what a decoder holds mean it is behind.
const BEHIND_MS: u16 = 150;
/// The reports a measurement reads: the last two seconds, long enough
/// for a decoder that finishes one frame a second to show it, and taken
/// once they cover at least `MEASURED_OVER`.
const WINDOW_US: u64 = 2_000_000;
const MEASURED_OVER_US: u64 = 1_500_000;
/// At least this share of them behind: a pause (a collection, a slow
/// keyframe) is behind for a moment and then catches up, which a decoder
/// that is simply slower than the stream never does.
const BEHIND_SHARE: f64 = 0.5;
/// Behind, and finishing under this share of the frames arriving: the
/// decoder is slower than the stream. At or above it, it keeps pace and
/// only lags a constant amount.
const SLOWER: f64 = 0.9;
/// After a limit is set, the next measurement waits this long: the new
/// frame rate reaches the encoder, and the backlog drains or is skipped.
const SETTLE: Duration = Duration::from_secs(2);
/// With the decoder keeping up this long, twice as much is tried: a busy
/// computer that is free again gets the whole picture back in a few
/// tries. The wait doubles each time a try is behind again within
/// `TRY_FAILS`, up to `HOLD_MOST`, so a decoder that is simply slow is
/// troubled less often; a try that holds brings it back to `HOLD_FIRST`.
const HOLD_FIRST: Duration = Duration::from_secs(6);
const HOLD_MOST: Duration = Duration::from_secs(60);
const TRY_FAILS: Duration = Duration::from_secs(10);
const TRY_MORE: f64 = 2.0;
/// Reports kept: more than two seconds' worth.
const KEPT: usize = 32;
/// A stream's first frames say how fast a decoder starts, not how fast it
/// goes: its reports count once it has finished this many of the stream
/// it is sent (a keyframe and the two after it).
const STARTED_AFTER: u32 = 3;

/// One receiver report's word on the decoder.
#[derive(Debug, Clone, Copy, Default)]
pub struct DecoderReport {
    /// Frames whose first datagram arrived in it.
    pub arrived: u16,
    /// Frames the decoder finished in it.
    pub finished: u16,
    /// The stream they are of (`pace_protocol::video`): a viewer moved to
    /// the other rung starts a decoder on it.
    pub stream: u16,
    /// How long frames have waited past what the decoder holds, now.
    pub behind_ms: u16,
    pub interval_us: u32,
}

/// What one viewer's decoder has shown it can do.
#[derive(Debug)]
pub struct DecoderGauge {
    /// The last reports, oldest first, covering about `WINDOW_US`.
    window: VecDeque<DecoderReport>,
    /// The most it shows, pixels a second; `None` while it keeps up with
    /// whatever it is sent.
    limit_pps: Option<f64>,
    /// When the limit was last set or lowered, and when it was last
    /// raised to try more.
    set_at: Option<Duration>,
    tried_at: Option<Duration>,
    hold: Duration,
    /// The stream the decoder is on, and what it has finished of it while
    /// it starts; `None` once it has started.
    stream: Option<u16>,
    starting: Option<u32>,
}

impl Default for DecoderGauge {
    fn default() -> Self {
        Self {
            window: VecDeque::with_capacity(KEPT),
            limit_pps: None,
            set_at: None,
            tried_at: None,
            hold: HOLD_FIRST,
            stream: None,
            starting: Some(0),
        }
    }
}

impl DecoderGauge {
    /// Takes a tick's reports, `pixels` being the size of each frame sent
    /// to this viewer now, and `pps_most` what the full picture at the
    /// frame rate agreed needs. Returns the most it shows, pixels a
    /// second, or `None` while it keeps up.
    pub fn update(
        &mut self,
        t: Duration,
        reports: &[DecoderReport],
        pixels: f64,
        pps_most: f64,
    ) -> Option<f64> {
        for r in reports {
            // A decoder that starts on another stream is measured again
            // once it has started.
            if self.stream != Some(r.stream) {
                self.stream = Some(r.stream);
                self.starting = Some(0);
                self.window.clear();
            }
            if let Some(done) = self.starting.as_mut() {
                *done += r.finished as u32;
                if *done >= STARTED_AFTER {
                    self.starting = None;
                }
                continue;
            }
            if self.window.len() == KEPT {
                self.window.pop_front();
            }
            self.window.push_back(*r);
        }
        let covers =
            |w: &VecDeque<DecoderReport>| w.iter().map(|r| r.interval_us as u64).sum::<u64>();
        while self.window.len() > 1 && covers(&self.window) > WINDOW_US {
            self.window.pop_front();
        }
        let settled = self.set_at.is_none_or(|at| t.saturating_sub(at) >= SETTLE);
        if settled && covers(&self.window) >= MEASURED_OVER_US {
            let behind = self
                .window
                .iter()
                .filter(|r| r.behind_ms >= BEHIND_MS)
                .count();
            let (mut arrived, mut finished) = (0u64, 0u64);
            for r in &self.window {
                arrived += r.arrived as u64;
                finished += r.finished as u64;
            }
            let secs = covers(&self.window) as f64 / 1e6;
            if behind as f64 >= BEHIND_SHARE * self.window.len() as f64
                && finished > 0
                && (finished as f64) < SLOWER * arrived as f64
            {
                let shows = finished as f64 / secs;
                // A try that was behind again soon: the next waits longer.
                if self
                    .tried_at
                    .is_some_and(|at| t.saturating_sub(at) < TRY_FAILS)
                {
                    self.hold = (self.hold * 2).min(HOLD_MOST);
                }
                self.tried_at = None;
                let pps = shows * pixels;
                // Said when it lowers what is sent, not at each look at a
                // decoder that stays as slow.
                if self.limit_pps.is_none_or(|l| pps < 0.9 * l) {
                    tracing::info!(
                        "the viewer's decoder is behind: it shows {shows:.1} of {:.1} frames a \
                         second at {pixels:.0} pixels each; sending it what it shows",
                        arrived as f64 / secs
                    );
                }
                self.limit_pps = Some(self.limit_pps.map_or(pps, |l| l.min(pps)));
                self.set_at = Some(t);
                self.window.clear();
            }
        }
        // Keeping up with the limit for a while: try more. A decoder that
        // is still slower than what it is sent was measured again since,
        // and lowered.
        if let Some(limit) = self.limit_pps {
            let calm_since = self.set_at.max(self.tried_at);
            if calm_since.is_none_or(|at| t.saturating_sub(at) >= self.hold) {
                // The last try held: the next comes as soon as the first.
                if self
                    .tried_at
                    .is_some_and(|tried| self.set_at.is_none_or(|set| set < tried))
                {
                    self.hold = HOLD_FIRST;
                }
                let more = limit * TRY_MORE;
                self.limit_pps = (more < pps_most).then_some(more);
                self.tried_at = Some(t);
                self.window.clear();
                if self.limit_pps.is_none() {
                    tracing::info!("the viewer's decoder kept up: sending it everything again");
                }
            }
        }
        self.limit_pps
    }
}
