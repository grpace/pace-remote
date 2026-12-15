//! Playing a little faster or slower than the sound came, here rather than
//! in each platform's player: SDL's stream, iOS's varispeed and Android's
//! track each did it their own way, SDL's clicked as the speed changed,
//! and Android's low-latency track refuses a change of rate
//! (`AudioTrack::setSampleRate` in AOSP), so clock drift was never taken
//! up there.
//!
//! Each sample handed to the device is read from the decoded sound at a
//! position that moves on by `speed` samples a sample, between them by a
//! windowed sinc of 16 taps: at a speed of exactly 1 and a whole position
//! that is the sound itself, untouched. The speed glides to what the
//! buffer asks over about half a second, so a change is never a step.
//!
//! It also takes sound out when far too much is waiting, by a crossfade
//! where the sound before and after match best ([`Resampler::cut`]),
//! never by a jump, and fades in where playback starts from silence.

use pace_protocol::audio::{CHANNELS, SAMPLE_RATE};
use std::collections::VecDeque;

/// Taps on each side of the position read.
const HALF: usize = 8;
const TAPS: usize = 2 * HALF;
/// Positions between two samples the kernel is worked out for; the ones
/// between those are interpolated.
const PHASES: usize = 256;
/// How fast the speed may change, per sample: a change of 0.5%, the most
/// the buffer asks, takes half a second.
const GLIDE: f64 = 0.005 / (SAMPLE_RATE as f64 / 2.0);
/// A crossfade's length, and how far either way a cut looks for the best
/// place: 5 ms and 2.5 ms.
const FADE: usize = SAMPLE_RATE as usize / 200;
const SEARCH: usize = FADE / 2;

pub(crate) struct Resampler {
    /// `kernel[p * TAPS + t]`: tap `t` at phase `p` of `PHASES` (and one
    /// more, phase 1.0, to interpolate the last against).
    kernel: Vec<f32>,
    /// Where the next sample is read, in samples (per channel) from the
    /// front of the decoded sound; what is before it is kept as long as
    /// the kernel reaches back to it.
    pos: f64,
    /// The speed now, and the one it glides toward.
    speed: f64,
    pub(crate) wanted: f64,
    /// Samples of fade-in still to apply at the front, after silence.
    fade_in: usize,
}

impl Resampler {
    pub(crate) fn new() -> Self {
        let mut kernel = vec![0.0; (PHASES + 1) * TAPS];
        for p in 0..=PHASES {
            let frac = p as f64 / PHASES as f64;
            for t in 0..TAPS {
                // Tap t multiplies the sample at offset t - HALF + 1 from
                // the one before the position, so its distance from the
                // position is (t - HALF + 1) - frac.
                let x = (t as f64 - HALF as f64 + 1.0) - frac;
                kernel[p * TAPS + t] = (sinc(x) * window(x)) as f32;
            }
        }
        Self {
            kernel,
            pos: HALF as f64 - 1.0,
            speed: 1.0,
            wanted: 1.0,
            fade_in: 0,
        }
    }

    /// Playback starts afresh, after silence: `decoded` is about to be
    /// filled from nothing. What it reads before the first sample is
    /// silence, and the first 5 ms fade in.
    pub(crate) fn restart(&mut self, decoded: &mut VecDeque<f32>) {
        decoded.clear();
        decoded.extend(std::iter::repeat_n(0.0, (HALF - 1) * CHANNELS));
        self.pos = HALF as f64 - 1.0;
        self.fade_in = FADE;
    }

    /// Samples (per channel) of `decoded` not yet read.
    pub(crate) fn ahead(&self, decoded: &VecDeque<f32>) -> f64 {
        (decoded.len() / CHANNELS) as f64 - self.pos
    }

    /// Adds newly decoded sound to `decoded`, fading it in after silence.
    pub(crate) fn push(&mut self, decoded: &mut VecDeque<f32>, sound: &[f32]) {
        for frame in sound.as_chunks::<CHANNELS>().0 {
            let g = if self.fade_in > 0 {
                self.fade_in -= 1;
                raised_cosine((FADE - self.fade_in) as f32 / FADE as f32)
            } else {
                1.0
            };
            decoded.extend(frame.iter().map(|s| s * g));
        }
    }

