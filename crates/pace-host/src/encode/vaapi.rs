//! H.264, HEVC and AV1 on AMD and Intel GPUs on Linux, through VA-API.
//!
//! VA-API codes pictures and leaves the stream's shape to the application:
//! which picture each one predicts from, and, for the drivers that ask
//! (`VAConfigAttribEncPackedHeaders`: Intel's, and newer Mesa), the
//! parameter sets and slice headers themselves. Here that shape is the
//! plainest a live stream can have: every picture predicts from the one
//! before it, keyframes come only when asked, and rate control is constant
//! bitrate with a buffer of one frame. `bits` writes the headers from the
//! same values the driver is given.
//!
//! **A screen kept on the GPU** (`Link::Dmabuf`: a Wayland screencast's
//! DMA-BUFs, or the system service's canvas) is read there: each encode
//! takes the newest buffer, imports it as a surface of the driver's, and
//! has the GPU's video processor convert it to NV12 (and scale it, when
//! the picture sent is smaller) into the surface encoded. The picture never
//! comes to system memory, as KDE's KPipeWire does it with FFmpeg's
//! `hwmap` and `scale_vaapi`. Only linear buffers are asked for
//! ([`dmabuf_modifiers`]): Mesa's radeonsi refuses AMD's compressed layouts
//! and Intel's iHD reads any other as linear. A buffer the driver will not
//! take sends the capture back to pixels in memory, below.
//!
//! **Pixels in memory** are kept as I420 (`yuv`), as the software encoder
//! keeps them, and only the rectangle that changed is converted and
//! written into the GPU's surface. HEVC 4:4:4 (Main 4:4:4, which Intel's
//! encoders have from Ice Lake on, and AMD's do not) is written straight
//! into a packed AYUV surface instead, a pixel for a pixel, and always
//! comes this way: the video processor is asked for NV12 alone.
//!
//! A larger picture than the one encoded (`EncoderConfig::source`) is kept
//! and written at its own size, and the GPU's video processor scales it
//! into the picture encoded before each frame; a driver with no video
//! processor has it scaled on the CPU first (`Shrink`).
//!
//! Nothing here has run on a GPU: the machines this was written on have
//! none that VA-API encodes with. What was checked instead is in
//! docs/linux.md.

use super::{
    Chroma, Codec, ERR_LEN, Encoded, EncoderConfig, Format, Link, Rect,
    bits::{self, Av1, H264, Hevc},
    dmabuf::{self, Reader},
    message,
    nal::ParameterSets,
    select::Device,
    shrink::Shrink,
    vendor,
    yuv::I420Frame,
};
use anyhow::{Context, bail, ensure};
use std::{
    collections::{HashMap, VecDeque},
    ffi::{CStr, CString, c_char, c_int},
    ptr,
    sync::{Arc, Mutex},
    time::Instant,
};

#[repr(C)]
struct RawVa {
    _private: [u8; 0],
}

#[repr(C)]
struct RawEnc {
    _private: [u8; 0],
}

/// `struct pace_va_caps` in shim/vaapi.c.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct RawCaps {
    profile: i32,
    entrypoint: i32,
    rate_control: u32,
    packed_headers: u32,
    max_ref_frames: u32,
    max_width: u32,
    max_height: u32,
    quality_range: u32,
    hevc_described: u8,
    separate_colour_planes: u8,
    scaling_lists: u8,
    amp: u8,
    sao: u8,
    pcm: u8,
    temporal_mvp: u8,
    strong_intra_smoothing: u8,
    dependent_slices: u8,
    sign_data_hiding: u8,
    constrained_intra_pred: u8,
    transform_skip: u8,
    cu_qp_delta: u8,
    weighted_prediction: u8,
    transquant_bypass: u8,
    deblocking_filter_disable: u8,
    log2_ctb: u8,
    log2_min_cb: u8,
    log2_max_tb: u8,
    log2_min_tb: u8,
    max_th_depth_inter: u8,
    max_th_depth_intra: u8,
    av1_tx_modes: u8,
    av1_obu_size_bytes: u8,
}

/// `struct pace_va_rate`.
#[repr(C)]
struct RawRate {
    bits_per_second: u32,
    fps: u32,
    hrd_buffer_bits: u32,
    hrd_initial_bits: u32,
    window_ms: u32,
    cbr: u32,
    quality_level: u32,
}

/// `struct pace_va_h264`.
#[repr(C)]
struct RawH264 {
    level_idc: u8,
    width_in_mbs: u16,
    height_in_mbs: u16,
    log2_max_frame_num_minus4: u8,
    log2_max_poc_lsb_minus4: u8,
    max_num_ref_frames: u8,
    cropping: u8,
    crop_right: u32,
    crop_bottom: u32,
    cabac: u8,
    transform_8x8: u8,
    pic_init_qp: u8,
    idr: u8,
    frame_num: u16,
    idr_pic_id: u16,
    poc: i32,
    ref_poc: i32,
    ref_frame_num: u16,
    dst_slot: u8,
    ref_slot: u8,
}

/// `struct pace_va_hevc`.
#[repr(C)]
struct RawHevc {
    level_idc: u8,
    width: u16,
    height: u16,
    log2_min_cb_minus3: u8,
    log2_diff_max_min_cb: u8,
    log2_min_tb_minus2: u8,
    log2_diff_max_min_tb: u8,
    max_th_depth_inter: u8,
    max_th_depth_intra: u8,
    amp: u8,
    sao: u8,
    temporal_mvp: u8,
    strong_intra_smoothing: u8,
    sign_data_hiding: u8,
    transform_skip: u8,
    cu_qp_delta: u8,
    diff_cu_qp_delta_depth: u8,
    pic_init_qp: u8,
    max_merge_cand: u8,
    idr: u8,
    poc: i32,
    ref_poc: i32,
    ctus: u32,
    dst_slot: u8,
    ref_slot: u8,
    unused: [u8; 2],
}

// The shim states the same sizes (shim/vaapi.c): a field added on one
// side alone fails the build instead of scrambling a stream.
const _: () = {
    assert!(size_of::<RawCaps>() == 56);
    assert!(size_of::<RawRate>() == 28);
    assert!(size_of::<RawH264>() == 40);
    assert!(size_of::<RawHevc>() == 40);
};

