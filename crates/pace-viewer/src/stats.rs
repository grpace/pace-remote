//! Latency bookkeeping for a session, and its summary.

use serde::Serialize;
use std::collections::VecDeque;
use std::time::Instant;

/// How many recent samples the periodic 2-second log summarizes, and the
/// cap kept by an interactive session that writes no end-of-run report.
const RECENT_CAP: usize = 256;

#[derive(Default)]
pub struct Series {
    values: VecDeque<f32>,
    bounded: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Default)]
pub struct Summary {
    pub count: usize,
    pub mean: f32,
    pub p50: f32,
    pub p90: f32,
    pub p99: f32,
    pub max: f32,
}

impl Series {
    fn new(keep_all: bool) -> Self {
        Self {
            values: VecDeque::with_capacity(if keep_all { 0 } else { RECENT_CAP }),
            bounded: !keep_all,
        }
    }

    pub fn add(&mut self, value_ms: f32) {
        if self.bounded && self.values.len() == RECENT_CAP {
            self.values.pop_front();
        }
        self.values.push_back(value_ms);
    }

    fn summarize(mut sorted: Vec<f32>) -> Summary {
        sorted.sort_by(f32::total_cmp);
        let Some(&max) = sorted.last() else {
            return Summary::default();
        };
        let at = |q: f32| sorted[((sorted.len() - 1) as f32 * q).round() as usize];
        Summary {
            count: sorted.len(),
            mean: sorted.iter().sum::<f32>() / sorted.len() as f32,
            p50: at(0.50),
            p90: at(0.90),
            p99: at(0.99),
            max,
        }
    }

    pub fn summary(&self) -> Summary {
        Self::summarize(self.values.iter().copied().collect())
    }

    /// Summary of at most the newest [`RECENT_CAP`] samples, so periodic
    /// logging stays O(1) even in long sessions.
    pub fn recent_summary(&self) -> Summary {
        let skip = self.values.len().saturating_sub(RECENT_CAP);
        Self::summarize(self.values.iter().skip(skip).copied().collect())
    }
}

/// How many pictures of each connection are kept stage by stage.
pub const FIRST_PICTURES: usize = 3;

/// One of the first pictures of a connection, stage by stage: the start of
/// a session, which the series below leave out (`window::WARM_UP`).
#[derive(Debug, Clone, Copy, Serialize)]
pub struct FirstPicture {
    pub end_to_end_ms: f32,
    pub host_ms: f32,
    pub network_ms: f32,
    pub decode_ms: f32,
    pub present_ms: f32,
    pub bytes: usize,
    pub keyframe: bool,
}

/// Everything measured in one session. All times are milliseconds.
pub struct Stats {
    /// When the first counted frame was presented.
    started: Option<Instant>,
    /// Capture start on the host to present returned on the viewer.
    pub end_to_end: Series,
    /// Host: capture, encode and hand-off to the network.
    pub host: Series,
    /// Sent by the host to fully reassembled on the viewer.
    pub network: Series,
    pub decode: Series,
    /// Decoded to on screen: wait for the UI thread, upload, draw, present.
    pub present: Series,
    /// From one new picture presented to the next: even at the display's
    /// refresh when pictures come evenly and are paced.
    pub present_interval: Series,
    /// Drawn on the host's screen to presented on the viewer, read from the
    /// beacon. Includes the wait for the next capture.
    pub beacon: Series,
    /// Click sent to the frame showing its effect presented.
    pub click: Series,
    /// Capture start on the host to the picture on this screen, as the
    /// system's compositor reports it (a Mac; `glass.rs`).
    pub glass: Series,
    /// How much that changed from one picture on the screen to the next:
    /// 0 when pictures reach the screen exactly as far apart as they were
    /// captured.
    pub glass_jitter: Series,
    /// Pictures drawn that never reached the screen: a newer one replaced
    /// them within the same refresh.
    pub never_shown: u64,
    last_glass: Option<f32>,
    pub clicks_unanswered: u32,
    pub frames: u64,
    /// Of those, the frames drawn straight from the GPU that decoded them.
    pub from_gpu: u64,
    /// Frames decoded but replaced by a newer one before they were shown.
    pub superseded: u64,
    pub keyframe_requests: u64,
    pub recovery: Recovery,
    pub bytes: u64,
    /// The first pictures of each connection, the session's first and each
    /// reconnect's, in order.
    pub first: Vec<Vec<FirstPicture>>,
}

/// What loss recovery did in a session.
#[derive(Debug, Clone, Copy, Serialize, Default)]
pub struct Recovery {
    /// Frames completed by rebuilding lost packets from parity.
    pub frames_rebuilt: u64,
    /// Packets that arrived after being asked for again.
    pub packets_resent: u64,
    pub resend_requests: u64,
    /// Frames that could not be recovered in time; each one cost a
    /// recovery frame or a keyframe.
    pub frames_given_up: u64,
    /// Of those, the ones a recovery frame ended: decoding went on from
    /// the pictures this viewer had.
    pub recovered: u64,
}

#[derive(Serialize)]
pub struct Report {
    pub seconds: f32,
    pub frames_presented: u64,
    /// Of those, the frames drawn straight from the GPU that decoded them;
    /// the rest were copied through system memory.
    pub frames_from_gpu: u64,
    pub fps: f32,
    pub video_kbps: f32,
    pub frames_superseded: u64,
    pub keyframe_requests: u64,
    #[serde(flatten)]
    pub recovery: Recovery,
    pub clicks_unanswered: u32,
    pub end_to_end_ms: Summary,
    pub host_ms: Summary,
    pub network_ms: Summary,
    pub decode_ms: Summary,
    pub present_ms: Summary,
    pub present_interval_ms: Summary,
    pub beacon_ms: Summary,
    pub click_to_display_ms: Summary,
    pub glass_ms: Summary,
    pub glass_jitter_ms: Summary,
    pub frames_never_shown: u64,
    pub first_pictures: Vec<Vec<FirstPicture>>,
    /// Each stream's first decoded pictures, shown or not
    /// (`crate::pipeline::Control::first_decodes`).
    pub first_decodes: Vec<Vec<crate::pipeline::FirstDecode>>,
}

