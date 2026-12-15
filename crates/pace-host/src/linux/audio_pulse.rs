//! Sound capture on Linux: the monitor of the default output, read through
//! the PulseAudio "simple" API, which PipeWire's PulseAudio server
//! (pipewire-pulse) answers as well as PulseAudio does.
//!
//! `libpulse-simple` is loaded when a session first wants sound, not
//! linked: a machine without it still runs the host, only without sound.

use crate::{audio::duration_of, platform::SoundCapture};
use anyhow::{Context, bail};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    sync::OnceLock,
    time::Duration,
};

/// The default output's monitor, in PulseAudio's own naming.
const DEFAULT_MONITOR: &str = "@DEFAULT_MONITOR@";

/// How much the server may hold before handing it over: the capture's
/// share of the delay. Smaller costs wakeups and risks overruns.
const FRAGMENT: Duration = Duration::from_millis(5);

// From <pulse/sample.h>, <pulse/def.h> and <pulse/simple.h>.
const PA_SAMPLE_FLOAT32LE: c_int = 5;
const PA_STREAM_RECORD: c_int = 2;

#[repr(C)]
struct SampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct BufferAttr {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}

type NewFn = unsafe extern "C" fn(
    server: *const c_char,
    name: *const c_char,
    dir: c_int,
    dev: *const c_char,
    stream_name: *const c_char,
    ss: *const SampleSpec,
    map: *const c_void,
    attr: *const BufferAttr,
    error: *mut c_int,
) -> *mut c_void;
type ReadFn = unsafe extern "C" fn(
    s: *mut c_void,
    data: *mut c_void,
    bytes: usize,
    error: *mut c_int,
) -> c_int;
type LatencyFn = unsafe extern "C" fn(s: *mut c_void, error: *mut c_int) -> u64;
type FreeFn = unsafe extern "C" fn(s: *mut c_void);
type StrErrorFn = unsafe extern "C" fn(error: c_int) -> *const c_char;

/// The few calls used, from `libpulse-simple.so.0`.
struct Api {
    new: NewFn,
    read: ReadFn,
    latency: LatencyFn,
    free: FreeFn,
    strerror: StrErrorFn,
}

impl Api {
    /// Loads the library once per process. The handle is never closed:
    /// the functions stay valid for the life of the program.
    fn get() -> anyhow::Result<&'static Api> {
        static API: OnceLock<Result<Api, String>> = OnceLock::new();
        API.get_or_init(|| {
            // SAFETY: dlopen and dlsym take NUL-terminated names; each
            // symbol is cast to the signature its header declares.
            unsafe {
                let lib = libc::dlopen(c"libpulse-simple.so.0".as_ptr(), libc::RTLD_NOW);
                if lib.is_null() {
                    return Err("libpulse-simple.so.0 is not installed".to_owned());
                }
                let sym = |name: &CStr| {
                    let f = libc::dlsym(lib, name.as_ptr());
                    if f.is_null() {
                        Err(format!(
                            "libpulse-simple.so.0 has no {}",
                            name.to_string_lossy()
                        ))
                    } else {
                        Ok(f)
                    }
                };
                Ok(Api {
                    new: std::mem::transmute::<*mut c_void, NewFn>(sym(c"pa_simple_new")?),
                    read: std::mem::transmute::<*mut c_void, ReadFn>(sym(c"pa_simple_read")?),
                    latency: std::mem::transmute::<*mut c_void, LatencyFn>(sym(
                        c"pa_simple_get_latency",
                    )?),
                    free: std::mem::transmute::<*mut c_void, FreeFn>(sym(c"pa_simple_free")?),
                    // Defined in libpulse, which libpulse-simple depends on;
                    // dlsym searches a handle's dependencies too.
                    strerror: std::mem::transmute::<*mut c_void, StrErrorFn>(sym(c"pa_strerror")?),
                })
            }
        })
        .as_ref()
        .map_err(|e| anyhow::anyhow!("{e}"))
    }

    fn error(&self, code: c_int) -> String {
        // SAFETY: pa_strerror returns a static string, or null.
        unsafe {
            let text = (self.strerror)(code);
            if text.is_null() {
                format!("error {code}")
            } else {
                CStr::from_ptr(text).to_string_lossy().into_owned()
            }
        }
    }
}

