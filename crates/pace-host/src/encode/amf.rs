//! H.264, HEVC and AV1 on an AMD GPU on Windows, through AMD's Advanced Media
//! Framework (`shim/amf.c`). The picture is converted to NV12 on the GPU
//! (`d3d::Nv12`) and handed to AMF as the texture it is.
//!
//! It recovers from a loss with long-term references (`ltr::Slots`), in
//! H.264 only where the SPS says no picture is reordered
//! (`nal::says_no_reordering`).
//!
//! Written from AMD's headers and documentation and cross-compiled; it
//! has not run on an AMD GPU (docs/verification.md).

use super::{
    Chroma, Codec, ERR_LEN, Encoded, EncoderConfig, Format, Link, Pick, Rect,
    bits::{H264, Hevc},
    d3d::{Nv12, Picture},
    ltr::Slots,
    message,
    nal::{self, Contents, ParameterSets},
};
use std::{
    ffi::{c_char, c_int, c_void},
    ptr,
    time::Instant,
};
use windows::core::Interface;

#[repr(C)]
struct RawAmf {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn pace_amf_open(
        device: *mut c_void,
        codec: c_int,
        width: c_int,
        height: c_int,
        fps: c_int,
        bitrate_kbps: c_int,
        level: c_int,
        preset: c_int,
        h264_baseline: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut RawAmf;
    fn pace_amf_version(enc: *const RawAmf) -> u64;
    fn pace_amf_ltr(enc: *const RawAmf) -> c_int;
    fn pace_amf_refused(enc: *const RawAmf) -> u32;
    fn pace_amf_encode(
        enc: *mut RawAmf,
        slot: c_int,
        texture: *mut c_void,
        force_key: c_int,
        mark: c_int,
        refer: i64,
        out: *mut *const u8,
        out_len: *mut usize,
        keyframe: *mut c_int,
        qp: *mut c_int,
        marked: *mut c_int,
        referred: *mut i64,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_amf_set_bitrate(
        enc: *mut RawAmf,
        bitrate_kbps: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_amf_close(enc: *mut RawAmf);
}

struct Raw(*mut RawAmf);

// SAFETY: the shim keeps no thread-local state, and AMF components may be
// called from any thread, one call at a time, which `&mut self` on every
// method guarantees.
unsafe impl Send for Raw {}

impl Drop for Raw {
    fn drop(&mut self) {
        // SAFETY: opened by `pace_amf_open`, closed only here.
        unsafe { pace_amf_close(self.0) }
    }
}

/// H.264, HEVC or AV1 on an AMD GPU, tuned for latency.
pub struct Amf {
    // Closed before the textures it reads are released.
    raw: Raw,
    nv12: Nv12,
    picture: Picture,
    name: String,
    config: EncoderConfig,
    sets: ParameterSets,
    encode_us: u32,
    /// Frames made so far: the next frame's token.
    made: u64,
    ltr: Slots,
    /// An H.264 keyframe with its SPS rewritten to allow gaps in
    /// `frame_num`, which recovery frames make.
    gaps_allowed: Vec<u8>,
}

impl Amf {
    pub fn open(pick: &Pick, config: EncoderConfig, link: &Link) -> anyhow::Result<Self> {
        anyhow::ensure!(
            config.format.chroma == Chroma::Yuv420,
            "4:4:4 through AMF is not built"
        );
        let (width, height, fps) = (config.width, config.height, config.fps.max(1));
        // AMF names levels by the numbers the streams carry.
        let (codec, level) = match config.format.codec {
            Codec::H264 => (0, H264::level_for(width, height, fps) as c_int),
            Codec::Hevc => (1, Hevc::level_for(width, height, fps) as c_int),
            // The encoder picks AV1's level from the size and rate.
            Codec::Av1 => (2, 0),
        };
        let picture = Picture::open(pick, link, &config)?;
        let nv12 = Nv12::new(&picture, false)?;
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: the device is a live COM object that `picture` keeps
        // alive for longer than the encoder (field order); plain values
        // and a writable buffer of the stated length.
        let raw = unsafe {
            pace_amf_open(
                picture.device.as_raw(),
                codec,
                width as c_int,
                height as c_int,
                fps as c_int,
                config.bitrate_kbps as c_int,
                level,
                config.preset.nvenc() as c_int,
                config.h264_baseline as c_int,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if raw.is_null() {
            anyhow::bail!("{}", message(&err));
        }
        // SAFETY: a live encoder.
        let version = unsafe { pace_amf_version(raw) };
        // SAFETY: a live encoder.
        let slots = unsafe { pace_amf_ltr(raw) }.max(0) as usize;
        // SAFETY: a live encoder.
        let refused = unsafe { pace_amf_refused(raw) };
        if refused != 0 {
            tracing::warn!(
                "AMF runtime refused optional latency properties (mask 0x{refused:x}), continuing with defaults"
            );
        }
        tracing::debug!(
            "AMF runtime {}.{}.{} on {}",
            version >> 48,
            (version >> 32) & 0xffff,
            (version >> 16) & 0xffff,
            pick.device.name
        );
        Ok(Self {
            raw: Raw(raw),
            nv12,
            picture,
            name: pick.short(),
            config,
            sets: ParameterSets::default(),
            encode_us: 0,
            made: 0,
            ltr: Slots::new(slots, fps),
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

    /// Encodes the picture as it stands.
    pub fn encode(&mut self, force_key: bool) -> anyhow::Result<Encoded<'_>> {
        let started = Instant::now();
        let changed = self.picture.ready();
        let (slot, texture) = self.nv12.convert(changed);
        let mut err = [0 as c_char; ERR_LEN];
        let (mut out, mut out_len) = (ptr::null(), 0usize);
        let (mut keyframe, mut qp) = (0 as c_int, -1 as c_int);
        let (mut marked, mut referred) = (-1 as c_int, -1i64);
        let asked = self.ltr.ask(self.made, force_key);
        // SAFETY: a live encoder; the texture is of the device given at
        // open and stays untouched until the call returns, and alive for
        // as long as the encoder, which keeps its wrapper (field order);
        // valid out-pointers and a writable buffer.
        let rc = unsafe {
            pace_amf_encode(
                self.raw.0,
                slot as c_int,
                texture.as_raw(),
                force_key as c_int,
                asked.mark.map_or(-1, |m| m as c_int),
                i64::from(asked.refer),
                &mut out,
                &mut out_len,
                &mut keyframe,
                &mut qp,
                &mut marked,
                &mut referred,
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
        let data = unsafe { std::slice::from_raw_parts(out, out_len) };
        let codec = self.config.format.codec;
        // A runtime that does not mark its output still shows it in the
        // stream.
        let keyframe = keyframe != 0 || (force_key && Contents::of(codec, data).idr);
        let token = self.made;
        self.made += 1;
        let recovers_from = self.ltr.told(
            asked,
            token,
            keyframe,
            usize::try_from(marked).ok(),
            u32::try_from(referred).ok(),
        );
        let mut data = self.sets.ensure(codec, data, keyframe);
        if keyframe && codec == Codec::H264 {
            self.ltr.ordered = nal::says_no_reordering(data);
            if nal::allow_frame_num_gaps(data, &mut self.gaps_allowed) {
                data = &self.gaps_allowed;
            }
        }
        self.encode_us = started.elapsed().as_micros() as u32;
        Ok(Encoded {
            data,
            keyframe,
            qp: (qp >= 0).then(|| super::common_qp(codec, qp)),
            token,
            recovers_from,
        })
    }

    /// The frames from `from` on were lost: the next frame refers only to
    /// a long-term reference every viewer decoded, made before them
    /// (`Encoder::recover`). False without one, and in H.264 where the
    /// stream does not say its pictures are never reordered.
    pub fn recover(&mut self, from: u64) -> bool {
        (self.config.format.codec != Codec::H264 || self.ltr.ordered) && self.ltr.recover(from)
    }

    /// Every viewer decoded every frame up to `token`.
    pub fn acknowledge(&mut self, token: u64) {
        self.ltr.acknowledge(token);
    }

    pub fn takes_acknowledgments(&self) -> bool {
        self.ltr.on()
    }

    /// Microseconds the last upload and the last encode took.
    pub fn last_timings(&self) -> (u32, u32) {
        (self.picture.upload_us(), self.encode_us)
    }

    pub fn set_bitrate(&mut self, bitrate_kbps: u32) -> anyhow::Result<()> {
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: a live encoder and a buffer of the stated length.
        let rc = unsafe {
            pace_amf_set_bitrate(self.raw.0, bitrate_kbps as c_int, err.as_mut_ptr(), ERR_LEN)
        };
        if rc != 0 {
            anyhow::bail!("{}", message(&err));
        }
        self.config.bitrate_kbps = bitrate_kbps;
        Ok(())
    }
}
