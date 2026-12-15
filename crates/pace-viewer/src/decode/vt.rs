//! A VideoToolbox session of the viewer's own, on a Mac
//! (`shim/decode_vt.c`): each frame goes straight to Apple's decoder, as
//! in the iPhone and iPad app, instead of through FFmpeg's wrapper around
//! it. The host's Annex B is turned into what the session takes by the
//! same converter the phones use (`pace_client::nal`).

use super::{ERR_LEN, RawPicture, allowed, codec_number};
use pace_client::nal::Converter;
use pace_protocol::control::Codec;
use std::ffi::{c_char, c_int};

#[repr(C)]
struct RawVt {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn pace_vt_new() -> *mut RawVt;
    fn pace_vt_free(vt: *mut RawVt);
    fn pace_vt_flush(vt: *mut RawVt);
    #[allow(clippy::too_many_arguments)]
    fn pace_vt_describe(
        vt: *mut RawVt,
        codec: c_int,
        sets: *const *const u8,
        lens: *const usize,
        count: c_int,
        width: c_int,
        height: c_int,
        out_w: *mut c_int,
        out_h: *mut c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_vt_start(vt: *mut RawVt, err: *mut c_char, errlen: usize) -> c_int;
    fn pace_vt_decode(
        vt: *mut RawVt,
        data: *const u8,
        len: usize,
        keep_on_gpu: c_int,
        out: *mut RawPicture,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
}

pub(super) struct Session {
    raw: *mut RawVt,
    codec: Codec,
    converter: Converter,
    /// The frame as the session takes it, kept to be reused.
    data: Vec<u8>,
    /// The stream has been described since the decoder opened or was
    /// flushed. Until it is, frames wait for a keyframe, which carries
    /// the description.
    described: bool,
    keep_on_gpu: bool,
    /// Microseconds the last frame took, converted and decoded.
    pub decode_us: u32,
}

// SAFETY: the session is used from one thread at a time (`&mut self`), and
// VideoToolbox sessions are not tied to the thread that made them.
unsafe impl Send for Session {}

impl Session {
    pub fn new(codec: Codec) -> anyhow::Result<Self> {
        // SAFETY: no arguments; NULL only when out of memory.
        let raw = unsafe { pace_vt_new() };
        anyhow::ensure!(!raw.is_null(), "out of memory");
        Ok(Self {
            raw,
            codec,
            converter: Converter::new(codec),
            data: Vec::new(),
            described: false,
            keep_on_gpu: false,
            decode_us: 0,
        })
    }

    pub fn keep_on_gpu(&mut self, on: bool) {
        self.keep_on_gpu = on;
    }

    /// Forgets the stream, so the next picture comes from a keyframe. The
    /// session stays for it, when it can take that stream.
    pub fn flush(&mut self) {
        self.converter = Converter::new(self.codec);
        self.described = false;
        // SAFETY: `raw` is live.
        unsafe { pace_vt_flush(self.raw) };
    }

    /// Decodes one frame into `pic`. Returns what `pace_dec_decode` does:
    /// 1 with a picture, 0 with none, -2 with `pic`'s size for a picture
    /// past the limit, -1 with `err` filled on any other failure.
    pub fn decode(
        &mut self,
        frame: &[u8],
        pic: &mut RawPicture,
        err: &mut [c_char; ERR_LEN],
    ) -> c_int {
        let started = std::time::Instant::now();
        let rc = self.decode_timed(frame, pic, err);
        self.decode_us = started.elapsed().as_micros() as u32;
        rc
    }

    fn decode_timed(
        &mut self,
        frame: &[u8],
        pic: &mut RawPicture,
        err: &mut [c_char; ERR_LEN],
    ) -> c_int {
        if let Some(sets) = self.converter.convert(frame, &mut self.data) {
            let rc = self.describe(&sets, pic, err);
            if rc < 0 {
                // The converter forgets these sets, so the next keyframe
                // describes the stream again even if they are the same.
                self.flush();
                return rc;
            }
        }
        if !self.described || self.data.is_empty() {
            return 0;
        }
        // SAFETY: `raw` is live, `data` is a valid slice that outlives the
        // (synchronous) call, and `pic` and `err` are valid for writes.
        unsafe {
            pace_vt_decode(
                self.raw,
                self.data.as_ptr(),
                self.data.len(),
                self.keep_on_gpu as c_int,
                pic,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        }
    }

    /// Describes the stream by its parameter sets and has a session ready
    /// for it. 0, or what `decode` returns for a failure.
    fn describe(
        &mut self,
        sets: &[Vec<u8>],
        pic: &mut RawPicture,
        err: &mut [c_char; ERR_LEN],
    ) -> c_int {
        // A keyframe whose parameter sets changed: rare, so the two small
        // lists made here are no cost per frame.
        let pointers: Vec<*const u8> = sets.iter().map(|s| s.as_ptr()).collect();
        let lens: Vec<usize> = sets.iter().map(Vec::len).collect();
        let (width, height) = self.converter.size();
        let (mut w, mut h) = (0, 0);
        // SAFETY: `raw` is live; `pointers` and `lens` hold `sets.len()`
        // entries naming buffers that outlive the call; the out
        // pointers and `err` are valid for writes.
        let described = unsafe {
            pace_vt_describe(
                self.raw,
                codec_number(self.codec),
                pointers.as_ptr(),
                lens.as_ptr(),
                sets.len() as c_int,
                width as c_int,
                height as c_int,
                &mut w,
                &mut h,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if described < 0 {
            return -1;
        }
        // Refused before the decoder allocates anything of that size.
        if !allowed(w.max(0) as u32, h.max(0) as u32) {
            (pic.width, pic.height) = (w, h);
            return -2;
        }
        // SAFETY: `raw` is live and `err` is writable.
        if unsafe { pace_vt_start(self.raw, err.as_mut_ptr(), ERR_LEN) } < 0 {
            return -1;
        }
        self.described = true;
        0
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: `raw` came from pace_vt_new and is freed only here; it
        // releases the session and any picture it still holds.
        unsafe { pace_vt_free(self.raw) }
    }
}
