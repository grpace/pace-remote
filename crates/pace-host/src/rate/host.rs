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
//! any frame rate, so nothing is tried on a guess.

/// A frame that takes this share of its slot or more, at the frame rate
/// it is asked for, leaves the rest of the capture thread's turn no room:
/// the encoder is behind.
const BEHIND: f64 = 0.95;
/// The share of what it makes that it is asked for, so a frame has its
/// slot with some to spare.
const SHARE: f64 = 0.85;
/// Ticks running, of those with frames to read, before it is asked for
/// less (a second behind) or for more (two seconds with room for a quarter
/// more than it is asked). One slow frame (the CPU's clock coming up, a
/// page fault) is not an encoder that cannot keep up, and a frame rate
/// that followed every reading would change ten times a second.
const BEHIND_TICKS: u8 = 10;
const ROOM_TICKS: u8 = 20;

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
}

impl HostGauge {
    /// Takes a tick's word from the capture thread: how many frames of a
    /// changing screen it made since the last, and what one takes,
    /// smoothed, in microseconds. Returns the most frames a second to ask
    /// of it, or `None` while it keeps up with `max_fps`.
    pub fn update(&mut self, frames: u32, busy_us: u32, max_fps: u32) -> Option<u32> {
        // A still screen says nothing: what was learned stands.
        if frames == 0 || busy_us == 0 {
            return self.fps;
        }
        let asked = self.fps.unwrap_or(max_fps).min(max_fps);
        let makes = SHARE * 1e6 / busy_us as f64;
        let way: i8 = if busy_us as f64 * asked as f64 >= BEHIND * 1e6 {
            1
        } else if self.fps.is_some() && makes >= 1.25 * asked as f64 {
            -1
        } else {
            0
        };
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
        if self.fps.is_none() {
            tracing::info!(
                "this computer's encoder is behind: a frame takes {:.1} ms to capture and \
                 encode, and {max_fps} a second leave {:.1} ms each; making what it keeps up with",
                busy * 1e3,
                1e3 / max_fps as f64
            );
        } else if fps >= max_fps {
            tracing::info!("this computer's encoder keeps up again: making every frame");
        }
        self.fps = (fps < max_fps).then_some(fps);
        self.fps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `seconds` of frames that each take `ms`, at 120 a second agreed.
    fn run(gauge: &mut HostGauge, ms: f64, seconds: u32) -> Option<u32> {
        (0..seconds * 10)
            .map(|_| gauge.update(10, (ms * 1e3) as u32, 120))
            .last()
            .unwrap()
    }

    #[test]
    fn an_encoder_slower_than_its_slot_is_asked_for_what_it_makes() {
        // 25 ms a frame where 120 a second leave 8.3: it makes 40.
        let mut gauge = HostGauge::default();
        assert_eq!(
            run(&mut gauge, 25.0, 1),
            Some(34),
            "0.85 of the 40 it makes"
        );
        assert_eq!(run(&mut gauge, 25.0, 30), Some(34), "and left there");
        // The game beside it ends. 8 ms is no room at 120 a second (96% of
        // a slot): more frames, still fewer than agreed. 5 ms is.
        assert_eq!(run(&mut gauge, 8.0, 5), Some(106));
        assert_eq!(run(&mut gauge, 5.0, 3), None);
    }

    #[test]
    fn slow_frames_for_a_moment_and_a_still_screen_change_nothing() {
        let mut gauge = HostGauge::default();
        assert_eq!(run(&mut gauge, 4.0, 5), None);
        // Half a second of slow frames: a build starting beside it.
        for _ in 0..5 {
            assert_eq!(gauge.update(10, 30_000, 120), None);
        }
        assert_eq!(run(&mut gauge, 4.0, 1), None);
        run(&mut gauge, 25.0, 2);
        assert_eq!(gauge.update(0, 0, 120), Some(34));
    }
}
