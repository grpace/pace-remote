//! Video decoding through libavcodec: H.264, HEVC and AV1, on the GPU where
//! a device works, in software otherwise.
//!
//! What a machine can decode is found out, not assumed: [`Decoders::probe`]
//! decodes a small keyframe of each codec (in `probe/`) on the chosen
//! device, and only the codecs that came out as pictures are offered to
//! the host.
//!
//! On a Mac, VideoToolbox decodes in a session of the viewer's own
//! (`vt`), as on the phones, and FFmpeg's wrapper around it is the fallback
//! for a codec that session will not take.

use pace_protocol::control::{Chroma, Codec, Format};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicUsize, Ordering},
    },
};

#[repr(C)]
struct RawDecoder {
    _private: [u8; 0],
}

#[cfg(target_os = "macos")]
mod vt;

#[repr(C)]
struct RawPicture {
    width: c_int,
    height: c_int,
    layout: c_int,
    planes: [*const u8; 3],
    strides: [c_int; 3],
    full_range: c_int,
    bt709: c_int,
    gpu: *mut c_void,
}

/// What a presenter needs to draw with the decoder's Vulkan device
/// (`shim/present_vk.c`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VulkanDevice {
    /// The `VkInstance`.
    pub instance: *mut c_void,
    /// The `VkPhysicalDevice`.
    pub physical_device: *mut c_void,
    /// The `VkDevice`.
    pub device: *mut c_void,
    /// The index of the queue family that draws.
    pub graphics_family: u32,
    /// The loader's `vkGetInstanceProcAddr`.
    pub get_instance_proc_addr: *mut c_void,
}

#[repr(C)]
struct RawPresenter {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn pace_dec_keep_on_gpu(dec: *mut RawDecoder, on: c_int);
    fn pace_frame_free(frame: *mut c_void);
    fn pace_vk_info(device: *mut c_void, out: *mut VulkanDevice) -> c_int;
    fn pace_vk_presenter_new(
        device: *mut c_void,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut RawPresenter;
    fn pace_vk_presenter_free(presenter: *mut RawPresenter);
    #[allow(clippy::too_many_arguments)]
    fn pace_vk_presenter_take(
        presenter: *mut RawPresenter,
        frame: *mut c_void,
        matrix: *const f32,
        images: *mut u64,
        remade: *mut c_int,
        rgba: *mut c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    #[allow(clippy::too_many_arguments)]
    fn pace_vk_presenter_scale(
        presenter: *mut RawPresenter,
        index: c_int,
        width: c_int,
        height: c_int,
        out_w: c_int,
        out_h: c_int,
        matrix: *const f32,
        images: *mut u64,
        remade: *mut c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    #[cfg(windows)]
    fn pace_dev_from_d3d11(device: *mut c_void, err: *mut c_char, errlen: usize) -> *mut c_void;
    #[cfg(windows)]
    fn pace_d3d11_rgb_texture(
        device: *mut c_void,
        width: u32,
        height: u32,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut c_void;
    #[cfg(windows)]
    fn pace_d3d11_release(texture: *mut c_void);
    #[cfg(windows)]
    fn pace_d3d11_convert_free(state: *mut c_void);
    #[cfg(windows)]
    fn pace_d3d11_convert(
        state: *mut *mut c_void,
        frame: *mut c_void,
        texture: *mut c_void,
        full_range: c_int,
        bt709: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    #[cfg(windows)]
    fn pace_d3d11_software(device: *mut c_void) -> c_int;
    #[cfg(windows)]
    fn pace_d3d11_copy(
        frame: *mut c_void,
        texture: *mut c_void,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    #[cfg(target_os = "macos")]
    fn pace_mtl_presenter_new(
        layer: *mut c_void,
        source: *const c_char,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut c_void;
    #[cfg(target_os = "macos")]
    fn pace_mtl_presenter_free(presenter: *mut c_void);
    #[cfg(target_os = "macos")]
    fn pace_mtl_presenter_counts(presenter: *mut c_void, pictures: *mut u64, wrapped: *mut u64);
    #[cfg(target_os = "macos")]
    fn pace_mtl_presenter_take(
        presenter: *mut c_void,
        frame: *mut c_void,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    #[cfg(target_os = "macos")]
    #[allow(clippy::too_many_arguments)]
    fn pace_mtl_presenter_draw(
        presenter: *mut c_void,
        layer: *mut c_void,
        encoder: *mut c_void,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        full_range: c_int,
        bt709: c_int,
        sharp: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_dev_open(device: *const c_char, err: *mut c_char, errlen: usize) -> *mut c_void;
    fn pace_dev_close(device: *mut c_void);
    fn pace_dec_open(
        device: *mut c_void,
        codec: c_int,
        threads: c_int,
        max_side: c_int,
        max_pixels: i64,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut RawDecoder;
    fn pace_dec_flush(dec: *mut RawDecoder);
    fn pace_dec_decode(
        dec: *mut RawDecoder,
        data: *const u8,
        len: usize,
        out: *mut RawPicture,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_dec_timings(dec: *const RawDecoder, decode_us: *mut u32, download_us: *mut u32);
    fn pace_dec_close(dec: *mut RawDecoder);
}

const ERR_LEN: usize = 256;

/// The longest side a decoder takes: `MAX_PICTURE_SIDE`, unless a test
/// lowered it (`--simulate-max-side`).
static MAX_SIDE: AtomicU32 = AtomicU32::new(pace_protocol::video::MAX_PICTURE_SIDE);

/// Testing only: refuse pictures with a side longer than this, to show
/// what a viewer does with a stream past the limit.
pub fn simulate_max_side(side: u32) {
    MAX_SIDE.store(
        side.min(pace_protocol::video::MAX_PICTURE_SIDE),
        Ordering::Relaxed,
    );
}

/// Whether this viewer takes a picture of this size.
fn allowed(width: u32, height: u32) -> bool {
    let side = MAX_SIDE.load(Ordering::Relaxed);
    width <= side && height <= side && pace_protocol::video::picture_allowed(width, height)
}

/// A computer sent a picture larger than a viewer takes. Ends the session:
/// the next keyframe would be the same size.
#[derive(Debug)]
pub struct TooLarge {
    /// The picture's width, in pixels.
    pub width: u32,
    /// The picture's height, in pixels.
    pub height: u32,
}

impl std::fmt::Display for TooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "The computer sent a picture of {}x{}, larger than this device can show (at most {} \
             pixels a side and {} million pixels). Lower its resolution, or show one monitor \
             instead of all of them",
            self.width,
            self.height,
            MAX_SIDE.load(Ordering::Relaxed),
            pace_protocol::video::MAX_PICTURE_PIXELS / 1_000_000
        )
    }
}

impl std::error::Error for TooLarge {}

fn message(buf: &[c_char; ERR_LEN]) -> String {
    // SAFETY: the shim NUL-terminates within the buffer, which starts zeroed.
    unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

/// The shim's number for a codec.
fn codec_number(codec: Codec) -> c_int {
    match codec {
        Codec::H264 => 0,
        Codec::Hevc => 1,
        Codec::Av1 => 2,
    }
}

/// A keyframe of each format, 256x256, for probing. How they were made is
/// in `probe/README.md`.
fn sample(format: Format) -> &'static [u8] {
    match (format.codec, format.chroma) {
        (Codec::H264, _) => include_bytes!("../probe/h264.264"),
        (Codec::Hevc, Chroma::Yuv420) => include_bytes!("../probe/hevc.265"),
        (Codec::Hevc, Chroma::Yuv444) => include_bytes!("../probe/hevc444.265"),
        (Codec::Av1, _) => include_bytes!("../probe/av1.obu"),
    }
}

/// H.264 as a host's software encoder sends it: Constrained Baseline,
/// from Cisco's OpenH264. A decoder that holds a High profile picture back
/// (OpenH264's own, which is FFmpeg's only H.264 decoder in Fedora's
/// `ffmpeg-free`) gives this one out at once.
const H264_BASELINE: &[u8] = include_bytes!("../probe/h264-baseline.264");

/// Codecs the viewer offers, in its order of preference: best compression
/// first, so the host sends the fewest bits for the picture.
const PREFERENCE: [Codec; 3] = [Codec::Av1, Codec::Hevc, Codec::H264];
/// On the CPU the order is the other way round: H.264 costs the least to
/// decode, and AV1 (dav1d, BSD) is there as a last resort for a host that
/// sends nothing else.
const PREFERENCE_SOFTWARE: [Codec; 3] = [Codec::H264, Codec::Hevc, Codec::Av1];

/// Codecs tried in 4:4:4 as well. AV1 4:4:4 needs the High profile, which
/// hardware decoders do not have.
const WITH_444: [Codec; 1] = [Codec::Hevc];

/// The codec a person asked this viewer for. Anything but `Auto` is the
/// only one offered to the host.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum CodecWanted {
    /// The best for this computer and the network.
    #[default]
    Auto,
    /// AV1 only.
    Av1,
    /// HEVC only.
    Hevc,
    /// H.264 only.
    H264,
}

impl CodecWanted {
    /// Every choice, in the order a menu lists them.
    pub const ALL: [CodecWanted; 4] = [Self::Auto, Self::Av1, Self::Hevc, Self::H264];

    /// The one codec asked for, or `None` for any.
    pub fn only(self) -> Option<Codec> {
        match self {
            Self::Auto => None,
            Self::Av1 => Some(Codec::Av1),
            Self::Hevc => Some(Codec::Hevc),
            Self::H264 => Some(Codec::H264),
        }
    }

    /// Its name in a menu.
    pub fn name(self) -> &'static str {
        match self.only() {
            None => "Automatic",
            Some(codec) => codec.label(),
        }
    }

    /// Its word on the command line.
    pub fn arg(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Av1 => "av1",
            Self::Hevc => "hevc",
            Self::H264 => "h264",
        }
    }
}

/// How the picture's samples map to RGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ColorInfo {
    /// Samples use the whole range of values (0 to 255), not the video
    /// range (16 to 235).
    pub full_range: bool,
    /// The BT.709 matrix, not BT.601's.
    pub bt709: bool,
}

/// How a decoded picture's samples are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    /// Three planes: Y, U, V, chroma at half size both ways. What software
    /// decoding of 4:2:0 produces.
    #[default]
    I420,
    /// Two planes: Y, then U and V interleaved, chroma at half size. What
    /// GPUs produce for 4:2:0.
    Nv12,
    /// Three planes, all at full size: software and NVDEC for 4:4:4.
    Yuv444,
    /// Y, then U and V interleaved at full size: Vulkan Video and
    /// VideoToolbox for 4:4:4.
    Nv24,
    /// One plane, 4:4:4 packed: V, U, Y and an unused byte a pixel. What
    /// D3D11VA produces for 4:4:4 (DXGI's AYUV).
    Vuyx,
}

impl Layout {
    fn from_raw(raw: c_int) -> Option<Self> {
        Some(match raw {
            0 => Self::I420,
            1 => Self::Nv12,
            2 => Self::Yuv444,
            3 => Self::Nv24,
            4 => Self::Vuyx,
            _ => return None,
        })
    }

    /// How much color detail this layout holds.
    pub fn chroma(self) -> Chroma {
        match self {
            Self::I420 | Self::Nv12 => Chroma::Yuv420,
            Self::Yuv444 | Self::Nv24 | Self::Vuyx => Chroma::Yuv444,
        }
    }

    /// Bytes per row of plane `i`, for a picture `width` wide; 0 for a
    /// plane the layout does not have.
    fn row_bytes(self, i: usize, width: usize) -> usize {
        match (self, i) {
            (Self::Vuyx, 0) => width * 4,
            (_, 0) => width,
            (Self::I420, _) => width.div_ceil(2),
            (Self::Nv12, 1) => width.div_ceil(2) * 2,
            (Self::Yuv444, _) => width,
            (Self::Nv24, 1) => width * 2,
            _ => 0,
        }
    }

    /// Rows in plane `i`, for a picture `height` high.
    fn rows(self, i: usize, height: usize) -> usize {
        match (self.chroma(), i) {
            (_, 0) | (Chroma::Yuv444, _) => height,
            (Chroma::Yuv420, _) => height.div_ceil(2),
        }
    }
}

/// Where decoding happens.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    /// The first hardware device that works, else software.
    Auto,
    /// FFmpeg's decoders on the CPU.
    Software,
    /// Vulkan Video: NVIDIA, AMD and Intel on Linux.
    Vulkan,
    /// NVIDIA's NVDEC.
    Cuda,
    /// Intel and AMD on Linux.
    Vaapi,
    /// Direct3D 11 video decoding: any GPU on Windows.
    D3d11va,
    /// Apple's media engine, on a Mac.
    Videotoolbox,
}

impl Backend {
    /// libavutil's name for the device, `None` for software.
    fn device(self) -> Option<&'static str> {
        match self {
            Self::Auto | Self::Software => None,
            Self::Vulkan => Some("vulkan"),
            Self::Cuda => Some("cuda"),
            Self::Vaapi => Some("vaapi"),
            Self::D3d11va => Some("d3d11va"),
            Self::Videotoolbox => Some("videotoolbox"),
        }
    }

    /// What each platform's GPUs offer, most widely supported first.
    fn hardware() -> &'static [Backend] {
        if cfg!(windows) {
            &[Backend::D3d11va, Backend::Vulkan]
        } else if cfg!(target_os = "macos") {
            &[Backend::Videotoolbox]
        } else {
            &[Backend::Vulkan, Backend::Cuda, Backend::Vaapi]
        }
    }
}

