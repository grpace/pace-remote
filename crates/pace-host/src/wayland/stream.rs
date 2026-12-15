//! The PipeWire screencast stream, through the C shim in
//! `shim/pipewire.c`. The shim lends out one buffer at a time; this side
//! reads it and gives it back. A stream of DMA-BUFs keeps its newest
//! buffer lent until the next is taken, for the encoder to read on the GPU.

use anyhow::bail;
use std::{
    ffi::{CStr, c_char, c_int},
    os::fd::{IntoRawFd, OwnedFd},
};

const ERR_LEN: usize = 512;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct RawRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Info {
    /// `pw_stream_state`: -1 error, 0 unconnected, 1 connecting, 2 paused,
    /// 3 streaming.
    pub state: i32,
    pub width: u32,
    pub height: u32,
    /// `spa_video_format` of the pixels.
    pub format: u32,
    /// Counts format negotiations: a new value means a new size.
    pub serial: u32,
    /// 1 when the pictures come as DMA-BUFs laid out as `modifier`.
    pub dmabuf: u32,
    pub modifier: u64,
    error: [c_char; 256],
}

impl Info {
    pub fn error(&self) -> String {
        // SAFETY: the shim always NUL-terminates (calloc, then vsnprintf).
        unsafe { CStr::from_ptr(self.error.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    }
}

#[repr(C)]
pub struct RawFrame {
    pub pixels: *const u8,
    pub stride: i32,
    pub size: u32,
    pub serial: u32,
    pub damage_count: i32,
    pub damage: [RawRect; 16],
    pub cursor: i32,
    pub cursor_pixels: *const u8,
    pub cursor_format: u32,
    pub cursor_width: u32,
    pub cursor_height: u32,
    pub cursor_stride: i32,
    pub cursor_hot_x: i32,
    pub cursor_hot_y: i32,
    /// Where the pointer is. 0: not said; 1: on this stream, at the place
    /// below, in the stream's pixels; 2: not on this stream.
    pub cursor_place: i32,
    pub cursor_x: i32,
    pub cursor_y: i32,
    /// A DMA-BUF stream's picture: its descriptor (-1 for none) and where it
    /// starts in it; `stride` and `size` are then the buffer's.
    pub dmabuf_fd: i32,
    pub dmabuf_offset: u32,
    /// The producer's count of the buffers it sent, when `has_seq` is 1:
    /// a step of more than one means buffers were lost on the way, and
    /// this one's damage does not cover theirs.
    pub has_seq: u32,
    pub seq: u64,
}

#[repr(C)]
struct RawStream {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn pace_pw_load(err: *mut c_char, errlen: usize) -> c_int;
    fn pace_pw_open(
        fd: c_int,
        node: u32,
        fps: u32,
        width: u32,
        height: u32,
        mods_x: *const u64,
        n_x: u32,
        mods_a: *const u64,
        n_a: u32,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut RawStream;
    fn pace_pw_use_shm(p: *mut RawStream);
    fn pace_pw_iterate(p: *mut RawStream, timeout_ms: c_int) -> c_int;
    fn pace_pw_fd(p: *mut RawStream) -> c_int;
    fn pace_pw_get_info(p: *const RawStream, out: *mut Info);
    fn pace_pw_take(p: *mut RawStream, out: *mut RawFrame) -> c_int;
    fn pace_pw_give_back(p: *mut RawStream);
    fn pace_pw_close(p: *mut RawStream);
}

// From <spa/param/video/raw.h>.
pub const FORMAT_RGBX: u32 = 7;
pub const FORMAT_RGBA: u32 = 11;
pub const FORMAT_BGRA: u32 = 12;
/// DRM's names for BGRx and BGRA, which DMA-BUF layouts are listed by.
pub const DRM_XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
pub const DRM_ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
pub const STATE_ERROR: i32 = -1;
pub const STATE_UNCONNECTED: i32 = 0;
pub const STATE_PAUSED: i32 = 2;
pub const STATE_STREAMING: i32 = 3;

/// Whether libpipewire can be loaded, for `doctor`.
pub fn available() -> anyhow::Result<()> {
    let mut err = [0 as c_char; ERR_LEN];
    // SAFETY: `err` is a writable buffer of the length given.
    if unsafe { pace_pw_load(err.as_mut_ptr(), ERR_LEN) } != 0 {
        bail!("{}", message(&err));
    }
    Ok(())
}

fn message(err: &[c_char]) -> String {
    // SAFETY: the shim NUL-terminates what it writes, and the buffer starts
    // zeroed.
    unsafe { CStr::from_ptr(err.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

pub struct Stream {
    raw: *mut RawStream,
}

// SAFETY: the stream and its loop are used from one thread at a time
// (every method takes `&mut self` or only reads plain data), and the loop
// is entered by whichever thread iterates it.
unsafe impl Send for Stream {}

impl Stream {
    /// Connects to the portal's PipeWire remote and starts reading `node`.
    /// `size` is the one size offered, for a screen the compositor makes
    /// for this stream; `None` takes a screen's own. `gpu` offers DMA-BUFs
    /// first, in the layouts the GPU's encoder imports, when it has any.
    pub fn open(
        remote: OwnedFd,
        node: u32,
        fps: u32,
        size: Option<(u32, u32)>,
        gpu: bool,
    ) -> anyhow::Result<Self> {
        let mut err = [0 as c_char; ERR_LEN];
        let (width, height) = size.unwrap_or((0, 0));
        let (mods_x, mods_a) = if gpu {
            (
                crate::encode::dmabuf_modifiers(DRM_XRGB8888),
                crate::encode::dmabuf_modifiers(DRM_ARGB8888),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        // SAFETY: the shim takes over the descriptor (closing it on failure
        // too); `err` is writable for its length.
        let raw = unsafe {
            pace_pw_open(
                remote.into_raw_fd(),
                node,
                fps,
                width,
                height,
                mods_x.as_ptr(),
                mods_x.len() as u32,
                mods_a.as_ptr(),
                mods_a.len() as u32,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if raw.is_null() {
            bail!("{}", message(&err));
        }
        Ok(Self { raw })
    }

    /// Runs PipeWire's loop once, waiting up to `timeout_ms`.
    pub fn iterate(&mut self, timeout_ms: i32) -> anyhow::Result<()> {
        // SAFETY: `raw` is live.
        let rc = unsafe { pace_pw_iterate(self.raw, timeout_ms) };
        if rc < 0 {
            bail!(
                "PipeWire's loop failed ({})",
                std::io::Error::from_raw_os_error(-rc)
            );
        }
        Ok(())
    }

    /// The loop's descriptor, readable when it has work to do.
    pub fn fd(&self) -> c_int {
        // SAFETY: `raw` is live.
        unsafe { pace_pw_fd(self.raw) }
    }

    pub fn info(&self) -> Info {
        let mut info = std::mem::MaybeUninit::<Info>::uninit();
        // SAFETY: `raw` is live; the shim writes the whole struct.
        unsafe {
            pace_pw_get_info(self.raw, info.as_mut_ptr());
            info.assume_init()
        }
    }

    /// The next buffer the compositor filled, lent until `give_back`.
    /// `None` when none is waiting or one is already lent.
    pub fn take(&mut self) -> Option<RawFrame> {
        let mut frame = std::mem::MaybeUninit::<RawFrame>::uninit();
        // SAFETY: `raw` is live; on 1 the shim has written the whole struct.
        unsafe { (pace_pw_take(self.raw, frame.as_mut_ptr()) == 1).then(|| frame.assume_init()) }
    }

    /// Hands the lent buffer back. Pointers in the `RawFrame` it came with
    /// are invalid from here on.
    pub fn give_back(&mut self) {
        // SAFETY: `raw` is live; the shim ignores a call with nothing lent.
        unsafe { pace_pw_give_back(self.raw) }
    }

    /// Asks for the pictures in shared memory from now on: the stream
    /// negotiates anew, and its next format says so.
    pub fn use_shm(&mut self) {
        // SAFETY: `raw` is live.
        unsafe { pace_pw_use_shm(self.raw) }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: `raw` came from `pace_pw_open` and is closed once.
        unsafe { pace_pw_close(self.raw) }
    }
}
