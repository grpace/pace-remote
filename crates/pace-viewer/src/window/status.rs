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

    /// How long the picture on the window has stood, with none after it.
    pub(super) fn quiet_for(&self, now: Instant) -> Duration {
        self.last_frame
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last))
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

    /// Closes a one-second window: whether one closed. Frames given up on
    /// mark ten seconds as troubled.
    pub(super) fn tick(&mut self, now: Instant, given_up: u64) -> bool {
        let elapsed = now - self.since;
        if elapsed < Duration::from_secs(1) {
            return false;
        }
        self.fps = self.frames as f32 / elapsed.as_secs_f32();
        if self.delay_n > 0 {
            self.delay_ms = Some(self.delay_sum / self.delay_n as f32);
        }
        if let Some(t) = self.trace.as_mut() {
            use std::io::Write;
            let mean = (self.delay_n > 0).then_some(self.delay_sum / self.delay_n as f32);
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
        true
    }

    /// Frames were given up on lately.
    pub(super) fn troubled(&self) -> bool {
        self.trouble_until.is_some_and(|t| Instant::now() < t)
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
            Self::Gpu => "Hardware",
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

/// What Statistics and the Meter say, from the core's numbers, read once a
/// second (`Session::stats` counts from one reading to the next).
#[derive(Default)]
pub(super) struct Measured {
    /// The Meter's lit bars, 4 the best; 0 before the first reading.
    pub(super) bars: u8,
    /// The delay, as every app says it.
    pub(super) delay: String,
    pub(super) delay_ms: f64,
    /// Statistics' facts, a line each as "Name\tValue", then its notes.
    pub(super) facts: String,
    /// The line Keep in View keeps over the picture.
    pub(super) brief: String,
}

impl View<'_> {
    /// Reads how the session goes, once a second.
    pub(super) fn measure(&mut self) {
        let stats = self.session.stats();
        let level = pace_client::quality_level(stats.clone(), self.recent.troubled());
        let shown = pace_client::PictureShown {
            width: self.video_size.0,
            height: self.video_size.1,
            decoder: self.drawn.map_or("", Drawn::label).to_owned(),
        };
        let delay = pace_client::delay_words(stats.clone());
        let delay_ms = stats.delay_ms;
        let said = self.session.statistics(stats, level, shown);
        let facts = said
            .facts
            .iter()
            .map(|f| format!("{}\t{}", f.name, f.value));
        let facts: Vec<_> = facts.chain(said.notes).collect();
        let kept = self.session.statistics_kept() && said.brief != self.measured.brief;
        self.redraw |= kept || self.bar.is_open();
        self.measured = Measured {
            bars: 4 - level.min(3),
            delay,
            delay_ms,
            facts: facts.join("\n"),
            brief: said.brief,
        };
    }
}
