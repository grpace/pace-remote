//! A timecode drawn on screen as black and white cells, so a viewer can
//! read from the video itself when a frame was drawn. Reading it back at
//! present time gives latency that includes everything between the two:
//! the wait for capture, encode, network, decode and present.
//!
//! One row of cells, left to right: white, black (to prove the strip is
//! there), 32 bits of milliseconds since the Unix epoch (high bit first),
//! 8 check bits, and one cell that flips on every mouse click.

pub const CELL_W: usize = 16;
pub const CELL_H: usize = 32;
pub const CELLS: usize = 2 + 32 + 8 + 1;
pub const WIDTH: usize = CELLS * CELL_W;
pub const HEIGHT: usize = CELL_H;

/// Index of the cell that flips on a click; the place to click.
pub const TOGGLE_CELL: usize = CELLS - 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    /// Low 32 bits of the Unix time in milliseconds when the strip was drawn.
    pub time_ms: u32,
    pub toggle: bool,
}

fn check(time_ms: u32) -> u8 {
    time_ms.to_be_bytes().iter().fold(0xA5, |acc, b| acc ^ b)
}

impl Reading {
    /// Which cells are white.
    pub fn cells(&self) -> [bool; CELLS] {
        let mut cells = [false; CELLS];
        cells[0] = true;
        for bit in 0..32 {
            cells[2 + bit] = self.time_ms >> (31 - bit) & 1 == 1;
        }
        let sum = check(self.time_ms);
        for bit in 0..8 {
            cells[34 + bit] = sum >> (7 - bit) & 1 == 1;
        }
        cells[TOGGLE_CELL] = self.toggle;
        cells
    }

    /// Reads the strip from the top-left of a luma plane. `None` when the
    /// strip is absent or was caught half-drawn.
    pub fn from_luma(luma: &[u8], stride: usize, width: usize, height: usize) -> Option<Self> {
        Self::from_samples(width, height, |x, y| luma[y * stride + x])
    }

    /// Reads the strip from any picture, given the brightness of the pixel
    /// at `(x, y)`. The strip is black and white, so for RGB any one
    /// channel will do.
    pub fn from_samples(
        width: usize,
        height: usize,
        brightness: impl Fn(usize, usize) -> u8,
    ) -> Option<Self> {
        if width < WIDTH || height < HEIGHT {
            return None;
        }
        // Average a small patch at each cell's center: compression blurs
        // edges, not centers.
        let sample = |cell: usize| -> u32 {
            let (cx, cy) = (cell * CELL_W + CELL_W / 2, CELL_H / 2);
            let mut sum = 0u32;
            for y in cy - 2..cy + 2 {
                for x in cx - 2..cx + 2 {
                    sum += brightness(x, y) as u32;
                }
            }
            sum / 16
        };
        // Reject mid-gray: a clean strip is near black or near white in
        // both limited-range and full-range video.
        let bit = |cell: usize| match sample(cell) {
            0..=80 => Some(false),
            160.. => Some(true),
            _ => None,
        };
        // The first cell must read white and the second black.
        if !bit(0)? || bit(1)? {
            return None;
        }
        let mut time_ms = 0u32;
        for i in 0..32 {
            time_ms = time_ms << 1 | bit(2 + i)? as u32;
        }
        let mut sum = 0u8;
        for i in 0..8 {
            sum = sum << 1 | bit(34 + i)? as u8;
        }
        (sum == check(time_ms)).then_some(Self {
            time_ms,
            toggle: bit(TOGGLE_CELL).unwrap_or(false),
        })
    }
}

/// Low 32 bits of the current Unix time in milliseconds.
pub fn now_ms() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u32)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint(reading: Reading, white: u8, black: u8) -> Vec<u8> {
        let mut luma = vec![black; WIDTH * HEIGHT];
        for (cell, on) in reading.cells().iter().enumerate() {
            for y in 0..CELL_H {
                for x in 0..CELL_W {
                    luma[y * WIDTH + cell * CELL_W + x] = if *on { white } else { black };
                }
            }
        }
        luma
    }

    #[test]
    fn reads_back_what_was_drawn_in_either_video_range() {
        for (white, black) in [(255, 0), (235, 16)] {
            for reading in [
                Reading {
                    time_ms: 0,
                    toggle: false,
                },
                Reading {
                    time_ms: u32::MAX,
                    toggle: true,
                },
                Reading {
                    time_ms: 0xDEAD_BEEF,
                    toggle: false,
                },
            ] {
                let luma = paint(reading, white, black);
                assert_eq!(
                    Reading::from_luma(&luma, WIDTH, WIDTH, HEIGHT),
                    Some(reading)
                );
            }
        }
    }

    #[test]
    fn rejects_a_torn_or_missing_strip() {
        // The high half of one timecode with the low half and check bits of
        // another: what a capture between two draws would look like.
        let a = paint(
            Reading {
                time_ms: 0x1234_0000,
                toggle: false,
            },
            235,
            16,
        );
        let b = paint(
            Reading {
                time_ms: 0x0000_5678,
                toggle: false,
            },
            235,
            16,
        );
        let split = (2 + 16) * CELL_W;
        let mut torn = a.clone();
        for y in 0..HEIGHT {
            let row = y * WIDTH;
            torn[row + split..row + WIDTH].copy_from_slice(&b[row + split..row + WIDTH]);
        }
        assert_eq!(Reading::from_luma(&torn, WIDTH, WIDTH, HEIGHT), None);
        // A desktop with no strip on it.
        assert_eq!(
            Reading::from_luma(&vec![128; WIDTH * HEIGHT], WIDTH, WIDTH, HEIGHT),
            None
        );
        assert_eq!(
            Reading::from_luma(&vec![16; WIDTH * HEIGHT], WIDTH, WIDTH, HEIGHT),
            None
        );
        // A frame smaller than the strip.
        assert_eq!(Reading::from_luma(&a, WIDTH, WIDTH - 1, HEIGHT), None);
    }
}
