//! What the Mac plays, for the viewer: ScreenCaptureKit's system audio
//! (macOS 13 and later), every program's sound but this one's, at 48 kHz in
//! stereo. It falls under the same permission as the screen, "Screen &
//! System Audio Recording", so a host that can show the screen can send its
//! sound with nothing more to grant.
//!
//! ScreenCaptureKit hands over blocks of samples on a queue of its own, in
//! whatever block size it likes (about 10 to 20 ms); the shim passes each
//! one here as it is, and this module keeps them in a short queue that the
//! audio thread reads in 5 ms frames. Policy stays here: the format is
//! checked, channels are interleaved, and a reader that falls behind loses
//! the oldest sound rather than hearing it late.

use crate::{audio::duration_of, platform::SoundCapture};
use pace_protocol::audio::{CHANNELS, SAMPLE_RATE};
use std::{
    collections::VecDeque,
    ffi::{c_char, c_int, c_void},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

/// The most sound kept waiting for the reader. More than this means the
/// reader stalled; the oldest is dropped, since late sound is worth less
/// than none.
const MOST_QUEUED: Duration = Duration::from_millis(60);

/// With nothing captured for this long, a read reports that nothing is
/// playing (ScreenCaptureKit may send nothing while the Mac is silent).
const QUIET: Duration = Duration::from_millis(100);

/// How long the capture may take to start before the session goes on
/// without sound.
const START: Duration = Duration::from_secs(10);

type BlockFn = unsafe extern "C" fn(
    ctx: *mut c_void,
    buffers: *const *const f32,
    sizes: *const u32,
    buffer_count: u32,
    channels: u32,
    interleaved: u32,
    is_float: u32,
    frames: u32,
    rate: f64,
    host_ns: u64,
);

unsafe extern "C" {
    fn pace_sck_audio_open(
        ctx: *mut c_void,
        f: BlockFn,
        rate: u32,
        channels: u32,
        start: c_int,
        start_ms: u32,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut c_void;
    fn pace_sck_audio_stopped(handle: *mut c_void, err: *mut c_char, errlen: usize) -> c_int;
    fn pace_sck_audio_close(handle: *mut c_void);
    fn pace_host_time_ns() -> u64;
    fn pace_audio_server_restarts() -> u32;
}

/// Samples waiting for the reader, interleaved stereo, and the host time of
/// the first one.
#[derive(Default)]
struct Queue {
    samples: VecDeque<f32>,
    first_ns: u64,
    /// The block's format was not one this module reads, said once.
    refused: Option<String>,
}

struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
}

pub struct MacSound {
    handle: *mut c_void,
    /// Kept alive while the shim holds a pointer to it.
    shared: Arc<Shared>,
    frame_samples: usize,
    last_data: Instant,
    /// How many times the Mac's sound server had restarted when this
    /// stream was opened: after one more, the stream hears nothing again.
    restarts: u32,
}

// SAFETY: the stream handle is used only from the thread that owns this
// value, and the shim's calls on it are safe from any thread.
unsafe impl Send for MacSound {}

impl Drop for MacSound {
    fn drop(&mut self) {
        // SAFETY: the handle came from `pace_sck_audio_open` and is closed
        // once, here. The shim detaches `block` (under the lock a call to
        // it holds) before it returns, so `shared`, which is dropped after
        // this, is never reached through the stream again.
        unsafe { pace_sck_audio_close(self.handle) };
    }
}

/// Called by the shim on its queue with each block captured.
///
/// # Safety
/// `ctx` is a live `Shared`; `buffers` and `sizes` hold `buffer_count`
/// entries, each pointer valid for its size in bytes during the call.
unsafe extern "C" fn block(
    ctx: *mut c_void,
    buffers: *const *const f32,
    sizes: *const u32,
    buffer_count: u32,
    channels: u32,
    interleaved: u32,
    is_float: u32,
    frames: u32,
    rate: f64,
    host_ns: u64,
) {
    // SAFETY: the shim calls this only while the stream is attached, with
    // the stream's lock held, and every way out of the shim (a failed
    // start, `pace_sck_audio_close`) detaches under that lock before
    // returning. Rust frees `Shared` only after one of those returns
    // (`open_stream`'s error, `Drop for MacSound`), so `ctx` is live here.
    let shared = unsafe { &*(ctx as *const Shared) };
    let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
    let frames = frames as usize;
    let wanted = channels as usize == CHANNELS && rate as u32 == SAMPLE_RATE && is_float != 0;
    let planes = if interleaved != 0 { 1 } else { CHANNELS };
    // Each plane must hold what `frames` says: a shorter buffer is not
    // read past its end.
    let plane_bytes =
        frames * std::mem::size_of::<f32>() * if interleaved != 0 { CHANNELS } else { 1 };
    // SAFETY: `sizes` holds `buffer_count` entries (the contract above),
    // and `planes` is checked against `buffer_count` first.
    let short = buffer_count as usize == planes
        && !sizes.is_null()
        && (0..planes).any(|i| (unsafe { *sizes.add(i) } as usize) < plane_bytes);
    if !wanted || buffer_count as usize != planes || buffers.is_null() || sizes.is_null() || short {
        if q.refused.is_none() {
            q.refused = Some(format!(
                "macOS sent sound in a format this host does not read ({channels} channels at \
                 {rate} Hz, {}, {})",
                if is_float != 0 { "float" } else { "not float" },
                if interleaved != 0 {
                    "interleaved"
                } else {
                    "planar"
                }
            ));
            shared.ready.notify_all();
        }
        return;
    }
    let plane = |i: usize, len: usize| {
        // SAFETY: `i` is below `buffer_count` (checked above), and the
        // buffer holds at least `len` samples: its size, checked above, is
        // at least `plane_bytes`, which is `len` samples.
        unsafe { std::slice::from_raw_parts(*buffers.add(i), len) }
    };
    if q.samples.is_empty() {
        q.first_ns = host_ns;
    }
    if interleaved != 0 {
        q.samples
            .extend(plane(0, frames * CHANNELS).iter().copied());
    } else {
        let (left, right) = (plane(0, frames), plane(1, frames));
        for (l, r) in left.iter().zip(right) {
            q.samples.push_back(*l);
            q.samples.push_back(*r);
        }
    }
    let most = (SAMPLE_RATE as u128 * MOST_QUEUED.as_millis() / 1000) as usize * CHANNELS;
    if q.samples.len() > most {
        let extra = q.samples.len() - most;
        q.samples.drain(..extra);
        q.first_ns += duration_of(extra / CHANNELS).as_nanos() as u64;
    }
    shared.ready.notify_all();
}

/// Sets the capture up without starting it, for `doctor`: whether macOS
/// would let this program record the Mac's sound, and how.
pub fn probe() -> anyhow::Result<String> {
    if !super::screen_recording_allowed() {
        anyhow::bail!(
            "this program does not have the Screen & System Audio Recording permission, which \
             sound needs as the screen does"
        );
    }
    let shared = Arc::new(Shared {
        queue: Mutex::new(Queue::default()),
        ready: Condvar::new(),
    });
    let handle = open_stream(&shared, false)?;
    // SAFETY: opened above, not started, closed once, before `shared`
    // (whose pointer the shim held) is dropped at the end of this scope.
    unsafe { pace_sck_audio_close(handle) };
    Ok(describe())
}

fn describe() -> String {
    format!(
        "ScreenCaptureKit system audio, {} kHz stereo",
        SAMPLE_RATE / 1000
    )
}

/// How long to let the capture take to start: `START`, or for testing
/// `$PACE_TEST_SOUND_START_MS`, which can only make the host give up on
/// sound sooner (0 gives up at once, before the start completes).
fn start_ms() -> u32 {
    let test = std::env::var("PACE_TEST_SOUND_START_MS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok());
    match test {
        Some(ms) => {
            tracing::warn!("PACE_TEST_SOUND_START_MS is set: sound may start for {ms} ms only");
            ms.min(START.as_millis() as u32)
        }
        None => START.as_millis() as u32,
    }
}

/// Opens the stream with `shared` as its callback's context. On success
/// the caller keeps `shared` until it closes the handle; on failure the
/// shim has already let go of it.
fn open_stream(shared: &Arc<Shared>, start: bool) -> anyhow::Result<*mut c_void> {
    let mut err = [0 as c_char; 512];
    // SAFETY: `shared` is live for the call. On success the caller keeps it
    // until `pace_sck_audio_close`; on failure the shim detached the
    // callback before returning, so nothing reads it afterward. `err` is
    // writable for its length.
    let handle = unsafe {
        pace_sck_audio_open(
            Arc::as_ptr(shared) as *mut c_void,
            block,
            SAMPLE_RATE,
            CHANNELS as u32,
            start as c_int,
            if start { start_ms() } else { 0 },
            err.as_mut_ptr(),
            err.len(),
        )
    };
    if handle.is_null() {
        let why = c_text(&err);
        let hint = if super::screen_recording_allowed() {
            String::new()
        } else {
            format!(
                ". Turn on {} in System Settings, Privacy & Security, Screen & System Audio \
                 Recording",
                super::listed_as()
            )
        };
        return Err(
            super::LocalFailure(format!("cannot capture this Mac's sound: {why}{hint}")).into(),
        );
    }
    Ok(handle)
}

fn c_text(buf: &[c_char]) -> String {
    // SAFETY: the shim NUL-terminates within the buffer (it was zeroed).
    unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

impl MacSound {
    /// After the Mac's sound server restarted (an audio plug-in added or
    /// removed, Pace Remote Microphone among them), the stream is taken
    /// down and opened again: the old one would stay silent.
    fn after_restart(&mut self) -> anyhow::Result<()> {
        // SAFETY: no arguments.
        let restarts = unsafe { pace_audio_server_restarts() };
        if restarts == self.restarts {
            return Ok(());
        }
        self.restarts = restarts;
        tracing::info!("the Mac's sound server restarted: capturing its sound again");
        let handle = open_stream(&self.shared, true)?;
        let old = std::mem::replace(&mut self.handle, handle);
        // SAFETY: the old handle came from `pace_sck_audio_open` and is
        // closed once, here; `shared` lives on with the new stream.
        unsafe { pace_sck_audio_close(old) };
        let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.samples.clear();
        Ok(())
    }
}

impl SoundCapture for MacSound {
    fn open(source: Option<&str>, frame_samples: usize) -> anyhow::Result<Self> {
        if let Some(source) = source {
            anyhow::bail!(
                "a Mac host captures what the whole Mac plays; it has no sources to choose \
                 ({source})"
            );
        }
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            ready: Condvar::new(),
        });
        // SAFETY: no arguments; the first call starts listening.
        let restarts = unsafe { pace_audio_server_restarts() };
        let handle = open_stream(&shared, true)?;
        Ok(Self {
            handle,
            shared,
            frame_samples,
            last_data: Instant::now(),
            restarts,
        })
    }

    fn describe(&self) -> String {
        describe()
    }

    fn read(&mut self, out: &mut [f32]) -> anyhow::Result<Option<Duration>> {
        let need = self.frame_samples * CHANNELS;
        let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(why) = &q.refused {
                anyhow::bail!("{why}");
            }
            if q.samples.len() >= need {
                break;
            }
            let mut err = [0 as c_char; 256];
            // SAFETY: a live handle; `err` is writable for its length.
            if unsafe { pace_sck_audio_stopped(self.handle, err.as_mut_ptr(), err.len()) } != 0 {
                return Err(super::LocalFailure(format!(
                    "the Mac's sound capture stopped: {}",
                    c_text(&err)
                ))
                .into());
            }
            if self.last_data.elapsed() > QUIET {
                self.last_data = Instant::now();
                drop(q);
                self.after_restart()?;
                return Ok(None);
            }
            q = self
                .shared
                .ready
                .wait_timeout(q, Duration::from_millis(10))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        for (o, s) in out[..need].iter_mut().zip(q.samples.drain(..need)) {
            *o = s;
        }
        let first = q.first_ns;
        q.first_ns += duration_of(self.frame_samples).as_nanos() as u64;
        drop(q);
        self.last_data = Instant::now();
        // SAFETY: no arguments.
        let now = unsafe { pace_host_time_ns() };
        Ok(Some(Duration::from_nanos(now.saturating_sub(first))))
    }
}