pub struct PulseCapture {
    api: &'static Api,
    stream: *mut c_void,
    source: String,
    frame_samples: usize,
}

// SAFETY: a pa_simple connection is used from one thread at a time, which
// `&mut self` guarantees; it is not tied to the thread that opened it.
unsafe impl Send for PulseCapture {}

impl Drop for PulseCapture {
    fn drop(&mut self) {
        // SAFETY: `stream` came from pa_simple_new and is freed once.
        unsafe { (self.api.free)(self.stream) };
    }
}

impl SoundCapture for PulseCapture {
    fn open(source: Option<&str>, frame_samples: usize) -> anyhow::Result<Self> {
        let api = Api::get().context(
            "PulseAudio's client library is missing (install pipewire-pulseaudio or pulseaudio)",
        )?;
        let source = source.unwrap_or(DEFAULT_MONITOR).to_owned();
        let device = CString::new(source.clone()).context("the audio source has a NUL in it")?;
        let spec = SampleSpec {
            format: PA_SAMPLE_FLOAT32LE,
            rate: pace_protocol::audio::SAMPLE_RATE,
            channels: pace_protocol::audio::CHANNELS as u8,
        };
        let bytes_per_ms = pace_protocol::audio::SAMPLE_RATE / 1000 * 8;
        let attr = BufferAttr {
            // Let the server choose, except how much it gathers before
            // handing it over.
            maxlength: u32::MAX,
            tlength: u32::MAX,
            prebuf: u32::MAX,
            minreq: u32::MAX,
            fragsize: bytes_per_ms * FRAGMENT.as_millis() as u32,
        };
        let mut error = 0;
        // SAFETY: every pointer is valid for the call; a null server means
        // the user's default one, and a null channel map the default.
        let stream = unsafe {
            (api.new)(
                std::ptr::null(),
                c"Pace Remote host".as_ptr(),
                PA_STREAM_RECORD,
                device.as_ptr(),
                c"Shared screen sound".as_ptr(),
                &spec,
                std::ptr::null(),
                &attr,
                &mut error,
            )
        };
        if stream.is_null() {
            bail!(
                "couldn't record {source} from the sound server (PipeWire or PulseAudio): {}",
                api.error(error)
            );
        }
        Ok(Self {
            api,
            stream,
            source,
            frame_samples,
        })
    }

    fn describe(&self) -> String {
        if self.source == DEFAULT_MONITOR {
            "the default output's monitor through PulseAudio".to_owned()
        } else {
            format!("{} through PulseAudio", self.source)
        }
    }

    fn read(&mut self, out: &mut [f32]) -> anyhow::Result<Option<Duration>> {
        debug_assert_eq!(
            out.len(),
            self.frame_samples * pace_protocol::audio::CHANNELS
        );
        let mut error = 0;
        // SAFETY: `out` is valid for its whole length in bytes, and the
        // stream delivers f32 samples, so any bytes written are valid.
        let read = unsafe {
            (self.api.read)(
                self.stream,
                out.as_mut_ptr().cast(),
                std::mem::size_of_val(out),
                &mut error,
            )
        };
        if read < 0 {
            bail!("the sound server stopped: {}", self.api.error(error));
        }
        // What the server still holds beyond this frame, plus the frame.
        // SAFETY: the stream is live.
        let held = unsafe { (self.api.latency)(self.stream, &mut error) };
        let held = if held == u64::MAX {
            Duration::ZERO
        } else {
            Duration::from_micros(held)
        };
        Ok(Some(held + duration_of(self.frame_samples)))
    }
}
