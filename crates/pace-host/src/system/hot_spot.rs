//! The hot spot of a pointer image read from a graphics card's pointer
//! plane, where the card does not say it (real hardware has no HOTSPOT
//! property; a virtual machine's driver does).
//!
//! It can only be worked out as where the service put the pointer less
//! where the card draws the image. Those two are read at different
//! moments: while the pointer moves the plane trails the newest position,
//! and the desk's own mouse moves the plane without the service putting
//! the pointer anywhere. A difference taken then is off by however far
//! the pointer moved, so it is taken only while both stand still, and
//! kept per image: a hot spot belongs to the image, not to the moment.
//!
//! An image is not sent before its hot spot is known (a viewer keeps the
//! first hot spot it gets for an image: `pace_protocol::control::SteadyCursor`),
//! unless the pointer never stands still for it for [`WAIT`]: then it goes
//! with its top left.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// How long a new image waits for its hot spot to be learned before it is
/// sent with its top left: the desk's mouse moving the pointer teaches
/// nothing, and a viewer watching it should still see the shape change.
pub const WAIT: Duration = Duration::from_secs(1);

/// What one look at the pointer saw.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Look {
    image: u64,
    plane: (i32, i32),
    placed: (i32, i32),
}

/// A hot spot worked out for one image.
struct Learned {
    hot: (i32, i32),
    /// Where the pointer had been put when it was worked out.
    placed: (i32, i32),
    /// Seen again with the pointer put somewhere else: a stale position
    /// (the desk's mouse moved it since) cannot agree with itself twice.
    sure: bool,
}

/// More images than a desktop shows in a session; past it the cache
/// starts again rather than grow.
const MOST: usize = 128;

/// Hot spots learned per image, by a hash of its pixels.
#[derive(Default)]
pub struct HotSpots {
    known: HashMap<u64, Learned>,
    last: Option<Look>,
    /// The image shown with no hot spot known, since when.
    unknown: Option<(u64, Instant)>,
}

/// A hash of an image's size and pixels, which names it in [`HotSpots`].
pub fn image_hash(size: (u32, u32), rgba: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    size.hash(&mut hasher);
    rgba.hash(&mut hasher);
    hasher.finish()
}

impl HotSpots {
    /// The hot spot to send `image` (of `size`, drawn at `plane`) with,
    /// given where the service last put the pointer; `None` while it is
    /// not known and the image should wait. Always inside the image.
    pub fn hot(
        &mut self,
        image: u64,
        size: (u32, u32),
        plane: (i32, i32),
        placed: Option<(i32, i32)>,
        now: Instant,
    ) -> Option<(i32, i32)> {
        if let Some(placed) = placed {
            let look = Look {
                image,
                plane,
                placed,
            };
            // Still: the same image in the same place, and the pointer
            // not put anywhere new, since the last look.
            if self.last == Some(look) {
                self.learn(image, size, plane, placed);
            }
            self.last = Some(look);
        } else {
            self.last = None;
        }
        if let Some(learned) = self.known.get(&image) {
            self.unknown = None;
            return Some(learned.hot);
        }
        let since = match self.unknown {
            Some((waiting, since)) if waiting == image => since,
            _ => self.unknown.insert((image, now)).1,
        };
        (now.duration_since(since) >= WAIT).then_some((0, 0))
    }

    fn learn(&mut self, image: u64, size: (u32, u32), plane: (i32, i32), placed: (i32, i32)) {
        let hot = (placed.0 - plane.0, placed.1 - plane.1);
        let inside = (0..size.0 as i32).contains(&hot.0) && (0..size.1 as i32).contains(&hot.1);
        if !inside {
            return;
        }
        if self.known.len() >= MOST && !self.known.contains_key(&image) {
            self.known.clear();
        }
        let learned = self.known.entry(image).or_insert(Learned {
            hot,
            placed,
            sure: false,
        });
        if learned.sure || learned.placed == placed {
            return;
        }
        if learned.hot == hot {
            learned.sure = true;
        } else {
            *learned = Learned {
                hot,
                placed,
                sure: false,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (64, 64);
    const ARROW: u64 = 1;
    const BEAM: u64 = 2;

    #[test]
    fn a_moving_pointer_teaches_nothing() {
        let (mut spots, now) = (HotSpots::default(), Instant::now());
        // The plane trails each newly put position by some pixels: the
        // difference wanders, and none of it is taken.
        for i in 0..50 {
            let placed = (100 + i * 7, 200 + i * 3);
            let plane = (placed.0 - 4 - (i % 5) * 9, placed.1 - 4 - (i % 3) * 11);
            assert_eq!(spots.hot(BEAM, SIZE, plane, Some(placed), now), None);
        }
        // Until it has waited long enough to go with its top left.
        let later = now + WAIT;
        assert_eq!(
            spots.hot(BEAM, SIZE, (5, 5), Some((900, 9)), later),
            Some((0, 0))
        );
    }

    #[test]
    fn a_still_pointer_teaches_the_image_its_hot_spot() {
        let (mut spots, now) = (HotSpots::default(), Instant::now());
        let (plane, placed) = ((300, 400), (316, 420));
        assert_eq!(spots.hot(BEAM, SIZE, plane, Some(placed), now), None);
        assert_eq!(
            spots.hot(BEAM, SIZE, plane, Some(placed), now),
            Some((16, 20))
        );
        // Moving again, it keeps what it learned for that image, however
        // far the plane trails.
        for i in 1..30 {
            let placed = (316 + i * 13, 420 - i * 5);
            let trailing = (placed.0 - 16 - i * 6, placed.1 - 20 + i * 2);
            assert_eq!(
                spots.hot(BEAM, SIZE, trailing, Some(placed), now),
                Some((16, 20))
            );
        }
        // Another image knows nothing yet.
        assert_eq!(
            spots.hot(ARROW, SIZE, (10, 10), Some((900, 900)), now),
            None
        );
    }

    #[test]
    fn a_difference_outside_the_image_is_refused() {
        let (mut spots, now) = (HotSpots::default(), Instant::now());
        // The desk's mouse took the pointer far from where the service
        // put it.
        for _ in 0..3 {
            assert_eq!(
                spots.hot(ARROW, SIZE, (800, 50), Some((100, 100)), now),
                None
            );
        }
    }

    #[test]
    fn a_stale_position_is_replaced_and_a_confirmed_one_is_kept() {
        let (mut spots, now) = (HotSpots::default(), Instant::now());
        let stale = ((90, 90), Some((130, 120)));
        // A stale put position that happens to land inside the image.
        spots.hot(ARROW, SIZE, stale.0, stale.1, now);
        assert_eq!(
            spots.hot(ARROW, SIZE, stale.0, stale.1, now),
            Some((40, 30))
        );
        // The real one, seen still at two places, replaces it and holds.
        for placed in [(500, 500), (700, 300)] {
            let plane = (placed.0 - 2, placed.1 - 1);
            spots.hot(ARROW, SIZE, plane, Some(placed), now);
            assert_eq!(
                spots.hot(ARROW, SIZE, plane, Some(placed), now),
                Some((2, 1))
            );
        }
        // Once confirmed, another stale stillness changes nothing.
        spots.hot(ARROW, SIZE, stale.0, stale.1, now);
        assert_eq!(spots.hot(ARROW, SIZE, stale.0, stale.1, now), Some((2, 1)));
    }
}
