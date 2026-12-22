//! This computer's own encoder not keeping up: what the capture thread
//! measures of each frame of a changing screen (the grab, the hand-over
//! to the encoder, the encode and the cut into datagrams), turned into
//! the most frames a second it makes, for the ladder to ask no more.
//!
//! The network has nothing to do with this, nor the viewer. An encoder on
//! the CPU beside a game that takes the CPU, or a GPU's encoder beside one
//! that takes the GPU, makes each frame in more than the frame's slot: the
//! stream then runs at whatever rate that comes to, every frame late by
//! the one before. Asked for a little less than it makes, each frame has
//! its slot again.
//!
//! Unlike a viewer's decoder ([`super::decoder`]), the host is measured
//! while it keeps up too: a frame's time says how much room is left at
//! any frame rate.
//!
//! **Only while it has no rest between frames.** What a frame takes says
//! what the encoder can do only when frames follow each other closely:
//! encoders clock down when they are asked for little, and take longer over
//! each. A pointer moved on a still screen, 20 frames a second of 23 ms on a
//! Mac with nothing else to do, was read as an encoder that makes 43 a
//! second: it was asked for 37, and stayed there, as each cut made the next
//! reading no better. So a tick in which the frames left the capture thread
//! time to spare says nothing, and a cut is taken back now and then to see
//! whether it is still needed.

use std::time::Duration;

/// A frame that takes this share of its slot or more, at the frame rate
/// it is asked for, leaves the rest of the capture thread's turn no room:
/// the encoder is behind.
const BEHIND: f64 = 0.95;
/// The share of a tick its frames must fill for their time to say that it
/// is behind. An encoder that is behind has its next picture waiting, so
/// its frames fill all of it; a tick cuts a frame at each end.
const FILLED: f64 = 0.8;
/// The share of what it makes that it is asked for, so a frame has its
/// slot with some to spare. A Mac's media engine shares its work with
/// nothing, and is asked for all it makes: held to 0.85 of it, full-screen
/// motion came at 64 to 74 frames a second where it made 77, no sooner.
const SHARE: f64 = if cfg!(target_os = "macos") { 1.0 } else { 0.85 };
/// As [`BEHIND`], for one that is asked for less already: slower than that,
/// and not the very rate it showed.
const BEHIND_AGAIN: f64 = if SHARE < BEHIND { BEHIND } else { 1.1 };
/// The frames a second it may make and not be held to them, for the same
/// reason: nothing is gained by asking for 77 of what makes 77.
const LET_BE: f64 = if cfg!(target_os = "macos") {
    60.0
} else {
    f64::INFINITY
};
/// Ticks running, of those with frames to read, before it is asked for
/// less (a second behind) or for more (two seconds with room for a quarter
/// more than it is asked). One slow frame (the CPU's clock coming up, a
/// page fault) is not an encoder that cannot keep up, and a frame rate
/// that followed every reading would change ten times a second.
const BEHIND_TICKS: u8 = 10;
const ROOM_TICKS: u8 = 20;
/// How long a cut stands before every frame is asked for again, and the
/// longest it comes to: twice as long after each time that showed it was
/// needed. The trial costs a second of late frames when it was.
const RETRY: Duration = Duration::from_secs(5);
const RETRY_MOST: Duration = Duration::from_secs(80);

/// What this computer has shown it makes.
#[derive(Debug, Default)]
pub struct HostGauge {
    /// The most frames a second it is asked for; `None` while it keeps up
    /// with the rate agreed.
    fps: Option<u32>,
    /// Ticks running that it was behind (counted up) or had room (down),
    /// and what a frame took over them, summed.
    run: i8,
    sum_us: u64,
    /// The time since the last cut in which the screen was changing, and
    /// how long this cut stands.
    since: Duration,
    stands: Duration,
    /// Every frame is asked for again, to see: for how long so far.
    trial: Option<Duration>,
}

