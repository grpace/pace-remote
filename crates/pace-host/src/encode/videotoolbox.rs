//! H.264 and HEVC on Apple's media engine through VideoToolbox, with
//! low-latency rate control, no frame reordering and keyframes only on
//! request.
//!
//! The encoder is handed ScreenCaptureKit's own frames (`Link::Surface`):
//! each is an IOSurface that VideoToolbox converts to YUV and encodes on
//! the media engine as it is, with nothing copied, and the second, smaller
//! encode for slower devices (`crate::picture::rungs`) is handed the same
//! frame and scales it there. A Mac's capture scales the picture itself,
//! so the picture's own encoder is handed its size.
//!
//! Every display as one picture is put together on the CPU: the encoder
//! then keeps the picture in an IOSurface-backed BGRA buffer of its own, the
//! caller uploads the rectangle that changed (a CPU copy of only that
//! rectangle, in unified memory), and the second encode scales it down
//! first (`shrink`). See docs/macos.md.
//!
//! VideoToolbox writes length-prefixed NAL units and keeps the parameter
//! sets aside, so each frame is rewritten as Annex B here, with the
//! parameter sets in front of every keyframe.
//!
//! Both codecs recover from a loss with long-term references: the encoder
//! marks some frames as such and asks to hear which every viewer has
//! (`acknowledge`); a frame it is asked to refresh (`recover`) refers only
//! to those. In H.264 such a frame skips frame numbers, which VideoToolbox's
//! SPS does not allow, so each keyframe's SPS is rewritten to allow them
//! (`nal::allow_frame_num_gaps`).

use super::{ERR_LEN, Encoded, EncoderConfig, Link, Rect, message, shrink::Shrink};
use crate::macos::capture::Surface;
use pace_protocol::control::{Chroma, Codec, Format};
use std::{
    collections::VecDeque,
    ffi::{c_char, c_int, c_void},
    ptr,
    sync::Arc,
    time::Instant,
};

/// Long-term references remembered until every viewer has them: more than
/// the encoder marks between two acknowledgments.
const LTR_KEPT: usize = 64;