/// A decoded 8-bit picture, borrowed from the decoder.
pub struct Picture<'a> {
    /// Its width, in pixels.
    pub width: usize,
    /// Its height, in pixels.
    pub height: usize,
    /// How its samples are laid out in `planes`.
    pub layout: Layout,
    /// Y, U, V for `I420` and `Yuv444`; Y, UV and an empty slice for `Nv12`
    /// and `Nv24`.
    pub planes: [&'a [u8]; 3],
    /// Bytes from one row to the next, for each plane.
    pub strides: [usize; 3],
    /// How its samples map to RGB.
    pub color: ColorInfo,
    /// Microseconds spent decoding this picture.
    pub decode_us: u32,
    /// Microseconds spent copying it back from the GPU; 0 in software.
    pub download_us: u32,
    /// The picture itself, left on the GPU (`Decoder::keep_on_gpu`): the
    /// planes are then empty.
    pub gpu: Option<GpuFrame>,
}

/// A decoded picture that never left the GPU: a frame of the decoder's
/// (Vulkan Video's, D3D11VA's or VideoToolbox's), held until dropped. Only
/// its platform's presenter can show it: a [`VulkanPresenter`] on the same
/// device, `d3d11_copy` into a texture of the same device, or a
/// `MetalPresenter`.
pub struct GpuFrame(*mut c_void, Chroma);

// SAFETY: an `AVFrame` reference is not tied to a thread, and libavutil's
// buffer reference counts are atomic: the decode thread makes it and the
// window's thread uses and frees it.
unsafe impl Send for GpuFrame {}

impl GpuFrame {
    /// The picture's chroma sampling, which a host may change at a keyframe.
    pub fn chroma(&self) -> Chroma {
        self.1
    }
}

impl Drop for GpuFrame {
    fn drop(&mut self) {
        // SAFETY: the frame came from the shim's `av_frame_clone` and is
        // freed only here.
        unsafe { pace_frame_free(self.0) }
    }
}

/// The decoder's hardware device, for a presenter that draws with it.
/// Keeps the device open while held.
#[derive(Clone)]
pub struct PresentDevice(Arc<Device>, Backend);

impl PresentDevice {
    /// What decodes on it.
    pub fn backend(&self) -> Backend {
        self.1
    }

    /// Whether `other` is this very device.
    pub fn same(&self, other: &PresentDevice) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// A decoding device on the renderer's own Direct3D 11 device (an
    /// `ID3D11Device`), which is switched to Direct3D's protection for use
    /// from two threads. Fails where that device decodes no video.
    ///
    /// # Safety
    ///
    /// `device` is NULL or a live `ID3D11Device`.
    #[cfg(windows)]
    pub unsafe fn from_d3d11(device: *mut c_void) -> anyhow::Result<Self> {
        let mut err = [0 as c_char; ERR_LEN];
        let _opening = InGpu::new();
        // SAFETY: `device` is the caller's live `ID3D11Device` (the shim
        // checks it for NULL and takes a reference of its own), and `err`
        // is a writable buffer of the stated length.
        let raw = unsafe { pace_dev_from_d3d11(device, err.as_mut_ptr(), ERR_LEN) };
        if raw.is_null() {
            anyhow::bail!("{}", message(&err));
        }
        Ok(Self(Arc::new(Device(raw)), Backend::D3d11va))
    }

