//! H.264, HEVC and AV1 on an NVIDIA GPU. The picture to encode lives on the GPU
//! between frames: the caller uploads the rectangle that changed, then
//! encodes. A larger picture than the one encoded is uploaded as it is and
//! scaled down there by a CUDA kernel (`shim/scale.cu`), only where it
//! changed; where the driver will not run the kernel, on the CPU
//! (`Shrink`).
//!
//! A Wayland screencast that keeps its pictures on the GPU (`Link::Dmabuf`)
//! is read there instead: each encode first copies what changed from the
//! newest DMA-BUF into the picture, on the GPU, and nothing is uploaded.

use super::{
    ERR_LEN, Encoded, EncoderConfig, Link, NvencSession, Rect,
    dmabuf::{self, Reader},
    message,
    shrink::{Shrink, scaled_rect},
};
use pace_protocol::control::{Chroma, Codec, Format};
use std::{
    ffi::{c_char, c_int, c_void},
    ptr,
};

#[repr(C)]
struct RawNvenc {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn pace_nvenc_open(
        width: c_int,
        height: c_int,
        fps: c_int,
        bitrate_kbps: c_int,
        codec: c_int,
        chroma444: c_int,
        preset: c_int,
        full_first_pass: c_int,
        h264_baseline: c_int,
        rgba: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut RawNvenc;
    fn pace_nvenc_formats(err: *mut c_char, errlen: usize) -> c_int;
    fn pace_nvenc_pin(enc: *mut RawNvenc, addr: *mut c_void, len: usize) -> c_int;
    fn pace_nvenc_unpin(enc: *mut RawNvenc);
    fn pace_nvenc_scaler(
        enc: *mut RawNvenc,
        width: c_int,
        height: c_int,
        ptx: *const c_char,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_nvenc_scale(
        enc: *mut RawNvenc,
        x: c_int,
        y: c_int,
        w: c_int,
        h: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_nvenc_upload(
        enc: *mut RawNvenc,
        bgrx: *const u8,
        stride: c_int,
        x: c_int,
        y: c_int,
        w: c_int,
        h: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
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
    fn pace_nvenc_dmabuf_modifiers(
        fourcc: u32,
        out: *mut u64,
        cap: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_nvenc_dmabuf_ready(enc: *mut RawNvenc, err: *mut c_char, errlen: usize) -> c_int;
    fn pace_nvenc_dmabuf_copy(
        enc: *mut RawNvenc,
        fd: c_int,
        fourcc: u32,
        modifier: u64,
        offset: u32,
        stride: u32,
        width: c_int,
        height: c_int,
        serial: u32,
        x: c_int,
        y: c_int,
        w: c_int,
        h: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_nvenc_invalidate(enc: *mut RawNvenc, from: u64) -> c_int;
    fn pace_nvenc_frames(enc: *const RawNvenc) -> u64;
    fn pace_nvenc_avg_qp(enc: *const RawNvenc) -> c_int;
    fn pace_nvenc_rest(enc: *mut RawNvenc);
    fn pace_nvenc_close(enc: *mut RawNvenc);
}

// The shim's format bits.
const H264: c_int = 1;
const HEVC: c_int = 2;
const HEVC_444: c_int = 4;
const AV1: c_int = 8;

/// What this machine's NVENC encodes. Starts an encode session to ask, so
/// it costs about as much as opening an encoder.
pub fn formats() -> anyhow::Result<Vec<Format>> {
    let mut err = [0 as c_char; ERR_LEN];
    let _session = NvencSession::new();
    // SAFETY: a writable buffer of the stated length.
    let bits = unsafe { pace_nvenc_formats(err.as_mut_ptr(), ERR_LEN) };
    if bits < 0 {
        anyhow::bail!("{}", message(&err));
    }
    Ok([
        (AV1, Format::new(Codec::Av1, Chroma::Yuv420)),
        (HEVC_444, Format::new(Codec::Hevc, Chroma::Yuv444)),
        (HEVC, Format::new(Codec::Hevc, Chroma::Yuv420)),
        (H264, Format::new(Codec::H264, Chroma::Yuv420)),
    ]
    .into_iter()
    .filter(|(bit, _)| bits & bit != 0)
    .map(|(_, format)| format)
    .collect())
}

/// The scaling kernel, as PTX the driver compiles (NUL-terminated).
const SCALE_PTX: &str = concat!(include_str!("../../shim/scale.ptx"), "\0");

/// How a larger source becomes the picture encoded.
enum Scaling {
    /// It is the same size.
    None,
    /// On the GPU: uploads go to the source there, and the picture's
    /// rectangle they changed is scaled before the next encode.
    Gpu {
        source: (u32, u32),
        due: Option<Rect>,
    },
    /// On the CPU, before the upload.
    Cpu(Box<Shrink>),
}

/// The DMA-BUF layouts this machine's NVIDIA GPU imports for a DRM
/// format, for a screencast to offer. Empty when it imports none (no
/// NVIDIA GPU, or its EGL cannot), or after an import failed.
pub fn dmabuf_modifiers(fourcc: u32) -> Vec<u64> {
    if !dmabuf::allowed() {
        return Vec::new();
    }
    let mut out = [0u64; 32];
    let mut err = [0 as c_char; ERR_LEN];
    // SAFETY: a writable array of the stated length and a writable buffer
    // of the stated length.
    let n = unsafe {
        pace_nvenc_dmabuf_modifiers(
            fourcc,
            out.as_mut_ptr(),
            out.len() as c_int,
            err.as_mut_ptr(),
            ERR_LEN,
        )
    };
    if n < 0 {
        tracing::debug!("no DMA-BUF screencasts: {}", message(&err));
        return Vec::new();
    }
    out[..n as usize].to_vec()
}

/// H.264, HEVC or AV1 on an NVIDIA GPU, tuned for latency.
pub struct Nvenc {
    raw: *mut RawNvenc,
    config: EncoderConfig,
    scaling: Scaling,
    /// The next frame is a recovery frame: the first token it skips.
    recovering: Option<u64>,
    /// An H.264 keyframe with its SPS rewritten to allow gaps in
    /// `frame_num` (`nal::allow_frame_num_gaps`), which recovery frames
    /// make.
    gaps_allowed: Vec<u8>,
    /// Reading the capture's DMA-BUFs in place, when it keeps them.
    reader: Option<Reader>,
    /// The DMA-BUFs could no longer be read, and the capture was told
    /// (`Slot::refuse`): this encoder makes nothing more, and one that is
    /// handed pixels is opened in its place.
    refused: bool,
    /// Let go of after the session has closed (`Drop`).
    _session: NvencSession,
}

// SAFETY: the shim pushes its CUDA context around every call, and `&mut
// self` on every method keeps calls from overlapping. One thing of its
// stays with a thread: the OpenGL context a DMA-BUF copy or an encode of
// such a picture leaves current there, to save making it so each frame.
// Whoever hands the encoder to another thread calls `rest` first (the
// picture's first encoder moves once, from the thread that opened and
// tried it to the capture's, and is used and dropped there); moved
// without it, the next copy fails cleanly and the capture goes back to
// shared memory.
unsafe impl Send for Nvenc {}

impl Nvenc {
    pub fn open(config: EncoderConfig, link: &Link) -> anyhow::Result<Self> {
        // The capture's DMA-BUFs are read in place when the picture is
        // scaled, if at all, on the GPU, and when the first one imports;
        // otherwise the encoder opens again to be handed pixels.
        if let Link::Dmabuf { slot, beside } = link
            && !slot.refused()
        {
            let mut nvenc = Self::open_with(config, true)?;
            if !matches!(nvenc.scaling, Scaling::Cpu(_)) {
                nvenc.reader = Some(slot.reader(*beside));
                match nvenc.pull().and_then(|()| nvenc.ready()) {
                    // The trial's frames may be drawn over it: the first
                    // real frame copies the whole picture again.
                    Ok(()) => {
                        if let Some(reader) = nvenc.reader.as_mut() {
                            reader.again();
                        }
                        return Ok(nvenc);
                    }
                    Err(e) if *beside => return Err(e),
                    Err(e) => slot.refuse(format!("{e:#}")),
                }
            }
        }
        Self::open_with(config, false)
    }

    /// Opens the encoder; `rgba` for a frame filled from DMA-BUFs, whose
    /// bytes come R first, rather than uploaded as BGRX.
    fn open_with(config: EncoderConfig, rgba: bool) -> anyhow::Result<Self> {
        let codec = match config.format.codec {
            Codec::H264 => H264,
            Codec::Hevc => HEVC,
            Codec::Av1 => AV1,
        };
        let chroma444 = config.format.chroma == Chroma::Yuv444;
        let mut err = [0 as c_char; ERR_LEN];
        let session = NvencSession::new();
        // SAFETY: plain values and a writable buffer of the stated length.
        let raw = unsafe {
            pace_nvenc_open(
                config.width as c_int,
                config.height as c_int,
                config.fps as c_int,
                config.bitrate_kbps as c_int,
                codec,
                chroma444 as c_int,
                config.preset.nvenc() as c_int,
                config.nvenc_full_first_pass() as c_int,
                config.h264_baseline as c_int,
                rgba as c_int,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if raw.is_null() {
            #[cfg(target_os = "linux")]
            if let Some((loaded, installed)) = crate::encode::nvidia_driver_mismatch() {
                anyhow::bail!(
                    "the NVIDIA driver was updated to {installed}, but {loaded} is still \
                     loaded: restart the computer to encode on the GPU ({})",
                    message(&err)
                );
            }
            anyhow::bail!("{}", message(&err));
        }
        let scaling = match config.scaled_from() {
            None => Scaling::None,
            Some(source) => {
                // SAFETY: a live encoder, NUL-terminated PTX and a writable
                // buffer of the stated length.
                let rc = unsafe {
                    pace_nvenc_scaler(
                        raw,
                        source.0 as c_int,
                        source.1 as c_int,
                        SCALE_PTX.as_ptr().cast(),
                        err.as_mut_ptr(),
                        ERR_LEN,
                    )
                };
                if rc == 0 {
                    Scaling::Gpu { source, due: None }
                } else {
                    tracing::warn!(
                        "NVENC scales the picture on the CPU instead: {}",
                        message(&err)
                    );
                    match Shrink::new(source, (config.width, config.height)) {
                        Ok(shrink) => Scaling::Cpu(Box::new(shrink)),
                        Err(e) => {
                            // SAFETY: `raw` came from pace_nvenc_open and
                            // is not used again.
                            unsafe { pace_nvenc_close(raw) };
                            return Err(e);
                        }
                    }
                }
            }
        };
        Ok(Self {
            raw,
            config,
            scaling,
            recovering: None,
            gaps_allowed: Vec::new(),
            reader: None,
            refused: false,
            _session: session,
        })
    }

    /// Whether this encoder reads the capture's DMA-BUFs in place.
    pub fn direct(&self) -> bool {
        self.reader.is_some()
    }

    /// The capture's thread has it from here on (`Encoder::attach`).
    pub fn attach(&mut self) {
        if let Some(reader) = self.reader.as_mut() {
            reader.attach();
        }
    }

    /// Lets go of the memory page-locked for uploads (`Encoder::unpin`).
    pub fn unpin(&mut self) {
        // SAFETY: a live encoder.
        unsafe { pace_nvenc_unpin(self.raw) }
    }

    /// Lets go of the calling thread (`Encoder::rest`).
    pub fn rest(&mut self) {
        // SAFETY: a live encoder.
        unsafe { pace_nvenc_rest(self.raw) }
    }

    /// Makes what the first DMA-BUF needs, where that is still to come: an
    /// encoder opened beside another for a new size.
    fn ready(&mut self) -> anyhow::Result<()> {
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: a live encoder and a writable buffer of the stated length.
        if unsafe { pace_nvenc_dmabuf_ready(self.raw, err.as_mut_ptr(), ERR_LEN) } != 0 {
            anyhow::bail!("{}", message(&err));
        }
        Ok(())
    }

    /// Copies what changed in the capture's newest DMA-BUF into the
    /// picture, on the GPU.
    fn pull(&mut self) -> anyhow::Result<()> {
        let Some(reader) = self.reader.as_mut() else {
            return Ok(());
        };
        let source = self
            .config
            .scaled_from()
            .unwrap_or((self.config.width, self.config.height));
        let Some((b, r)) = reader.take(source) else {
            return Ok(());
        };
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: a live encoder; `b.fd` is a DMA-BUF the capture keeps open
        // until it takes the next picture, which happens on this same
        // thread after this call. The shim checks the rectangle and the
        // buffer's size against the picture.
        let rc = unsafe {
            pace_nvenc_dmabuf_copy(
                self.raw,
                b.fd,
                b.fourcc,
                b.modifier,
                b.offset,
                b.stride,
                b.width as c_int,
                b.height as c_int,
                b.serial,
                r.x as c_int,
                r.y as c_int,
                r.width as c_int,
                r.height as c_int,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if rc != 0 {
            reader.again();
            anyhow::bail!("{}", message(&err));
        }
        if let Scaling::Gpu { source, due } = &mut self.scaling {
            let changed = scaled_rect(r, *source, (self.config.width, self.config.height));
            if changed.width > 0 && changed.height > 0 {
                *due = Some(due.map_or(changed, |d| d.union(changed)));
            }
        }
        Ok(())
    }

    pub fn describe(&self) -> String {
        "NVIDIA NVENC".to_owned()
    }

    pub fn format(&self) -> Format {
        self.config.format
    }

    /// Page-locks the memory uploads will come from, so the driver can copy
    /// from it directly. Returns whether it worked; uploads work either way.
    ///
    /// # Safety
    ///
    /// `addr..addr + len` must stay mapped for as long as this encoder
    /// lives.
    pub unsafe fn pin_source(&mut self, addr: *mut u8, len: usize) -> bool {
        // SAFETY: `raw` is a live encoder; the caller vouches for the range.
        unsafe { pace_nvenc_pin(self.raw, addr.cast(), len) == 0 }
    }

    /// Copies `rect` into the GPU frame (or the larger source there).
    /// `pixels` holds the rectangle's rows of packed BGRX, `stride` bytes
    /// apart.
    pub fn upload(&mut self, pixels: &[u8], stride: usize, rect: Rect) -> anyhow::Result<()> {
        match &mut self.scaling {
            Scaling::Cpu(shrink) => match shrink.put(pixels, stride, rect)? {
                Some(g) => Self::copy_in(self.raw, g.pixels, g.stride, g.rect),
                None => Ok(()),
            },
            Scaling::Gpu { source, due } => {
                Self::copy_in(self.raw, pixels, stride, rect)?;
                let changed = scaled_rect(rect, *source, (self.config.width, self.config.height));
                if changed.width > 0 && changed.height > 0 {
                    *due = Some(due.map_or(changed, |d| d.union(changed)));
                }
                Ok(())
            }
            Scaling::None => Self::copy_in(self.raw, pixels, stride, rect),
        }
    }

    fn copy_in(raw: *mut RawNvenc, pixels: &[u8], stride: usize, rect: Rect) -> anyhow::Result<()> {
        anyhow::ensure!(rect.width > 0 && rect.height > 0, "empty upload");
        let needed = stride * (rect.height as usize - 1) + rect.width as usize * 4;
        anyhow::ensure!(
            pixels.len() >= needed && stride >= rect.width as usize * 4,
            "{} bytes is too few for a {}x{} upload",
            pixels.len(),
            rect.width,
            rect.height
        );
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: `raw` is live and `pixels` covers every row the shim
        // reads (checked above). The shim checks the rectangle against the
        // frame.
        let rc = unsafe {
            pace_nvenc_upload(
                raw,
                pixels.as_ptr(),
                stride as c_int,
                rect.x as c_int,
                rect.y as c_int,
                rect.width as c_int,
                rect.height as c_int,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if rc != 0 {
            anyhow::bail!("{}", message(&err));
        }
        Ok(())
    }

    /// Encodes the GPU frame as it stands (after copying in what changed
    /// in the capture's DMA-BUF, when it is read in place).
    pub fn encode(&mut self, force_key: bool) -> anyhow::Result<Encoded<'_>> {
        if let Err(e) = self.pull() {
            if self.reader.as_ref().is_some_and(Reader::beside) {
                return Err(e);
            }
            self.refuse(format!("{e:#}"));
        }
        if self.refused {
            return Ok(Self::nothing());
        }
        let mut err = [0 as c_char; ERR_LEN];
        if let Scaling::Gpu { due, .. } = &mut self.scaling
            && let Some(r) = due.take()
        {
            // SAFETY: a live encoder and a writable buffer of the stated
            // length; the shim checks the rectangle.
            let rc = unsafe {
                pace_nvenc_scale(
                    self.raw,
                    r.x as c_int,
                    r.y as c_int,
                    r.width as c_int,
                    r.height as c_int,
                    err.as_mut_ptr(),
                    ERR_LEN,
                )
            };
            if rc != 0 {
                anyhow::bail!("{}", message(&err));
            }
        }
        let (mut out, mut out_len, mut keyframe) = (ptr::null(), 0usize, 0 as c_int);
        // SAFETY: `raw` is a live encoder and the out-pointers are valid
        // locals.
        let rc = unsafe {
            pace_nvenc_encode(
                self.raw,
                force_key as c_int,
                &mut out,
                &mut out_len,
                &mut keyframe,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        // The picture's texture could not be read where it is, and nothing
        // was encoded.
        if rc == 1 && self.reader.as_ref().is_some_and(|r| !r.beside()) {
            self.refuse(message(&err));
            return Ok(Self::nothing());
        }
        if rc != 0 {
            anyhow::bail!("{}", message(&err));
        }
        // SAFETY: on success the shim returns a buffer it owns, valid until
        // the next encode call, which the `&mut self` borrow rules out for
        // the lifetime of this slice.
        let mut data = unsafe { std::slice::from_raw_parts(out, out_len) };
        // SAFETY: `raw` is a live encoder.
        let (raw_qp, token) = unsafe { (pace_nvenc_avg_qp(self.raw), pace_nvenc_frames(self.raw)) };
        let codec = self.config.format.codec;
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
            qp: Some(super::common_qp(codec, raw_qp)),
            token: token.wrapping_sub(1),
            recovers_from: recovering.filter(|_| !keyframe),
        })
    }

    /// The capture's DMA-BUFs cannot be read (anymore): it goes back to
    /// shared memory, and opens an encoder again to be handed pixels. This
    /// one is not at fault, and until then makes no frames, as one that
    /// skips them does.
    fn refuse(&mut self, why: String) {
        if let Some(reader) = self.reader.take() {
            reader.slot().refuse(why);
            self.refused = true;
        }
    }

    fn nothing() -> Encoded<'static> {
        Encoded {
            data: &[],
            keyframe: false,
            qp: None,
            token: 0,
            recovers_from: None,
        }
    }

    /// The frames from `from` on were lost: invalidated, so the next frame
    /// refers back past them (`Encoder::recover`).
    pub fn recover(&mut self, from: u64) -> bool {
        // SAFETY: a live encoder; the shim checks the timestamp.
        if unsafe { pace_nvenc_invalidate(self.raw, from) } != 0 {
            return false;
        }
        self.recovering = Some(self.recovering.map_or(from, |r| r.min(from)));
        true
    }

    /// Microseconds the last upload and the last encode took.
    pub fn last_timings(&self) -> (u32, u32) {
        let (mut upload, mut encode) = (0, 0);
        // SAFETY: `raw` is a live encoder and both pointers are valid.
        unsafe { pace_nvenc_timings(self.raw, &mut upload, &mut encode) };
        (upload, encode)
    }

    pub fn set_bitrate(&mut self, bitrate_kbps: u32) -> anyhow::Result<()> {
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: `raw` is a live encoder and the buffer length is correct.
        let rc = unsafe {
            pace_nvenc_set_bitrate(self.raw, bitrate_kbps as c_int, err.as_mut_ptr(), ERR_LEN)
        };
        if rc != 0 {
            anyhow::bail!("{}", message(&err));
        }
        self.config.bitrate_kbps = bitrate_kbps;
        Ok(())
    }
}

impl Drop for Nvenc {
    fn drop(&mut self) {
        // SAFETY: `raw` came from pace_nvenc_open and is closed only here.
        unsafe { pace_nvenc_close(self.raw) }
    }
}
