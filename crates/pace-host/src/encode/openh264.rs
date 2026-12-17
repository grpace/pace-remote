//! H.264 in software with Cisco's OpenH264, for machines without a
//! supported GPU. The picture lives in system memory between frames as
//! I420: the caller uploads the rectangle that changed, which is converted
//! from BGRX on the way in, then encodes.
//!
//! It recovers from a loss with long-term references: the encoder marks
//! some frames as such, refers back to one only once it hears every viewer
//! decoded it (`acknowledge`), and when asked (`recover`) makes a frame
//! that refers to one of those. It says nothing of which frames it marked
//! or referred to, so each frame's slice header is read for it
//! (`nal::SliceReader`).

use super::{
    ERR_LEN, Encoded, EncoderConfig, Rect, message,
    nal::{self, SliceReader},
    shrink::Shrink,
    yuv::I420Frame,
};
use std::{
    collections::VecDeque,
    ffi::{c_char, c_int, c_uint},
    ptr,
    time::Instant,
};

#[repr(C)]
struct RawOpenH264 {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn pace_oh264_open(
        library: *const c_char,
        width: c_int,
        height: c_int,
        fps: c_int,
        bitrate_kbps: c_int,
        threads: c_int,
        slices: c_int,
        ltr: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut RawOpenH264;
    fn pace_oh264_version(
        enc: *const RawOpenH264,
        major: *mut c_uint,
        minor: *mut c_uint,
        revision: *mut c_uint,
    );
    fn pace_oh264_encode(
        enc: *mut RawOpenH264,
        y: *const u8,
        y_stride: c_int,
        u: *const u8,
        v: *const u8,
        c_stride: c_int,
        force_key: c_int,
        out: *mut *const u8,
        out_len: *mut usize,
        keyframe: *mut c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_oh264_set_bitrate(
        enc: *mut RawOpenH264,
        bitrate_kbps: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_oh264_ltr_decoded(enc: *mut RawOpenH264, idr_pic_id: c_uint, frame_num: c_int)
    -> c_int;
    fn pace_oh264_ltr_recover(
        enc: *mut RawOpenH264,
        idr_pic_id: c_uint,
        last_correct: c_int,
        current: c_int,
    ) -> c_int;
    fn pace_oh264_close(enc: *mut RawOpenH264);
}

/// Frames remembered since the last IDR, for their frame numbers: more
/// than a recovery reaches back.
const FRAMES_KEPT: usize = 256;

/// Recovery from long-term references, as the stream shows it.
#[derive(Default)]
struct Ltr {
    slices: SliceReader,
    /// The current IDR's `idr_pic_id`.
    idr_pic_id: u32,
    /// Frames made since it: token and `frame_num`.
    frames: VecDeque<(u64, u32)>,
    /// Long-term references marked and not yet decoded by every viewer:
    /// token and `frame_num`.
    unacked: VecDeque<(u64, u32)>,
    /// The newest long-term reference every viewer decoded.
    acked: Option<u64>,
    /// The token of the frame each `LongTermFrameIdx` was last given to.
    by_index: [Option<u64>; 16],
    /// A recovery frame was asked for, and is the next frame.
    asked: bool,
    /// A slice header could not be read: no more recovery frames.
    lost_track: bool,
}

impl Ltr {
    fn frame_num(&self, token: u64) -> Option<u32> {
        self.frames
            .iter()
            .rev()
            .find(|&&(t, _)| t == token)
            .map(|&(_, n)| n)
    }

    fn token(&self, frame_num: u32) -> Option<u64> {
        self.frames
            .iter()
            .rev()
            .find(|&&(_, n)| n == frame_num)
            .map(|&(t, _)| t)
    }

    /// Notes frame `token`, made as `slice` says. Returns, for a recovery
    /// frame, the first token it skips: every frame after the long-term
    /// reference it refers to.
    fn made(&mut self, token: u64, slice: Option<nal::Slice>) -> Option<u64> {
        let asked = std::mem::take(&mut self.asked);
        let Some(slice) = slice else {
            self.lost_track = true;
            return None;
        };
        if slice.idr {
            self.idr_pic_id = slice.idr_pic_id.unwrap_or(0);
            self.frames.clear();
            self.unacked.clear();
            self.acked = None;
            self.by_index = [None; 16];
        }
        if self.frames.len() == FRAMES_KEPT {
            self.frames.pop_front();
        }
        self.frames.push_back((token, slice.frame_num));
        let earlier = slice
            .converted_long_term
            .and_then(|(frame_num, index)| Some((self.token(frame_num)?, frame_num, index)));
        let now = slice
            .marked_long_term
            .map(|index| (token, slice.frame_num, index));
        for (token, frame_num, index) in earlier.into_iter().chain(now) {
            if let Some(slot) = self.by_index.get_mut(index as usize) {
                *slot = Some(token);
                self.unacked.push_back((token, frame_num));
            }
        }
        if !asked || slice.idr {
            return None;
        }
        slice
            .refers_long_term
            .and_then(|index| *self.by_index.get(index as usize)?)
            .map(|reference| reference + 1)
    }
}

/// OpenH264 uses at most this many threads.
const MAX_THREADS: usize = 4;

/// The most frames a second OpenH264's rate control counts on: it holds
/// the frame rate it is given to this (`MAX_FRAME_RATE` in its
/// `wels_const.h`, 2.6.0 and 2.7.0), and gives each frame the bitrate's
/// share of a second at that rate. It encodes whatever it is handed all
/// the same: at 120 frames a second each got a sixtieth of the bitrate,
/// and a stream asked for 16.4 Mb/s sent 30 to 32.
pub const CLOCK_MOST_FPS: u32 = 60;

/// H.264 in software, tuned for latency.
pub struct OpenH264 {
    raw: *mut RawOpenH264,
    picture: I420Frame,
    /// Scales the source down to the picture, when it is larger.
    shrink: Option<Box<Shrink>>,
    version: (u32, u32, u32),
    /// Why this library was admitted, in words.
    origin: String,
    threads: usize,
    /// The frame rate it was opened for.
    fps: u32,
    upload_us: u32,
    encode_us: u32,
    /// Frames made so far: the next frame's token.
    made: u64,
    ltr: Ltr,
    /// An IDR with its SPS rewritten to allow gaps in `frame_num`, which
    /// recovery frames make.
    gaps_allowed: Vec<u8>,
}

// SAFETY: the encoder object keeps no thread-local state and may be called
// from any thread, one call at a time, which `&mut self` on every method
// guarantees. Its worker threads are its own.
unsafe impl Send for OpenH264 {}

impl OpenH264 {
    pub fn open(config: EncoderConfig) -> anyhow::Result<Self> {
        anyhow::ensure!(
            config.format == super::H264_420,
            "the software encoder only makes H.264 4:2:0, not {}",
            config.format
        );
        let picture = I420Frame::new(config.width, config.height)?;
        let shrink = match config.scaled_from() {
            Some(source) => Some(Box::new(Shrink::new(
                source,
                (config.width, config.height),
            )?)),
            None => None,
        };
        // One thread per slice, up to the encoder's limit, leaving a core
        // for capture where the machine is small.
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let threads = cores.saturating_sub(1).clamp(1, MAX_THREADS);
        // Several slices per thread: the threads share the work more
        // evenly (measured 2.0 ms a 1080p frame with 16 slices against 2.8
        // with 4), and the viewer decodes slices in parallel too. One
        // thread gains nothing from slices, which cost bits.
        let slices = if threads > 1 { threads * 4 } else { 1 };
        // Only a library Cisco distributed is loaded (`crate::codec`): the
        // copy `pace share openh264 install` fetched first, then the
        // system's. Each is opened by its full path.
        let found = crate::codec::find();
        let mut unusable = Vec::new();
        let mut opened = None;
        for library in &found.admitted {
            // Looked at again just before it is opened: for a system
            // service, nobody but root or the service could have changed
            // the file since it was checked.
            if let Err(why) = crate::codec::kept_from_others(&library.path) {
                unusable.push(format!("{} was not used: {why}", library.name()));
                continue;
            }
            let Ok(path) = std::ffi::CString::new(library.path.to_string_lossy().as_bytes()) else {
                continue;
            };
            let mut err = [0 as c_char; ERR_LEN];
            // SAFETY: a NUL-terminated path the shim only reads, plain
            // values, and a writable buffer of the stated length.
            let raw = unsafe {
                pace_oh264_open(
                    path.as_ptr(),
                    config.width as c_int,
                    config.height as c_int,
                    config.fps as c_int,
                    // For the rate its clock runs at, as `set_rate` does.
                    (config.bitrate_kbps as u64 * config.fps.clamp(1, CLOCK_MOST_FPS) as u64
                        / config.fps.max(1) as u64) as c_int,
                    threads as c_int,
                    slices as c_int,
                    1,
                    err.as_mut_ptr(),
                    ERR_LEN,
                )
            };
            if raw.is_null() {
                unusable.push(format!(
                    "{} was not used: {}",
                    library.name(),
                    message(&err)
                ));
            } else {
                opened = Some((raw, library.describe()));
                break;
            }
        }
        let Some((raw, origin)) = opened else {
            anyhow::bail!("{}", found.why_none(&unusable));
        };
        let (mut major, mut minor, mut revision) = (0, 0, 0);
        // SAFETY: `raw` is a live encoder and the out-pointers are valid.
        unsafe { pace_oh264_version(raw, &mut major, &mut minor, &mut revision) };
        Ok(Self {
            raw,
            picture,
            shrink,
            version: (major, minor, revision),
            origin,
            threads,
            fps: config.fps.max(1),
            upload_us: 0,
            encode_us: 0,
            made: 0,
            ltr: Ltr::default(),
            gaps_allowed: Vec::new(),
        })
    }

    /// Which library, and how it runs, for logs and `doctor`.
    pub fn format(&self) -> super::Format {
        super::H264_420
    }

    pub fn describe(&self) -> String {
        let (major, minor, revision) = self.version;
        format!(
            "OpenH264 {major}.{minor}.{revision}, {} thread{}",
            self.threads,
            if self.threads == 1 { "" } else { "s" }
        )
    }

    /// The frame rate its rate control spreads the bitrate over: the one
    /// it was opened for, as far as it counts (`CLOCK_MOST_FPS`).
    pub fn clock_fps(&self) -> u32 {
        self.fps.min(CLOCK_MOST_FPS)
    }

    /// Where the library came from, for `doctor`: Cisco's binary, or a
    /// package Cisco serves.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Converts `rect` into the picture, scaled down first when the
    /// source is larger. `pixels` holds the rectangle's rows of packed
    /// BGRX, `stride` bytes apart.
    pub fn upload(&mut self, pixels: &[u8], stride: usize, rect: Rect) -> anyhow::Result<()> {
        let started = Instant::now();
        match &mut self.shrink {
            Some(shrink) => {
                if let Some(g) = shrink.put(pixels, stride, rect)? {
                    self.picture.upload(g.pixels, g.stride, g.rect)?;
                }
            }
            None => self.picture.upload(pixels, stride, rect)?,
        }
        self.upload_us = started.elapsed().as_micros() as u32;
        Ok(())
    }

    /// Encodes the picture as it stands.
    pub fn encode(&mut self, force_key: bool) -> anyhow::Result<Encoded<'_>> {
        let started = Instant::now();
        let mut err = [0 as c_char; ERR_LEN];
        let (mut out, mut out_len, mut keyframe) = (ptr::null(), 0usize, 0 as c_int);
        let (y, u, v) = self.picture.planes();
        // SAFETY: `raw` is a live encoder; the planes are the picture's
        // own, sized for its width and height with the strides given, and
        // the encoder only reads them during the call.
        let rc = unsafe {
            pace_oh264_encode(
                self.raw,
                y.as_ptr(),
                self.picture.luma_stride() as c_int,
                u.as_ptr(),
                v.as_ptr(),
                self.picture.chroma_stride() as c_int,
                force_key as c_int,
                &mut out,
                &mut out_len,
                &mut keyframe,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if rc != 0 {
            anyhow::bail!("{}", message(&err));
        }
        if out_len == 0 {
            self.encode_us = started.elapsed().as_micros() as u32;
            return Ok(Encoded {
                data: &[],
                keyframe: false,
                qp: None,
                token: 0,
                recovers_from: None,
            });
        }
        // SAFETY: on success the shim returns a buffer it owns, valid
        // until the next encode call, which the `&mut self` borrow rules
        // out for the lifetime of this slice.
        let mut data = unsafe { std::slice::from_raw_parts(out, out_len) };
        let token = self.made;
        self.made += 1;
        let slice = self.ltr.slices.read(data);
        let recovers_from = self.ltr.made(token, slice);
        if keyframe != 0 && nal::allow_frame_num_gaps(data, &mut self.gaps_allowed) {
            data = &self.gaps_allowed;
        }
        self.encode_us = started.elapsed().as_micros() as u32;
        Ok(Encoded {
            data,
            keyframe: keyframe != 0,
            qp: None,
            token,
            recovers_from,
        })
    }

    /// The frames from `from` on were lost: the next frame refers only to
    /// a long-term reference every viewer decoded, made before them, or
    /// is an IDR when the encoder finds none (`Encoder::recover`). False
    /// when there is none to be had.
    pub fn recover(&mut self, from: u64) -> bool {
        let ltr = &self.ltr;
        if ltr.lost_track || ltr.acked.is_none_or(|acked| acked >= from) {
            return false;
        }
        let (Some(last_correct), Some(current)) =
            (ltr.frame_num(from.wrapping_sub(1)), ltr.frame_num(from))
        else {
            return false;
        };
        // SAFETY: `raw` is a live encoder.
        let rc = unsafe {
            pace_oh264_ltr_recover(
                self.raw,
                ltr.idr_pic_id,
                last_correct as c_int,
                current as c_int,
            )
        };
        if rc != 0 {
            return false;
        }
        self.ltr.asked = true;
        true
    }

    /// Every viewer decoded every frame up to `token`: the long-term
    /// references among them may be referred back to.
    pub fn acknowledge(&mut self, token: u64) {
        while let Some(&(t, frame_num)) = self.ltr.unacked.front()
            && t <= token
        {
            self.ltr.unacked.pop_front();
            // SAFETY: `raw` is a live encoder.
            let rc = unsafe {
                pace_oh264_ltr_decoded(self.raw, self.ltr.idr_pic_id, frame_num as c_int)
            };
            if rc == 0 {
                self.ltr.acked = Some(t);
            }
        }
    }

    pub fn takes_acknowledgments(&self) -> bool {
        !self.ltr.lost_track
    }

    /// Microseconds the last conversion and the last encode took.
    pub fn last_timings(&self) -> (u32, u32) {
        (self.upload_us, self.encode_us)
    }

    pub fn set_bitrate(&mut self, bitrate_kbps: u32) -> anyhow::Result<()> {
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: `raw` is a live encoder and the buffer length is correct.
        let rc = unsafe {
            pace_oh264_set_bitrate(self.raw, bitrate_kbps as c_int, err.as_mut_ptr(), ERR_LEN)
        };
        if rc != 0 {
            anyhow::bail!("{}", message(&err));
        }
        Ok(())
    }
}

impl Drop for OpenH264 {
    fn drop(&mut self) {
        // SAFETY: `raw` came from pace_oh264_open and is closed only here.
        unsafe { pace_oh264_close(self.raw) }
    }
}