    /// The Vulkan handles to make a renderer with, when this is a Vulkan
    /// device that can present: opened with a surface and a swapchain, with
    /// a graphics queue the decoder does not use.
    pub fn vulkan(&self) -> Option<VulkanDevice> {
        let mut info = VulkanDevice {
            instance: std::ptr::null_mut(),
            physical_device: std::ptr::null_mut(),
            device: std::ptr::null_mut(),
            graphics_family: 0,
            get_instance_proc_addr: std::ptr::null_mut(),
        };
        // SAFETY: the device is live and `info` is valid for writes.
        (unsafe { pace_vk_info(self.0.0, &mut info) } == 1).then_some(info)
    }
}

/// Copies decoded pictures, on the GPU, into two pictures of its own for a
/// Vulkan renderer on the same device to draw (`shim/present_vk.c` says
/// why two, and why a copy). Used from the renderer's thread only.
pub struct VulkanPresenter {
    raw: *mut RawPresenter,
    /// Keeps the device alive for as long as the pictures are.
    _device: PresentDevice,
}

/// Where a picture went: which of the presenter's two pictures, and, when
/// they were just made anew, their `VkImage` handles to wrap.
pub struct Taken {
    /// Which of the presenter's two pictures it went to: 0 or 1.
    pub index: usize,
    /// Both pictures' `VkImage` handles, when they were just made anew.
    pub remade: Option<[u64; 2]>,
    /// The pictures are RGBA (`VK_FORMAT_R8G8B8A8_UNORM`), made from a
    /// 4:4:4 one on the GPU; otherwise two-plane 4:2:0, as decoded.
    pub rgba: bool,
}

impl VulkanPresenter {
    /// A presenter that draws with the decoder's own device.
    pub fn new(device: &PresentDevice) -> anyhow::Result<Self> {
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: the device is live; `err` is a writable buffer of the
        // stated length.
        let raw = unsafe { pace_vk_presenter_new(device.0.0, err.as_mut_ptr(), ERR_LEN) };
        if raw.is_null() {
            anyhow::bail!("{}", message(&err));
        }
        Ok(Self {
            raw,
            _device: device.clone(),
        })
    }