unsafe extern "C" {
    fn pace_va_open(node: *const c_char, err: *mut c_char, errlen: usize) -> *mut RawVa;
    fn pace_va_vendor(va: *const RawVa) -> *const c_char;
    fn pace_va_caps(va: *mut RawVa, codec: c_int, out: *mut RawCaps) -> c_int;
    fn pace_va_close(va: *mut RawVa);
    fn pace_va_has_vpp(va: *mut RawVa) -> c_int;
    fn pace_va_enc_open(
        va: *mut RawVa,
        caps: *const RawCaps,
        width: c_int,
        height: c_int,
        rc_mode: u32,
        packed: u32,
        recon_count: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut RawEnc;
    fn pace_va_enc_recon_count(enc: *const RawEnc) -> c_int;
    fn pace_va_enc_quality_refused(enc: *const RawEnc) -> c_int;
    fn pace_va_enc_close(enc: *mut RawEnc);
    fn pace_va_scaler(
        enc: *mut RawEnc,
        width: c_int,
        height: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_va_scale(
        enc: *mut RawEnc,
        src_w: c_int,
        src_h: c_int,
        dst_w: c_int,
        dst_h: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_va_dmabuf_ready(enc: *mut RawEnc, err: *mut c_char, errlen: usize) -> c_int;
    fn pace_va_dmabuf_convert(
        enc: *mut RawEnc,
        fd: c_int,
        fourcc: u32,
        modifier: u64,
        offset: u32,
        pitch: u32,
        width: c_int,
        height: c_int,
        serial: u32,
        dst_w: c_int,
        dst_h: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_va_map_input(
        enc: *mut RawEnc,
        y: *mut *mut u8,
        y_pitch: *mut u32,
        uv: *mut *mut u8,
        uv_pitch: *mut u32,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_va_unmap_input(
        enc: *mut RawEnc,
        x: c_int,
        y: c_int,
        w: c_int,
        h: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_va_encode_h264(
        enc: *mut RawEnc,
        frame: *const RawH264,
        rate: *const RawRate,
        seq: *const u8,
        seq_bits: u32,
        slice: *const u8,
        slice_bits: u32,
        out: *mut *const u8,
        out_len: *mut usize,
        status: *mut u32,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_va_encode_av1(
        enc: *mut RawEnc,
        frame: *const RawAv1,
        rate: *const RawRate,
        seq: *const u8,
        seq_bits: u32,
        header: *const u8,
        header_bits: u32,
        out: *mut *const u8,
        out_len: *mut usize,
        status: *mut u32,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_va_encode_hevc(
        enc: *mut RawEnc,
        frame: *const RawHevc,
        rate: *const RawRate,
        seq: *const u8,
        seq_bits: u32,
        slice: *const u8,
        slice_bits: u32,
        out: *mut *const u8,
        out_len: *mut usize,
        status: *mut u32,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
}

// libva's numbers (third_party/libva/va/va.h).
const VA_RC_CBR: u32 = 0x2;
const VA_RC_VBR: u32 = 0x4;
const PACKED_SEQUENCE: u32 = 0x1;
const PACKED_PICTURE: u32 = 0x2;
const PACKED_SLICE: u32 = 0x4;
const PROFILE_H264_MAIN: i32 = 6;
const PROFILE_H264_HIGH: i32 = 7;
const PROFILE_HEVC_MAIN_444: i32 = 26;
const ENTRYPOINT_LOW_POWER: i32 = 8;
/// `DRM_FORMAT_MOD_LINEAR`.
const MOD_LINEAR: u64 = 0;
/// `DRM_FORMAT_XRGB8888`, `XR24`: what a screencast sends with no alpha.
const XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
/// The coded picture's average quantizer, in a coded buffer's status.
const STATUS_AVERAGE_QP: u32 = 0xff;

/// `struct pace_va_av1`.
#[repr(C)]
struct RawAv1 {
    width: u16,
    height: u16,
    sb_cols: u16,
    sb_rows: u16,
    level_idx: u8,
    key: u8,
    order_hint: u8,
    tx_mode: u8,
    qindex_bit: u32,
    loop_filter_bit: u32,
    cdef_bit: u32,
    cdef_bits: u32,
    obu_size_byte: u32,
    header_bits: u32,
    base_qindex: u8,
    filter_level: u8,
}

const _: () = assert!(size_of::<RawAv1>() == 40);

/// A display: libva on one render node.
struct Display(*mut RawVa);

// SAFETY: the shim keeps no thread-local state, and libva displays may be
// used from any thread, one call at a time, which `&mut` on every use
// guarantees.
unsafe impl Send for Display {}

impl Display {
    fn open(device: &Device) -> anyhow::Result<Self> {
        let node = CString::new(node_of(device)).expect("no NUL in a device path");
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: a NUL-terminated path the shim only reads, and a
        // writable buffer of the stated length.
        let raw = unsafe { pace_va_open(node.as_ptr(), err.as_mut_ptr(), ERR_LEN) };
        if raw.is_null() {
            bail!("{}", message(&err));
        }
        Ok(Self(raw))
    }

    fn vendor(&self) -> String {
        // SAFETY: a live display; the string lives as long as it does.
        unsafe { CStr::from_ptr(pace_va_vendor(self.0)) }
            .to_string_lossy()
            .into_owned()
    }

    /// What the driver encodes as HEVC Main 4:4:4, if it does.
    fn caps_444(&mut self) -> Option<RawCaps> {
        let mut caps = RawCaps::default();
        // SAFETY: a live display and a valid out-pointer.
        let found = unsafe { pace_va_caps(self.0, 3, &mut caps) } == 0;
        found.then_some(caps)
    }

    fn has_vpp(&mut self) -> bool {
        // SAFETY: a live display.
        unsafe { pace_va_has_vpp(self.0) != 0 }
    }

    fn caps(&mut self, codec: Codec) -> Option<RawCaps> {
        let mut caps = RawCaps::default();
        // SAFETY: a live display and a valid out-pointer.
        let found = unsafe {
            pace_va_caps(
                self.0,
                match codec {
                    Codec::H264 => 0,
                    Codec::Hevc => 1,
                    Codec::Av1 => 2,
                },
                &mut caps,
            )
        } == 0;
        found.then_some(caps)
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        // SAFETY: opened in `open`, closed only here, after any encoder on
        // it (`Vaapi` drops its encoder first).
        unsafe { pace_va_close(self.0) }
    }
}

fn node_of(device: &Device) -> String {
    format!("/dev/dri/renderD{}", device.id)
}

/// The GPUs VA-API might encode on: every DRM render node, in order, with
/// its maker.
pub fn devices() -> Vec<Device> {
    let mut nodes: Vec<u64> = std::fs::read_dir("/dev/dri")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_prefix("renderD")?
                .parse()
                .ok()
        })
        .collect();
    nodes.sort_unstable();
    nodes
        .into_iter()
        .map(|id| {
            let vendor =
                std::fs::read_to_string(format!("/sys/class/drm/renderD{id}/device/vendor"))
                    .ok()
                    .and_then(|v| u32::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok())
                    .unwrap_or(0);
            let maker = match vendor {
                vendor::AMD => "AMD graphics",
                vendor::INTEL => "Intel graphics",
                vendor::NVIDIA => "NVIDIA graphics",
                _ => "a GPU",
            };
            Device {
                id,
                name: format!("{maker} (renderD{id})"),
                vendor,
                driver: String::new(),
            }
        })
        .collect()
}

/// What one GPU's VA-API driver said, asked once per process.
#[derive(Debug, Clone)]
pub struct Probe {
    /// The driver's own description.
    pub driver: String,
    h264: Option<RawCaps>,
    hevc: Option<RawCaps>,
    av1: Option<RawCaps>,
    /// HEVC Main 4:4:4.
    hevc444: Option<RawCaps>,
    /// The driver has a video processor, which converts a screen kept on
    /// the GPU for the encoder.
    vpp: bool,
}

impl Probe {
    /// What the driver encodes and how, in words for `doctor`.
    pub fn words(&self) -> String {
        let one = |name: &str, caps: &Option<RawCaps>, usable: Result<(), String>| match caps {
            None => format!("no {name} encoder"),
            Some(c) => {
                let entry = if c.entrypoint == ENTRYPOINT_LOW_POWER {
                    "low-power"
                } else {
                    "full"
                };
                let headers = match c.packed_headers & (PACKED_SEQUENCE | PACKED_SLICE) {
                    0 => "writes its own headers",
                    _ => "takes this program's headers",
                };
                match usable {
                    Ok(()) => {
                        let speed = if c.quality_range > 1 {
                            format!(", {} speed levels", c.quality_range)
                        } else {
                            String::new()
                        };
                        format!("{name} ({entry} entrypoint, {headers}{speed})")
                    }
                    Err(why) => format!("{name} not usable: {why}"),
                }
            }
        };
        format!(
            "{}; {}; {}; {}; {}",
            one(
                "H.264",
                &self.h264,
                self.h264.map_or(Ok(()), |c| rate_mode(&c).map(|_| ()))
            ),
            one(
                "HEVC",
                &self.hevc,
                self.hevc
                    .map_or(Ok(()), |c| hevc_stream(&c, 1920, 1080, 60).map(|_| ()))
            ),
            one(
                "AV1",
                &self.av1,
                self.av1.map_or(Ok(()), |c| av1_usable(&c))
            ),
            one(
                "HEVC 4:4:4",
                &self.hevc444,
                self.hevc444
                    .map_or(Ok(()), |c| hevc_stream(&c, 1920, 1080, 60).map(|_| ()))
            ),
            if self.vpp {
                "a video processor, which reads the screen where the desktop keeps it"
            } else {
                "no video processor: the screen is converted on the CPU"
            }
        )
    }
}

/// What a driver said, or why it would not start.
pub type Probed = Arc<Result<Probe, String>>;

/// Opens the driver on `device` and asks what it encodes. The answer, or
/// the reason there is none, is kept for the life of the process.
pub fn probe(device: &Device) -> Probed {
    static KNOWN: Mutex<Option<HashMap<u64, Probed>>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let known = known.get_or_insert_with(HashMap::new);
    if let Some(probe) = known.get(&device.id) {
        return probe.clone();
    }
    let probe = Arc::new(
        Display::open(device)
            .map(|mut display| Probe {
                driver: display.vendor(),
                h264: display.caps(Codec::H264),
                hevc: display.caps(Codec::Hevc),
                av1: display.caps(Codec::Av1),
                hevc444: display.caps_444(),
                vpp: display.has_vpp(),
            })
            .map_err(|e| format!("{e:#}")),
    );
    tracing::debug!("VA-API on {}: {:?}", device.name, probe);
    known.insert(device.id, probe.clone());
    probe
}

/// Whether the driver on `device` can be asked for `format`, and why not
/// when it cannot.
pub fn supports(device: &Device, format: Format) -> Result<(), String> {
    let probe = probe(device);
    let probe = (*probe).as_ref().map_err(String::clone)?;
    if format.chroma == Chroma::Yuv444 {
        if format.codec != Codec::Hevc {
            return Err(format!("{} 4:4:4 is not built", format.codec.label()));
        }
        let caps = probe.hevc444.ok_or_else(|| {
            format!(
                "its driver ({}) has no HEVC 4:4:4 encoder: Intel's have one from Ice Lake \
                 (10th generation) on, and AMD's make 4:2:0 only",
                probe.driver
            )
        })?;
        rate_mode(&caps)?;
        hevc_stream(&caps, 1920, 1080, 60)?;
        return Ok(());
    }
    let caps = match format.codec {
        Codec::H264 => probe.h264,
        Codec::Hevc => probe.hevc,
        Codec::Av1 => probe.av1,
    }
    .ok_or_else(|| {
        format!(
            "its driver ({}) has no {} encoder",
            probe.driver,
            format.codec.label()
        )
    })?;
    rate_mode(&caps)?;
    if format.codec == Codec::Hevc {
        hevc_stream(&caps, 1920, 1080, 60)?;
    }
    if format.codec == Codec::Av1 {
        av1_usable(&caps)?;
    }
    Ok(())
}

/// The DMA-BUF layouts a screen kept on the GPU may come in for VA-API to
/// read it there: linear alone, when an AMD or Intel GPU has an encoder and
/// a video processor (see the module's notes). Empty otherwise, and after
/// an import failed (`dmabuf::allowed`).
pub fn dmabuf_modifiers(fourcc: u32) -> Vec<u64> {
    if !dmabuf::allowed() || ![XRGB8888, dmabuf::ARGB8888].contains(&fourcc) {
        return Vec::new();
    }
    let usable = devices()
        .iter()
        .filter(|d| d.vendor != vendor::NVIDIA)
        .any(|device| {
            (*probe(device))
                .as_ref()
                .is_ok_and(|p| p.vpp && (p.h264.is_some() || p.hevc.is_some() || p.av1.is_some()))
        });
    if usable { vec![MOD_LINEAR] } else { Vec::new() }
}

/// Whether a driver can make the plain AV1 stream written here: it must
/// take this program's sequence and frame headers, which the stream's
/// shape is decided in.
fn av1_usable(caps: &RawCaps) -> Result<(), String> {
    let needs = PACKED_SEQUENCE | PACKED_PICTURE;
    if caps.packed_headers & needs != needs {
        return Err("the driver does not take packed AV1 headers".to_owned());
    }
    if caps.av1_tx_modes != 0 && caps.av1_tx_modes & 0b110 == 0 {
        return Err("the driver has neither of the transform modes used here".to_owned());
    }
    Ok(())
}

/// Constant bitrate where the driver has it, else variable up to the
/// target. A driver with neither cannot follow the network.
fn rate_mode(caps: &RawCaps) -> Result<u32, String> {
    if caps.rate_control & VA_RC_CBR != 0 {
        Ok(VA_RC_CBR)
    } else if caps.rate_control & VA_RC_VBR != 0 {
        Ok(VA_RC_VBR)
    } else {
        Err("the driver offers no bitrate control (only a fixed quantizer)".to_owned())
    }
}

/// The HEVC stream this driver's hardware makes, from what it says about
/// its tools and block sizes.
fn hevc_stream(caps: &RawCaps, width: u32, height: u32, fps: u32) -> Result<Hevc, String> {
    if caps.hevc_described == 0 {
        // With no word on block sizes and tools, the stream's headers and
        // what the hardware codes could disagree, and a stream like that
        // decodes as garbage rather than failing. H.264 needs none of it.
        return Err(
            "the driver does not say which block sizes and tools its hardware uses for HEVC \
             (VAConfigAttribEncHEVCBlockSizes and ...Features, libva 2.13 and the drivers \
             since)"
                .to_owned(),
        );
    }
    // Tools this encoder never writes headers for.
    for (required, name) in [
        (caps.separate_colour_planes, "separate color planes"),
        (caps.scaling_lists, "scaling lists"),
        (caps.pcm, "PCM blocks"),
        (caps.dependent_slices, "dependent slices"),
        (caps.constrained_intra_pred, "constrained intra prediction"),
        (caps.weighted_prediction, "weighted prediction"),
        (caps.transquant_bypass, "transform bypass"),
        (
            caps.deblocking_filter_disable,
            "a disabled deblocking filter",
        ),
    ] {
        if required == 2 {
            return Err(format!(
                "the driver's hardware requires {name}, which is not built"
            ));
        }
    }
    let sane = (3..=6).contains(&caps.log2_ctb)
        && (3..=caps.log2_ctb).contains(&caps.log2_min_cb)
        && (2..=5).contains(&caps.log2_max_tb)
        && (2..=caps.log2_max_tb).contains(&caps.log2_min_tb)
        && caps.log2_max_tb <= caps.log2_ctb
        && caps.log2_min_tb < caps.log2_min_cb;
    if !sane {
        return Err(format!(
            "the driver's block sizes make no sense (tree block 2^{}, coding block 2^{}, \
             transform 2^{} to 2^{})",
            caps.log2_ctb, caps.log2_min_cb, caps.log2_min_tb, caps.log2_max_tb
        ));
    }
    Ok(Hevc {
        width,
        height,
        level_idc: Hevc::level_for(width, height, fps),
        log2_min_cb: caps.log2_min_cb as u32,
        log2_ctb: caps.log2_ctb as u32,
        log2_min_tb: caps.log2_min_tb as u32,
        log2_max_tb: caps.log2_max_tb as u32,
        max_th_depth_inter: caps.max_th_depth_inter as u32,
        max_th_depth_intra: caps.max_th_depth_intra as u32,
        // What the hardware does, the stream says; a tool that is only
        // optional and costs latency or nothing is left off.
        amp: caps.amp != 0,
        sao: caps.sao != 0,
        temporal_mvp: caps.temporal_mvp != 0,
        strong_intra_smoothing: caps.strong_intra_smoothing != 0,
        sign_data_hiding: caps.sign_data_hiding == 2,
        transform_skip: caps.transform_skip == 2,
        // The rate controller changes the quantizer within a picture.
        cu_qp_delta: caps.cu_qp_delta != 0,
        pic_init_qp: 26,
        chroma444: caps.profile == PROFILE_HEVC_MAIN_444,
        max_ref_frames: 1,
    })
}

/// The driver's quality level for a preset (`VAEncMiscParameterTypeQualityLevel`):
/// 1 is its best picture and `quality_range` its fastest. 0, which leaves
/// the driver at its own, where it has no range, and for `Auto`: that is
/// how it has always run, and no AMD or Intel GPU was at hand to measure
/// another on.
fn quality_level_for(preset: super::PresetChoice, quality_range: u32) -> u32 {
    if quality_range <= 1 {
        return 0;
    }
    match preset {
        super::PresetChoice::Auto => 0,
        super::PresetChoice::P1 => quality_range,
        super::PresetChoice::P2 => quality_range.div_ceil(2),
        super::PresetChoice::P3 => 1,
    }
}

/// The most reference frames kept to recover from a loss with: an eighth
/// of a second at 60 frames a second.
const MOST_REFS: u8 = 8;

/// A reconstructed picture kept to predict from: the surface it is in,
/// the encoder's token for it, and its number since the keyframe, which
/// gives its `frame_num` and picture order count.
#[derive(Clone, Copy)]
struct Kept {
    slot: u8,
    token: u64,
    number: u32,
}

/// One frame as the driver made it: the shim's buffer, which holds until
/// the next frame is asked for.
struct Made {
    out: *const u8,
    out_len: usize,
    status: u32,
    idr: bool,
    token: u64,
    recovers_from: Option<u64>,
}

enum Stream {
    H264(H264),
    Hevc(Hevc),
    Av1(Av1),
}

impl Stream {
    /// How many reference frames its headers say a decoder keeps.
    fn max_refs(&self) -> u8 {
        match self {
            Self::H264(s) => s.max_ref_frames,
            Self::Hevc(s) => s.max_ref_frames,
            Self::Av1(_) => 1,
        }
    }

    /// Back to one reference frame, the frame before, and the level a
    /// stream of one needs: what every VA-API stream was.
    fn keep_one(&mut self, fps: u32) {
        match self {
            Self::H264(s) => {
                s.max_ref_frames = 1;
                s.level_idc = H264::level_for(s.width, s.height, fps);
            }
            Self::Hevc(s) => s.max_ref_frames = 1,
            Self::Av1(_) => {}
        }
    }
}

/// Converts `rect` of BGRX `pixels` to packed AYUV and writes it into the
/// encoder's 4:4:4 surface, which is `surface_width` pixels wide.
fn write_ayuv(
    enc: &Enc,
    surface_width: u32,
    pixels: &[u8],
    stride: usize,
    rect: Rect,
) -> anyhow::Result<()> {
    let (x, y0, w, h) = (
        rect.x as usize,
        rect.y as usize,
        rect.width as usize,
        rect.height as usize,
    );
    ensure!(
        x + w <= surface_width as usize
            && stride >= w * 4
            && pixels.len() >= stride * h.saturating_sub(1) + w * 4,
        "a {w}x{h} picture at {x},{y0} does not fit the 4:4:4 surface"
    );
    let (mut plane, mut unused) = (ptr::null_mut::<u8>(), ptr::null_mut::<u8>());
    let (mut pitch, mut unused_pitch) = (0u32, 0u32);
    let mut err = [0 as c_char; ERR_LEN];
    // SAFETY: a live encoder, valid out-pointers and a writable buffer of
    // the stated length.
    let rc = unsafe {
        pace_va_map_input(
            enc.0,
            &mut plane,
            &mut pitch,
            &mut unused,
            &mut unused_pitch,
            err.as_mut_ptr(),
            ERR_LEN,
        )
    };
    if rc != 0 {
        bail!("{}", message(&err));
    }
    let pitch = pitch as usize;
    // Checked rather than trusted, since the memory is the driver's.
    let fits = pitch >= surface_width as usize * 4;
    if fits {
        for row in 0..h {
            // SAFETY: the mapped plane holds the coded height's rows of
            // `pitch` bytes, four a pixel; `y0 + row` is inside the picture,
            // which is at most the coded height, and `x + w` at most the
            // surface's width, whose four bytes a pixel fit in `pitch`.
            let dst = unsafe {
                std::slice::from_raw_parts_mut(plane.add((y0 + row) * pitch + x * 4), w * 4)
            };
            super::yuv::bgrx_to_ayuv(&pixels[row * stride..][..w * 4], dst);
        }
    }
    // SAFETY: balances the map above; plain values and a writable buffer.
    let rc = unsafe {
        pace_va_unmap_input(
            enc.0,
            x as c_int,
            y0 as c_int,
            w as c_int,
            h as c_int,
            err.as_mut_ptr(),
            ERR_LEN,
        )
    };
    ensure!(
        fits,
        "the driver's surface is narrower than the picture ({pitch} bytes a row for {surface_width} \
         pixels)"
    );
    if rc != 0 {
        bail!("{}", message(&err));
    }
    Ok(())
}

/// H.264, HEVC or AV1 on an AMD or Intel GPU, tuned for latency.
pub struct Vaapi {
    // Declared before the display, so it is closed first.
    enc: Enc,
    _display: Display,
    name: String,
    config: EncoderConfig,
    stream: Stream,
    /// The size the hardware codes: the picture's, in whole blocks.
    coded: (u32, u32),
    /// The headers the driver takes from this program.
    packed: u32,
    cbr: bool,
    /// The driver's speed against quality (`quality_level_for`); 0 leaves
    /// it at its own.
    quality_level: u32,
    /// Reconstructed surfaces, 2 to 9, and how many frames are kept to
    /// predict from: 1, the frame before, as every VA-API stream was; or
    /// up to `MOST_REFS`, so that a frame can refer back past ones a
    /// viewer lost (`recover`).
    recon_count: u8,
    max_refs: u8,
    /// The kept frames, newest first: what a decoder still holds.
    kept: VecDeque<Kept>,
    next_token: u64,
    /// The first of the frames a viewer lost, when the next frame is to
    /// skip them.
    recovering: Option<u64>,
    /// The picture as written, at the source's size when the video
    /// processor scales it. `None` for 4:4:4, which is written straight
    /// into the surface.
    picture: Option<I420Frame>,
    /// The width of the surface `picture` is written into.
    surface_width: u32,
    scaling: Scaling,
    /// Frames since the last keyframe; `None` before the first.
    since_key: Option<u32>,
    idr_pic_id: u32,
    /// Rate control is sent with the next frame.
    rate_due: bool,
    headers: Vec<u8>,
    slice: Vec<u8>,
    sets: ParameterSets,
    /// Reading the capture's DMA-BUFs on the GPU, when it keeps them.
    reader: Option<Reader>,
    /// The DMA-BUFs could no longer be read, and the capture was told
    /// (`Slot::refuse`): this encoder makes nothing more, and one that is
    /// handed pixels is opened in its place.
    refused: bool,
    upload_us: u32,
    encode_us: u32,
}

struct Enc(*mut RawEnc);

/// How a larger source becomes the picture encoded.
enum Scaling {
    None,
    /// By the video processor, before the next frame when `due`.
    Gpu {
        source: (u32, u32),
        due: bool,
    },
    /// On the CPU, before the conversion.
    Cpu(Box<Shrink>),
}

// SAFETY: as for `Display`.
unsafe impl Send for Enc {}

impl Drop for Enc {
    fn drop(&mut self) {
        // SAFETY: opened by `pace_va_enc_open`, closed only here.
        unsafe { pace_va_enc_close(self.0) }
    }
}

impl Vaapi {
    pub fn open(device: &Device, config: EncoderConfig, link: &Link) -> anyhow::Result<Self> {
        // The capture's DMA-BUFs are read on the GPU when the first one
        // converts; otherwise the encoder opens again to be handed pixels.
        if let Link::Dmabuf { slot, beside } = link
            && !slot.refused()
            && config.format.chroma != Chroma::Yuv444
        {
            let mut vaapi = Self::open_with(device, config, true)?;
            vaapi.reader = Some(slot.reader(*beside));
            match vaapi.pull().and_then(|()| vaapi.ready()) {
                // The trial's frames may be drawn over it: the first real
                // frame converts the whole picture again.
                Ok(()) => {
                    if let Some(reader) = vaapi.reader.as_mut() {
                        reader.again();
                    }
                    return Ok(vaapi);
                }
                Err(e) if *beside => return Err(e),
                Err(e) => slot.refuse(format!("{e:#}")),
            }
        }
        Self::open_with(device, config, false)
    }

    /// Opens the encoder; `gpu` for one that reads DMA-BUFs, which keeps no
    /// picture in memory and has the video processor scale.
    fn open_with(device: &Device, config: EncoderConfig, gpu: bool) -> anyhow::Result<Self> {
        let chroma444 = config.format.chroma == Chroma::Yuv444;
        ensure!(
            !chroma444 || config.format.codec == Codec::Hevc,
            "{} 4:4:4 through VA-API is not built",
            config.format.codec.label()
        );
        let (width, height, fps) = (config.width, config.height, config.fps.max(1));
        let mut display = Display::open(device)?;
        let driver = display.vendor();
        let caps = if chroma444 {
            display.caps_444()
        } else {
            display.caps(config.format.codec)
        }
        .with_context(|| {
            format!(
                "this GPU's VA-API driver ({driver}) has no {} encoder",
                config.format
            )
        })?;
        if caps.max_width != 0 && caps.max_height != 0 {
            ensure!(
                width <= caps.max_width && height <= caps.max_height,
                "{width}x{height} is more than this GPU's {} encoder takes ({}x{})",
                config.format.codec.label(),
                caps.max_width,
                caps.max_height
            );
        }
        let rc_mode = rate_mode(&caps).map_err(anyhow::Error::msg)?;
        let packed = caps.packed_headers
            & match config.format.codec {
                Codec::Av1 => PACKED_SEQUENCE | PACKED_PICTURE,
                _ => PACKED_SEQUENCE | PACKED_SLICE,
            };
        // Frames kept to recover from a loss without a keyframe, where
        // the driver takes this program's headers, which is where they
        // are named, and says it predicts from more than one frame: one
        // that manages its references itself predicts from the frame
        // before whatever it is told.
        let several = matches!(config.format.codec, Codec::H264 | Codec::Hevc)
            && packed == (PACKED_SEQUENCE | PACKED_SLICE)
            && caps.max_ref_frames >= 2;
        let quality_level = quality_level_for(config.preset, caps.quality_range);
        let (mut stream, coded) = match config.format.codec {
            Codec::H264 => {
                let (level_idc, max_ref_frames) = if several {
                    H264::level_holding(width, height, fps, MOST_REFS)
                } else {
                    (H264::level_for(width, height, fps), 1)
                };
                let h264 = H264 {
                    width,
                    height,
                    // Asked for, Constrained Baseline is made under any of
                    // the profiles: the picture parameters turn CABAC and
                    // the 8x8 transform off, which is all that differs
                    // with no B-frames.
                    profile_idc: match caps.profile {
                        _ if config.h264_baseline => 66,
                        PROFILE_H264_HIGH => 100,
                        PROFILE_H264_MAIN => 77,
                        _ => 66,
                    },
                    level_idc,
                    pic_init_qp: 26,
                    max_ref_frames,
                };
                let coded = (h264.width_in_mbs() * 16, h264.height_in_mbs() * 16);
                (Stream::H264(h264), coded)
            }
            Codec::Hevc => {
                let mut hevc =
                    hevc_stream(&caps, width, height, fps).map_err(anyhow::Error::msg)?;
                if several {
                    hevc.max_ref_frames = hevc.most_refs().min(MOST_REFS);
                }
                let coded = hevc.coded();
                (Stream::Hevc(hevc), coded)
            }
            Codec::Av1 => {
                av1_usable(&caps).map_err(anyhow::Error::msg)?;
                ensure!(
                    width <= bits::AV1_MAX_TILE_WIDTH && width * height <= bits::AV1_MAX_TILE_AREA,
                    "{width}x{height} takes more than the one AV1 tile written here"
                );
                let av1 = Av1 {
                    width,
                    height,
                    level_idx: Av1::level_for(width, height, fps),
                    tx_select: caps.av1_tx_modes == 0 || caps.av1_tx_modes & 0b100 != 0,
                    obu_size_bytes: match caps.av1_obu_size_bytes {
                        0 => 4,
                        n => n,
                    },
                };
                (Stream::Av1(av1), (width, height))
            }
        };
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: a live display, capabilities it filled, plain values and
        // a writable buffer of the stated length.
        let raw = unsafe {
            pace_va_enc_open(
                display.0,
                &caps,
                coded.0 as c_int,
                coded.1 as c_int,
                rc_mode,
                packed,
                stream.max_refs() as c_int + 1,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if raw.is_null() {
            bail!("{} ({driver})", message(&err));
        }
        let enc = Enc(raw);
        // SAFETY: `enc.0` is live.
        let recon_count = (unsafe { pace_va_enc_recon_count(enc.0) }).clamp(2, 9) as u8;
        let wanted = stream.max_refs();
        if recon_count <= wanted {
            tracing::warn!(
                "VA-API: the driver would not make the surfaces for {wanted} reference frames: one is kept, as before, and a loss is answered with a keyframe"
            );
            stream.keep_one(fps);
        }
        let max_refs = stream.max_refs();
        tracing::debug!(
            "VA-API: {} with {max_refs} reference frame(s) kept, quality level {quality_level} of {}",
            config.format,
            caps.quality_range
        );
        let scaling = match config.scaled_from() {
            None => Scaling::None,
            // Scaled as it is converted (`pull`).
            Some(_) if gpu => Scaling::None,
            // The video processor is asked for NV12 alone.
            Some(source) if chroma444 => {
                Scaling::Cpu(Box::new(Shrink::new(source, (width, height))?))
            }
            Some(source) => {
                // SAFETY: a live encoder, plain values and a writable
                // buffer of the stated length.
                let rc = unsafe {
                    pace_va_scaler(
                        enc.0,
                        source.0 as c_int,
                        source.1 as c_int,
                        err.as_mut_ptr(),
                        ERR_LEN,
                    )
                };
                if rc == 0 {
                    Scaling::Gpu { source, due: false }
                } else {
                    tracing::warn!(
                        "VA-API scales the picture on the CPU instead: {}",
                        message(&err)
                    );
                    Scaling::Cpu(Box::new(Shrink::new(source, (width, height))?))
                }
            }
        };
        let (picture, surface_width) = match scaling {
            Scaling::Gpu { source, .. } => (Some(I420Frame::new(source.0, source.1)?), source.0),
            _ if chroma444 || gpu => (None, coded.0),
            _ => (Some(I420Frame::new(width, height)?), coded.0),
        };
        Ok(Self {
            enc,
            _display: display,
            name: {
                tracing::debug!("VA-API driver on {}: {driver}", device.name);
                super::Pick {
                    kind: super::Kind::Vaapi,
                    device: device.clone(),
                }
                .short()
            },
            config,
            stream,
            coded,
            packed,
            cbr: rc_mode == VA_RC_CBR,
            quality_level,
            recon_count,
            max_refs,
            kept: VecDeque::with_capacity(usize::from(max_refs) + 1),
            next_token: 0,
            recovering: None,
            picture,
            surface_width,
            scaling,
            since_key: None,
            idr_pic_id: 0,
            rate_due: true,
            headers: Vec::new(),
            slice: Vec::new(),
            sets: ParameterSets::default(),
            reader: None,
            refused: false,
            upload_us: 0,
            encode_us: 0,
        })
    }

    /// The capture's thread has it from here on (`Encoder::attach`).
    pub fn attach(&mut self) {
        if let Some(reader) = self.reader.as_mut() {
            reader.attach();
        }
    }

    /// Whether this encoder reads the capture's DMA-BUFs on the GPU.
    pub fn direct(&self) -> bool {
        self.reader.is_some()
    }

    /// Starts what converts the first DMA-BUF, where that is still to come:
    /// an encoder opened beside another for a new size.
    fn ready(&mut self) -> anyhow::Result<()> {
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: a live encoder and a writable buffer of the stated length.
        if unsafe { pace_va_dmabuf_ready(self.enc.0, err.as_mut_ptr(), ERR_LEN) } != 0 {
            bail!("{}", message(&err));
        }
        Ok(())
    }

    /// Converts the capture's newest DMA-BUF into the picture encoded, on
    /// the GPU, when it changed since the last.
    fn pull(&mut self) -> anyhow::Result<()> {
        let Some(reader) = self.reader.as_mut() else {
            return Ok(());
        };
        let source = self
            .config
            .scaled_from()
            .unwrap_or((self.config.width, self.config.height));
        let Some((b, _)) = reader.take(source) else {
            return Ok(());
        };
        let started = Instant::now();
        if (b.width, b.height) != source {
            reader.again();
            bail!(
                "a {}x{} DMA-BUF does not fit the {}x{} picture",
                b.width,
                b.height,
                source.0,
                source.1
            );
        }
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: a live encoder; `b.fd` is a DMA-BUF the capture keeps
        // open until it takes the next picture, which happens on this same
        // thread after this call. The shim checks the sizes against its
        // surfaces and the buffer's length against its rows.
        let rc = unsafe {
            pace_va_dmabuf_convert(
                self.enc.0,
                b.fd,
                b.fourcc,
                b.modifier,
                b.offset,
                b.stride,
                b.width as c_int,
                b.height as c_int,
                b.serial,
                self.config.width as c_int,
                self.config.height as c_int,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if rc != 0 {
            reader.again();
            bail!("{}", message(&err));
        }
        self.upload_us = started.elapsed().as_micros() as u32;
        Ok(())
    }

    /// The capture's DMA-BUFs cannot be read (anymore): it goes back to
    /// pixels in memory, and opens an encoder again to be handed them. This
    /// one is not at fault, and until then makes no frames.
    fn refuse(&mut self, why: String) {
        if let Some(reader) = self.reader.take() {
            reader.slot().refuse(why);
            self.refused = true;
        }
    }

    pub fn describe(&self) -> String {
        self.name.clone()
    }

    pub fn format(&self) -> Format {
        self.config.format
    }

    /// Converts `rect` to I420 in the kept picture and writes what that
    /// touched into the GPU's surface (scaled down first on the CPU, when
    /// the video processor cannot).
    pub fn upload(&mut self, pixels: &[u8], stride: usize, rect: Rect) -> anyhow::Result<()> {
        ensure!(
            self.reader.is_none(),
            "this encoder reads the screen on the GPU and is handed no pixels"
        );
        let started = Instant::now();
        let Some(picture) = self.picture.as_mut() else {
            let (enc, surface_width) = (&self.enc, self.surface_width);
            match &mut self.scaling {
                Scaling::Cpu(shrink) => match shrink.put(pixels, stride, rect)? {
                    Some(g) => write_ayuv(enc, surface_width, g.pixels, g.stride, g.rect)?,
                    None => return Ok(()),
                },
                _ => write_ayuv(enc, surface_width, pixels, stride, rect)?,
            }
            self.upload_us = started.elapsed().as_micros() as u32;
            return Ok(());
        };
        let rect = match &mut self.scaling {
            Scaling::Cpu(shrink) => match shrink.put(pixels, stride, rect)? {
                Some(g) => {
                    picture.upload(g.pixels, g.stride, g.rect)?;
                    g.rect
                }
                None => return Ok(()),
            },
            Scaling::Gpu { due, .. } => {
                picture.upload(pixels, stride, rect)?;
                *due = true;
                rect
            }
            Scaling::None => {
                picture.upload(pixels, stride, rect)?;
                rect
            }
        };
        // What the conversion touched: the rectangle grown to whole 2x2
        // blocks.
        let (x0, x1) = (
            rect.x as usize & !1,
            (rect.x + rect.width + 1) as usize & !1,
        );
        let (y0, y1) = (
            rect.y as usize & !1,
            (rect.y + rect.height + 1) as usize & !1,
        );
        let (mut y, mut uv) = (ptr::null_mut::<u8>(), ptr::null_mut::<u8>());
        let (mut y_pitch, mut uv_pitch) = (0u32, 0u32);
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: a live encoder, valid out-pointers and a writable buffer
        // of the stated length.
        let rc = unsafe {
            pace_va_map_input(
                self.enc.0,
                &mut y,
                &mut y_pitch,
                &mut uv,
                &mut uv_pitch,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if rc != 0 {
            bail!("{}", message(&err));
        }
        let (y_pitch, uv_pitch) = (y_pitch as usize, uv_pitch as usize);
        let (planes_y, planes_u, planes_v) = picture.planes();
        let (ys, cs) = (picture.luma_stride(), picture.chroma_stride());
        let wide = x1 - x0;
        // The surface is at least the picture's size (the coded size, or
        // the source's), and its pitches are at least its width: checked
        // rather than trusted, since the memory is the driver's.
        let surface = self.surface_width as usize;
        let fits = y_pitch >= surface && uv_pitch >= surface;
        if fits {
            for row in y0..y1 {
                // SAFETY: the mapped luma plane holds `coded.1` rows of
                // `y_pitch` bytes; `row` is below the picture's height,
                // which is at most `coded.1`, and `x1` at most its width,
                // which is at most `y_pitch`.
                let dst =
                    unsafe { std::slice::from_raw_parts_mut(y.add(row * y_pitch + x0), wide) };
                dst.copy_from_slice(&planes_y[row * ys + x0..][..wide]);
            }
            for row in y0 / 2..y1 / 2 {
                // SAFETY: the chroma plane holds `coded.1 / 2` rows of
                // `uv_pitch` bytes, interleaved U and V; the span is the
                // same columns as above.
                let dst =
                    unsafe { std::slice::from_raw_parts_mut(uv.add(row * uv_pitch + x0), wide) };
                let u = &planes_u[row * cs + x0 / 2..][..wide / 2];
                let v = &planes_v[row * cs + x0 / 2..][..wide / 2];
                for ((pair, u), v) in dst.as_chunks_mut::<2>().0.iter_mut().zip(u).zip(v) {
                    *pair = [*u, *v];
                }
            }
        }
        // SAFETY: balances the map above; plain values and a writable
        // buffer.
        let rc = unsafe {
            pace_va_unmap_input(
                self.enc.0,
                x0 as c_int,
                y0 as c_int,
                wide as c_int,
                (y1 - y0) as c_int,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        ensure!(
            fits,
            "the driver's surface is narrower than the picture ({y_pitch} bytes a row for {} \
             pixels)",
            self.surface_width
        );
        if rc != 0 {
            bail!("{}", message(&err));
        }
        self.upload_us = started.elapsed().as_micros() as u32;
        Ok(())
    }

    /// Encodes the picture as it stands.
    pub fn encode(&mut self, force_key: bool) -> anyhow::Result<Encoded<'_>> {
        if let Err(e) = self.pull() {
            if self.reader.as_ref().is_some_and(Reader::beside) {
                return Err(e);
            }
            self.refuse(format!("{e:#}"));
        }
        if self.refused {
            return Ok(Encoded {
                data: &[],
                keyframe: false,
                qp: None,
                token: 0,
                recovers_from: None,
            });
        }
        let started = Instant::now();
        if let Scaling::Gpu { source, due } = &mut self.scaling
            && *due
        {
            let mut err = [0 as c_char; ERR_LEN];
            // SAFETY: a live encoder whose scaler started, plain values
            // and a writable buffer of the stated length.
            let rc = unsafe {
                pace_va_scale(
                    self.enc.0,
                    source.0 as c_int,
                    source.1 as c_int,
                    self.config.width as c_int,
                    self.config.height as c_int,
                    err.as_mut_ptr(),
                    ERR_LEN,
                )
            };
            if rc != 0 {
                bail!("{}", message(&err));
            }
            *due = false;
        }
        let made = match self.make(force_key) {
            // With frames kept to recover with, the driver is shown a
            // higher level and a reference from further back than it ever
            // was with one: a driver that refuses is asked again as it
            // was before, from a keyframe, for the rest of the session.
            Err(e) if self.max_refs > 1 => {
                tracing::warn!(
                    "VA-API: the driver refused a frame of a stream that keeps {} reference frames ({e:#}): one is kept, as before, and a loss is answered with a keyframe",
                    self.max_refs
                );
                self.stream.keep_one(self.config.fps.max(1));
                self.max_refs = 1;
                self.since_key = None;
                self.make(true)?
            }
            made => made?,
        };
        // SAFETY: on success the shim returns a buffer it owns, valid until
        // the next encode call, which the `&mut self` borrow rules out for
        // the lifetime of this slice.
        let data = unsafe { std::slice::from_raw_parts(made.out, made.out_len) };
        // A driver that writes its own headers may leave them off a later
        // keyframe.
        let data = self.sets.ensure(self.config.format.codec, data, made.idr);
        self.encode_us = started.elapsed().as_micros() as u32;
        // Drivers that report the picture's average quantizer put it in
        // the status; the others leave it zero.
        let qp = made.status & STATUS_AVERAGE_QP;
        Ok(Encoded {
            data,
            keyframe: made.idr,
            qp: (qp != 0).then(|| super::common_qp(self.config.format.codec, qp as i32)),
            token: made.token,
            recovers_from: made.recovers_from,
        })
    }

    /// Has the driver make the next frame: a keyframe when asked or when
    /// nothing is kept to predict from, else a P frame predicted from the
    /// newest kept frame, which after `recover` is the newest from before
    /// the loss.
    fn make(&mut self, force_key: bool) -> anyhow::Result<Made> {
        let mut number = match self.since_key {
            Some(last) if !force_key => last + 1,
            _ => 0,
        };
        let mut recovers_from = None;
        // (AV1 keeps the frame before in the shim, as it always has.)
        if number != 0 && !matches!(self.stream, Stream::Av1(_)) {
            // What a decoder still holds: the frames numbered within
            // `max_refs` of this one. H.264's keeps the newest that many
            // by number, counting the ones it never got (a recovery frame
            // skips frame numbers, and the decoder fills them in); HEVC's
            // keeps the ones each slice header names, which are these.
            let window = u32::from(self.max_refs);
            self.kept.retain(|k| number - k.number <= window);
            if let Some(from) = self.recovering.take() {
                self.kept.retain(|k| k.token < from);
                // The first frame this one skips: the one after the frame
                // it predicts from.
                recovers_from = self.kept.front().map(|k| k.token + 1);
            }
            if self.kept.is_empty() {
                (number, recovers_from) = (0, None);
            }
        }
        let idr = number == 0;
        if idr {
            self.kept.clear();
            self.recovering = None;
        }
        // The frame predicted from, and a surface no kept frame is in:
        // there is one more of them than frames kept.
        let from = self.kept.front().copied();
        let dst_slot = (0..self.recon_count)
            .find(|&slot| !self.kept.iter().any(|k| k.slot == slot))
            .unwrap_or(0);
        let fps = self.config.fps.max(1);
        let bits_per_second = self.config.bitrate_kbps.saturating_mul(1000);
        // One frame's worth of buffer: no frame much larger than its
        // share, so none queues behind a large one on the network.
        let hrd = (bits_per_second / fps).max(1);
        let rate = RawRate {
            bits_per_second,
            fps,
            hrd_buffer_bits: hrd,
            hrd_initial_bits: hrd,
            window_ms: (1000 / fps).max(1),
            cbr: self.cbr as u32,
            quality_level: self.quality_level,
        };
        // With every keyframe, and when the bitrate changed.
        let rate_ptr = if idr || self.rate_due {
            &rate as *const RawRate
        } else {
            ptr::null()
        };

        self.headers.clear();
        self.slice.clear();
        let (mut out, mut out_len, mut status) = (ptr::null(), 0usize, 0u32);
        let mut err = [0 as c_char; ERR_LEN];
        let rc = match &self.stream {
            Stream::H264(s) => {
                // Pictures count up by two, as frames do in H.264.
                let (poc, frame_num) = (number * 2, number & 0xff);
                let ref_number = from.map_or(0, |k| k.number);
                let seq_bits = if idr && self.packed & PACKED_SEQUENCE != 0 {
                    s.parameter_sets(&mut self.headers)
                } else {
                    0
                };
                let slice_bits = if self.packed & PACKED_SLICE != 0 {
                    s.slice_header(
                        &mut self.slice,
                        idr,
                        frame_num,
                        self.idr_pic_id,
                        poc,
                        from.map(|k| k.number),
                    )
                } else {
                    0
                };
                let (crop_right, crop_bottom) = s.crop();
                let frame = RawH264 {
                    level_idc: s.level_idc,
                    width_in_mbs: s.width_in_mbs() as u16,
                    height_in_mbs: s.height_in_mbs() as u16,
                    log2_max_frame_num_minus4: (bits::H264_LOG2_MAX_FRAME_NUM - 4) as u8,
                    log2_max_poc_lsb_minus4: (bits::H264_LOG2_MAX_POC_LSB - 4) as u8,
                    max_num_ref_frames: s.max_ref_frames,
                    cropping: (crop_right != 0 || crop_bottom != 0) as u8,
                    crop_right,
                    crop_bottom,
                    cabac: s.cabac() as u8,
                    transform_8x8: s.transform_8x8() as u8,
                    pic_init_qp: s.pic_init_qp,
                    idr: idr as u8,
                    frame_num: frame_num as u16,
                    idr_pic_id: self.idr_pic_id as u16,
                    poc: poc as i32,
                    ref_poc: (ref_number * 2) as i32,
                    ref_frame_num: (ref_number & 0xff) as u16,
                    dst_slot,
                    ref_slot: from.map_or(0, |k| k.slot),
                };
                // SAFETY: a live encoder; the frame and rate are locals
                // that outlive the call; each header pointer is NULL or
                // covers the stated number of bits; valid out-pointers and
                // a writable buffer of the stated length.
                unsafe {
                    pace_va_encode_h264(
                        self.enc.0,
                        &frame,
                        rate_ptr,
                        if seq_bits != 0 {
                            self.headers.as_ptr()
                        } else {
                            ptr::null()
                        },
                        seq_bits,
                        if slice_bits != 0 {
                            self.slice.as_ptr()
                        } else {
                            ptr::null()
                        },
                        slice_bits,
                        &mut out,
                        &mut out_len,
                        &mut status,
                        err.as_mut_ptr(),
                        ERR_LEN,
                    )
                }
            }
            Stream::Hevc(s) => {
                let poc = number;
                let seq_bits = if idr && self.packed & PACKED_SEQUENCE != 0 {
                    s.parameter_sets(&mut self.headers)
                } else {
                    0
                };
                // Every kept picture, newest first: the one predicted from,
                // and the ones a decoder is to hold on to.
                let mut pocs = [0u32; MOST_REFS as usize];
                let count = self.kept.len().min(pocs.len());
                for (poc, k) in pocs.iter_mut().zip(&self.kept) {
                    *poc = k.number;
                }
                let slice_bits = if self.packed & PACKED_SLICE != 0 {
                    s.slice_header(&mut self.slice, idr, poc, &pocs[..count])
                } else {
                    0
                };
                let frame = RawHevc {
                    level_idc: s.level_idc,
                    width: self.coded.0 as u16,
                    height: self.coded.1 as u16,
                    log2_min_cb_minus3: (s.log2_min_cb - 3) as u8,
                    log2_diff_max_min_cb: (s.log2_ctb - s.log2_min_cb) as u8,
                    log2_min_tb_minus2: (s.log2_min_tb - 2) as u8,
                    log2_diff_max_min_tb: (s.log2_max_tb - s.log2_min_tb) as u8,
                    max_th_depth_inter: s.max_th_depth_inter as u8,
                    max_th_depth_intra: s.max_th_depth_intra as u8,
                    amp: s.amp as u8,
                    sao: s.sao as u8,
                    temporal_mvp: s.temporal_mvp as u8,
                    strong_intra_smoothing: s.strong_intra_smoothing as u8,
                    sign_data_hiding: s.sign_data_hiding as u8,
                    transform_skip: s.transform_skip as u8,
                    cu_qp_delta: s.cu_qp_delta as u8,
                    diff_cu_qp_delta_depth: 0,
                    pic_init_qp: s.pic_init_qp,
                    max_merge_cand: bits::HEVC_MERGE_CANDIDATES as u8,
                    idr: idr as u8,
                    poc: poc as i32,
                    ref_poc: from.map_or(0, |k| k.number) as i32,
                    ctus: s.ctus(),
                    dst_slot,
                    ref_slot: from.map_or(0, |k| k.slot),
                    unused: [0; 2],
                };
                // SAFETY: as for H.264 above.
                unsafe {
                    pace_va_encode_hevc(
                        self.enc.0,
                        &frame,
                        rate_ptr,
                        if seq_bits != 0 {
                            self.headers.as_ptr()
                        } else {
                            ptr::null()
                        },
                        seq_bits,
                        if slice_bits != 0 {
                            self.slice.as_ptr()
                        } else {
                            ptr::null()
                        },
                        slice_bits,
                        &mut out,
                        &mut out_len,
                        &mut status,
                        err.as_mut_ptr(),
                        ERR_LEN,
                    )
                }
            }
            Stream::Av1(s) => {
                let seq_bits = if idr {
                    s.sequence_header(&mut self.headers)
                } else {
                    0
                };
                let order_hint = (number & 0xff) as u8;
                let at = s.frame_header(&mut self.slice, idr, order_hint);
                let (sb_cols, sb_rows) = s.superblocks();
                let frame = RawAv1 {
                    width: s.width as u16,
                    height: s.height as u16,
                    sb_cols: sb_cols as u16,
                    sb_rows: sb_rows as u16,
                    level_idx: s.level_idx,
                    key: idr as u8,
                    order_hint,
                    tx_mode: if s.tx_select { 2 } else { 1 },
                    qindex_bit: at.qindex_bit,
                    loop_filter_bit: at.loop_filter_bit,
                    cdef_bit: at.cdef_bit,
                    cdef_bits: at.cdef_bits,
                    obu_size_byte: at.obu_size_byte,
                    header_bits: at.header_bits,
                    base_qindex: bits::AV1_BASE_QINDEX,
                    filter_level: bits::AV1_FILTER_LEVEL,
                };
                // SAFETY: as for H.264 above; the frame header is always
                // there, and covers the stated number of bits.
                unsafe {
                    pace_va_encode_av1(
                        self.enc.0,
                        &frame,
                        rate_ptr,
                        if seq_bits != 0 {
                            self.headers.as_ptr()
                        } else {
                            ptr::null()
                        },
                        seq_bits,
                        self.slice.as_ptr(),
                        at.header_bits,
                        &mut out,
                        &mut out_len,
                        &mut status,
                        err.as_mut_ptr(),
                        ERR_LEN,
                    )
                }
            }
        };
        if rc != 0 {
            bail!("{}", message(&err));
        }
        let token = self.next_token;
        self.next_token += 1;
        if !matches!(self.stream, Stream::Av1(_)) {
            self.kept.push_front(Kept {
                slot: dst_slot,
                token,
                number,
            });
        }
        self.since_key = Some(number);
        self.rate_due = false;
        // SAFETY: `self.enc.0` is live.
        if self.quality_level > 0 && unsafe { pace_va_enc_quality_refused(self.enc.0) } != 0 {
            tracing::warn!(
                "VA-API: the driver refused quality level {}: it runs at its own",
                self.quality_level
            );
            self.quality_level = 0;
        }
        if idr {
            self.idr_pic_id = (self.idr_pic_id + 1) & 0xffff;
        }
        Ok(Made {
            out,
            out_len,
            status,
            idr,
            token,
            recovers_from,
        })
    }

    /// A viewer lost the frames from `from` (a token) on: the next frame
    /// predicts from the newest frame before them that a decoder still
    /// holds, and skips them. False when no such frame is kept, or none
    /// ever is (one reference frame): a keyframe answers instead.
    pub fn recover(&mut self, from: u64) -> bool {
        let next = self.since_key.map_or(0, |last| last + 1);
        let window = u32::from(self.max_refs);
        let held = |k: &Kept| k.token < from && next - k.number <= window;
        if self.max_refs < 2 || !self.kept.iter().any(held) {
            return false;
        }
        self.recovering = Some(self.recovering.map_or(from, |r| r.min(from)));
        true
    }

    /// Microseconds the last upload and the last encode took.
    pub fn last_timings(&self) -> (u32, u32) {
        (self.upload_us, self.encode_us)
    }

    /// Changes the target bitrate from the next frame, with no keyframe.
    pub fn set_bitrate(&mut self, bitrate_kbps: u32) -> anyhow::Result<()> {
        if bitrate_kbps != self.config.bitrate_kbps {
            self.config.bitrate_kbps = bitrate_kbps;
            self.rate_due = true;
        }
        Ok(())
    }
}
