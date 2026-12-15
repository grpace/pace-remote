//! What the window says about the session: the link's state, the host's
//! rate, why no picture comes, and the notices it shows for a while.

use super::*;

/// The state of the link to the host, as the window shows it.
pub(super) enum Link {
    Up,
    Reconnecting {
        reason: String,
        retry_at: Instant,
        /// What its banner says and offers (`pace_client`'s).
        banner: pace_client::ReconnectingBanner,
    },
    /// Over: how, and the panel that says so (`pace_client`'s), for the
    /// person to read before the window closes.
    Ended {
        kind: EndKind,
        panel: pace_client::EndedPanel,
    },
}

/// A connection that has shown no picture this long says so, rather than
/// showing black: a host sends its first picture within a second.
pub(super) const NO_PICTURE: Duration = Duration::from_secs(4);

/// How the link has been doing over the last second or so, for the bar.
pub(super) struct Recent {
    pub(super) since: Instant,
    pub(super) frames: u32,
    delay_sum: f32,
    delay_n: u32,
    pub(super) fps: f32,
    pub(super) delay_ms: Option<f32>,
    given_up: u64,
    trouble_until: Option<Instant>,
    /// When the last frame was shown, to notice the first after a silence.
    last_frame: Option<Instant>,
    /// `$PACE_VIEW_TRACE`: a file that gets one line a second (frame rate
    /// and mean delay) and one for the first frame after a silence, for
    /// measurements.
    trace: Option<std::io::BufWriter<std::fs::File>>,
}

impl Recent {
    pub(super) fn new() -> Self {
        let trace = std::env::var_os("PACE_VIEW_TRACE")
            .filter(|p| !p.is_empty())
            .and_then(|p| {
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(p)
                    .ok()
            })
            .map(std::io::BufWriter::new);
        Self {
            last_frame: None,
            trace,
            since: Instant::now(),
            frames: 0,
            delay_sum: 0.0,
            delay_n: 0,
            fps: 0.0,
            delay_ms: None,
            given_up: 0,
            trouble_until: None,
        }
    }

    pub(super) fn frame(&mut self, end_to_end_ms: Option<f32>) {
        let now = Instant::now();
        // The trace notes shorter gaps than the log, so a measurement can
        // time a one-second outage.
        if let Some(last) = self.last_frame
            && now - last >= Duration::from_millis(300)
        {
            let gap = (now - last).as_secs_f32();
            if gap >= 1.0 {
                tracing::info!("a frame again after {gap:.1} s without one");
            }
            if let Some(t) = self.trace.as_mut() {
                use std::io::Write;
                let _ = writeln!(t, "{} resumed after {gap:.3} s", now_micros() / 1000);
                let _ = t.flush();
            }
        }
        self.last_frame = Some(now);
        self.frames += 1;
        if let Some(ms) = end_to_end_ms.filter(|ms| (0.0..10_000.0).contains(ms)) {
            self.delay_sum += ms;
            self.delay_n += 1;
        }
    }

    /// A line for the trace, for an event a measurement times: input held
    /// back or let through again.
    pub(super) fn note(&mut self, what: &str) {
        if let Some(t) = self.trace.as_mut() {
            use std::io::Write;
            let _ = writeln!(t, "{} {what}", now_micros() / 1000);
            let _ = t.flush();
        }
    }

    /// Closes a one-second window. Frames given up on mark ten seconds as
    /// troubled.
    pub(super) fn tick(&mut self, now: Instant, given_up: u64) {
        let elapsed = now - self.since;
        if elapsed < Duration::from_secs(1) {
            return;
        }
        self.fps = self.frames as f32 / elapsed.as_secs_f32();
        if self.delay_n > 0 {
            self.delay_ms = Some(self.delay_sum / self.delay_n as f32);
        }
        if let Some(t) = self.trace.as_mut() {
            use std::io::Write;
            let mean = (self.delay_n > 0).then(|| self.delay_sum / self.delay_n as f32);
            let _ = writeln!(
                t,
                "{} fps={:.1} delay_ms={}",
                now_micros() / 1000,
                self.fps,
                mean.map_or("-".to_owned(), |m| format!("{m:.1}"))
            );
            let _ = t.flush();
        }
        if given_up > self.given_up {
            self.trouble_until = Some(now + Duration::from_secs(10));
        }
        self.given_up = given_up;
        (self.since, self.frames, self.delay_sum, self.delay_n) = (now, 0, 0.0, 0);
    }

    /// How good the link is, 0 (excellent) to 3 (poor). With a host that
    /// has a rate controller, the controller's view of the path (the queue
    /// it measures, the loss, whether it had to reduce the stream)
    /// decides; until the host says, the round trip does.
    fn level(&self, rtt_ms: f32, host: &HostRate) -> usize {
        pace_viewer::meter::level(
            rtt_ms,
            host.rate,
            host.held_by.is_some(),
            self.trouble_until.is_some_and(|t| Instant::now() < t),
        )
    }