    /// Copies `frame` into one of the presenter's pictures and waits until
    /// it is there (the decode it depends on, then the copy). A 4:4:4
    /// picture is turned into RGBA on the way, with `color`'s matrix.
    pub fn take(&mut self, frame: &GpuFrame, color: ColorInfo) -> anyhow::Result<Taken> {
        let mut err = [0 as c_char; ERR_LEN];
        let (mut images, mut remade, mut rgba) = ([0u64; 2], 0, 0);
        let matrix = crate::convert::matrix(color);
        // SAFETY: presenter and frame are live, `matrix` holds the twelve
        // numbers the shim reads, `images` holds two handles as the shim
        // writes, and the other pointers are valid for writes.
        let index = unsafe {
            pace_vk_presenter_take(
                self.raw,
                frame.0,
                matrix.as_ptr(),
                images.as_mut_ptr(),
                &mut remade,
                &mut rgba,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if index < 0 {
            anyhow::bail!("{}", message(&err));
        }
        Ok(Taken {
            index: index as usize,
            remade: (remade != 0).then_some(images),
            rgba: rgba != 0,
        })
    }
}

impl VulkanPresenter {
    /// Draws picture `index` (as [`Taken`] said), `size` stream pixels of
    /// it, through the sharp scaler (`shaders/scale.wgsl`) into one of two
    /// RGBA pictures of `out` pixels, for the renderer to draw one to one,
    /// and waits until it is there. `color` is the picture's.
    pub fn scale(
        &mut self,
        index: usize,
        size: (usize, usize),
        out: (u32, u32),
        color: ColorInfo,
    ) -> anyhow::Result<Taken> {
        let mut err = [0 as c_char; ERR_LEN];
        let (mut images, mut remade) = ([0u64; 2], 0);
        let matrix = crate::convert::matrix(color);
        // SAFETY: the presenter is live, `matrix` holds the twelve numbers
        // the shim reads, `images` holds two handles as the shim writes,
        // and the other pointers are valid for writes.
        let shown = unsafe {
            pace_vk_presenter_scale(
                self.raw,
                index as c_int,
                size.0 as c_int,
                size.1 as c_int,
                out.0 as c_int,
                out.1 as c_int,
                matrix.as_ptr(),
                images.as_mut_ptr(),
                &mut remade,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if shown < 0 {
            anyhow::bail!("{}", message(&err));
        }
        Ok(Taken {
            index: shown as usize,
            remade: (remade != 0).then_some(images),
            rgba: true,
        })
    }
}

impl Drop for VulkanPresenter {
    fn drop(&mut self) {
        // SAFETY: `raw` came from pace_vk_presenter_new and is freed only
        // here; the shim waits for the device to be idle first.
        unsafe { pace_vk_presenter_free(self.raw) }
    }
}

/// Copies `frame`, a D3D11VA picture, on the GPU into `texture`, an
/// `ID3D11Texture2D` the renderer owns on the same device, two-plane 4:2:0
/// and at least the picture's size (`shim/present_d3d11.c` says why a
/// copy). The frame can be dropped at once: nothing drawn later reads it.
///
/// # Safety
///
/// `texture` must be a live `ID3D11Texture2D`.
#[cfg(windows)]
pub unsafe fn d3d11_copy(frame: &GpuFrame, texture: *mut c_void) -> anyhow::Result<()> {
    let mut err = [0 as c_char; ERR_LEN];
    // SAFETY: the frame is live, the caller vouches for the texture, and
    // `err` is a writable buffer of the stated length.
    if unsafe { pace_d3d11_copy(frame.0, texture, err.as_mut_ptr(), ERR_LEN) } < 0 {
        anyhow::bail!("{}", message(&err));
    }
    Ok(())
}

/// Whether `device`, an `ID3D11Device`, draws with the CPU: WARP, or the
/// Basic Render Driver Windows puts in place of a missing GPU driver.
///
/// # Safety
///
/// `device` is NULL or a live `ID3D11Device`.
#[cfg(windows)]
pub unsafe fn d3d11_software(device: *mut c_void) -> bool {
    // SAFETY: the caller's device is live, and the shim checks it for NULL.
    unsafe { pace_d3d11_software(device) == 1 }
}

/// A texture of the renderer's Direct3D 11 device that 4:4:4 D3D11VA
/// pictures are converted into, RGB, by the GPU's video processor
/// (`shim/present_d3d11.c`), for SDL to draw. Used from the renderer's
/// thread only.
#[cfg(windows)]
pub struct D3d11Rgb {
    texture: *mut c_void,
    state: *mut c_void,
}

#[cfg(windows)]
impl D3d11Rgb {
    /// A `width` x `height` texture on `device`, the renderer's
    /// `ID3D11Device`.
    ///
    /// # Safety
    ///
    /// `device` is NULL or a live `ID3D11Device`.
    pub unsafe fn new(
        device: *mut c_void,
        (width, height): (usize, usize),
    ) -> anyhow::Result<Self> {
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: the caller's device is live (the shim checks it for
        // NULL), and `err` is a writable buffer of the stated length.
        let texture = unsafe {
            pace_d3d11_rgb_texture(
                device,
                width as u32,
                height as u32,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if texture.is_null() {
            anyhow::bail!("{}", message(&err));
        }
        Ok(Self {
            texture,
            state: std::ptr::null_mut(),
        })
    }

    /// The `ID3D11Texture2D`, for SDL to wrap; it stays this struct's.
    pub fn texture(&self) -> *mut c_void {
        self.texture
    }

    /// Converts `frame`, a 4:4:4 D3D11VA picture of this texture's size on
    /// its device, into the texture. The frame can be dropped at once.
    pub fn convert(&mut self, frame: &GpuFrame, color: ColorInfo) -> anyhow::Result<()> {
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: the frame and texture are live, `state` is this struct's
        // (NULL until the shim makes it), and `err` is a writable buffer of
        // the stated length.
        let rc = unsafe {
            pace_d3d11_convert(
                &mut self.state,
                frame.0,
                self.texture,
                color.full_range as c_int,
                color.bt709 as c_int,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if rc < 0 {
            anyhow::bail!("{}", message(&err));
        }
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for D3d11Rgb {
    fn drop(&mut self) {
        // SAFETY: both came from the shim and are freed only here.
        unsafe {
            pace_d3d11_convert_free(self.state);
            pace_d3d11_release(self.texture);
        }
    }
}

/// Draws VideoToolbox pictures with Metal from the surfaces the decoder
/// wrote them to, inside the renderer's own pass (`shim/present_mtl.m`).
/// Used from the renderer's thread only.
#[cfg(target_os = "macos")]
pub struct MetalPresenter {
    raw: *mut c_void,
    /// The renderer's `CAMetalLayer`, which outlives this (the caller
    /// drops the presenter before its renderer).
    layer: *mut c_void,
}

#[cfg(target_os = "macos")]
impl MetalPresenter {
    /// A presenter for the renderer that draws into `layer`, its
    /// `CAMetalLayer`.
    ///
    /// # Safety
    ///
    /// `layer` must be a live `CAMetalLayer` that outlives the presenter.
    pub unsafe fn new(layer: *mut c_void) -> anyhow::Result<Self> {
        let mut err = [0 as c_char; ERR_LEN];
        // The shader every Apple device draws these pictures with.
        let source = std::ffi::CString::new(include_str!("../shaders/picture.metal"))
            .expect("the shader has no NUL");
        // SAFETY: the caller vouches for the layer (the shim checks it for
        // NULL); `source` is a C string that lives through the call; `err`
        // is a writable buffer of the stated length.
        let raw =
            unsafe { pace_mtl_presenter_new(layer, source.as_ptr(), err.as_mut_ptr(), ERR_LEN) };
        if raw.is_null() {
            anyhow::bail!("{}", message(&err));
        }
        Ok(Self { raw, layer })
    }

    /// Makes `frame` the picture to draw. It is kept, with the one before
    /// it, until two more have come: the decoder must not write to a
    /// surface the GPU may still be reading.
    pub fn take(&mut self, frame: GpuFrame) -> anyhow::Result<()> {
        let mut err = [0 as c_char; ERR_LEN];
        let raw = frame.0;
        // The shim owns the frame from here, on success and on failure.
        std::mem::forget(frame);
        // SAFETY: the presenter is live, the frame is a live `AVFrame`
        // whose ownership passes to the shim, and `err` is a writable
        // buffer of the stated length.
        if unsafe { pace_mtl_presenter_take(self.raw, raw, err.as_mut_ptr(), ERR_LEN) } < 0 {
            anyhow::bail!("{}", message(&err));
        }
        Ok(())
    }

    /// Draws the picture last taken over `rect` (x, y, width, height in
    /// the drawable's pixels) into `encoder`, the renderer's current
    /// `MTLRenderCommandEncoder`: through the sharp filter when `sharp`
    /// (`crate::scale`), else bilinear. `Ok(false)` while there is no
    /// picture.
    ///
    /// # Safety
    ///
    /// `encoder` must be the live encoder of a pass on this presenter's
    /// layer's drawable.
    pub unsafe fn draw(
        &mut self,
        encoder: *mut c_void,
        rect: [f32; 4],
        color: ColorInfo,
        sharp: bool,
    ) -> anyhow::Result<bool> {
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: presenter and layer are live, the caller vouches for the
        // encoder, and `err` is a writable buffer of the stated length.
        let drawn = unsafe {
            pace_mtl_presenter_draw(
                self.raw,
                self.layer,
                encoder,
                rect[0] as f64,
                rect[1] as f64,
                rect[2] as f64,
                rect[3] as f64,
                color.full_range as c_int,
                color.bt709 as c_int,
                sharp as c_int,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if drawn < 0 {
            anyhow::bail!("{}", message(&err));
        }
        Ok(drawn == 1)
    }
}

#[cfg(target_os = "macos")]
impl Drop for MetalPresenter {
    fn drop(&mut self) {
        let (mut pictures, mut wrapped) = (0, 0);
        // SAFETY: `raw` came from pace_mtl_presenter_new and is freed
        // only here, after its counts are read into valid places; it
        // frees the frames it kept.
        unsafe {
            pace_mtl_presenter_counts(self.raw, &mut pictures, &mut wrapped);
            pace_mtl_presenter_free(self.raw);
        }
        tracing::debug!(
            "{pictures} pictures were drawn from the decoder's surfaces; {wrapped} surfaces \
             were wrapped as textures for them"
        );
    }
}

/// An open hardware decoding device. Decoders keep their own reference,
/// so this may be dropped once they are open.
struct Device(*mut c_void);

/// Hardware decoders this process has open, or is opening or closing, and
/// devices being opened or closed: what a thread may be inside the GPU's
/// driver for. A device left open with nothing on it ends with the
/// process like any other.
static IN_GPU: AtomicUsize = AtomicUsize::new(0);

/// Counted in [`IN_GPU`] while held.
struct InGpu(());

impl InGpu {
    fn new() -> Self {
        IN_GPU.fetch_add(1, Ordering::SeqCst);
        Self(())
    }
}

impl Drop for InGpu {
    fn drop(&mut self) {
        IN_GPU.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Whether a thread may still be decoding on a GPU, or opening or closing
/// a decoder there. A program must not run its exit handlers then
/// (`crate::end`).
pub fn gpu_busy() -> bool {
    IN_GPU.load(Ordering::SeqCst) > 0
}

// SAFETY: an `AVBufferRef` to a hardware device may be used and released
// from any thread; libavutil's reference counts are atomic.
unsafe impl Send for Device {}
// SAFETY: as above; `&Device` only hands out the pointer, for libavcodec
// to take a reference of its own.
unsafe impl Sync for Device {}

impl Device {
    fn open(backend: Backend) -> anyhow::Result<Option<Self>> {
        let Some(name) = backend.device() else {
            return Ok(None);
        };
        let name = CString::new(name).expect("device names have no NUL");
        let mut err = [0 as c_char; ERR_LEN];
        let _opening = InGpu::new();
        // SAFETY: `name` is NUL-terminated and outlives the call; `err` is
        // a writable buffer of the stated length.
        let raw = unsafe { pace_dev_open(name.as_ptr(), err.as_mut_ptr(), ERR_LEN) };
        if raw.is_null() {
            anyhow::bail!("{}", message(&err));
        }
        Ok(Some(Self(raw)))
    }

    fn raw(device: Option<&Self>) -> *mut c_void {
        device.map_or(std::ptr::null_mut(), |d| d.0)
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _closing = InGpu::new();
        // SAFETY: the pointer came from pace_dev_open and is released only
        // here; decoders hold references of their own.
        unsafe { pace_dev_close(self.0) }
    }
}

/// What decodes: libavcodec, or on a Mac a VideoToolbox session of the
/// viewer's own.
enum Engine {
    Ffmpeg(*mut RawDecoder),
    #[cfg(target_os = "macos")]
    Own(vt::Session),
}

/// One stream's decoder: FFmpeg's on the device a [`Backend`] names, or
/// on a Mac a VideoToolbox session. Feed it whole frames in order.
pub struct Decoder {
    engine: Engine,
    backend: Backend,
    codec: Codec,
    /// The hardware device it decodes on, shared with a presenter and with
    /// the decoder that replaces this one when the codec changes.
    device: Option<Arc<Device>>,
    threads: usize,
    /// What `keep_on_gpu` last said, for a decoder restarted under it.
    keep: bool,
    /// AV1 only: the size of the stream so far. libavcodec's AV1 decoder
    /// keeps its GPU picture pool across a new sequence header, and a
    /// larger picture then reads back as rows of the old width, so a new
    /// size takes a new decoder (`follow_av1_size`).
    av1_size: Option<(u32, u32)>,
    /// On a GPU: counted until it has closed (after `Drop`).
    _in_gpu: Option<InGpu>,
}

// SAFETY: the decoder is used from one thread at a time (`&mut self`), and
// libavcodec contexts are not tied to the thread that created them.
unsafe impl Send for Decoder {}

impl Decoder {
    /// Opens a decoder for `codec` on `backend`, which must not be `Auto`.
    /// `threads` splits each picture's slices across cores when decoding
    /// in software; it adds no delay.
    pub fn open(backend: Backend, codec: Codec, threads: usize) -> anyhow::Result<Self> {
        let device = Device::open(backend)?.map(Arc::new);
        Self::open_on(device.as_ref(), backend, codec, threads)
    }

    /// A decoder for another codec on this decoder's own device, so a
    /// presenter sharing the device goes on working.
    pub fn reopen(&self, codec: Codec, threads: usize) -> anyhow::Result<Self> {
        Self::open_on(self.device.as_ref(), self.backend, codec, threads)
    }

    /// The device for a presenter to share; `None` in software.
    pub fn present_device(&self) -> Option<PresentDevice> {
        self.device
            .clone()
            .map(|device| PresentDevice(device, self.backend))
    }

    /// A decoder for `codec` on `device`, the renderer's own, tried on a
    /// test picture before it is trusted with the stream: the renderer's
    /// device may be another GPU than the one the viewer's first decoder
    /// found, or one that decodes no video at all.
    #[cfg(windows)]
    pub fn open_shared(
        device: &PresentDevice,
        codec: Codec,
        threads: usize,
    ) -> anyhow::Result<Self> {
        let mut decoder = Self::open_on(Some(&device.0), device.1, codec, threads)?;
        decoder.decodes(Format::new(codec, Chroma::Yuv420))?;
        Ok(decoder)
    }

    /// Whether pictures stay on the GPU (`Picture::gpu`) where the device
    /// can leave them there (Vulkan Video, D3D11VA and VideoToolbox, 8-bit
    /// in two planes), for a presenter that asked. May change between any
    /// two frames.
    pub fn keep_on_gpu(&mut self, on: bool) {
        self.keep = on;
        match &mut self.engine {
            // SAFETY: `raw` is a live decoder.
            Engine::Ffmpeg(raw) => unsafe { pace_dec_keep_on_gpu(*raw, on as c_int) },
            #[cfg(target_os = "macos")]
            Engine::Own(session) => session.keep_on_gpu(on),
        }
    }

    /// Forgets every picture decoded so far, so the next must be a keyframe.
    fn flush(&mut self) {
        match &mut self.engine {
            // SAFETY: `raw` is a live decoder.
            Engine::Ffmpeg(raw) => unsafe { pace_dec_flush(*raw) },
            #[cfg(target_os = "macos")]
            Engine::Own(session) => session.flush(),
        }
    }

    /// A decoder for `codec` on `backend`: on a Mac, VideoToolbox in a
    /// session of the viewer's own; libavcodec otherwise.
    fn open_on(
        device: Option<&Arc<Device>>,
        backend: Backend,
        codec: Codec,
        threads: usize,
    ) -> anyhow::Result<Self> {
        #[cfg(target_os = "macos")]
        if backend == Backend::Videotoolbox {
            let in_gpu = InGpu::new();
            return Ok(Self {
                engine: Engine::Own(vt::Session::new(codec)?),
                backend,
                codec,
                device: device.cloned(),
                threads,
                keep: false,
                av1_size: None,
                _in_gpu: Some(in_gpu),
            });
        }
        Self::open_wrapped(device, backend, codec, threads)
    }

    /// A decoder for `codec` on `backend` through libavcodec, which wraps
    /// each platform's own.
    fn open_wrapped(
        device: Option<&Arc<Device>>,
        backend: Backend,
        codec: Codec,
        threads: usize,
    ) -> anyhow::Result<Self> {
        let mut err = [0 as c_char; ERR_LEN];
        let in_gpu = device.map(|_| InGpu::new());
        // SAFETY: the device is live or NULL, and `err` is a writable
        // buffer of the stated length.
        let raw = unsafe {
            pace_dec_open(
                Device::raw(device.map(|d| &**d)),
                codec_number(codec),
                threads as c_int,
                MAX_SIDE.load(Ordering::Relaxed) as c_int,
                pace_protocol::video::MAX_PICTURE_PIXELS as i64,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if raw.is_null() {
            anyhow::bail!("{}", message(&err));
        }
        Ok(Self {
            engine: Engine::Ffmpeg(raw),
            backend,
            codec,
            device: device.cloned(),
            threads,
            keep: false,
            av1_size: None,
            _in_gpu: in_gpu,
        })
    }

    /// Restarts an AV1 decoder on its own device when `data` begins a
    /// stream of another size: such a frame is a keyframe with a sequence
    /// header, so nothing decoded before it is needed. Every sequence
    /// header in the frame counts: libavcodec applies each, and a later
    /// one of another size would otherwise be decoded into a pool made for
    /// the old size. A new decoder makes its pool at the size it decodes.
    fn follow_av1_size(&mut self, data: &[u8]) -> anyhow::Result<()> {
        let (mut last, mut changed) = (None, false);
        for header in pace_protocol::av1::sequence_headers(data) {
            let size = (header.width, header.height);
            if !allowed(size.0, size.1) {
                return Err(TooLarge {
                    width: size.0,
                    height: size.1,
                }
                .into());
            }
            changed |= self.av1_size.is_some_and(|before| before != size);
            last = Some(size);
        }
        let Some(size) = last else {
            return Ok(());
        };
        self.av1_size = Some(size);
        if !changed {
            return Ok(());
        }
        let mut new =
            Self::open_wrapped(self.device.as_ref(), self.backend, self.codec, self.threads)?;
        // The old one goes with `new`, at the end of this function.
        std::mem::swap(&mut self.engine, &mut new.engine);
        self.keep_on_gpu(self.keep);
        Ok(())
    }

    /// What it decodes on.
    pub fn backend(&self) -> Backend {
        self.backend
    }

    /// The codec it decodes.
    pub fn codec(&self) -> Codec {
        self.codec
    }

    /// Whether this decoder turns `format`'s sample into a picture of the
    /// right size and chroma. Leaves the decoder waiting for a keyframe.
    fn decodes(&mut self, format: Format) -> anyhow::Result<()> {
        self.decodes_sample(sample(format), format.chroma)
    }

    fn decodes_sample(&mut self, sample: &[u8], chroma: Chroma) -> anyhow::Result<()> {
        let result = match self.decode(sample)? {
            Some(p) if p.width == 256 && p.height == 256 && p.layout.chroma() == chroma => Ok(()),
            Some(p) => Err(anyhow::anyhow!(
                "the test picture came out as {}x{} {:?}",
                p.width,
                p.height,
                p.layout
            )),
            None => Err(anyhow::anyhow!("the test picture did not come out")),
        };
        self.flush();
        result
    }

    /// Whether this H.264 decoder takes a recovery frame, one whose
    /// `frame_num` skips the frames it lacks (`Hello::h264_recovery`): each
    /// probe stream as a viewer that lost 14 frames gets it
    /// (`pace_client::recovery_probes`) must end in the pictures the
    /// stream that lost nothing decodes to, which H.264's exact decoding
    /// makes the same on every decoder. Leaves the decoder waiting for a
    /// keyframe.
    fn takes_h264_recovery(&mut self) -> bool {
        let takes = pace_client::recovery_probes()
            .iter()
            .all(|probe| self.last_pictures(&probe.lossy).as_deref() == Some(&probe.pictures[..]));
        self.flush();
        takes
    }

    /// The digest ([`picture_digest`]) of each of the last three pictures
    /// `frames` decode to, from a keyframe; `None` when the decoder
    /// refused one. Pictures before those stay on the GPU where they can.
    fn last_pictures(&mut self, frames: &[&[u8]]) -> Option<Vec<u64>> {
        const COMPARED: usize = 3;
        let keep = self.keep;
        self.flush();
        let mut last = Vec::with_capacity(COMPARED);
        let result = (|| {
            for (i, frame) in frames.iter().enumerate() {
                let tail = i + COMPARED >= frames.len();
                self.keep_on_gpu(keep || !tail);
                if let Some(p) = self.decode(frame).ok()?
                    && tail
                {
                    last.push(picture_digest(&p)?);
                }
            }
            Some(())
        })();
        self.keep_on_gpu(keep);
        result.map(|()| last)
    }

    /// Decodes one frame. `Ok(None)` when the decoder had nothing to show.
    pub fn decode(&mut self, data: &[u8]) -> anyhow::Result<Option<Picture<'_>>> {
        if self.codec == Codec::Av1 && matches!(self.engine, Engine::Ffmpeg(_)) {
            self.follow_av1_size(data)?;
        }
        let mut err = [0 as c_char; ERR_LEN];
        let mut pic = RawPicture {
            width: 0,
            height: 0,
            layout: 0,
            planes: [std::ptr::null(); 3],
            strides: [0; 3],
            full_range: 0,
            bt709: 0,
            gpu: std::ptr::null_mut(),
        };
        let rc = match &mut self.engine {
            // SAFETY: `raw` is live, `data` is a valid slice, `pic` and
            // `err` are valid for writes.
            Engine::Ffmpeg(raw) => unsafe {
                pace_dec_decode(
                    *raw,
                    data.as_ptr(),
                    data.len(),
                    &mut pic,
                    err.as_mut_ptr(),
                    ERR_LEN,
                )
            },
            #[cfg(target_os = "macos")]
            Engine::Own(session) => session.decode(data, &mut pic, &mut err),
        };
        match rc {
            0 => Ok(None),
            1 => {
                // Owned from here, so an early return frees it.
                let mut gpu = (!pic.gpu.is_null()).then(|| GpuFrame(pic.gpu, Chroma::Yuv420));
                if !allowed(pic.width.max(0) as u32, pic.height.max(0) as u32) {
                    return Err(TooLarge {
                        width: pic.width.max(0) as u32,
                        height: pic.height.max(0) as u32,
                    }
                    .into());
                }
                let (w, h) = (pic.width as usize, pic.height as usize);
                // A negative stride (a picture stored bottom up) is never
                // one a decoder returns here; it reads as too short.
                let strides = pic.strides.map(|s| usize::try_from(s).unwrap_or(0));
                let layout = Layout::from_raw(pic.layout)
                    .ok_or_else(|| anyhow::anyhow!("the decoder returned an unknown layout"))?;
                if let Some(frame) = &mut gpu {
                    frame.1 = layout.chroma();
                }
                let planes_in = match &gpu {
                    Some(_) => 0,
                    None => (0..3).filter(|&i| layout.row_bytes(i, 1) > 0).count(),
                };
                let lengths: [Option<usize>; 3] =
                    std::array::from_fn(|i| strides[i].checked_mul(layout.rows(i, h)));
                anyhow::ensure!(
                    w > 0
                        && h > 0
                        && (0..planes_in).all(|i| strides[i] >= layout.row_bytes(i, w)
                            && lengths[i].is_some_and(|n| n <= isize::MAX as usize)
                            && !pic.planes[i].is_null()),
                    "the decoder returned a malformed picture ({w}x{h}, {layout:?}, rows of {:?} \
                     bytes)",
                    &pic.strides[..planes_in]
                );
                // SAFETY: the decoder (libavcodec, or VideoToolbox's locked
                // picture) guarantees each plane holds `stride` bytes for
                // every row of its height, and the picture stays alive
                // until the next decode call, which `&mut self` rules out
                // while this borrow lives. Planes past the layout's own
                // are never read.
                let plane = |i: usize| -> &[u8] {
                    match lengths[i] {
                        Some(len) if i < planes_in => unsafe {
                            std::slice::from_raw_parts(pic.planes[i], len)
                        },
                        _ => &[],
                    }
                };
                let planes = [plane(0), plane(1), plane(2)];
                let (mut decode_us, mut download_us) = (0, 0);
                match &self.engine {
                    // SAFETY: `raw` is a live decoder and both pointers are
                    // valid.
                    Engine::Ffmpeg(raw) => unsafe {
                        pace_dec_timings(*raw, &mut decode_us, &mut download_us)
                    },
                    #[cfg(target_os = "macos")]
                    Engine::Own(session) => decode_us = session.decode_us,
                }
                Ok(Some(Picture {
                    width: w,
                    height: h,
                    layout,
                    planes,
                    strides,
                    color: ColorInfo {
                        full_range: pic.full_range != 0,
                        bt709: pic.bt709 != 0,
                    },
                    decode_us,
                    download_us,
                    gpu,
                }))
            }
            -2 => Err(TooLarge {
                width: pic.width.max(0) as u32,
                height: pic.height.max(0) as u32,
            }
            .into()),
            _ => anyhow::bail!("{}", message(&err)),
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        match self.engine {
            // SAFETY: `raw` came from pace_dec_open and is closed only here.
            Engine::Ffmpeg(raw) => unsafe { pace_dec_close(raw) },
            // A session of the viewer's own closes itself.
            #[cfg(target_os = "macos")]
            Engine::Own(_) => {}
        }
    }
}

fn shows_scaled_hevc(backend: Backend) -> bool {
    let nvidia =
        !cfg!(target_os = "linux") || std::path::Path::new("/proc/driver/nvidia/version").exists();
    !(backend == Backend::Vulkan && nvidia)
}

/// What a probe found, as a `hello` says it: kept in a file between runs,
/// so the next one can offer the host the same while its own probe is
/// still opening the GPU's device (`pipeline::probe_ahead`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Found {
    /// The machine it was found on (`machine_key`).
    pub key: String,
    pub backend: Backend,
    /// Best first, as offered to the host.
    pub codecs: Vec<Codec>,
    pub codecs_444: Vec<Codec>,
    /// Of `codecs`, those a hardware backend decodes in software.
    #[serde(default)]
    pub codecs_software: Vec<Codec>,
    pub h264_recovery: bool,
    pub h264_baseline: bool,
}

impl Found {
    /// As `Decoders::decodes_asked`.
    pub fn decodes_asked(&self, wanted: CodecWanted) -> anyhow::Result<()> {
        let Some(codec) = wanted.only() else {
            return Ok(());
        };
        anyhow::ensure!(self.codecs.contains(&codec), "not decoded here");
        Ok(())
    }

    /// Of what is offered, what decodes on a GPU or media engine: all of
    /// it on a hardware backend but what its device does not decode, none
    /// in software.
    pub fn in_hardware(&self) -> Vec<Codec> {
        if self.backend == Backend::Software {
            Vec::new()
        } else {
            let software = &self.codecs_software;
            self.codecs
                .iter()
                .copied()
                .filter(|c| !software.contains(c))
                .collect()
        }
    }

    /// Whether HEVC from a host that scales its picture shows here
    /// (`Hello::scaled_hevc`). NVIDIA's Vulkan decoder showed a Mac's
    /// HEVC at some scaled sizes as a blank green picture (docs/macos.md),
    /// so a scaling host is asked to put H.264 first for it. Which GPU
    /// Vulkan picked is not asked: on Linux, NVIDIA's driver being loaded
    /// is taken to mean it, and elsewhere any Vulkan decoding might be.
    pub fn shows_scaled_hevc(&self) -> bool {
        shows_scaled_hevc(self.backend)
    }

    /// What was found on this machine as it is now, if `file` holds it.
    pub fn read(file: &std::path::Path, key: &str) -> Option<Self> {
        let found: Self = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        (found.key == key && found.codecs.contains(&Codec::H264)).then_some(found)
    }

    /// Keeps it for the next run. A file that cannot be written only costs
    /// that run its head start.
    pub fn write(&self, file: &std::path::Path) {
        let written = serde_json::to_vec_pretty(self)
            .map_err(std::io::Error::other)
            .and_then(|json| std::fs::write(file, json));
        if let Err(e) = written {
            tracing::debug!("what decodes here was not kept in {}: {e}", file.display());
        }
    }
}

/// What a probe's answer depends on, in one line: this program, FFmpeg,
/// the GPUs and their drivers, and the settings that steer it. A probe's
/// answer is trusted on the next run only while this reads the same.
/// `None` where it is not kept at all: FFmpeg decoding H.264 through
/// OpenH264, whose library is examined afresh each run.
///
/// The drivers are told apart on Linux (NVIDIA's version, the GPUs' PCI
/// IDs, the Vulkan driver manifests and when each was last written), and
/// more roughly elsewhere (a Mac's system version; on Windows when the
/// kernel and the driver store were last written). A driver changed in a
/// way these miss is found by the run after: that one run may decode on
/// the CPU what the old driver decoded.
pub fn machine_key(backend: Backend, threads: usize) -> Option<String> {
    unsafe extern "C" {
        fn pace_dec_avcodec_version() -> std::ffi::c_uint;
        fn pace_dec_avcodec_configuration() -> *const c_char;
    }
    if crate::openh264::decodes_through_openh264() {
        return None;
    }
    use std::fmt::Write as _;
    let mut key = format!("{} {backend:?} {threads}", env!("CARGO_PKG_VERSION"));
    // This build: another may try the codecs another way.
    if let Some(meta) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.metadata().ok())
    {
        let _ = write!(key, " exe {} {:?}", meta.len(), meta.modified().ok());
    }
    // SAFETY: both return values libavcodec holds for the process's life;
    // the configuration is a NUL-terminated string.
    let (version, configuration) = unsafe {
        (
            pace_dec_avcodec_version(),
            CStr::from_ptr(pace_dec_avcodec_configuration()),
        )
    };
    let _ = write!(key, " avcodec {version} {}", fnv(configuration.to_bytes()));
    let _ = write!(key, " side {}", MAX_SIDE.load(Ordering::Relaxed));
    for name in [
        "VK_ICD_FILENAMES",
        "VK_DRIVER_FILES",
        "CUDA_VISIBLE_DEVICES",
        "LIBVA_DRIVER_NAME",
        "DRI_PRIME",
    ] {
        if let Some(value) = std::env::var_os(name) {
            let _ = write!(key, " {name}={value:?}");
        }
    }
    let _ = write!(key, " os {}", std::env::consts::OS);
    #[cfg(target_os = "linux")]
    {
        let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
        let _ = write!(
            key,
            " kernel {} nvidia {}",
            read("/proc/sys/kernel/osrelease").trim(),
            fnv(read("/proc/driver/nvidia/version").as_bytes())
        );
        let mut seen = Vec::new();
        let listed = |dir: &str| {
            std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .collect::<Vec<_>>()
        };
        for card in listed("/sys/class/drm") {
            let id = |file: &str| read(&card.join("device").join(file).to_string_lossy());
            let (vendor, device) = (id("vendor"), id("device"));
            if !vendor.is_empty() {
                seen.push(format!("{}:{}", vendor.trim(), device.trim()));
            }
        }
        for dir in [
            "/usr/share/vulkan/icd.d",
            "/etc/vulkan/icd.d",
            "/usr/local/share/vulkan/icd.d",
        ] {
            for file in listed(dir) {
                let written = file.metadata().and_then(|m| m.modified()).ok();
                seen.push(format!("{} {written:?}", file.display()));
            }
        }
        seen.sort();
        seen.dedup();
        let _ = write!(key, " gpus {}", fnv(seen.join("|").as_bytes()));
    }
    // A Mac's system version, which its media engine comes with; on
    // Windows the kernel and the folder a new driver is added to.
    #[cfg(target_os = "macos")]
    {
        let version = std::fs::read("/System/Library/CoreServices/SystemVersion.plist");
        let _ = write!(key, " system {}", fnv(&version.unwrap_or_default()));
    }
    #[cfg(windows)]
    {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        for file in [
            "System32\\ntoskrnl.exe",
            "System32\\DriverStore\\FileRepository",
        ] {
            let written = std::fs::metadata(std::path::Path::new(&root).join(file))
                .and_then(|m| m.modified())
                .ok();
            let _ = write!(key, " {written:?}");
        }
    }
    Some(key)
}

/// FNV-1a, 64 bits: to keep a long text short in `machine_key`.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &b| {
        (hash ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// One open, tested decoder per codec a backend can decode, ready before
/// the host has said which codec it will send. Opening a GPU decoder can
/// take a few hundred milliseconds; doing it after the host starts
/// sending made the first frames queue up and arrive late, all at once.
pub struct Decoders {
    backend: Backend,
    /// Best first, as offered to the host.
    decoders: Vec<Decoder>,
    codecs_444: Vec<Codec>,
    /// The H.264 decoder takes a recovery frame (`Hello::h264_recovery`).
    h264_recovery: bool,
    /// The H.264 decoder shows only Constrained Baseline at once
    /// (`Hello::h264_baseline`).
    h264_baseline: bool,
    threads: usize,
    /// Probed on the window's renderer's own device (`probe_on`).
    on_renderer: bool,
}

/// A 4:2:0 picture's samples run through FNV-1a (64-bit): every luma
/// sample row by row, then every Cb sample, then every Cr, however the
/// decoder lays them out. `None` for a picture left on the GPU or in
/// another layout.
fn picture_digest(p: &Picture<'_>) -> Option<u64> {
    let mut digest = 0xcbf2_9ce4_8422_2325u64;
    let mut eat = |b: u8| digest = (digest ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    let row = |i: usize, y: usize| -> Option<&[u8]> {
        let len = p.layout.row_bytes(i, p.width);
        p.planes[i].get(y * p.strides[i]..)?.get(..len)
    };
    for y in 0..p.height {
        row(0, y)?.iter().for_each(|&b| eat(b));
    }
    let chroma_rows = p.layout.rows(1, p.height);
    match p.layout {
        Layout::I420 => {
            for i in [1, 2] {
                for y in 0..chroma_rows {
                    row(i, y)?.iter().for_each(|&b| eat(b));
                }
            }
        }
        Layout::Nv12 => {
            for half in [0, 1] {
                for y in 0..chroma_rows {
                    row(1, y)?
                        .iter()
                        .skip(half)
                        .step_by(2)
                        .for_each(|&b| eat(b));
                }
            }
        }
        _ => return None,
    }
    Some(digest)
}

/// One codec tried on `device`: a decoder that decoded a test picture,
/// whether a second one decoded it in 4:4:4, and for H.264 whether it
/// takes a recovery frame and whether it shows only Constrained Baseline
/// at once.
fn try_codec(
    device: Option<&Arc<Device>>,
    backend: Backend,
    codec: Codec,
    threads: usize,
) -> anyhow::Result<(Decoder, bool, bool, bool)> {
    let tried = Decoder::open_on(device, backend, codec, threads).and_then(|mut d| {
        d.decodes(Format::new(codec, Chroma::Yuv420))?;
        Ok(d)
    });
    // A codec the Mac's own session will not take may still go through
    // FFmpeg's wrapper around the same decoder.
    #[cfg(target_os = "macos")]
    let tried = match tried {
        Err(own) if backend == Backend::Videotoolbox => {
            tracing::debug!(
                "VideoToolbox's own session does not decode {}: {own:#}",
                codec.label()
            );
            Decoder::open_wrapped(device, backend, codec, threads)
                .and_then(|mut d| {
                    d.decodes(Format::new(codec, Chroma::Yuv420))?;
                    Ok(d)
                })
                .map_err(|_| own)
        }
        other => other,
    };
    // OpenH264's decoder (all `ffmpeg-free` has) holds a picture of any
    // profile but Baseline until the next arrives, and gives a Constrained
    // Baseline one out at once: H.264 is offered on that ground, and the
    // host is asked for that profile (`Hello::h264_baseline`).
    let mut baseline = false;
    let mut decoder = match tried {
        Err(high) if codec == Codec::H264 => Decoder::open_on(device, backend, codec, threads)
            .and_then(|mut d| {
                d.decodes_sample(H264_BASELINE, Chroma::Yuv420)?;
                tracing::info!(
                    "{backend:?} shows H.264 at once only in Constrained Baseline, which the \
                     host is asked for ({high:#})"
                );
                baseline = true;
                Ok(d)
            })
            .map_err(|_| high),
        other => other,
    }?;
    // OpenH264's decoder drifts from what VideoToolbox's High profile
    // encoder meant, frame after frame until a keyframe (a Mac host's
    // H.264 goes soft), and decodes its Constrained Baseline exactly. So
    // H.264 through OpenH264 always asks for Constrained Baseline, from a
    // version that gives a High picture out at once too.
    if codec == Codec::H264 && !baseline && crate::openh264::decodes_through_openh264() {
        tracing::info!(
            "H.264 decodes through OpenH264: the host is asked for Constrained Baseline"
        );
        baseline = true;
    }
    // 4:4:4 on a decoder of its own, so a failure cannot leave the one kept
    // in a bad state.
    let full = WITH_444.contains(&codec) && {
        let format = Format::new(codec, Chroma::Yuv444);
        match Decoder::open_on(device, backend, codec, threads).and_then(|mut d| d.decodes(format))
        {
            Ok(()) => true,
            Err(e) => {
                tracing::debug!("{backend:?} does not decode {format}: {e:#}");
                false
            }
        }
    };
    let recovery = codec == Codec::H264 && {
        let started = std::time::Instant::now();
        let takes = decoder.takes_h264_recovery();
        tracing::debug!(
            "{backend:?} {} an H.264 recovery frame (tried in {:.1?})",
            if takes { "takes" } else { "does not take" },
            started.elapsed()
        );
        takes
    };
    Ok((decoder, full, recovery, baseline))
}

impl Decoders {
    /// Finds what `backend` decodes on this machine. `Auto` takes the first
    /// hardware device that decodes H.264, and software if none does; a
    /// named backend that cannot decode H.264 is an error.
    pub fn probe(backend: Backend, threads: usize) -> anyhow::Result<Self> {
        if backend != Backend::Auto {
            return Self::probe_one(backend, threads);
        }
        for &candidate in Backend::hardware() {
            match Self::probe_one(candidate, threads) {
                Ok(found) => return Ok(found),
                Err(e) => tracing::debug!("{candidate:?} decoding is not available: {e:#}"),
            }
        }
        Self::probe_one(Backend::Software, threads)
    }

    fn probe_one(backend: Backend, threads: usize) -> anyhow::Result<Self> {
        let started = std::time::Instant::now();
        let device = Device::open(backend)?.map(Arc::new);
        let opened = started.elapsed();
        let found = Self::probe_device(device, backend, threads, false)?;
        tracing::debug!(
            "{backend:?}: the device opened in {opened:.0?}, its codecs tried in {:.0?}",
            started.elapsed().saturating_sub(opened)
        );
        Ok(found)
    }

    /// What decodes on `device`, the window's own renderer's (Direct3D 11
    /// on Windows): the decoder then draws without moving to it later and
    /// asking the host for another keyframe. Fails where that device
    /// decodes no H.264, and the caller probes as before.
    #[cfg(windows)]
    pub fn probe_on(device: &PresentDevice, threads: usize) -> anyhow::Result<Self> {
        Self::probe_device(Some(device.0.clone()), device.1, threads, true)
    }

    /// Each codec tried on `device`, best first. (Tried all at once, on a
    /// thread each, they took 43 ms on Vulkan Video against 45 to 46 one
    /// after another: the device's own opening, 290 to 420 ms, is the cost.)
    fn probe_device(
        device: Option<Arc<Device>>,
        backend: Backend,
        threads: usize,
        on_renderer: bool,
    ) -> anyhow::Result<Self> {
        let order = if backend == Backend::Software {
            PREFERENCE_SOFTWARE
        } else {
            PREFERENCE
        };
        let mut refused = None;
        let codecs: Vec<Codec> = order
            .into_iter()
            .filter(|&codec| {
                if codec == Codec::H264
                    && let Some(why) = crate::openh264::refusal()
                {
                    tracing::warn!("{why}");
                    refused = Some(why);
                    return false;
                }
                true
            })
            .collect();
        let tried = codecs
            .into_iter()
            .map(|codec| (codec, try_codec(device.as_ref(), backend, codec, threads)));
        let mut decoders = Vec::new();
        let mut codecs_444 = Vec::new();
        let mut h264_recovery = false;
        let mut h264_baseline = false;
        for (codec, result) in tried {
            match result {
                Ok((decoder, full, recovery, baseline)) => {
                    if full {
                        codecs_444.push(codec);
                    }
                    h264_recovery |= recovery;
                    h264_baseline |= baseline;
                    decoders.push(decoder);
                }
                Err(e) if codec == Codec::H264 => {
                    // H.264 is the fallback every host can send. A backend
                    // without it is no use.
                    return Err(e.context(format!("{backend:?} can't decode H.264")));
                }
                Err(e) => {
                    tracing::debug!("{backend:?} does not decode {}: {e:#}", codec.label());
                }
            }
        }
        if let (true, Some(why)) = (decoders.is_empty(), refused) {
            anyhow::bail!("{why}");
        }
        // AV1 that this device does not decode is still offered, last and
        // as software, where FFmpeg decodes it on the CPU (dav1d): a host
        // takes it only when nothing decoded on the GPU is in common, or
        // when it is the one codec the person asked for.
        if backend != Backend::Software && !decoders.iter().any(|d| d.codec == Codec::Av1) {
            match try_codec(None, Backend::Software, Codec::Av1, threads) {
                Ok((decoder, ..)) => decoders.push(decoder),
                Err(e) => tracing::debug!("AV1 is not decoded in software either: {e:#}"),
            }
        }
        Ok(Self {
            backend,
            decoders,
            codecs_444,
            h264_recovery,
            h264_baseline,
            threads,
            on_renderer,
        })
    }

    /// The device every decoder here shares, for a presenter that draws
    /// from it; `None` in software.
    pub fn present_device(&self) -> Option<PresentDevice> {
        self.decoders.first().and_then(Decoder::present_device)
    }

    /// Whether these decoders are on the window's renderer's own device.
    pub fn on_renderer(&self) -> bool {
        self.on_renderer
    }

    /// What they decode on.
    pub fn backend(&self) -> Backend {
        self.backend
    }

    /// What was found, to keep for the next run (`Found`).
    pub fn found(&self) -> Found {
        let (codecs, codecs_444) = self.offer();
        Found {
            key: String::new(),
            backend: self.backend,
            codecs,
            codecs_444,
            codecs_software: self.beside_in_software(),
            h264_recovery: self.h264_recovery,
            h264_baseline: self.h264_baseline,
        }
    }

    /// What to offer the host: codecs best first, and those also decoded
    /// in 4:4:4.
    pub fn offer(&self) -> (Vec<Codec>, Vec<Codec>) {
        (
            self.decoders.iter().map(Decoder::codec).collect(),
            self.codecs_444.clone(),
        )
    }

    /// Whether this device decodes what the person asked for. An error
    /// says it cannot, rather than letting the host pick something else.
    /// Every decoder is kept and offered all the same, with the one asked
    /// for named apart (`Hello::codec_asked`): a computer that cannot send
    /// it, or shares its picture with a device that does not decode it,
    /// sends another and says why.
    pub fn decodes_asked(&self, wanted: CodecWanted) -> anyhow::Result<()> {
        let Some(codec) = wanted.only() else {
            return Ok(());
        };
        anyhow::ensure!(
            self.decoders.iter().any(|d| d.codec == codec),
            "this device's video codec is set to {}, which {:?} here can't decode. Set Video \
             Codec back to Automatic",
            codec.label(),
            self.backend
        );
        Ok(())
    }

    /// What a hardware backend offers that is decoded in software.
    fn beside_in_software(&self) -> Vec<Codec> {
        if self.backend == Backend::Software {
            return Vec::new();
        }
        self.decoders
            .iter()
            .filter(|d| d.backend == Backend::Software)
            .map(Decoder::codec)
            .collect()
    }

    /// The offered formats in words, for the log.
    pub fn describe(&self) -> String {
        self.decoders
            .iter()
            .map(|d| {
                if self.codecs_444.contains(&d.codec) {
                    format!("{} (4:2:0 and 4:4:4)", d.codec.label())
                } else if d.codec == Codec::H264 && self.h264_baseline {
                    let recovery = if self.h264_recovery {
                        ", with recovery frames"
                    } else {
                        ""
                    };
                    format!("{} (Constrained Baseline{recovery})", d.codec.label())
                } else if d.codec == Codec::H264 && self.h264_recovery {
                    format!("{} (with recovery frames)", d.codec.label())
                } else if d.backend == Backend::Software && self.backend != Backend::Software {
                    format!("{} (in software)", d.codec.label())
                } else {
                    d.codec.label().to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The decoder for the codec the host chose; the others are closed.
    pub fn take(self, codec: Codec) -> anyhow::Result<Decoder> {
        if let Some(d) = self.decoders.into_iter().find(|d| d.codec == codec) {
            return Ok(d);
        }
        // Only a host that ignored the offer gets here.
        Decoder::open(self.backend, codec, self.threads)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The probes that decide `Hello::h264_recovery`: each stream that
    /// lost nothing ends in the pictures it names, and so does the one a
    /// viewer that lost 14 frames gets, on FFmpeg's own decoder. Were they
    /// to disagree, every viewer would say it takes no H.264 recovery
    /// frame, and nothing would show it.
    #[test]
    fn the_recovery_probes_end_in_the_pictures_they_name() {
        // The claim is about FFmpeg's own decoder. Where FFmpeg decodes
        // H.264 through OpenH264 (Fedora's ffmpeg-free, as CI's image has),
        // pictures come out one late and the viewer says it takes no
        // recovery frame, which is the safe answer, not a broken probe.
        if crate::openh264::decodes_through_openh264() {
            eprintln!("skipped: H.264 decodes through OpenH264 here, not FFmpeg's own decoder");
            return;
        }
        let mut decoder = match Decoder::open(Backend::Software, Codec::H264, 1) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("skipped: no software H.264 decoder here: {e:#}");
                return;
            }
        };
        for probe in pace_client::recovery_probes() {
            assert_eq!(probe.whole.len(), 22);
            assert_eq!(
                decoder.last_pictures(&probe.whole).as_deref(),
                Some(&probe.pictures[..]),
                "{:x?}",
                decoder.last_pictures(&probe.whole)
            );
        }
        assert!(decoder.takes_h264_recovery());
    }
}