impl HostGauge {
    /// Takes a tick's word from the capture thread: how many frames of a
    /// changing screen it made in the `tick` since the last, and what one
    /// takes, smoothed, in microseconds. Returns the most frames a second
    /// to ask of it, or `None` while it keeps up with `max_fps`.
    pub fn update(
        &mut self,
        frames: u32,
        busy_us: u32,
        max_fps: u32,
        tick: Duration,
    ) -> Option<u32> {
        // A still screen says nothing: what was learned stands.
        if frames == 0 || busy_us == 0 {
            return self.fps;
        }
        let asked = self.fps.unwrap_or(max_fps).min(max_fps);
        let makes = SHARE * 1e6 / busy_us as f64;
        let filled = frames as f64 * busy_us as f64 >= FILLED * tick.as_micros() as f64;
        let most = match self.fps {
            Some(_) => BEHIND_AGAIN,
            None => BEHIND,
        };
        let behind = busy_us as f64 * asked as f64 >= most * 1e6 && busy_us as f64 * LET_BE > 1e6;
        let way: i8 = if filled && behind {
            1
        } else if self.fps.is_some() && makes >= 1.25 * asked as f64 {
            -1
        } else {
            0
        };
        if self.fps.is_some() && way <= 0 {
            self.since += tick;
            if self.since >= self.stands {
                tracing::debug!("asking this computer's encoder for every frame again, to see");
                (self.fps, self.trial) = (None, Some(Duration::ZERO));
                (self.run, self.sum_us) = (0, 0);
                return None;
            }
        }
        // A trial it came through: the next cut starts over.
        if let Some(for_) = &mut self.trial
            && way <= 0
        {
            *for_ += tick;
            if *for_ >= RETRY {
                tracing::info!("this computer's encoder keeps up again: making every frame");
                (self.trial, self.stands) = (None, Duration::ZERO);
            }
        }
        if way == 0 || way != self.run.signum() {
            (self.run, self.sum_us) = (0, 0);
        }
        if way == 0 {
            return self.fps;
        }
        self.run += way;
        self.sum_us += busy_us as u64;
        let ticks = self.run.unsigned_abs();
        if ticks < if way > 0 { BEHIND_TICKS } else { ROOM_TICKS } {
            return self.fps;
        }
        // What a frame took over the run, not at its last tick.
        let busy = self.sum_us as f64 / ticks as f64 / 1e6;
        (self.run, self.sum_us) = (0, 0);
        let fps = ((SHARE / busy) as u32).max(1);
        if self.fps.is_none() && self.trial.is_none() {
            tracing::info!(
                "this computer's encoder is behind: a frame takes {:.1} ms to capture and \
                 encode, and {max_fps} a second leave {:.1} ms each; making what it keeps up with",
                busy * 1e3,
                1e3 / max_fps as f64
            );
        } else if fps >= max_fps {
            tracing::info!("this computer's encoder keeps up again: making every frame");
        }
        if way > 0 {
            self.stands = (self.stands * 2).clamp(RETRY, RETRY_MOST);
            (self.since, self.trial) = (Duration::ZERO, None);
        }
        self.fps = (fps < max_fps).then_some(fps);
        self.fps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_millis(100);

    /// `seconds` of a screen that changes all the time, on an encoder that
    /// takes `ms` a frame, with 120 a second agreed.
    fn run(gauge: &mut HostGauge, ms: f64, seconds: u32) -> Option<u32> {
        (0..seconds * 10)
            .map(|_| {
                let asked = gauge.fps.unwrap_or(120) as f64;
                let frames = (100.0 / ms).min(asked / 10.0).round() as u32;
                gauge.update(frames, (ms * 1e3) as u32, 120, TICK)
            })
            .last()
            .unwrap()
    }

    #[test]
    fn an_encoder_slower_than_its_slot_is_asked_for_what_it_makes() {
        // 25 ms a frame where 120 a second leave 8.3: it makes 40.
        let mut gauge = HostGauge::default();
        assert_eq!(
            run(&mut gauge, 25.0, 1),
            Some((SHARE * 40.0) as u32),
            "its share of the 40 it makes"
        );
        // Left there but for a second in every so many, ever fewer.
        let asked: Vec<_> = (0..200).map(|_| run(&mut gauge, 25.0, 1)).collect();
        let tried = asked.iter().filter(|fps| fps.is_none()).count();
        assert!((2..=8).contains(&tried), "{tried} s of 200 spent trying");
        assert!(
            asked
                .iter()
                .flatten()
                .all(|&fps| fps == (SHARE * 40.0) as u32)
        );
        // The game beside it ends.
        assert_eq!(run(&mut gauge, 5.0, 3), None);
        assert_eq!(run(&mut gauge, 5.0, 60), None);
    }

    #[test]
    fn slow_frames_for_a_moment_and_a_still_screen_change_nothing() {
        let mut gauge = HostGauge::default();
        assert_eq!(run(&mut gauge, 4.0, 5), None);
        // Half a second of slow frames: a build starting beside it.
        assert_eq!(gauge.update(4, 30_000, 120, TICK), None);
        for _ in 0..4 {
            assert_eq!(gauge.update(4, 30_000, 120, TICK), None);
        }
        assert_eq!(run(&mut gauge, 4.0, 1), None);
        run(&mut gauge, 25.0, 2);
        assert_eq!(gauge.update(0, 0, 120, TICK), Some((SHARE * 40.0) as u32));
    }

    #[test]
    fn an_encoder_that_rests_between_frames_is_not_behind() {
        // A pointer moved on a still screen, on an M1 Pro: 30 frames a
        // second, and 23 ms over each as its clock is down.
        let mut gauge = HostGauge::default();
        for _ in 0..600 {
            assert_eq!(gauge.update(3, 23_000, 120, TICK), None);
        }
    }
}
