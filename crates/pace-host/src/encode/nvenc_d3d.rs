//! H.264, HEVC and AV1 on an NVIDIA GPU on Windows: NVENC reading a Direct3D 11
//! texture. The settings are the Linux host's (`shim/nvenc.c` makes them
//! in one function for both): constant bitrate with a one-frame buffer, no
//! B-frames, keyframes on request with parameter sets, BT.709 limited
//! range. NVENC converts the BGRA picture to YUV itself, which is what
//! lets it code HEVC in 4:4:4.
//!
//! Written and cross-compiled; not yet run on an NVIDIA GPU under Windows
//! (docs/verification.md).

use super::{
    Chroma, Codec, ERR_LEN, Encoded, EncoderConfig, Format, Link, NvencSession, Pick, Rect,
    d3d::Picture, message,
};
use std::{
    ffi::{c_char, c_int, c_void},
    ptr,
};
use windows::core::Interface;

#[repr(C)]
struct RawNvenc {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn pace_nvenc_open_d3d11(
        device: *mut c_void,
        texture: *mut c_void,
        width: c_int,
        height: c_int,
        fps: c_int,
        bitrate_kbps: c_int,
        codec: c_int,
        chroma444: c_int,
        preset: c_int,
        full_first_pass: c_int,
        h264_baseline: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut RawNvenc;
    fn pace_nvenc_encode(
        enc: *mut RawNvenc,
        force_key: c_int,
        out: *mut *const u8,
        out_len: *mut usize,
        keyframe: *mut c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_nvenc_set_bitrate(
        enc: *mut RawNvenc,
        bitrate_kbps: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_nvenc_timings(enc: *const RawNvenc, upload_us: *mut u32, encode_us: *mut u32);
    fn pace_nvenc_split_state(enc: *const RawNvenc) -> c_int;
    fn pace_nvenc_avg_qp(enc: *const RawNvenc) -> c_int;
    fn pace_nvenc_invalidate(enc: *mut RawNvenc, from: u64) -> c_int;
    fn pace_nvenc_frames(enc: *const RawNvenc) -> u64;
    fn pace_nvenc_close(enc: *mut RawNvenc);
}

// The shim's format bits.
const H264: c_int = 1;
const HEVC: c_int = 2;
const AV1: c_int = 8;

/// H.264, HEVC or AV1 on an NVIDIA GPU, tuned for latency.
pub struct Nvenc {
    // Closed before the picture it reads is released.
    raw: Raw,
    picture: Picture,
    name: String,
    config: EncoderConfig,
    /// The next frame is a recovery frame: the first token it skips.
    recovering: Option<u64>,
    /// An H.264 keyframe with its SPS rewritten to allow gaps in
    /// `frame_num` (`nal::allow_frame_num_gaps`), which recovery frames
    /// make.
    gaps_allowed: Vec<u8>,
}

/// The session, and its count, let go of once it has closed.
struct Raw(*mut RawNvenc, NvencSession);

// SAFETY: the shim keeps no thread-local state, and NVENC on a Direct3D
// device may be called from any thread, one call at a time, which `&mut
// self` on every method guarantees.
unsafe impl Send for Raw {}

impl Drop for Raw {
    fn drop(&mut self) {
        // SAFETY: opened by `pace_nvenc_open_d3d11`, closed only here.
        unsafe { pace_nvenc_close(self.0) }
    }
}

impl Nvenc {
    pub fn open(pick: &Pick, config: EncoderConfig, link: &Link) -> anyhow::Result<Self> {
        let codec = match config.format.codec {
            Codec::H264 => H264,
            Codec::Hevc => HEVC,
            Codec::Av1 => AV1,
        };
        let picture = Picture::open(pick, link, &config)?;
        let mut err = [0 as c_char; ERR_LEN];
        let session = NvencSession::new();
        // SAFETY: the device and texture are live COM objects that
        // `picture` keeps alive for longer than the encoder (field order);
        // plain values and a writable buffer of the stated length.
        let raw = unsafe {
            pace_nvenc_open_d3d11(
                picture.device.as_raw(),
                picture.texture.as_raw(),
                config.width as c_int,
                config.height as c_int,
                config.fps.max(1) as c_int,
                config.bitrate_kbps as c_int,
                codec,
                (config.format.chroma == Chroma::Yuv444) as c_int,
                config.preset.nvenc() as c_int,
                config.nvenc_full_first_pass() as c_int,
                config.h264_baseline as c_int,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if raw.is_null() {
            anyhow::bail!("{}", message(&err));
        }
        // SAFETY: `raw` is a live encoder returned by `pace_nvenc_open_d3d11`.
        match unsafe { pace_nvenc_split_state(raw) } {
            1 => tracing::info!(
                "NVENC: split-frame encoding active for {}x{} at {} fps",
                config.width,
                config.height,
                config.fps
            ),
            -1 => tracing::debug!("NVENC: driver refused forced split-frame encoding; using auto"),
            _ => {}
        }
        Ok(Self {
            raw: Raw(raw, session),
            picture,
            name: pick.short(),
            config,
            recovering: None,
            gaps_allowed: Vec::new(),
        })
    }

    pub fn describe(&self) -> String {
        self.name.clone()
    }

    pub fn format(&self) -> Format {
        self.config.format
    }

    pub fn direct(&self) -> bool {
        self.picture.linked()
    }

    pub fn upload(&mut self, pixels: &[u8], stride: usize, rect: Rect) -> anyhow::Result<()> {
        self.picture.upload(pixels, stride, rect)
    }

    pub fn touched(&mut self) {
        self.picture.touched();
    }

    /// Encodes the texture as it stands.
    pub fn encode(&mut self, force_key: bool) -> anyhow::Result<Encoded<'_>> {
        self.picture.ready();
        let mut err = [0 as c_char; ERR_LEN];
        let (mut out, mut out_len, mut keyframe) = (ptr::null(), 0usize, 0 as c_int);
        // SAFETY: a live encoder and valid out-pointers.
        let rc = unsafe {
            pace_nvenc_encode(
                self.raw.0,
                force_key as c_int,
                &mut out,
                &mut out_len,
                &mut keyframe,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if rc != 0 {
            let lost = self
                .picture
                .lost()
                .map_or(String::new(), |l| format!("; {l}"));
            anyhow::bail!("{}{lost}", message(&err));
        }
        // SAFETY: on success the shim returns a buffer it owns, valid until
        // the next encode call, which the `&mut self` borrow rules out for
        // the lifetime of this slice.
        let mut data = unsafe { std::slice::from_raw_parts(out, out_len) };
        // SAFETY: a live encoder.
        let (raw_qp, token) =
            unsafe { (pace_nvenc_avg_qp(self.raw.0), pace_nvenc_frames(self.raw.0)) };
        let codec = self.config.format.codec;
        let qp = super::common_qp(codec, raw_qp);
        let keyframe = super::is_keyframe(codec, keyframe != 0, data);
        if keyframe
            && codec == Codec::H264
            && super::nal::allow_frame_num_gaps(data, &mut self.gaps_allowed)
        {
            data = &self.gaps_allowed;
        }
        let recovering = self.recovering.take();
        Ok(Encoded {
            data,
            keyframe,
            qp: Some(qp),
            token: token.wrapping_sub(1),
            recovers_from: recovering.filter(|_| !keyframe),
        })
    }

    /// The frames from `from` on were lost: invalidated, so the next frame
    /// refers back past them (`Encoder::recover`).
    pub fn recover(&mut self, from: u64) -> bool {
        // SAFETY: a live encoder; the shim checks the timestamp.
        if unsafe { pace_nvenc_invalidate(self.raw.0, from) } != 0 {
            return false;
        }
        self.recovering = Some(self.recovering.map_or(from, |r| r.min(from)));
        true
    }

    /// Microseconds the last upload and the last encode took.
    pub fn last_timings(&self) -> (u32, u32) {
        let (mut upload, mut encode) = (0, 0);
        // SAFETY: a live encoder and valid out-pointers.
        unsafe { pace_nvenc_timings(self.raw.0, &mut upload, &mut encode) };
        (self.picture.upload_us(), encode)
    }

    pub fn set_bitrate(&mut self, bitrate_kbps: u32) -> anyhow::Result<()> {
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: a live encoder and a buffer of the stated length.
        let rc = unsafe {
            pace_nvenc_set_bitrate(self.raw.0, bitrate_kbps as c_int, err.as_mut_ptr(), ERR_LEN)
        };
        if rc != 0 {
            anyhow::bail!("{}", message(&err));
        }
        self.config.bitrate_kbps = bitrate_kbps;
        Ok(())
    }
}
