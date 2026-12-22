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
//! The media engine is told of a faster video than it is given
//! ([`EXPECTED_FPS`], [`HASTE`]), or it settles at half its speed a few
//! seconds into every session.
//!
//! Both codecs recover from a loss with long-term references: the encoder
//! marks some frames as such and asks to hear which every viewer has
//! (`acknowledge`); a frame it is asked to refresh (`recover`) refers only
//! to those. In H.264 such a frame skips frame numbers, which VideoToolbox's
//! SPS does not allow, so each keyframe's SPS is rewritten to allow them
//! (`nal::allow_frame_num_gaps`).

use super::{ERR_LEN, Encoded, EncoderConfig, Link, Rect, message, nal, shrink::Shrink};
use crate::macos::capture::Surface;
use pace_protocol::control::{Chroma, Codec, Format};
use std::{
    collections::VecDeque,
    ffi::{c_char, c_int, c_void},
    ptr,
    sync::Arc,
    time::{Duration, Instant},
};

/// Long-term references remembered until every viewer has them: more than
/// the encoder marks between two acknowledgments.
const LTR_KEPT: usize = 64;

/// The media engine runs at half its speed unless it is told of a video that
/// needs more, and it goes by what it is told, not by how busy it is. A
/// 1776x1152 frame on an M1 Pro takes 12 ms at its full speed and 23 at
/// half, 43 frames a second at most (docs/performance.md, "A Mac's Media
/// Engine"). Two things keep it up:
///
/// - It slows down after as many frames as three seconds of the expected
///   rate have: 360, told the 120 a second that are the most there are. So it
///   is told to expect far more, and before that runs out another session
///   takes over ([`VideoToolbox::renew`]).
/// - It slows down when the frames' time stamps are less than some 40 a
///   second, as they are when a pointer moves on a still screen. So they run
///   this many times as fast as real time, and the bitrate with them, which
///   leaves each frame the bits it had. Not more: the rate control saves up
///   what a still screen leaves for about a second of that time, and at 8
///   times it sent twice its bitrate for 1.4 s when the screen began to move.
///
/// Only for HEVC of up to [`super::SIXTEEN_REFERENCES`]. The level follows
/// what the encoder is told, and the pictures it refers back to follow the
/// level: at 3456x2234 they went from 6 to 16, which NVIDIA's Vulkan decoder
/// shows as a green picture, and nothing was gained, as a frame of that
/// size takes 28 ms at either speed. H.264's levels leave room for some
/// seconds of it only.
const EXPECTED_FPS: u32 = 6_000;
const HASTE: u32 = 2;
/// The rate control shares the bitrate out by the expected rate until it has
/// seen a few frames, so these are told a bitrate as much higher. Without,
/// the frames after the first were left out.
const OPENING: u32 = 8;
/// The most it is told, in kilobits a second: told 2.1 Gb/s, VideoToolbox
/// never returns from its first frame.
const TOLD_MOST_KBPS: u64 = 1_000_000;
/// Frames before the session slows down that the next one is opened, and
/// how long a pause between frames it takes over in: its first frame is a
/// keyframe, which a moving picture has less room for.
const RENEW_BEFORE: u32 = 1_800;
const PAUSE: Duration = Duration::from_millis(100);
/// How much lower a bitrate must be to be a cut, and how long the stamps
/// then run in real time: what was saved up is gone as soon as it would
/// have been, and a network that has just lost its room is not sent more.
const CUT: f64 = 0.95;
const CUT_FOR: Duration = Duration::from_millis(600);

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
    fn pace_vt_prove(e: *mut RawVt, width: u32, height: u32) -> c_int;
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
    /// The bitrate it is to make, in real time, and what it is told of the
    /// video ([`Told`]).
    bitrate_kbps: u32,
    told: Told,
    /// How much faster than real time its clock runs now, the last frame's
    /// stamp on it, when that was, and when the bitrate was last cut.
    haste: u32,
    stamp_us: u64,
    stamped: Instant,
    cut: Option<Instant>,
    /// Frames of the opening still to come.
    opening: u32,
    /// What it was opened with, the frames this session was handed, and the
    /// one to take over from it, while that is being opened.
    config: EncoderConfig,
    hardware_only: bool,
    handed: u32,
    next: Option<std::thread::JoinHandle<Option<Self>>>,
    /// A session that took over has not made its keyframe: until it has, its
    /// frames refer to a blank picture no viewer was sent.
    key_owed: bool,
    /// The level the stream has at its real speed, where the encoder writes
    /// another.
    level: Option<nal::Level>,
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