    /// The Statistics panel's facts, a line each as "Name\tValue", then
    /// what the stream was reduced for as a sentence, when it is.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn words(
        &self,
        rtt_ms: f32,
        host: &HostRate,
        path: &str,
        codec: &str,
        encoder: &str,
        drawn: Option<Drawn>,
        picture: (u32, u32),
    ) -> String {
        let level = self.level(rtt_ms, host);
        let quality = pace_viewer::meter::word(level);
        let delay = self.delay_ms.unwrap_or(rtt_ms);
        let fps = if self.fps < 0.5 {
            "Screen Idle".to_owned()
        } else {
            format!("{:.0} fps", self.fps)
        };
        // Under 10 ms a tenth matters: a round trip on one network is
        // often under one.
        let ms = |v: f32| {
            if v < 10.0 {
                format!("{v:.1} ms")
            } else {
                format!("{v:.0} ms")
            }
        };
        let (delay, rtt) = (ms(delay), ms(rtt_ms));
        let path_row = if path.is_empty() {
            String::new()
        } else {
            format!("\nPath\t{path}")
        };
        let mut text = format!(
            "Connection\t{quality}{path_row}\nDelay\t{delay}\nRound Trip\t{rtt}\n\
             Frame Rate\t{fps}\nBitrate\t{}\nCodec\t{codec}\nPicture\t{}x{}",
            bitrate(host.sent_kbps),
            picture.0,
            picture.1
        );
        // What the host encodes with, from hosts that say: a GPU's
        // encoder, or the software one.
        if !encoder.is_empty() {
            text.push_str("\nEncoder\t");
            text.push_str(encoder);
        }
        // How this viewer puts each picture on the screen: what its CPU
        // use turns on.
        if let Some(drawn) = drawn {
            text.push_str("\nDrawn\t");
            text.push_str(drawn.label());
        }
        if let Some(reduced) = host.reduced_words() {
            for line in [reduced.line, reduced.held] {
                if !line.is_empty() {
                    text.push('\n');
                    text.push_str(&line);
                }
            }
        }
        if let Some(note) = &host.codec_note {
            text.push('\n');
            text.push_str(note);
        }
        text
    }

    /// The Meter's lit bars (4 is excellent) and the delay, as `words`
    /// says them.
    pub(super) fn meter(&self, rtt_ms: f32, host: &HostRate) -> (u8, f32) {
        let level = self.level(rtt_ms, host);
        (4 - level.min(3) as u8, self.delay_ms.unwrap_or(rtt_ms))
    }
}

/// How decoded pictures reach the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Drawn {
    /// From the GPU that decoded them, never through system memory.
    Gpu,
    /// Read back from the decoder (or decoded in software) and uploaded.
    Memory,
}

impl Drawn {
    /// For the Statistics panel.
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Gpu => "From the GPU",
            Self::Memory => "Through Memory",
        }
    }
}

/// What the host last said about its rate.
#[derive(Default)]
pub(super) struct HostRate {
    /// What it sent over the last second.
    pub(super) sent_kbps: u32,
    pub(super) rate: Option<pace_protocol::control::RateState>,
    /// Another device viewing the same computer whose slower link holds
    /// the picture down for everyone, when the host named one.
    pub(super) held_by: Option<String>,
    /// Why the picture is not in the codec this viewer asked for, as the
    /// host says it.
    pub(super) codec_note: Option<String>,
}

impl HostRate {
    /// What the stream was reduced for, when it is
    /// (`pace_client::keeping_up::reduced_words`).
    fn reduced_words(&self) -> Option<pace_client::keeping_up::ReducedWords> {
        pace_client::keeping_up::reduced_words(self.rate, self.held_by.as_deref())
    }

    /// Takes a report. Returns a notice to show when the picture has just
    /// left the codec this viewer asked for. That it was turned down, or
    /// this device can't keep up with it, is the picture's state
    /// (`Session::picture_state`), a mark, never a notice.
    pub(super) fn update(
        &mut self,
        sent_kbps: u32,
        rate: Option<pace_protocol::control::RateState>,
        held_by: Option<String>,
        codec_note: Option<String>,
    ) -> Option<Vec<String>> {
        self.sent_kbps = sent_kbps;
        self.rate = rate;
        self.held_by = held_by;
        let new_note = codec_note.is_some() && codec_note != self.codec_note;
        self.codec_note = codec_note;
        if !new_note {
            return None;
        }
        self.codec_note
            .as_ref()
            .map(|note| vec![format!("{note}.")])
    }
}

/// A notice shown for a few seconds. It arrives from the window's foot
/// when it is made, and fades where it is when its time is up.
pub(super) struct Notice {
    pub(super) lines: Vec<String>,
    pub(super) since: Instant,
    pub(super) until: Instant,
    /// What its button does, and the button's words.
    pub(super) action: Option<(Action, String)>,
}

impl Notice {
    /// News that arrived by itself (what the computer sends at, who came
    /// or went) in the place of `now`: unless `now` asks something of the
    /// person (a guest that sees nothing, with what puts it right) and
    /// still shows, which the news would otherwise sweep away unread.
    pub(super) fn news(now: &mut Option<Self>, news: Option<Self>) {
        let asking = now
            .as_ref()
            .is_some_and(|n| n.action.is_some() && Instant::now() < n.until);
        if !asking {
            *now = news;
        }
    }

    pub(super) fn new(lines: &[&str]) -> Option<Self> {
        Self::owned(lines.iter().map(|l| (*l).to_owned()).collect())
    }

    /// Shown over the picture for as long as its words take to read
    /// (`pace_client::kit::picture_notice_ms`, the same on every platform).
    pub(super) fn owned(lines: Vec<String>) -> Option<Self> {
        let now = Instant::now();
        let ms = pace_client::kit::picture_notice_ms(lines.join(" "), String::new());
        Some(Self {
            lines,
            since: now,
            until: now + Duration::from_millis(ms.into()),
            action: None,
        })
    }
}