impl Stats {
    /// When `keep_all` is false (normal interactive viewing), each series
    /// holds only a bounded recent window so memory and periodic log
    /// summaries stay O(1) over multi-hour sessions.
    pub fn with_history(keep_all: bool) -> Self {
        Self {
            started: None,
            end_to_end: Series::new(keep_all),
            host: Series::new(keep_all),
            network: Series::new(keep_all),
            decode: Series::new(keep_all),
            present: Series::new(keep_all),
            present_interval: Series::new(keep_all),
            beacon: Series::new(keep_all),
            click: Series::new(keep_all),
            glass: Series::new(keep_all),
            glass_jitter: Series::new(keep_all),
            never_shown: 0,
            last_glass: None,
            clicks_unanswered: 0,
            frames: 0,
            from_gpu: 0,
            superseded: 0,
            keyframe_requests: 0,
            recovery: Recovery::default(),
            bytes: 0,
            // The window opens on a session already connected.
            first: vec![Vec::with_capacity(FIRST_PICTURES)],
        }
    }

    /// A connection after the first began: its first pictures are kept
    /// from here.
    pub fn connected(&mut self) {
        self.first.push(Vec::with_capacity(FIRST_PICTURES));
    }

    /// A picture presented: kept if it is one of its connection's first.
    pub fn first_picture(&mut self, picture: FirstPicture) {
        if let Some(first) = self.first.last_mut()
            && first.len() < FIRST_PICTURES
        {
            if first.is_empty() {
                // Once a connection: what a start is timed to.
                tracing::debug!("a connection's first picture is presented");
            }
            first.push(picture);
        }
    }

    /// Counts one presented frame of `bytes` encoded bytes, drawn from the
    /// GPU that decoded it or from a copy in system memory.
    pub fn count_frame(&mut self, bytes: usize, from_gpu: bool) {
        self.started.get_or_insert_with(Instant::now);
        self.frames += 1;
        self.from_gpu += from_gpu as u64;
        self.bytes += bytes as u64;
    }

    /// A picture captured at `captured_us` reached the screen at `shown_us`
    /// (both this machine's clock), or never did.
    pub fn on_glass(&mut self, captured_us: u64, shown_us: Option<u64>) {
        let Some(shown) = shown_us else {
            self.never_shown += 1;
            return;
        };
        let delay = (shown as i64 - captured_us as i64) as f32 / 1000.0;
        self.glass.add(delay);
        if let Some(last) = self.last_glass.replace(delay) {
            self.glass_jitter.add((delay - last).abs());
        }
    }

    /// Periodic O(1) summary for the 2-second log line, avoiding sorting the
    /// full session history on the UI/present thread.
    pub fn recent_log(&self) -> (f32, Summary, Summary, Summary, Summary, Summary) {
        let seconds = self
            .started
            .map_or(0.0, |t| t.elapsed().as_secs_f32())
            .max(0.001);
        let intervals = self.frames.saturating_sub(1) as f32;
        (
            intervals / seconds,
            self.end_to_end.recent_summary(),
            self.host.recent_summary(),
            self.network.recent_summary(),
            self.decode.recent_summary(),
            self.present.recent_summary(),
        )
    }

    pub fn report(&self) -> Report {
        // Rates are measured from the first counted frame, so the warm-up
        // that was left out of the counts is left out of the time too.
        let seconds = self
            .started
            .map_or(0.0, |t| t.elapsed().as_secs_f32())
            .max(0.001);
        // The first frame opens the interval rather than filling it.
        let intervals = self.frames.saturating_sub(1) as f32;
        Report {
            seconds,
            frames_presented: self.frames,
            frames_from_gpu: self.from_gpu,
            fps: intervals / seconds,
            video_kbps: self.bytes as f32 * 8.0 / 1000.0 / seconds,
            frames_superseded: self.superseded,
            keyframe_requests: self.keyframe_requests,
            recovery: self.recovery,
            clicks_unanswered: self.clicks_unanswered,
            end_to_end_ms: self.end_to_end.summary(),
            host_ms: self.host.summary(),
            network_ms: self.network.summary(),
            decode_ms: self.decode.summary(),
            present_ms: self.present.summary(),
            present_interval_ms: self.present_interval.summary(),
            beacon_ms: self.beacon.summary(),
            click_to_display_ms: self.click.summary(),
            glass_ms: self.glass.summary(),
            glass_jitter_ms: self.glass_jitter.summary(),
            frames_never_shown: self.never_shown,
            first_pictures: self.first.clone(),
            first_decodes: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_of_a_known_series() {
        let mut s = Series::default();
        for v in 1..=100 {
            s.add(v as f32);
        }
        let sum = s.summary();
        assert_eq!(sum.count, 100);
        assert_eq!(sum.p50, 51.0);
        assert_eq!(sum.p90, 90.0);
        assert_eq!(sum.p99, 99.0);
        assert_eq!(sum.max, 100.0);
        assert!((sum.mean - 50.5).abs() < 0.01);
        assert_eq!(Series::default().summary().count, 0);
    }
}