/// What an encoder is told of the video it is to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Told {
    /// The frame rate it is to expect.
    expected_fps: u32,
    /// The most frames a second there are, in real time.
    fps: u32,
    /// How many times faster than real time its frames' stamps run.
    haste: u32,
}

impl Told {
    /// The plain truth, or as near as the encoder takes. With low-latency
    /// rate control the media engine runs only as fast as the expected rate
    /// needs: at 60 a 1670x1080 frame took 13 to 16 ms, at 120 about 9. So
    /// 120, or more when more was asked for. But H.264 has no level above
    /// 5.2's 2,073,600 macroblocks a second, and told to expect more than
    /// that it returns no frame at all (seen at 2992x1936 and the full
    /// 3456x2234 at 120): a large H.264 picture is told only what its level
    /// allows.
    fn plainly(hevc: bool, width: u32, height: u32, fps: u32) -> Self {
        let most = Self::level_allows(hevc, width, height);
        let fps = fps.max(120).min(most);
        Self {
            expected_fps: fps,
            fps,
            haste: 1,
        }
    }

    /// What keeps the media engine at its full speed ([`EXPECTED_FPS`]),
    /// for a picture that is told it.
    fn fast(hevc: bool, width: u32, height: u32, fps: u32) -> Option<Self> {
        let small = width as u64 * height as u64 <= super::SIXTEEN_REFERENCES;
        (hevc && small).then(|| Self {
            expected_fps: EXPECTED_FPS,
            fps: fps.max(120),
            haste: HASTE,
        })
    }

    fn level_allows(hevc: bool, width: u32, height: u32) -> u32 {
        if hevc {
            return u32::MAX;
        }
        (2_073_600 / (width.div_ceil(16) * height.div_ceil(16)).max(1)).max(1)
    }

    /// How many frames a session makes at full speed.
    fn frames(self) -> u32 {
        self.expected_fps.saturating_mul(3)
    }

    /// `kbps` of real time as the encoder is told it while its stamps run
    /// `haste` times as fast, for a frame of the opening or a later one.
    fn bitrate(self, kbps: u32, haste: u32, opening: bool) -> u32 {
        let mut told = kbps as u64 * haste as u64;
        if opening {
            told = told * self.expected_fps as u64 / (self.fps as u64 * self.haste as u64).max(1);
        }
        told.min(TOLD_MOST_KBPS) as u32
    }
}

impl VideoToolbox {
    /// Opens an encoder; with `hardware_only`, only on the media engine.
    /// With `Link::Surface` it encodes the capture's frames as they are.
    pub fn open(config: EncoderConfig, hardware_only: bool, link: &Link) -> anyhow::Result<Self> {
        let hevc = config.format.codec == Codec::Hevc;
        let (width, height, fps) = (config.width, config.height, config.fps);
        if let Some(told) = Told::fast(hevc, width, height, fps) {
            match Self::open_told(&config, hardware_only, link, told) {
                // Tried on a blank picture first: an encoder told more than
                // it takes does not say so, it returns no frames.
                // SAFETY: a live encoder, given its own size.
                Ok(e) if unsafe { pace_vt_prove(e.raw, width, height) } == 1 => return Ok(e),
                Ok(_) => tracing::debug!("VideoToolbox makes no frames when told {told:?}"),
                Err(e) => tracing::debug!("VideoToolbox told {told:?}: {e:#}"),
            }
        }
        let told = Told::plainly(hevc, width, height, fps);
        Self::open_told(&config, hardware_only, link, told)
    }

