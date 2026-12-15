//! Sound capture on Linux, straight from PipeWire: what the default output
//! plays, through the C shim in `shim/pipewire.c`.
//!
//! Beside what a PulseAudio monitor gives, this leaves GNOME's microphone
//! icon off while a viewer is connected: the shell lights it for any
//! program PipeWire's PulseAudio server lists as recording, whatever it
//! records, and a stream of the class this one has is not on that list.
//! Where PipeWire is not running, `linux::Sound` uses PulseAudio.
//!
//! PipeWire hands each buffer over on its own data thread, which leaves
//! the samples here ([`Waiting`]) and gives the buffer straight back; the
//! encoder's thread takes a frame at a time from what waits. So a reader
//! that is late (a busy machine, or the system service asking the owner's
//! helper for each frame) delays the sound but loses none of it.

use crate::{audio::duration_of, platform::SoundCapture};
use anyhow::bail;
use pace_protocol::audio::{CHANNELS, SAMPLE_RATE};
use std::{
    collections::VecDeque,
    ffi::{CStr, c_char, c_int, c_void},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

const ERR_LEN: usize = 512;

/// How much PipeWire gathers before handing it over: the capture's share
/// of the delay. The whole graph runs at the smallest any stream asks, so
/// this is also what every other program playing sound must keep up with.
const FRAGMENT_FRAMES: u32 = SAMPLE_RATE / 200;

/// How long a read waits before saying nothing is playing.
const QUIET: Duration = Duration::from_millis(250);

/// How much sound may wait for a reader that fell behind; past that the
/// oldest goes, since sound this late is worth nothing to the viewer.
const MOST_WAITING: Duration = Duration::from_millis(250);

#[repr(C)]
struct RawSound {
    _private: [u8; 0],
}

type Take = unsafe extern "C" fn(user: *mut c_void, samples: *const f32, frames: u32, age_us: u64);

unsafe extern "C" {
    fn pace_pws_open(
        rate: u32,
        channels: u32,
        frames: u32,
        take: Take,
        user: *mut c_void,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut RawSound;
    fn pace_pws_iterate(
        p: *mut RawSound,
        timeout_ms: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_pws_close(p: *mut RawSound);
}

fn message(err: &[c_char]) -> String {
    // SAFETY: the shim NUL-terminates what it writes, and the buffer
    // starts zeroed.
    unsafe { CStr::from_ptr(err.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

/// What PipeWire has captured and no frame has taken yet.
struct Waiting {
    samples: Mutex<Samples>,
    came: Condvar,
}

struct Samples {
    /// Interleaved, oldest first; never grows past its first capacity.
    queue: VecDeque<f32>,
    /// When the newest sample came, and how long before that it was
    /// played.
    newest: Option<(Instant, Duration)>,
    /// Samples per channel let go because the reader fell too far behind.
    dropped: u64,
}

/// PipeWire's data thread hands a buffer over.
///
/// # Safety
/// `user` is the `Waiting` the capture holds until the stream is closed,
/// and `samples` holds `frames` frames of `CHANNELS` floats.
unsafe extern "C" fn take(user: *mut c_void, samples: *const f32, frames: u32, age_us: u64) {
    // SAFETY: as the function's contract says.
    let (waiting, samples) = unsafe {
        (
            &*(user as *const Waiting),
            std::slice::from_raw_parts(samples, frames as usize * CHANNELS),
        )
    };
    let mut s = waiting.samples.lock().unwrap_or_else(|e| e.into_inner());
    let room = s.queue.capacity() - s.queue.len();
    if samples.len() > room {
        let over = (samples.len() - room).min(s.queue.len());
        s.queue.drain(..over);
        s.dropped += (over / CHANNELS) as u64;
    }
    let keep = samples.len().min(s.queue.capacity());
    s.queue.extend(&samples[samples.len() - keep..]);
    s.newest = Some((Instant::now(), Duration::from_micros(age_us)));
    drop(s);
    waiting.came.notify_one();
}

pub struct PipewireCapture {
    raw: *mut RawSound,
    waiting: Arc<Waiting>,
    frame_samples: usize,
}

// SAFETY: the stream's loop is run from one thread at a time, which
// `&mut self` guarantees; what PipeWire's data thread shares with it is
// behind `Waiting`'s lock.
unsafe impl Send for PipewireCapture {}

impl Drop for PipewireCapture {
    fn drop(&mut self) {
        let dropped = self
            .waiting
            .samples
            .lock()
            .map(|s| s.dropped)
            .unwrap_or_default();
        if dropped > 0 {
            tracing::info!(
                "sound capture: {} ms let go because the encoder fell behind",
                dropped * 1000 / SAMPLE_RATE as u64
            );
        }
        // SAFETY: `raw` came from `pace_pws_open` and is closed once; once
        // closed, the data thread no longer calls `take` with `waiting`,
        // which is dropped after this.
        unsafe { pace_pws_close(self.raw) }
    }
}

impl SoundCapture for PipewireCapture {
    /// Only the default output: a source named for testing is PulseAudio's
    /// name for it, and goes there.
    fn open(source: Option<&str>, frame_samples: usize) -> anyhow::Result<Self> {
        if source.is_some() {
            bail!("a named source is read through PulseAudio");
        }
        let most = SAMPLE_RATE as usize * MOST_WAITING.as_millis() as usize / 1000;
        let waiting = Arc::new(Waiting {
            samples: Mutex::new(Samples {
                queue: VecDeque::with_capacity(most * CHANNELS),
                newest: None,
                dropped: 0,
            }),
            came: Condvar::new(),
        });
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: `err` is writable for its length, and `waiting` outlives
        // the stream (see `Drop`).
        let raw = unsafe {
            pace_pws_open(
                SAMPLE_RATE,
                CHANNELS as u32,
                FRAGMENT_FRAMES,
                take,
                Arc::as_ptr(&waiting) as *mut c_void,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if raw.is_null() {
            bail!("{}", message(&err));
        }
        Ok(Self {
            raw,
            waiting,
            frame_samples,
        })
    }

    fn describe(&self) -> String {
        "the default output through PipeWire".to_owned()
    }

    fn read(&mut self, out: &mut [f32]) -> anyhow::Result<Option<Duration>> {
        debug_assert_eq!(out.len(), self.frame_samples * CHANNELS);
        let started = Instant::now();
        loop {
            let mut err = [0 as c_char; ERR_LEN];
            // SAFETY: `raw` is live and `err` writable for its length. A
            // zero timeout only handles what is pending: the samples come
            // on the data thread, not through this loop.
            if unsafe { pace_pws_iterate(self.raw, 0, err.as_mut_ptr(), ERR_LEN) } < 0 {
                bail!("the sound server stopped: {}", message(&err));
            }
            let s = self
                .waiting
                .samples
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let (mut s, _) = self
                .waiting
                .came
                .wait_timeout_while(s, Duration::from_millis(10), |s| s.queue.len() < out.len())
                .unwrap_or_else(|e| e.into_inner());
            let quiet = started.elapsed() >= QUIET;
            if s.queue.len() < out.len() && !(quiet && !s.queue.is_empty()) {
                if quiet {
                    return Ok(None);
                }
                continue;
            }
            // The sound stopped inside this frame: the rest is silence.
            let n = out.len().min(s.queue.len());
            for (o, v) in out.iter_mut().zip(s.queue.drain(..n)) {
                *o = v;
            }
            out[n..].fill(0.0);
            // The newest sample came at `at`, `age` after it was played;
            // what is still waiting came after the last one taken.
            let after = duration_of(s.queue.len() / CHANNELS);
            let age = s
                .newest
                .map(|(at, age)| at.elapsed() + age + after)
                .unwrap_or_default();
            return Ok(Some(age + duration_of(self.frame_samples)));
        }
    }
}