    /// Fills `out` (interleaved) from `decoded` for as long as there is
    /// enough of it. Returns how many samples (per channel) were written.
    pub(crate) fn read(&mut self, decoded: &mut VecDeque<f32>, out: &mut [f32]) -> usize {
        let frames = out.len() / CHANNELS;
        let mut written = 0;
        {
            let src = decoded.make_contiguous();
            let have = src.len() / CHANNELS;
            while written < frames && (self.pos as usize) + HALF < have {
                let i = self.pos as usize;
                let frac = self.pos - i as f64;
                // The kernel at this phase, between the two worked out.
                let p = frac * PHASES as f64;
                let p0 = (p as usize).min(PHASES - 1);
                let w = (p - p0 as f64) as f32;
                let (k0, k1) = (
                    &self.kernel[p0 * TAPS..(p0 + 1) * TAPS],
                    &self.kernel[(p0 + 1) * TAPS..(p0 + 2) * TAPS],
                );
                let first = (i + 1 - HALF) * CHANNELS;
                let mut acc = [0.0f32; CHANNELS];
                for t in 0..TAPS {
                    let k = k0[t] + (k1[t] - k0[t]) * w;
                    let at = first + t * CHANNELS;
                    for (c, a) in acc.iter_mut().enumerate() {
                        *a += src[at + c] * k;
                    }
                }
                out[written * CHANNELS..(written + 1) * CHANNELS].copy_from_slice(&acc);
                written += 1;
                // Glide toward the speed asked for.
                self.speed += (self.wanted - self.speed).clamp(-GLIDE, GLIDE);
                self.pos += self.speed;
            }
        }
        // Let go of what the kernel no longer reaches.
        let done = (self.pos as usize + 1).saturating_sub(HALF);
        decoded.drain(..done * CHANNELS);
        self.pos -= done as f64;
        written
    }

    /// Takes about `want` samples (per channel) out of what waits in
    /// `decoded`, crossfading the sound before the cut into the sound
    /// after it where they match best, so nothing clicks. Needs `want`,
    /// a crossfade and a little to search waiting beyond what is read
    /// next; takes nothing otherwise. Returns how many it took.
    pub(crate) fn cut(&mut self, decoded: &mut VecDeque<f32>, want: usize) -> usize {
        // The cut starts past what the kernel reads next.
        let from = self.pos as usize + HALF + 1;
        let have = decoded.len() / CHANNELS;
        if want <= SEARCH || from + want + SEARCH + FADE > have {
            return 0;
        }
        let src = decoded.make_contiguous();
        // Where the sound after the cut is most like the sound it follows.
        let similarity = |n: usize| {
            let (mut xy, mut xx, mut yy) = (0.0f32, 0.0f32, 0.0f32);
            for i in 0..FADE * CHANNELS {
                let (x, y) = (src[from * CHANNELS + i], src[(from + n) * CHANNELS + i]);
                xy += x * y;
                xx += x * x;
                yy += y * y;
            }
            if xx * yy > 0.0 {
                xy / (xx * yy).sqrt()
            } else {
                0.0
            }
        };
        let n = (want - SEARCH..=want + SEARCH)
            .step_by(4)
            .map(|n| (n, similarity(n)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(want, |(n, _)| n);
        for i in 0..FADE {
            let g = raised_cosine(i as f32 / FADE as f32);
            for c in 0..CHANNELS {
                let (x, y) = (
                    src[(from + i) * CHANNELS + c],
                    src[(from + n + i) * CHANNELS + c],
                );
                src[(from + i) * CHANNELS + c] = x * (1.0 - g) + y * g;
            }
        }
        decoded.drain((from + FADE) * CHANNELS..(from + FADE + n) * CHANNELS);
        n
    }
}

/// 0 at 0, 1 at 1, smoothly.
fn raised_cosine(x: f32) -> f32 {
    0.5 - 0.5 * (std::f32::consts::PI * x).cos()
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        let px = std::f64::consts::PI * x;
        px.sin() / px
    }
}

/// A Blackman-Harris window over the kernel's span, `x` from its middle.
fn window(x: f64) -> f64 {
    let n = (x + HALF as f64) / TAPS as f64;
    if !(0.0..=1.0).contains(&n) {
        return 0.0;
    }
    let a = 2.0 * std::f64::consts::PI * n;
    0.35875 - 0.48829 * a.cos() + 0.14128 * (2.0 * a).cos() - 0.01168 * (3.0 * a).cos()
}
