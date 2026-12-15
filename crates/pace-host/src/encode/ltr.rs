//! Recovery from long-term references, for an encoder that keeps a few of
//! them in numbered slots, marks a frame into one when told, refers to
//! the ones it is told to, and says afterwards what it did: AMD's AMF and
//! Media Foundation's transforms.
//!
//! About every quarter of a second a frame is marked, in turn in one of the
//! slots, never the one a recovery frame would use now. Every viewer's
//! receiver reports say which frames all of them decoded
//! (`Encoder::acknowledge`); a recovery frame refers to the newest marked
//! frame among those, alone. It counts as a recovery frame only when the
//! encoder says it referred to that one and no other long-term reference;
//! one that does not say, or did otherwise, is answered by a keyframe
//! (`picture::frames`), so an encoder that ignores the request costs what
//! a loss cost before.

/// The most slots kept.
pub const MOST: usize = 4;

/// What one frame is to do: be marked into a slot, and refer to these
/// slots alone (a bit each; 0 for an ordinary frame).
#[derive(Debug, Clone, Copy)]
pub struct Asked {
    pub mark: Option<usize>,
    pub refer: u32,
    /// For a recovery frame, the token of the frame it refers to.
    refers_to: Option<u64>,
}

#[derive(Debug)]
pub struct Slots {
    /// Slots the encoder keeps; 0 when it has none.
    count: usize,
    /// The token of the frame each slot holds, as the encoder said.
    held: [Option<u64>; MOST],
    /// The slot marked next, and frames until then.
    next: usize,
    until_mark: u32,
    mark_every: u32,
    /// Every viewer decoded every frame up to this token.
    acked: Option<u64>,
    /// A recovery frame asked for: the slot it refers to, and the token
    /// of the frame there.
    refresh: Option<(usize, u64)>,
    /// H.264 only: the last keyframe's SPS says no picture is reordered
    /// (`nal::says_no_reordering`).
    pub ordered: bool,
}

impl Slots {
    pub fn new(count: usize, fps: u32) -> Self {
        Self {
            count: count.min(MOST),
            held: [None; MOST],
            next: 0,
            until_mark: 0,
            mark_every: (fps / 4).max(4),
            acked: None,
            refresh: None,
            ordered: false,
        }
    }

    /// Whether the encoder keeps long-term references at all.
    pub fn on(&self) -> bool {
        self.count > 0
    }

    /// The slot holding the newest frame every viewer decoded from before
    /// `from`, and that frame's token.
    fn usable(&self, from: u64) -> Option<(usize, u64)> {
        let acked = self.acked?;
        self.held
            .iter()
            .enumerate()
            .take(self.count)
            .filter_map(|(slot, t)| t.map(|t| (slot, t)))
            .filter(|&(_, t)| t <= acked && t < from)
            .max_by_key(|&(_, t)| t)
    }

    /// What the frame about to be made, `made`, is to do. A keyframe is
    /// marked into the first slot.
    pub fn ask(&mut self, made: u64, force_key: bool) -> Asked {
        let refresh = self.refresh.take().filter(|_| !force_key);
        let mut asked = Asked {
            mark: None,
            refer: refresh.map_or(0, |(slot, _)| 1 << slot),
            refers_to: refresh.map(|(_, t)| t),
        };
        if self.count == 0 {
            return asked;
        }
        if force_key {
            asked.mark = Some(0);
            self.next = 1 % self.count;
            self.until_mark = self.mark_every;
        } else if refresh.is_none() {
            if self.until_mark > 0 {
                self.until_mark -= 1;
            } else {
                self.until_mark = self.mark_every;
                let kept = self.usable(made).map(|(slot, _)| slot);
                let mut slot = self.next;
                if Some(slot) == kept {
                    slot = (slot + 1) % self.count;
                }
                self.next = (slot + 1) % self.count;
                asked.mark = Some(slot);
            }
        }
        asked
    }

    /// What the encoder said of frame `token`, made as `asked`: the slot
    /// it marked it into, and the slots it referred to (a bit each), each
    /// `None` where it did not say. Returns, for a recovery frame, the
    /// first token it skips: every frame after the one it refers to.
    pub fn told(
        &mut self,
        asked: Asked,
        token: u64,
        keyframe: bool,
        marked: Option<usize>,
        referred: Option<u32>,
    ) -> Option<u64> {
        if keyframe {
            // A keyframe lets go of every reference before it.
            self.held = [None; MOST];
            self.acked = None;
        }
        if let Some(slot) = marked.filter(|&m| Some(m) == asked.mark && m < self.count) {
            self.held[slot] = Some(token);
        }
        asked
            .refers_to
            .filter(|_| !keyframe && referred == Some(asked.refer))
            .map(|t| t + 1)
    }

    /// The frames from `from` on were lost: the next frame is to refer to
    /// a long-term reference every viewer decoded, made before them. False
    /// without one.
    pub fn recover(&mut self, from: u64) -> bool {
        self.refresh = self.usable(from);
        self.refresh.is_some()
    }

    /// Every viewer decoded every frame up to `token`.
    pub fn acknowledge(&mut self, token: u64) {
        self.acked = Some(self.acked.map_or(token, |a| a.max(token)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recovery frame refers to the newest frame every viewer decoded
    /// from before the loss, and counts only when the encoder says it
    /// referred to that one alone: anything else is a keyframe's to answer.
    #[test]
    fn a_recovery_frame_refers_to_an_acknowledged_mark_and_is_checked() {
        let mut slots = Slots::new(4, 16); // a mark every 4 frames
        let mut made = 0;
        let mut frame = |slots: &mut Slots, key: bool, referred: Option<u32>| {
            let asked = slots.ask(made, key);
            let marked = asked.mark;
            let skip = slots.told(asked, made, key, marked, referred);
            made += 1;
            (asked, skip)
        };
        for n in 0..12 {
            frame(&mut slots, n == 0, Some(0));
        }
        // Marked: 0 (the keyframe) in slot 0, 5 in slot 1, 10 in slot 2.
        slots.acknowledge(7);
        assert!(!slots.recover(0), "nothing from before frame 0");
        assert!(slots.recover(9));
        let (asked, skip) = frame(&mut slots, false, Some(0b10));
        assert_eq!((asked.mark, asked.refer, skip), (None, 0b10, Some(6)));
        // Lost from 5 on: the keyframe is the newest decoded before it.
        assert!(slots.recover(5));
        let (asked, skip) = frame(&mut slots, false, Some(0b1));
        assert_eq!((asked.refer, skip), (0b1, Some(1)));
        // The encoder did otherwise: no recovery frame.
        assert!(slots.recover(9));
        let (_, skip) = frame(&mut slots, false, Some(0b11));
        assert_eq!(skip, None);
        assert!(slots.recover(9));
        let (_, skip) = frame(&mut slots, false, None);
        assert_eq!(skip, None);
        // A keyframe lets go of all of them.
        frame(&mut slots, true, Some(0));
        assert!(!slots.recover(made));
    }
}