#[repr(C)]
struct RawVt {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn pace_vt_open(
        codec: c_int,
        width: u32,
        height: u32,
        expected_fps: u32,
        bitrate_kbps: u32,
        hardware_only: c_int,
        handed: c_int,
        speed_priority: c_int,
        h264_baseline: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut RawVt;
    fn pace_vt_is_hardware(e: *mut RawVt) -> c_int;
    fn pace_vt_lock(e: *mut RawVt, base: *mut *mut u8, stride: *mut usize) -> c_int;
    fn pace_vt_unlock(e: *mut RawVt);
    fn pace_vt_encode(
        e: *mut RawVt,
        frame: *mut c_void,
        force_key: c_int,
        refresh: c_int,
        acks: *const i64,
        n_acks: usize,
        pts_us: i64,
        out: *mut *const u8,
        out_len: *mut usize,
        keyframe: *mut c_int,
        ltr_token: *mut i64,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_vt_ltr(e: *const RawVt) -> c_int;
    fn pace_vt_refused(e: *const RawVt) -> u32;
    fn pace_vt_parameter_set(
        e: *mut RawVt,
        index: usize,
        data: *mut *const u8,
        len: *mut usize,
        nal_length: *mut c_int,
    ) -> c_int;
    fn pace_vt_set_bitrate(e: *mut RawVt, bitrate_kbps: u32) -> c_int;
    fn pace_vt_close(e: *mut RawVt);
}

const START_CODE: [u8; 4] = [0, 0, 0, 1];

pub struct VideoToolbox {
    raw: *mut RawVt,
    format: Format,
    width: u32,
    height: u32,
    /// Scales what it is handed down to the picture, when that is larger.
    shrink: Option<Box<Shrink>>,
    /// The capture's frames, which it encodes in place: no picture of its
    /// own, and nothing uploaded.
    surface: Option<Arc<Surface>>,
    hardware: bool,
    started: Instant,
    /// The last frame as Annex B.
    out: Vec<u8>,
    /// An H.264 keyframe with its SPS rewritten to allow gaps in
    /// `frame_num`.
    gaps_allowed: Vec<u8>,
    upload_us: u32,
    encode_us: u32,
    /// Recovery from long-term references: frames made so far (the
    /// next frame's token); the long-term references not yet acknowledged,
    /// as (token, the encoder's own token); those to acknowledge with the
    /// next frame; the newest acknowledged; and the refresh asked for.
    ltr: bool,
    made: u64,
    unacked: VecDeque<(u64, i64)>,
    acks: Vec<i64>,
    acked: Option<u64>,
    refresh: bool,
}

// SAFETY: the session is used from one thread at a time (`&mut self`);
// VideoToolbox sessions are not tied to the thread that made them.
unsafe impl Send for VideoToolbox {}

/// What the media engine encodes on this machine, best first. Each codec is
/// tried with a small session.
pub fn formats() -> Vec<Format> {
    [Codec::Hevc, Codec::H264]
        .into_iter()
        .map(|codec| Format::new(codec, Chroma::Yuv420))
        .filter(|&format| {
            VideoToolbox::open(
                EncoderConfig {
                    width: 640,
                    height: 360,
                    fps: 60,
                    bitrate_kbps: 2000,
                    format,
                    preset: super::PresetChoice::default(),
                    source: None,
                    h264_baseline: false,
                },
                true,
                &Link::None,
            )
            .is_ok()
        })
        .collect()
}

/// The frame rate the encoder is told to expect. With low-latency rate
/// control the media engine runs only as fast as this rate needs: at 60 a
/// 1670x1080 frame took 13 to 16 ms, at 120 about 9, and at 240 and up it
/// dropped frames under load (docs/performance.md). So 120, or more when
/// more was asked for. But H.264 has no level above 5.2's 2,073,600
/// macroblocks a second, and told to expect more than that it returns no
/// frame at all (seen at 2992x1936 and the full 3456x2234 at 120): a large
/// H.264 picture is told only what its level allows.
fn expected_fps(hevc: bool, width: u32, height: u32, fps: u32) -> u32 {
    let wanted = fps.max(120);
    if hevc {
        return wanted;
    }
    let macroblocks = u64::from(width.div_ceil(16)) * u64::from(height.div_ceil(16));
    let level_allows = 2_073_600 / macroblocks.max(1);
    (u64::from(wanted).min(level_allows) as u32).max(1)
}

impl VideoToolbox {
    /// Opens an encoder; with `hardware_only`, only on the media engine.
    /// With `Link::Surface` it encodes the capture's frames as they are.
    pub fn open(config: EncoderConfig, hardware_only: bool, link: &Link) -> anyhow::Result<Self> {
        let surface = match link {
            Link::Surface(surface) => Some(surface.clone()),
            _ => None,
        };
        let codec = match (config.format.codec, config.format.chroma) {
            (Codec::H264, Chroma::Yuv420) => 0,
            (Codec::Hevc, Chroma::Yuv420) => 1,
            _ => anyhow::bail!("VideoToolbox does not encode {} here", config.format),
        };
        // The media engine scales a frame handed to it.
        let shrink = match config.scaled_from().filter(|_| surface.is_none()) {
            Some(source) => Some(Box::new(Shrink::new(
                source,
                (config.width, config.height),
            )?)),
            None => None,
        };
        // Speed over quality only where the person chose it: left to
        // itself (Auto) the encoder keeps its own default, as before, which
        // for H.264 and HEVC in hardware is quality (VTCompressionProperties.h).
        let speed_priority = match config.preset {
            super::PresetChoice::P1 => 1,
            super::PresetChoice::Auto | super::PresetChoice::P2 => 0,
            super::PresetChoice::P3 => -1,
        };
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: plain values in, and `err` is a writable buffer of the
        // stated length.
        let raw = unsafe {
            pace_vt_open(
                codec,
                config.width,
                config.height,
                expected_fps(codec == 1, config.width, config.height, config.fps),
                config.bitrate_kbps,
                hardware_only as c_int,
                surface.is_some() as c_int,
                speed_priority,
                config.h264_baseline as c_int,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if raw.is_null() {
            anyhow::bail!("{}", message(&err));
        }
        // SAFETY: `raw` is a live encoder.
        // A session made with hardware required is on the media engine;
        // the low-latency encoder does not always answer the question.
        let hardware = hardware_only || unsafe { pace_vt_is_hardware(raw) } != 0;
        // SAFETY: `raw` is a live encoder.
        let ltr = unsafe { pace_vt_ltr(raw) } != 0;
        // SAFETY: `raw` is a live encoder.
        let refused = unsafe { pace_vt_refused(raw) };
        if refused != 0 {
            tracing::debug!(
                "VideoToolbox refused optional latency properties (mask 0x{refused:x}), continuing with defaults"
            );
        }
        Ok(Self {
            raw,
            format: config.format,
            width: config.width,
            height: config.height,
            shrink,
            surface,
            hardware,
            started: Instant::now(),
            out: Vec::new(),
            gaps_allowed: Vec::new(),
            upload_us: 0,
            encode_us: 0,
            ltr,
            made: 0,
            unacked: VecDeque::with_capacity(LTR_KEPT),
            acks: Vec::with_capacity(LTR_KEPT),
            acked: None,
            refresh: false,
        })
    }

    pub fn describe(&self) -> String {
        format!(
            "Apple VideoToolbox{}",
            if self.hardware { "" } else { " (software)" }
        )
    }

    pub fn format(&self) -> Format {
        self.format
    }

    /// Whether it encodes the capture's frames in place.
    pub fn direct(&self) -> bool {
        self.surface.is_some()
    }

    /// The capture's stream now, for an encoder that reads its frames
    /// (`Encoder::follow`).
    pub fn follow(&mut self, link: &Link) {
        if let (Some(surface), Link::Surface(now)) = (&mut self.surface, link) {
            *surface = now.clone();
        }
    }

    /// The capture has a new frame: each encode takes the newest anyway.
    pub fn touched(&mut self) {}

    /// Copies `rect` into the encoder's picture, scaled down first when
    /// what it is handed is larger.
    pub fn upload(&mut self, pixels: &[u8], stride: usize, rect: Rect) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.surface.is_none(),
            "this encoder reads the capture's frames in place and takes no uploads"
        );
        let started = Instant::now();
        // Out of `self` while it lends its scaled rows to `write`.
        let mut shrink = self.shrink.take();
        let written = match &mut shrink {
            Some(shrink) => match shrink.put(pixels, stride, rect) {
                Ok(Some(scaled)) => self.write(scaled.pixels, scaled.stride, scaled.rect),
                Ok(None) => Ok(()),
                Err(e) => Err(e),
            },
            None => self.write(pixels, stride, rect),
        };
        self.shrink = shrink;
        self.upload_us = started.elapsed().as_micros() as u32;
        written
    }

    /// Copies `rect`, at the picture's own size, into the encoder's
    /// surface.
    fn write(&mut self, pixels: &[u8], stride: usize, rect: Rect) -> anyhow::Result<()> {
        let (x, y) = (rect.x as usize, rect.y as usize);
        let (w, h) = (rect.width as usize, rect.height as usize);
        anyhow::ensure!(w > 0 && h > 0, "empty upload");
        anyhow::ensure!(
            x + w <= self.width as usize && y + h <= self.height as usize,
            "upload rectangle {w}x{h} at {x},{y} is outside the {}x{} frame",
            self.width,
            self.height
        );
        anyhow::ensure!(
            stride >= w * 4 && pixels.len() >= stride * (h - 1) + w * 4,
            "{} bytes is too few for a {w}x{h} upload",
            pixels.len()
        );
        let (mut base, mut dst_stride) = (ptr::null_mut(), 0usize);
        // SAFETY: `raw` is live; the out-pointers are locals.
        if unsafe { pace_vt_lock(self.raw, &mut base, &mut dst_stride) } != 0 || base.is_null() {
            anyhow::bail!("cannot write to the encoder's picture");
        }
        for row in 0..h {
            let src = &pixels[row * stride..][..w * 4];
            // SAFETY: the picture is locked, `height` rows of `dst_stride`
            // bytes, each holding `width` BGRA pixels; the checks above keep
            // the rectangle inside it.
            unsafe {
                ptr::copy_nonoverlapping(
                    src.as_ptr(),
                    base.add((y + row) * dst_stride + x * 4),
                    w * 4,
                );
            }
        }
        // SAFETY: locked just above.
        unsafe { pace_vt_unlock(self.raw) };
        Ok(())
    }

    /// Encodes the picture as it stands.
    pub fn encode(&mut self, force_key: bool) -> anyhow::Result<Encoded<'_>> {
        let started = Instant::now();
        let mut err = [0 as c_char; ERR_LEN];
        let (mut data, mut len, mut keyframe) = (ptr::null(), 0usize, 0 as c_int);
        let mut ltr_token = -1i64;
        // Real time stamps, so rate control sees the actual frame rate,
        // which drops when the screen is still.
        let pts = self.started.elapsed().as_micros() as i64;
        // The capture's newest frame, held until this frame is encoded. A
        // capture between sizes has none: the frame is dropped, and what
        // was asked of it (a keyframe) is still owed.
        let frame = match &self.surface {
            Some(surface) => match surface.frame() {
                Some(frame) => Some(frame),
                None => {
                    self.out.clear();
                    self.encode_us = started.elapsed().as_micros() as u32;
                    return Ok(Encoded {
                        data: &[],
                        keyframe: false,
                        qp: None,
                        token: 0,
                        recovers_from: None,
                    });
                }
            },
            None => None,
        };
        let refresh = std::mem::take(&mut self.refresh) && !force_key;
        // SAFETY: `raw` is live; `frame`, when there is one, is a held
        // CVPixelBuffer that outlives the call; `acks` holds `acks.len()`
        // values the shim only reads during the call; the out-pointers are
        // locals and `err` is a writable buffer of the stated length.
        let rc = unsafe {
            pace_vt_encode(
                self.raw,
                frame.as_ref().map_or(ptr::null_mut(), |f| f.as_ptr()),
                force_key as c_int,
                refresh as c_int,
                self.acks.as_ptr(),
                self.acks.len(),
                pts,
                &mut data,
                &mut len,
                &mut keyframe,
                &mut ltr_token,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        drop(frame);
        self.acks.clear();
        self.out.clear();
        match rc {
            1 => {}
            0 => {
                // Dropped: a refresh asked for is still owed.
                self.refresh |= refresh;
                self.encode_us = started.elapsed().as_micros() as u32;
                return Ok(Encoded {
                    data: &[],
                    keyframe: false,
                    qp: None,
                    token: 0,
                    recovers_from: None,
                });
            }
            _ => anyhow::bail!("{}", message(&err)),
        }
        let token = self.made;
        self.made += 1;
        let recovers_from = self.made_one(token, keyframe != 0, ltr_token, refresh);
        // SAFETY: the shim keeps the frame until the next encode call,
        // which `&mut self` rules out while this borrow lives.
        let frame = unsafe { std::slice::from_raw_parts(data, len) };
        let mut nal_length = 4;
        if keyframe != 0 {
            let mut index = 0;
            loop {
                let (mut set, mut set_len, mut length) = (ptr::null(), 0usize, 0 as c_int);
                // SAFETY: `raw` is live; out-pointers are locals.
                let count = unsafe {
                    pace_vt_parameter_set(self.raw, index, &mut set, &mut set_len, &mut length)
                };
                anyhow::ensure!(
                    count > 0,
                    "the encoder gave a keyframe without parameter sets"
                );
                nal_length = length as usize;
                self.out.extend_from_slice(&START_CODE);
                // SAFETY: the format description the set lives in is kept
                // by the shim until the next keyframe.
                self.out
                    .extend_from_slice(unsafe { std::slice::from_raw_parts(set, set_len) });
                index += 1;
                if index >= count as usize {
                    break;
                }
            }
        }
        to_annex_b(frame, nal_length, &mut self.out)?;
        if keyframe != 0
            && self.format.codec == Codec::H264
            && super::nal::allow_frame_num_gaps(&self.out, &mut self.gaps_allowed)
        {
            std::mem::swap(&mut self.out, &mut self.gaps_allowed);
        }
        self.encode_us = started.elapsed().as_micros() as u32;
        Ok(Encoded {
            data: &self.out,
            keyframe: keyframe != 0,
            qp: None,
            token,
            recovers_from,
        })
    }

    /// Notes a frame made: a long-term reference is remembered until every
    /// viewer has it. Returns, for a refresh, the first frame it skips:
    /// every frame after the newest acknowledged long-term reference. What
    /// it skips is never acknowledged after, as a viewer that took the
    /// refresh does not have it.
    fn made_one(
        &mut self,
        token: u64,
        keyframe: bool,
        ltr_token: i64,
        refresh: bool,
    ) -> Option<u64> {
        if keyframe {
            self.unacked.clear();
            self.acked = None;
        }
        let skips = (refresh && !keyframe)
            .then_some(())
            .and(self.acked)
            .map(|acked| acked + 1);
        if let Some(skip) = skips {
            self.unacked.retain(|&(t, _)| t < skip);
        }
        if ltr_token >= 0 {
            if self.unacked.len() == LTR_KEPT {
                self.unacked.pop_front();
            }
            self.unacked.push_back((token, ltr_token));
        }
        skips
    }

    /// The frames from `from` on were lost: the next frame refers only to
    /// long-term references every viewer has, all made before them. False
    /// without one, and a keyframe answers instead.
    pub fn recover(&mut self, from: u64) -> bool {
        if !self.ltr || self.acked.is_none_or(|acked| acked >= from) {
            return false;
        }
        self.refresh = true;
        true
    }

    /// Every viewer has every frame up to `token`: its long-term
    /// references are acknowledged with the next frame.
    pub fn acknowledge(&mut self, token: u64) {
        while let Some(&(t, ltr)) = self.unacked.front()
            && t <= token
        {
            self.unacked.pop_front();
            self.acks.push(ltr);
            self.acked = Some(t);
        }
    }

    pub fn takes_acknowledgments(&self) -> bool {
        self.ltr
    }

    pub fn last_timings(&self) -> (u32, u32) {
        (self.upload_us, self.encode_us)
    }

    pub fn set_bitrate(&mut self, bitrate_kbps: u32) -> anyhow::Result<()> {
        // SAFETY: `raw` is live.
        anyhow::ensure!(
            unsafe { pace_vt_set_bitrate(self.raw, bitrate_kbps) } == 0,
            "the encoder refused the new bitrate"
        );
        Ok(())
    }
}

impl Drop for VideoToolbox {
    fn drop(&mut self) {
        // SAFETY: `raw` came from pace_vt_open and is closed only here.
        unsafe { pace_vt_close(self.raw) }
    }
}

/// Rewrites NAL units with `nal_length`-byte big-endian length prefixes as
/// Annex B, appending to `out`.
fn to_annex_b(mut data: &[u8], nal_length: usize, out: &mut Vec<u8>) -> anyhow::Result<()> {
    anyhow::ensure!(
        (1..=4).contains(&nal_length),
        "unexpected NAL length size {nal_length}"
    );
    while !data.is_empty() {
        anyhow::ensure!(data.len() >= nal_length, "a truncated NAL unit");
        let len = data[..nal_length]
            .iter()
            .fold(0usize, |acc, &b| (acc << 8) | b as usize);
        data = &data[nal_length..];
        anyhow::ensure!(len <= data.len(), "a NAL unit longer than its frame");
        out.extend_from_slice(&START_CODE);
        out.extend_from_slice(&data[..len]);
        data = &data[len..];
    }
    Ok(())
}