    fn open_told(
        config: &EncoderConfig,
        hardware_only: bool,
        link: &Link,
        told: Told,
    ) -> anyhow::Result<Self> {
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
                told.expected_fps,
                told.bitrate(config.bitrate_kbps, told.haste, true),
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
            bitrate_kbps: config.bitrate_kbps,
            told,
            haste: told.haste,
            stamp_us: 0,
            stamped: Instant::now(),
            cut: None,
            opening: OPENING,
            config: *config,
            hardware_only,
            handed: 0,
            next: None,
            key_owed: false,
            level: (told.haste > 1).then(|| {
                nal::Level::of(config.width, config.height, told.fps, config.bitrate_kbps)
            }),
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

    /// Another session takes over before this one slows down: opened on a
    /// thread of its own, as that takes a fifth of a second to one, and put
    /// in its place at a pause, or when there is no more time to wait for
    /// one. Its first frame must be a keyframe (`key_owed`).
    fn renew(&mut self) {
        self.handed = self.handed.saturating_add(1);
        // A picture of its own (every display as one) is not the next one's.
        if self.told.haste == 1 || self.surface.is_none() {
            return;
        }
        let last = self.told.frames();
        if self.handed == last - RENEW_BEFORE && self.next.is_none() {
            let config = EncoderConfig {
                bitrate_kbps: self.bitrate_kbps,
                ..self.config
            };
            let (hardware_only, told) = (self.hardware_only, self.told);
            let link = self.surface.clone().map_or(Link::None, Link::Surface);
            self.next = std::thread::Builder::new()
                .name("encoder".into())
                .spawn(move || {
                    let next = Self::open_told(&config, hardware_only, &link, told).ok()?;
                    // Its first frame takes 70 ms: a blank one, here.
                    // SAFETY: a live encoder, given its own size.
                    (unsafe { pace_vt_prove(next.raw, next.width, next.height) } == 1)
                        .then_some(next)
                })
                .ok();
        }
        if !self.next.as_ref().is_some_and(|next| next.is_finished())
            || (self.stamped.elapsed() < PAUSE && self.handed < last)
        {
            return;
        }
        let Some(Ok(Some(mut new))) = self.next.take().map(|next| next.join()) else {
            return;
        };
        std::mem::swap(&mut self.raw, &mut new.raw);
        (self.opening, self.handed) = (OPENING, 1);
        (self.stamp_us, self.stamped) = (0, Instant::now());
        // Its long-term references are its own.
        self.acks.clear();
        self.unacked.clear();
        self.acked = None;
        self.key_owed = true;
        // Closing waits for the encoder service.
        let _ = std::thread::Builder::new()
            .name("encoder".into())
            .spawn(move || drop(new));
        if let Err(e) = self.tell_bitrate() {
            tracing::warn!("{e:#}");
        }
        tracing::debug!("another VideoToolbox session took over");
    }

    /// The next frame's time stamp, on the encoder's clock: real time, so
    /// the rate control sees the actual frame rate, which drops when the
    /// screen is still, but as many times faster as it is told
    /// ([`HASTE`], [`CUT_FOR`]).
    fn stamp(&mut self) -> anyhow::Result<i64> {
        let now = Instant::now();
        self.cut = self.cut.filter(|&at| now - at < CUT_FOR);
        let haste = match self.cut {
            Some(_) => 1,
            None => self.told.haste,
        };
        let opened = self.opening == 1;
        self.opening = self.opening.saturating_sub(1);
        if haste != self.haste || opened {
            self.haste = haste;
            self.tell_bitrate()?;
        }
        let after = (now - self.stamped).as_micros() as u64 / haste as u64;
        self.stamped = now;
        // No two are the same.
        self.stamp_us += after.max(1);
        Ok(self.stamp_us as i64)
    }

    /// Encodes the picture as it stands.
    pub fn encode(&mut self, force_key: bool) -> anyhow::Result<Encoded<'_>> {
        let started = Instant::now();
        let mut err = [0 as c_char; ERR_LEN];
        let (mut data, mut len, mut keyframe) = (ptr::null(), 0usize, 0 as c_int);
        let mut ltr_token = -1i64;
        self.renew();
        let force_key = force_key || self.key_owed;
        let pts = self.stamp()?;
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
        let unusable = self.key_owed && keyframe == 0;
        match rc {
            1 if !unusable => self.key_owed = false,
            0 | 1 => {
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
        if let Some(level) = self.level.filter(|_| keyframe != 0) {
            level.write(&mut self.out);
        }
        to_annex_b(frame, nal_length, &mut self.out)?;
        if keyframe != 0
            && self.format.codec == Codec::H264
            && nal::allow_frame_num_gaps(&self.out, &mut self.gaps_allowed)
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
        if (bitrate_kbps as f64) < CUT * self.bitrate_kbps as f64 && self.told.haste > 1 {
            self.cut = Some(Instant::now());
            self.haste = 1;
        }
        self.bitrate_kbps = bitrate_kbps;
        self.tell_bitrate()
    }

    fn tell_bitrate(&mut self) -> anyhow::Result<()> {
        let told = self
            .told
            .bitrate(self.bitrate_kbps, self.haste, self.opening > 0);
        // SAFETY: `raw` is live.
        anyhow::ensure!(
            unsafe { pace_vt_set_bitrate(self.raw, told) } == 0,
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
