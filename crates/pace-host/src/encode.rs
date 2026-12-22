//! Video encoders. One frame in, one frame out, no reordering.
//!
//! An encoder keeps the picture between frames: the caller uploads the
//! rectangle that changed, then encodes. On the GPU: NVENC (NVIDIA, on
//! Linux and Windows), VA-API (AMD and Intel on Linux), AMF (AMD on
//! Windows), Media Foundation's hardware transforms (Intel Quick Sync on
//! Windows, and the second way in to the other two there) and
//! VideoToolbox on a Mac. On the CPU: OpenH264 (H.264 4:2:0), with a
//! library Cisco distributed and no other (`crate::codec`).
//!
//! Which one a session gets is decided in one place for every platform,
//! `select`: the platform lists its candidates here (`candidates`), each
//! hardware candidate is tried with real frames before it is trusted, and
//! what fails is passed over with the reason, down to software.

#[cfg(windows)]
mod amf;
// The level tables serve AMF on Windows too; the header writers are
// VA-API's.
#[cfg(any(target_os = "linux", windows))]
#[cfg_attr(windows, allow(dead_code))]
mod bits;
#[cfg(windows)]
pub mod d3d;
#[cfg(target_os = "linux")]
pub mod dmabuf;
#[cfg(windows)]
mod mf;
// Used by AMF and Media Foundation, on Windows; tested everywhere.
#[cfg_attr(not(windows), allow(dead_code))]
mod ltr;
mod nal;
#[cfg(target_os = "linux")]
mod nvenc;
#[cfg(windows)]
mod nvenc_d3d;
mod openh264;
pub mod policy;
pub mod select;
pub mod shrink;
#[cfg(feature = "standin-av1")]
mod standin_av1;
#[cfg(target_os = "linux")]
mod vaapi;
#[cfg(target_os = "macos")]
mod videotoolbox;
mod yuv;

#[cfg(target_os = "linux")]
pub use nvenc::Nvenc;
#[cfg(windows)]
pub use nvenc_d3d::Nvenc;
pub use openh264::OpenH264;
pub use select::{Kind, Pick, Report};
#[cfg(target_os = "macos")]
pub use videotoolbox::VideoToolbox;

pub use pace_protocol::control::{Chroma, Codec, Format};
use std::ffi::{CStr, c_char};

/// The format every encoder makes and every viewer decodes.
pub const H264_420: Format = Format::new(Codec::H264, Chroma::Yuv420);
const HEVC_420: Format = Format::new(Codec::Hevc, Chroma::Yuv420);
const HEVC_444: Format = Format::new(Codec::Hevc, Chroma::Yuv444);
const AV1_420: Format = Format::new(Codec::Av1, Chroma::Yuv420);

/// The most any encoder is asked for, in kbit/s: its bits a second still
/// fit the signed 32 bits every encoder's settings take.
pub const MAX_KBPS: u32 = i32::MAX as u32 / 1000;

#[derive(Debug, Clone, Copy)]
pub struct EncoderConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub format: Format,
    /// Read by NVENC only.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub preset: PresetChoice,
    /// The size of the picture the encoder is handed (uploaded, or the
    /// capture's own on the GPU) when it is larger than `width` by
    /// `height`: the encoder scales it down first (`shrink`). `None` when
    /// the two are the same, as for the picture's own encoder on a Mac,
    /// whose capture scales.
    pub source: Option<(u32, u32)>,
    /// H.264 is made in Constrained Baseline: a viewer's decoder shows no
    /// other profile at once (`Hello::h264_baseline`). It costs bits (no
    /// CABAC, no 8x8 transform), so it is made only when asked for.
    /// OpenH264 makes nothing else, and the other codecs do not read it.
    pub h264_baseline: bool,
}

impl EncoderConfig {
    /// The source's size, when the encoder scales it down.
    pub fn scaled_from(&self) -> Option<(u32, u32)> {
        self.source.filter(|&s| s != (self.width, self.height))
    }

    /// Whether NVENC's rate control looks at each frame at full size
    /// before coding it, instead of at a quarter of it as its presets do.
    ///
    /// In 4:4:4 the quarter-size look misjudges what a frame will cost: on
    /// steady motion the encoder used 62% of its bitrate with frames from
    /// half their share to a third over it, where the full-size look uses
    /// 94 to 96% and keeps every frame within a sixth of its share
    /// (docs/performance.md, "Findings"). It costs
    /// encoding time by the pixel: 1.0 ms a frame at 1080p, 1.7 to 2.0 at
    /// 1440p and 3.8 at 4K on an RTX 3070, where 4K at 60 frames a second
    /// would no longer fit its 16.7 ms. So it is used up to 1440p at 60
    /// frames a second's worth of pixels, and larger or faster pictures
    /// keep the preset's look. 4:2:0 is held to its share either way.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn nvenc_full_first_pass(&self) -> bool {
        const MOST_PIXELS_A_SECOND: u64 = 2560 * 1440 * 60;
        self.format.chroma == Chroma::Yuv444
            && u64::from(self.width) * u64::from(self.height) * u64::from(self.fps)
                <= MOST_PIXELS_A_SECOND
    }
}

/// How long the hardware encoder may work on a frame: NVENC's presets, of
/// which P1 is the fastest and each one after it spends more GPU time for
/// a little fewer bits. The other hardware encoders follow P1 to P3 with
/// the nearest setting of their own (AMF's quality preset, Media
/// Foundation's quality against speed, VA-API's quality level,
/// VideoToolbox's speed hint) where the encoder takes one; `Auto` leaves
/// each of them as it is without the choice. The software encoder ignores
/// it.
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
pub enum PresetChoice {
    /// The fastest, P1 (`docs/performance.md` has the measurements).
    #[default]
    Auto,
    P1,
    P2,
    P3,
}

impl PresetChoice {
    /// NVENC's number for it.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn nvenc(self) -> u8 {
        match self {
            Self::Auto | Self::P1 => 1,
            Self::P2 => 2,
            Self::P3 => 3,
        }
    }
}

pub struct Encoded<'a> {
    /// Annex B bitstream, valid until the next call to `encode`. Empty if
    /// the encoder skipped the frame.
    pub data: &'a [u8],
    pub keyframe: bool,
    /// How coarsely the frame was coded, where the encoder says: its
    /// average quantizer, 0 (finest) to 51. A still picture encoded again
    /// gets finer each time, and this is how the session knows when it is
    /// sharp. `None` from encoders that do not report it.
    pub qp: Option<u8>,
    /// The encoder's own number for this frame, which
    /// [`Encoder::recover`] and [`Encoder::acknowledge`] take: one more
    /// for each frame it makes. 0 from encoders that cannot recover.
    pub token: u64,
    /// A recovery frame (`Encoder::recover`): neither it nor any frame
    /// after it refers to this encoder's frames from this token on.
    pub recovers_from: Option<u64>,
}

/// A rectangle of the screen, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

// Used by the Windows capture, and by its tests on every platform.
#[cfg_attr(not(windows), allow(dead_code))]
impl Rect {
    pub fn area(&self) -> u64 {
        self.width as u64 * self.height as u64
    }

    /// The smallest rectangle holding both.
    pub fn union(self, other: Rect) -> Rect {
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }
    }
}

/// Which encoder to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum EncoderChoice {
    /// The first GPU encoder that starts and passes its trial, software
    /// otherwise.
    #[default]
    Auto,
    /// NVIDIA's hardware encoder only.
    Nvenc,
    /// AMD's hardware encoder only, through AMF.
    #[cfg(windows)]
    Amf,
    /// Intel's hardware encoder only (Quick Sync), through Media
    /// Foundation.
    #[cfg(windows)]
    Qsv,
    /// Whichever GPU's Media Foundation encoder only.
    #[cfg(windows)]
    Mf,
    /// AMD's or Intel's hardware encoder only, through VA-API.
    #[cfg(target_os = "linux")]
    Vaapi,
    /// Apple's media engine only, through VideoToolbox.
    #[cfg(target_os = "macos")]
    Videotoolbox,
    /// OpenH264 on the CPU only.
    Software,
}

/// Which codec to stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum CodecChoice {
    /// The best for this viewer and this link (`policy`), and it may
    /// change during a session when the network changes a lot.
    #[default]
    Auto,
    /// H.264 only.
    H264,
    /// HEVC only: a viewer that cannot decode it is turned away.
    Hevc,
    /// AV1 only: a viewer that cannot decode it, or a host whose GPU cannot
    /// encode it, ends the session with the reason.
    Av1,
}

impl CodecChoice {
    pub fn only(self) -> Option<Codec> {
        match self {
            Self::Auto => None,
            Self::H264 => Some(Codec::H264),
            Self::Hevc => Some(Codec::Hevc),
            Self::Av1 => Some(Codec::Av1),
        }
    }
}

/// Which chroma sampling the host prefers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum ChromaChoice {
    /// 4:4:4 while the link has bits to spare and both ends do it in
    /// hardware, 4:2:0 otherwise (`policy`).
    #[default]
    Auto,
    /// One color sample per 2x2 pixels: fewer bits for the same picture.
    #[value(name = "420")]
    Yuv420,
    /// One color sample per pixel, for sharp colored text, when both the
    /// encoder and the viewer's decoder can; 4:2:0 otherwise.
    #[value(name = "444")]
    Yuv444,
}

/// The most pixels of a picture whose HEVC a Mac's encoder makes with 16
/// reference pictures: a quarter of what its level allows (H.265 A.4.2). A
/// larger one has 6 or 12.
pub const SIXTEEN_REFERENCES: u64 = 2_228_224;

/// Whether H.264 goes ahead of whatever the link would choose. A Mac's
/// encoder makes HEVC of up to [`SIXTEEN_REFERENCES`] that NVIDIA's Vulkan
/// decoder on the Linux viewer shows wrong from the seventeenth frame on,
/// with pieces of old pictures or all green (it decodes in software and
/// through CUDA; the encoder takes no lower count). A viewer that decodes
/// so leaves `Hello::scaled_hevc` false, and is sent H.264 at those sizes,
/// which encodes as fast, unless `--codec` says otherwise. So is one the
/// picture is scaled for, whatever its size.
/// Every other viewer (phones, Macs, other decoders) keeps its own order,
/// and with it HEVC's better picture for the bits on a slow link. At full
/// Retina size it is the other way round (HEVC shows, H.264 showed
/// nothing), so the viewer's order stands. See docs/macos.md.
pub fn h264_first(codec: CodecChoice, scaled: bool, pixels: u64, scaled_hevc: bool) -> bool {
    cfg!(target_os = "macos")
        && (scaled || pixels <= SIXTEEN_REFERENCES)
        && !scaled_hevc
        && codec == CodecChoice::Auto
}

/// How an encoder gets the capture's picture.
#[derive(Clone, Default)]
pub enum Link {
    /// Pixels come by `upload`, from system memory.
    #[default]
    None,
    /// The capture keeps its picture of the screen in a texture on this
    /// Direct3D device, and an encoder on the same GPU reads it there:
    /// the picture never leaves the GPU.
    #[cfg(windows)]
    Gpu(d3d::Shared),
    /// The capture is in a helper process (the Windows service's), and
    /// GPU encoders run there beside it, so only encoded frames cross to
    /// this process.
    #[cfg(windows)]
    Helper(std::sync::Arc<crate::windows::remote::EncoderLink>),
    /// The capture's frames are IOSurfaces that VideoToolbox encodes as
    /// they are, scaled to its size on the media engine where they are
    /// larger: nothing is copied (a Mac's one display).
    #[cfg(target_os = "macos")]
    Surface(std::sync::Arc<crate::macos::capture::Surface>),
    /// The capture keeps its picture on the GPU as a Wayland screencast's
    /// DMA-BUFs, and an encoder on that GPU copies what changed there.
    #[cfg(target_os = "linux")]
    Dmabuf {
        slot: std::sync::Arc<dmabuf::Slot>,
        /// The encoder is opened on another thread than the capture's
        /// ([`Link::beside`]).
        beside: bool,
    },
}

impl Link {
    /// The same for an encoder opened on another thread while the capture
    /// and the encoder in use go on: it becomes the capture thread's with
    /// [`Encoder::attach`]. `None` where an encoder can only be opened by
    /// the thread that captures.
    pub fn beside(self) -> Option<Self> {
        match self {
            // The one pipe to the capture's helper carries the frames too,
            // and the helper opens it there ([`Encoder::open_in_helper`]).
            #[cfg(windows)]
            Self::Helper(_) => None,
            #[cfg(target_os = "linux")]
            Self::Dmabuf { slot, .. } => Some(Self::Dmabuf { slot, beside: true }),
            // Pixels are uploaded by whoever holds the encoder; a Mac's
            // surfaces and a Direct3D device have locks of their own.
            #[allow(unreachable_patterns, reason = "the last where nothing else is")]
            other => Some(other),
        }
    }
}

/// The DMA-BUF layouts a screen kept on the GPU may come in, for a DRM
/// format, so a GPU encoder here reads it there: those NVIDIA's GPU
/// imports, else linear, for VA-API on an AMD or Intel GPU. Empty when no
/// encoder here reads one (the capture then hands over pixels in memory).
#[cfg(target_os = "linux")]
pub fn dmabuf_modifiers(fourcc: u32) -> Vec<u64> {
    let nvidia = nvenc::dmabuf_modifiers(fourcc);
    if !nvidia.is_empty() {
        return nvidia;
    }
    vaapi::dmabuf_modifiers(fourcc)
}

/// PCI vendor numbers, which is how a GPU's maker is told.
#[cfg(any(windows, target_os = "linux"))]
pub mod vendor {
    pub const NVIDIA: u32 = 0x10de;
    pub const AMD: u32 = 0x1002;
    pub const INTEL: u32 = 0x8086;
}

/// The most pixels an encoder on the CPU is opened for. A GPU's encoder
/// takes a viewer's whole screen; OpenH264 does not, on any computer
/// measured. On an i5-12600K with full-screen motion, capture to
/// bitstream: a 4K frame takes 28 ms on every core and 37 on four slow
/// ones, where a frame has 16.7 ms at 60 a second; a 1080p frame takes 5.0
/// ms on every core and 8.2 to 9.3 on two to four slow ones; a 720p frame
/// 1.7 to 3.7. So the size has a ceiling, known before the first frame: a
/// 1080p picture's pixels, or a 720p one's on four processors or fewer.
/// The frame rate has none: what the computer makes of the rate asked,
/// beside whatever else it is doing, is measured as it goes
/// (`crate::rate::host`). `None` for a GPU's encoder.
pub fn software_pixels(pick: &Pick) -> Option<u64> {
    (!pick.kind.hardware()).then(|| {
        match std::thread::available_parallelism().map_or(1, |n| n.get()) {
            ..=4 => 1280 * 720,
            _ => 1920 * 1080,
        }
    })
}

/// The candidates for `choice` on this computer, in the order they are
/// tried: GPU encoders, then software.
pub fn candidates(choice: EncoderChoice, link: &Link) -> Vec<Pick> {
    let mut picks = hardware_candidates(choice, link);
    if matches!(choice, EncoderChoice::Auto | EncoderChoice::Software) {
        picks.push(Pick::new(Kind::Software));
    }
    picks
}

#[cfg(target_os = "linux")]
fn hardware_candidates(choice: EncoderChoice, _: &Link) -> Vec<Pick> {
    let mut picks = Vec::new();
    #[cfg(feature = "standin-av1")]
    if choice == EncoderChoice::Auto && standin_av1::asked() {
        picks.push(Pick::new(Kind::StandInAv1));
    }
    if matches!(choice, EncoderChoice::Auto | EncoderChoice::Nvenc) {
        picks.push(Pick {
            kind: Kind::Nvenc,
            device: nvidia_device(),
        });
    }
    if matches!(choice, EncoderChoice::Auto | EncoderChoice::Vaapi) {
        // NVIDIA's VA-API driver only decodes, so its GPUs are left to
        // NVENC unless VA-API was asked for by name.
        let every = choice == EncoderChoice::Vaapi;
        picks.extend(
            vaapi::devices()
                .into_iter()
                .filter(|d| every || d.vendor != vendor::NVIDIA)
                .map(|device| Pick {
                    kind: Kind::Vaapi,
                    device,
                }),
        );
    }
    picks
}

/// The NVIDIA driver loaded in the kernel and the one installed beside it,
/// when they differ: after an update the new libraries cannot drive the old
/// module until the computer restarts, and NVENC refuses every session.
#[cfg(target_os = "linux")]
pub(crate) fn nvidia_driver_mismatch() -> Option<(String, String)> {
    let loaded = nvidia_device().driver;
    if loaded.is_empty() {
        return None;
    }
    let installed = [
        "/usr/lib64",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
        "/usr/lib",
    ]
    .iter()
    .find_map(|dir| std::fs::canonicalize(format!("{dir}/libnvidia-encode.so.1")).ok())
    .and_then(|path| {
        path.file_name()?
            .to_str()?
            .strip_prefix("libnvidia-encode.so.")
            .map(str::to_owned)
    })?;
    (installed != loaded).then_some((loaded, installed))
}

/// The NVIDIA GPU and its driver's version, as the driver itself says
/// (`/proc/driver/nvidia`), for reports. Empty where there is none.
#[cfg(target_os = "linux")]
fn nvidia_device() -> select::Device {
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    // "NVRM version: NVIDIA UNIX ... Kernel Module  570.86.16  Release ...".
    let driver = read("/proc/driver/nvidia/version")
        .lines()
        .next()
        .and_then(|line| {
            line.split_whitespace()
                .find(|word| word.contains('.') && word.starts_with(|c: char| c.is_ascii_digit()))
                .map(str::to_owned)
        })
        .unwrap_or_default();
    let name = std::fs::read_dir("/proc/driver/nvidia/gpus")
        .into_iter()
        .flatten()
        .flatten()
        .find_map(|gpu| {
            read(&gpu.path().join("information").to_string_lossy())
                .lines()
                .find_map(|line| line.strip_prefix("Model:").map(|m| m.trim().to_owned()))
        })
        .unwrap_or_default();
    select::Device {
        id: 0,
        name,
        vendor: vendor::NVIDIA,
        driver,
    }
}

/// On Windows each GPU has its maker's own way in, and Media Foundation's
/// transform behind it. The GPU that shows the screen comes first: its
/// encoder reads the picture where Desktop Duplication left it. On a
/// laptop with two GPUs that is usually the built-in one, and the other
/// follows, fed from system memory.
#[cfg(windows)]
fn hardware_candidates(choice: EncoderChoice, link: &Link) -> Vec<Pick> {
    use EncoderChoice as C;
    let screen = match link {
        Link::Gpu(shared) => Some(shared.luid),
        Link::Helper(helper) => helper.gpu,
        Link::None => None,
    };
    let mut adapters = d3d::adapters();
    adapters.sort_by_key(|a| Some(a.id) != screen);
    let mut picks = Vec::new();
    for device in adapters {
        let mut add = |kind, wanted: bool| {
            if wanted {
                picks.push(Pick {
                    kind,
                    device: device.clone(),
                });
            }
        };
        match device.vendor {
            vendor::NVIDIA => {
                add(Kind::Nvenc, matches!(choice, C::Auto | C::Nvenc));
                add(Kind::MediaFoundation, matches!(choice, C::Auto | C::Mf));
            }
            vendor::AMD => {
                add(Kind::Amf, matches!(choice, C::Auto | C::Amf));
                add(Kind::MediaFoundation, matches!(choice, C::Auto | C::Mf));
            }
            vendor::INTEL => {
                add(Kind::QuickSync, matches!(choice, C::Auto | C::Qsv | C::Mf));
            }
            _ => add(Kind::MediaFoundation, matches!(choice, C::Auto | C::Mf)),
        }
    }
    // Microsoft's own H.264 encoder, on the CPU: only when asked for, to
    // run the Media Foundation path where there is no GPU encoder
    // (docs/development.md).
    if choice == C::Mf && mf::software_allowed() {
        picks.push(Pick::new(Kind::MediaFoundationSoftware));
    }
    picks
}

#[cfg(target_os = "macos")]
fn hardware_candidates(choice: EncoderChoice, _: &Link) -> Vec<Pick> {
    if matches!(choice, EncoderChoice::Auto | EncoderChoice::Videotoolbox) {
        vec![Pick::new(Kind::VideoToolbox)]
    } else {
        Vec::new()
    }
}

/// Whether a candidate makes a format at all, as far as can be said
/// without opening it, and why not when it does not: the reason goes in
/// the session's log, so that a host encoding in software says what kept
/// its GPU out. On Windows the answer is what that kind of GPU can make,
/// and opening it settles the rest; elsewhere the hardware is asked once.
pub(crate) fn supports(pick: &Pick, format: Format) -> Result<(), String> {
    let among = |formats: &[Format]| {
        if formats.contains(&format) {
            Ok(())
        } else {
            Err(format!("it does not make {format}"))
        }
    };
    match pick.kind {
        Kind::Software | Kind::MediaFoundationSoftware => among(&[H264_420]),
        #[cfg(feature = "standin-av1")]
        Kind::StandInAv1 => among(&[AV1_420]),
        #[cfg(target_os = "linux")]
        Kind::Nvenc => among(&nvenc_formats()?),
        #[cfg(target_os = "linux")]
        Kind::Vaapi => vaapi::supports(&pick.device, format),
        #[cfg(target_os = "macos")]
        Kind::VideoToolbox => among(&videotoolbox_formats()),
        #[cfg(windows)]
        Kind::Nvenc => among(&[AV1_420, H264_420, HEVC_420, HEVC_444]),
        // Intel's Quick Sync makes HEVC 4:4:4 from Ice Lake on; opening the
        // transform tells an older one. AMD's encoders make 4:2:0 only.
        #[cfg(windows)]
        Kind::QuickSync => among(&[AV1_420, H264_420, HEVC_420, HEVC_444]),
        #[cfg(windows)]
        Kind::Amf | Kind::MediaFoundation => among(&[AV1_420, H264_420, HEVC_420]),
        #[allow(unreachable_patterns)]
        other => Err(format!("{} is not built for this system", other.label())),
    }
}

pub(crate) fn makes(pick: &Pick, format: Format) -> bool {
    supports(pick, format).is_ok()
}

/// Whether a candidate's way of making a format has never run on any
/// hardware, in a way a trial cannot catch: HEVC through VA-API, whose
/// headers this program writes for the driver. If they and the hardware
/// disagreed, the stream would still be well formed and decode as garbage.
/// Such a format is offered only when the owner asks for the codec by
/// name (`codec hevc`), until someone with the hardware has seen it work
/// (docs/verification.md).
fn unseen(pick: &Pick, format: Format) -> bool {
    pick.kind == Kind::Vaapi && matches!(format.codec, Codec::Hevc | Codec::Av1)
}

/// What `choice` can encode on this machine, best first: every format a
/// candidate makes that has not failed lately. `asked` is the codec the
/// owner named, if any. Software's H.264 is listed whether or not Cisco's
/// library is here, so a viewer is told what to install rather than that
/// there is no codec in common.
pub fn formats(choice: EncoderChoice, link: &Link, asked: CodecChoice) -> Vec<Format> {
    formats_of(&candidates(choice, link), choice, asked)
}

/// Of [`formats`], those a GPU or media engine makes.
pub fn hardware_formats(choice: EncoderChoice, link: &Link, asked: CodecChoice) -> Vec<Format> {
    let picks: Vec<Pick> = candidates(choice, link)
        .into_iter()
        .filter(|pick| pick.kind.hardware())
        .collect();
    formats_of(&picks, choice, asked)
}

fn formats_of(picks: &[Pick], choice: EncoderChoice, asked: CodecChoice) -> Vec<Format> {
    let explicit = choice != EncoderChoice::Auto;
    [AV1_420, HEVC_444, HEVC_420, H264_420]
        .into_iter()
        .filter(|&format| {
            picks.iter().any(|pick| {
                makes(pick, format)
                    && (asked.only() == Some(format.codec) || !unseen(pick, format))
                    && (explicit || !pick.kind.tried() || select::failed(pick, format).is_none())
            })
        })
        .collect()
}

/// What NVENC encodes here, or why it cannot be asked.
#[cfg(target_os = "linux")]
fn nvenc_formats() -> Result<Vec<Format>, String> {
    use std::sync::Mutex;
    // Only an answer is remembered: NVENC may refuse a session now (too
    // many open) and work for the next viewer.
    static KNOWN: Mutex<Option<Vec<Format>>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(formats) = &*known {
        return Ok(formats.clone());
    }
    match nvenc::formats() {
        Ok(formats) => {
            tracing::debug!("NVENC encodes {formats:?}");
            *known = Some(formats.clone());
            Ok(formats)
        }
        Err(e) => {
            tracing::debug!("NVENC is not available: {e:#}");
            Err(format!("{e:#}"))
        }
    }
}

/// What the media engine encodes, asked once per process.
#[cfg(target_os = "macos")]
fn videotoolbox_formats() -> Vec<Format> {
    static KNOWN: std::sync::OnceLock<Vec<Format>> = std::sync::OnceLock::new();
    KNOWN
        .get_or_init(|| {
            let formats = videotoolbox::formats();
            tracing::debug!("VideoToolbox encodes {formats:?}");
            formats
        })
        .clone()
}

/// What to do for a hardware encoder on this computer: a restart, when an
/// updated NVIDIA driver is not yet loaded, or else [`HARDWARE_HINT`].
pub fn hardware_hint() -> String {
    #[cfg(target_os = "linux")]
    if let Some((loaded, installed)) = nvidia_driver_mismatch() {
        return format!(
            "Restart the computer: the NVIDIA driver was updated to {installed}, but \
             {loaded} is still loaded, and NVENC will not start until the new one is."
        );
    }
    HARDWARE_HINT.to_owned()
}

/// What to install for a hardware encoder.
pub const HARDWARE_HINT: &str = if cfg!(target_os = "linux") {
    "On a machine with an NVIDIA GPU, install the NVIDIA driver, 530 or newer. With AMD or \
     Intel graphics, install the VA-API driver that encodes H.264 (Mesa's for AMD, with the \
     codecs your distribution may ship apart, such as mesa-va-drivers-freeworld on Fedora; \
     intel-media-driver for Intel) and check with `vainfo` that it lists an encoding \
     entrypoint (VAEntrypointEncSlice or VAEntrypointEncSliceLP)."
} else if cfg!(windows) {
    "Install the current graphics driver from NVIDIA, AMD or Intel: NVENC needs NVIDIA's 531.61 \
     or newer. `pace doctor` lists each GPU encoder it found and why one was passed \
     over."
} else if cfg!(target_os = "macos") {
    "Every Mac with Apple silicon, and Intel Macs from 2017 on, encode H.264 and HEVC \
     in hardware. If it will not start, another program may be using every encoder \
     session; quit screen recorders and video calls and try again."
} else {
    "Hardware encoding is not supported on this platform yet."
};

/// What to do for a software encoder: the one action that gets Cisco's
/// OpenH264, then the system's own package of it where there is one.
pub fn software_hint() -> String {
    let get = crate::codec::how_to_get();
    match crate::codec::other_ways() {
        Some(other) => format!("{get} {other}"),
        None => get,
    }
}

/// One GPU encoder found on this computer, and how each format it might
/// make fared when it was tried just now.
pub struct Found {
    pub pick: Pick,
    /// What the driver says of itself and of what it encodes, where it is
    /// asked (VA-API).
    pub note: Option<String>,
    pub formats: Vec<(Format, Result<select::Trial, String>)>,
}

impl Found {
    /// The formats that passed their trial, best first.
    pub fn working(&self) -> Vec<Format> {
        self.formats
            .iter()
            .filter(|(_, tried)| tried.is_ok())
            .map(|(format, _)| *format)
            .collect()
    }

    /// One line: the encoder, then each format and how it fared.
    pub fn words(&self) -> String {
        let formats: Vec<String> = self
            .formats
            .iter()
            .map(|(format, tried)| match tried {
                Ok(t) => format!(
                    "{format} ok (first frame {:.0} ms, then {:.1} ms)",
                    t.open_ms + t.first_frame_ms,
                    t.frame_ms
                ),
                Err(why) => format!("{format} passed over ({why})"),
            })
            .collect();
        let note = self
            .note
            .as_ref()
            .map_or(String::new(), |n| format!(" [{n}]"));
        format!("{}{note}: {}", self.pick.name(), formats.join("; "))
    }
}

/// Every GPU encoder this computer might have, each tried now with every
/// format it might make, at a small size: what `doctor` lists and `bench`
/// heads its report with. Nothing is skipped for having failed earlier,
/// and nothing is remembered as failed beyond this process.
pub fn survey(link: &Link) -> Vec<Found> {
    let config = |format| EncoderConfig {
        width: 1280,
        height: 720,
        fps: 60,
        bitrate_kbps: 4000,
        format,
        preset: PresetChoice::default(),
        source: None,
        h264_baseline: false,
    };
    hardware_candidates(EncoderChoice::Auto, link)
        .into_iter()
        .map(|pick| {
            let mut formats: Vec<Format> = [AV1_420, HEVC_444, HEVC_420, H264_420]
                .into_iter()
                .filter(|&format| makes(&pick, format))
                .collect();
            // One that makes nothing still says why when it is asked.
            if formats.is_empty() {
                formats.push(H264_420);
            }
            let formats = formats
                .into_iter()
                .map(|format| {
                    let tried = select::open_one(&pick, config(format), link, select::Mode::Afresh)
                        .map(|(_, trial)| trial)
                        .map_err(|e| format!("{e:#}"));
                    (format, tried)
                })
                .collect();
            Found {
                note: note_for(&pick),
                pick,
                formats,
            }
        })
        .collect()
}

/// Whether a second encoder of `pick` opens while a first is open: what
/// the low rung needs (`crate::picture::rungs`), and what a GPU whose
/// driver has no encode session left refuses. Both are opened at small
/// sizes with no trial, and closed again. For `doctor`.
pub fn two_at_once(pick: &Pick, format: Format, link: &Link) -> Result<(), String> {
    let config = EncoderConfig {
        width: 1280,
        height: 720,
        fps: 60,
        bitrate_kbps: 4000,
        format,
        preset: PresetChoice::default(),
        source: None,
        h264_baseline: false,
    };
    let first = open_pick(pick, config, link).map_err(|e| format!("{e:#}"))?;
    let second = open_pick(
        pick,
        EncoderConfig {
            width: 640,
            height: 360,
            bitrate_kbps: 1000,
            ..config
        },
        link,
    );
    drop(first);
    second.map(drop).map_err(|e| format!("{e:#}"))
}

#[cfg(target_os = "linux")]
fn note_for(pick: &Pick) -> Option<String> {
    match (pick.kind, &*vaapi::probe(&pick.device)) {
        (Kind::Vaapi, Ok(probe)) => Some(format!("{}: {}", probe.driver, probe.words())),
        _ => None,
    }
}

#[cfg(not(target_os = "linux"))]
fn note_for(_: &Pick) -> Option<String> {
    None
}

/// Why `survey` found nothing, where that can happen: the display
/// adapters this computer has, none of which has a hardware encoder.
pub fn none_found() -> String {
    #[cfg(windows)]
    {
        let all = d3d::adapter_names();
        format!(
            "no GPU with a hardware encoder was found (display adapters: {})",
            if all.is_empty() {
                "none".to_owned()
            } else {
                all.join(", ")
            }
        )
    }
    #[cfg(not(windows))]
    {
        "no GPU encoder was found".to_owned()
    }
}

/// Why the encoder the owner named makes nothing on this computer, for the
/// viewer that is turned away and for the log: nothing stands in for a
/// named encoder, so the person has to be told which one it is, why it is
/// not here and how to let the host choose again. `None` when the host
/// chooses for itself, or the named encoder is here.
pub fn makes_nothing(choice: EncoderChoice, link: &Link) -> Option<String> {
    use clap::ValueEnum;
    if choice == EncoderChoice::Auto {
        return None;
    }
    let picks = candidates(choice, link);
    let whys: Vec<String> = picks
        .iter()
        .filter_map(|pick| {
            supports(pick, H264_420)
                .err()
                .map(|why| format!("{}: {why}", pick.name()))
        })
        .collect();
    if whys.len() < picks.len() {
        return None;
    }
    let why = if !whys.is_empty() {
        whys.join("; ")
    } else if cfg!(windows) {
        // "No GPU with a hardware encoder" would be wrong of a computer
        // whose GPU is another maker's.
        none_found().replacen("with a hardware encoder", "of its kind", 1)
    } else if cfg!(target_os = "linux") {
        "no GPU for it was found (no render node in /dev/dri)".to_owned()
    } else {
        none_found()
    };
    let name = choice
        .to_possible_value()
        .map(|v| v.get_name().to_owned())
        .unwrap_or_default();
    // The way through comes before the reason: a viewer shows the start
    // of a long refusal, and a driver's reason can be long.
    Some(format!(
        "this host is set to encode with `{name}` and nothing else, which this computer cannot \
         do. On the host, `pace share set encoder auto` lets it choose again. Why: {why}"
    ))
}

/// An encoder that was chosen: which candidate it is, and what was tried
/// on the way to it.
pub struct Opened {
    pub encoder: Encoder,
    pub pick: Pick,
    pub report: Report,
}

/// Chooses and opens an encoder for `config.format`: the first candidate
/// of `choice` that starts and, if it is a GPU's, passes its trial.
pub fn open(
    choice: EncoderChoice,
    config: EncoderConfig,
    link: &Link,
    mode: select::Mode,
) -> Result<Opened, (anyhow::Error, Report)> {
    let picks = candidates(choice, link);
    let explicit = choice != EncoderChoice::Auto;
    let (encoder, report) = select::open(&picks, config, link, mode, explicit);
    if let Some(encoder) = encoder {
        let pick = report
            .attempts
            .last()
            .map(|a| a.pick.clone())
            .expect("the encoder in use is the last attempt");
        return Ok(Opened {
            encoder,
            pick,
            report,
        });
    }
    let software = report
        .attempts
        .iter()
        .find(|a| a.pick.kind == Kind::Software)
        .map(|a| match &a.outcome {
            select::Outcome::Passed(why) => why.clone(),
            other => format!("{other:?}"),
        });
    let hardware = Report {
        attempts: report
            .attempts
            .iter()
            .filter(|a| a.pick.kind != Kind::Software)
            .cloned()
            .collect(),
    };
    let hardware = if hardware.attempts.is_empty() {
        format!("no GPU encoder that makes {} was found", config.format)
    } else {
        hardware.reasons()
    };
    let error = match software {
        // The way through comes first: a viewer shows only the start of a
        // long refusal, and the person reading it needs what to do before
        // why.
        Some(software) => anyhow::anyhow!(
            "the host has no video encoder it can use. On the host, run `pace share openh264 \
             install`, or choose Get OpenH264 From Cisco in the app under This Computer. Why: \
             {software}. {} A GPU encoder would need no OpenH264, and none here would start \
             either ({hardware}): {}",
            software_hint(),
            hardware_hint()
        ),
        None => anyhow::anyhow!("cannot start the hardware encoder: {hardware}"),
    };
    Err((error, report))
}

/// An encoder opened ahead of a change, beside the one in use.
pub struct OpenedAhead {
    pub encoder: Encoder,
    pub pick: Pick,
    pub report: Report,
    /// A keyframe of a black picture in the very stream the encoder is to
    /// make, for the viewers' decoders to start on; empty when there is
    /// none.
    pub start: Vec<u8>,
}

/// Opens the first of `picks` that makes `config.format` and passes its
/// trial, on a thread that is not the capture's, and makes the blank
/// keyframe. `link` is the capture's, as [`Link::beside`] makes it. The
/// encoder is the capture thread's from [`Encoder::attach`] on.
pub fn ahead(
    picks: &[Pick],
    explicit: bool,
    config: EncoderConfig,
    link: &Link,
) -> anyhow::Result<OpenedAhead> {
    let (encoder, report) = select::open(picks, config, link, select::Mode::Beside, explicit);
    let (Some(mut encoder), Some(pick)) = (encoder, report.attempts.last().map(|a| a.pick.clone()))
    else {
        anyhow::bail!("{}", report.reasons());
    };
    let start = blank(&mut encoder, &pick, config).unwrap_or_else(|e| {
        tracing::debug!("no blank keyframe for the viewers' decoders: {e:#}");
        Vec::new()
    });
    encoder.rest();
    Ok(OpenedAhead {
        encoder,
        pick,
        report,
        start,
    })
}

/// A keyframe of a black picture as `encoder` makes it. One that reads the
/// screen where the capture keeps it has the screen in it, which not every
/// viewer may see (a guest): another, opened the same but handed pixels,
/// makes it then.
fn blank(encoder: &mut Encoder, pick: &Pick, config: EncoderConfig) -> anyhow::Result<Vec<u8>> {
    if encoder.direct() {
        let mut apart = open_pick(pick, config, &Link::None)?;
        return blank(&mut apart, pick, config);
    }
    let (width, height) = config
        .scaled_from()
        .unwrap_or((config.width, config.height));
    let stride = width as usize * 4;
    let whole = Rect {
        x: 0,
        y: 0,
        width,
        height,
    };
    encoder.upload(&vec![0; stride * height as usize], stride, whole)?;
    // At the stream's own bitrate: an encoder may choose the stream's level
    // by it, which its parameter sets say. A black picture takes a few
    // hundred bytes whatever the bitrate.
    let made = encoder.encode(true)?;
    Ok(
        if made.keyframe && made.data.len() <= pace_protocol::control::Upcoming::START_MOST {
            made.data.to_vec()
        } else {
            Vec::new()
        },
    )
}

/// Opens one candidate, with no trial. `select` calls it.
pub(crate) fn open_pick(
    pick: &Pick,
    mut config: EncoderConfig,
    link: &Link,
) -> anyhow::Result<Encoder> {
    config.bitrate_kbps = config.bitrate_kbps.min(MAX_KBPS);
    // Every encoder scales only down, and none takes a side under 16.
    if let Some(source) = config.scaled_from() {
        anyhow::ensure!(
            config.width <= source.0 && config.height <= source.1,
            "a {}x{} screen cannot be encoded at {}x{}: the picture is only ever scaled down",
            source.0,
            source.1,
            config.width,
            config.height
        );
    }
    anyhow::ensure!(
        config.width >= crate::platform::MIN_SIDE && config.height >= crate::platform::MIN_SIDE,
        "a {}x{} picture is too small to encode",
        config.width,
        config.height
    );
    // In the Windows service the GPU's encoders run beside the capture, in
    // its helper.
    #[cfg(windows)]
    if let Link::Helper(helper) = link
        && pick.kind.tried()
    {
        return crate::windows::remote::RemoteEncoder::open(helper, pick, config)
            .map(|e| Encoder::Helper(Box::new(e)));
    }
    match pick.kind {
        Kind::Software => OpenH264::open(config)
            .map(|e| Encoder::Software(Box::new(e)))
            .map_err(|e| e.context("cannot start the software encoder")),
        #[cfg(feature = "standin-av1")]
        Kind::StandInAv1 => {
            standin_av1::StandInAv1::open(config).map(|e| Encoder::StandInAv1(Box::new(e)))
        }
        #[cfg(target_os = "linux")]
        Kind::Nvenc => Nvenc::open(config, link).map(Encoder::Nvenc),
        #[cfg(target_os = "linux")]
        Kind::Vaapi => {
            vaapi::Vaapi::open(&pick.device, config, link).map(|e| Encoder::Vaapi(Box::new(e)))
        }
        #[cfg(windows)]
        Kind::Nvenc => Nvenc::open(pick, config, link).map(|e| Encoder::Nvenc(Box::new(e))),
        #[cfg(windows)]
        Kind::Amf => amf::Amf::open(pick, config, link).map(|e| Encoder::Amf(Box::new(e))),
        #[cfg(windows)]
        Kind::QuickSync | Kind::MediaFoundation | Kind::MediaFoundationSoftware => {
            mf::MediaFoundation::open(pick, config, link).map(|e| Encoder::Mf(Box::new(e)))
        }
        #[cfg(target_os = "macos")]
        Kind::VideoToolbox => {
            VideoToolbox::open(config, true, link).map(|e| Encoder::VideoToolbox(Box::new(e)))
        }
        #[allow(unreachable_patterns)]
        other => anyhow::bail!("{} is not built for this system", other.label()),
    }
}

/// An open encoder. A plain enum: each call is one predictable branch.
pub enum Encoder {
    #[cfg(target_os = "linux")]
    Nvenc(Nvenc),
    #[cfg(target_os = "linux")]
    Vaapi(Box<vaapi::Vaapi>),
    #[cfg(windows)]
    Nvenc(Box<Nvenc>),
    #[cfg(windows)]
    Amf(Box<amf::Amf>),
    #[cfg(windows)]
    Mf(Box<mf::MediaFoundation>),
    /// A GPU encoder in the capture's helper process.
    #[cfg(windows)]
    Helper(Box<crate::windows::remote::RemoteEncoder>),
    #[cfg(target_os = "macos")]
    VideoToolbox(Box<VideoToolbox>),
    /// Only in a test build (`standin_av1`).
    #[cfg(feature = "standin-av1")]
    StandInAv1(Box<standin_av1::StandInAv1>),
    Software(Box<OpenH264>),
}

/// Runs the same expression on whichever encoder this is.
macro_rules! each {
    ($self:expr, $e:ident => $call:expr) => {
        match $self {
            #[cfg(target_os = "linux")]
            Encoder::Nvenc($e) => $call,
            #[cfg(target_os = "linux")]
            Encoder::Vaapi($e) => $call,
            #[cfg(windows)]
            Encoder::Nvenc($e) => $call,
            #[cfg(windows)]
            Encoder::Amf($e) => $call,
            #[cfg(windows)]
            Encoder::Mf($e) => $call,
            #[cfg(windows)]
            Encoder::Helper($e) => $call,
            #[cfg(target_os = "macos")]
            Encoder::VideoToolbox($e) => $call,
            #[cfg(feature = "standin-av1")]
            Encoder::StandInAv1($e) => $call,
            Encoder::Software($e) => $call,
        }
    };
}

impl Encoder {
    /// The encoder in a few words, for logs, the viewer and `doctor`.
    pub fn describe(&self) -> String {
        match self {
            Self::Software(e) => format!("software, {}", e.describe()),
            other => each!(other, e => e.describe()),
        }
    }

    /// The codec and chroma sampling this encoder makes.
    pub fn format(&self) -> Format {
        each!(self, e => e.format())
    }

    /// Whether this encoder reads the capture's picture where the capture
    /// keeps it (`Link::Gpu`, `Link::Helper`), so nothing is uploaded: the
    /// capture is told, and its grabs then carry no pixels.
    pub fn direct(&self) -> bool {
        match self {
            #[cfg(any(windows, target_os = "linux"))]
            Self::Nvenc(e) => e.direct(),
            #[cfg(target_os = "linux")]
            Self::Vaapi(e) => e.direct(),
            #[cfg(windows)]
            Self::Amf(e) => e.direct(),
            #[cfg(windows)]
            Self::Mf(e) => e.direct(),
            #[cfg(windows)]
            Self::Helper(_) => true,
            #[cfg(target_os = "macos")]
            Self::VideoToolbox(e) => e.direct(),
            _ => false,
        }
    }

    /// Lets go of what the encoder keeps on the calling thread from one
    /// frame to the next (NVENC reading DMA-BUFs: its OpenGL context),
    /// before it is handed to another thread: the one that opens the
    /// picture's first encoder is not the one that encodes.
    pub fn rest(&mut self) {
        #[cfg(target_os = "linux")]
        if let Self::Nvenc(e) = self {
            e.rest();
        }
    }

    /// The calling thread, the capture's, has this encoder from here on:
    /// for one opened beside it (`Link::beside`), before its first frame.
    /// The first picture it is handed must be whole.
    pub fn attach(&mut self) {
        match self {
            #[cfg(target_os = "linux")]
            Self::Nvenc(e) => e.attach(),
            #[cfg(target_os = "linux")]
            Self::Vaapi(e) => e.attach(),
            #[cfg(windows)]
            Self::Helper(e) => e.attach(),
            _ => {}
        }
    }

    /// Reads the frames of the capture's stream as it is now (`link`): a
    /// Mac's capture of a still screen starts another at a new size, after
    /// an encoder for that size was opened beside.
    #[cfg(target_os = "macos")]
    pub fn follow(&mut self, link: &Link) {
        if let Self::VideoToolbox(e) = self {
            e.follow(link);
        }
    }

    /// Another encoder has taken this one's place where that closes it (in
    /// the Windows service's helper).
    pub fn replaced(&mut self) {
        #[cfg(windows)]
        if let Self::Helper(e) = self {
            e.replaced();
        }
    }

    /// Whether only the capture's thread may close it: it is closed
    /// through the pipe that thread reads.
    pub fn closes_here(&self) -> bool {
        #[cfg(windows)]
        let here = matches!(self, Self::Helper(_));
        #[cfg(not(windows))]
        let here = false;
        here
    }

    /// Lets go of the capture's memory (`pin_source`), so the encoder may
    /// be closed after that memory goes, or beside another that locks it.
    pub fn unpin(&mut self) {
        #[cfg(target_os = "linux")]
        if let Self::Nvenc(e) = self {
            e.unpin();
        }
    }

    /// Whether the picture goes from capture to this encoder without
    /// leaving the GPU, for the log. An encoder in the capture helper is
    /// always `direct` (nothing is uploaded from here) and says for itself
    /// whether the picture stayed on the GPU there.
    pub fn on_gpu(&self) -> bool {
        match self {
            #[cfg(windows)]
            Self::Helper(e) => e.in_place(),
            other => other.direct(),
        }
    }

    /// What `upload` does with the pixels, for the benchmark.
    pub fn upload_stage(&self) -> &'static str {
        match self {
            #[cfg(target_os = "linux")]
            Self::Nvenc(e) if e.direct() => "copied on the GPU",
            #[cfg(target_os = "linux")]
            Self::Nvenc(_) => "upload to the GPU",
            #[cfg(target_os = "linux")]
            Self::Vaapi(e) if e.direct() => "converted on the GPU",
            #[cfg(target_os = "linux")]
            Self::Vaapi(_) => "convert and upload",
            #[cfg(windows)]
            Self::Helper(_) => "in the helper",
            #[cfg(windows)]
            Self::Nvenc(_) | Self::Amf(_) | Self::Mf(_) => {
                if self.direct() {
                    "already on the GPU"
                } else {
                    "upload to the GPU"
                }
            }
            #[cfg(target_os = "macos")]
            Self::VideoToolbox(e) => {
                if e.direct() {
                    "handed the capture's surface"
                } else {
                    "copy to the encoder's surface"
                }
            }
            #[cfg(feature = "standin-av1")]
            Self::StandInAv1(_) => "copy for ffmpeg",
            Self::Software(_) => "convert to I420",
        }
    }

    /// Page-locks the memory uploads will come from, for an encoder that
    /// copies to a GPU. `None` when the encoder has no use for it,
    /// otherwise whether it worked; uploads work either way.
    ///
    /// # Safety
    ///
    /// `addr..addr + len` must stay mapped for as long as this encoder
    /// lives.
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    pub unsafe fn pin_source(&mut self, addr: *mut u8, len: usize) -> Option<bool> {
        match self {
            // SAFETY: the caller's promise is passed on unchanged.
            #[cfg(target_os = "linux")]
            Self::Nvenc(e) => Some(unsafe { e.pin_source(addr, len) }),
            _ => None,
        }
    }

    /// Copies `rect` into the encoder's picture. `pixels` holds the
    /// rectangle's rows of packed BGRX, `stride` bytes apart.
    #[inline]
    pub fn upload(&mut self, pixels: &[u8], stride: usize, rect: Rect) -> anyhow::Result<()> {
        each!(self, e => e.upload(pixels, stride, rect))
    }

    /// The capture changed the picture where it keeps it, for an encoder
    /// that reads it there (`direct`): the next encode takes it. An
    /// encoder told nothing between two encodes encodes the same picture
    /// again without converting or scaling it again.
    #[inline]
    pub fn touched(&mut self) {
        match self {
            #[cfg(windows)]
            Self::Nvenc(e) => e.touched(),
            #[cfg(windows)]
            Self::Amf(e) => e.touched(),
            #[cfg(windows)]
            Self::Mf(e) => e.touched(),
            #[cfg(target_os = "macos")]
            Self::VideoToolbox(e) => e.touched(),
            _ => {}
        }
    }

    /// Encodes the picture as it stands.
    #[inline]
    pub fn encode(&mut self, force_key: bool) -> anyhow::Result<Encoded<'_>> {
        each!(self, e => e.encode(force_key))
    }

    /// Microseconds the last upload and the last encode took.
    pub fn last_timings(&self) -> (u32, u32) {
        each!(self, e => e.last_timings())
    }

    /// A viewer lost this encoder's frames from `from` (a token, as
    /// `Encoded::token`) on: makes the next frame a recovery frame, one
    /// that refers only to frames before them, as do all after it. False
    /// when this encoder cannot, for this codec or this far back: the
    /// caller makes a keyframe instead.
    ///
    /// NVENC recovers by invalidating the lost frames, from the 16 (AV1:
    /// 8) reference frames it keeps. VideoToolbox, OpenH264, AMF and Media
    /// Foundation recover from long-term references every viewer
    /// acknowledged ([`Encoder::acknowledge`]).
    /// An H.264 recovery frame skips frame numbers, which its keyframes'
    /// SPS allows (`nal::allow_frame_num_gaps`); a viewer whose decoder
    /// does not take one is answered with a keyframe before the encoder
    /// is asked (`crate::picture`).
    pub fn recover(&mut self, from: u64) -> bool {
        match self {
            #[cfg(target_os = "linux")]
            Self::Nvenc(e) => e.recover(from),
            #[cfg(target_os = "linux")]
            Self::Vaapi(e) => e.recover(from),
            #[cfg(windows)]
            Self::Nvenc(e) => e.recover(from),
            #[cfg(windows)]
            Self::Helper(e) => e.recover(from),
            #[cfg(windows)]
            Self::Amf(e) => e.recover(from),
            #[cfg(windows)]
            Self::Mf(e) => e.recover(from),
            #[cfg(target_os = "macos")]
            Self::VideoToolbox(e) => e.recover(from),
            Self::Software(e) => e.recover(from),
            #[allow(unreachable_patterns)]
            _ => {
                let _ = from;
                false
            }
        }
    }

    /// Every viewer has every frame it needs up to `token`: an encoder
    /// that recovers from long-term references may now refer back to
    /// those it made up to there.
    pub fn acknowledge(&mut self, token: u64) {
        match self {
            #[cfg(windows)]
            Self::Helper(e) => e.acknowledge(token),
            #[cfg(windows)]
            Self::Amf(e) => e.acknowledge(token),
            #[cfg(windows)]
            Self::Mf(e) => e.acknowledge(token),
            #[cfg(target_os = "macos")]
            Self::VideoToolbox(e) => e.acknowledge(token),
            Self::Software(e) => e.acknowledge(token),
            #[allow(unreachable_patterns)]
            _ => {
                let _ = token;
            }
        }
    }

    /// Whether [`Encoder::acknowledge`] is of use to this encoder, so the
    /// caller works out what every viewer has only for one that is.
    pub fn takes_acknowledgments(&self) -> bool {
        match self {
            #[cfg(windows)]
            Self::Helper(e) => e.takes_acknowledgments(),
            #[cfg(windows)]
            Self::Amf(e) => e.takes_acknowledgments(),
            #[cfg(windows)]
            Self::Mf(e) => e.takes_acknowledgments(),
            #[cfg(target_os = "macos")]
            Self::VideoToolbox(e) => e.takes_acknowledgments(),
            Self::Software(e) => e.takes_acknowledgments(),
            #[allow(unreachable_patterns)]
            _ => false,
        }
    }

    /// Aims at `bitrate_kbps` while frames come `fps` times a second, for
    /// an encoder opened for `opened_fps`. Every encoder but VideoToolbox
    /// (constant bitrate with a one-frame buffer, or timestamps made up at
    /// the opened rate) spends `bitrate / opened_fps` on each frame
    /// whatever the clock says, so with frames coming less often it is
    /// told proportionally more. OpenH264 spends `bitrate / 60` at most
    /// (`OpenH264::clock_fps`): opened for 120 and told the rate as it
    /// was, it sent twice its bitrate. VideoToolbox reads the frames' real
    /// timestamps and is told the rate as it is. None needs a keyframe
    /// for it.
    pub fn set_rate(&mut self, bitrate_kbps: u32, fps: u32, opened_fps: u32) -> anyhow::Result<()> {
        let _ = opened_fps;
        let clock = match self {
            #[cfg(target_os = "macos")]
            Self::VideoToolbox(_) => None,
            Self::Software(e) => Some(e.clock_fps()),
            #[cfg(not(target_os = "macos"))]
            _ => Some(opened_fps),
        };
        let per_clock = match clock {
            Some(clock) => (bitrate_kbps as u64 * clock.max(1) as u64 / fps.max(1) as u64)
                .min(MAX_KBPS as u64) as u32,
            None => bitrate_kbps,
        };
        self.set_bitrate(per_clock.max(50))
    }

    /// Asks for `bitrate_kbps`, at most [`MAX_KBPS`].
    pub fn set_bitrate(&mut self, bitrate_kbps: u32) -> anyhow::Result<()> {
        let bitrate_kbps = bitrate_kbps.min(MAX_KBPS);
        each!(self, e => e.set_bitrate(bitrate_kbps))
    }
}

/// An encoder's quantizer on the scale `Encoded::qp` uses, 0 to 51: AV1
/// counts in qindex, 0 to 255.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn common_qp(codec: Codec, raw: i32) -> u8 {
    match codec {
        Codec::Av1 => (raw.clamp(0, 255) * 51 / 255) as u8,
        _ => raw.clamp(0, 51) as u8,
    }
}

/// Whether a frame is a keyframe. For AV1 the stream itself says, whatever
/// picture type the encoder reports for it.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn is_keyframe(codec: Codec, reported: bool, data: &[u8]) -> bool {
    match codec {
        Codec::Av1 => pace_protocol::av1::contents(data).key_frame,
        _ => reported,
    }
}

/// NVENC sessions this process has open, or is opening or closing (none
/// on a Mac).
static NVENC_SESSIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Counted in [`NVENC_SESSIONS`] from just before an NVENC session opens
/// until it has closed.
#[cfg(any(target_os = "linux", windows))]
struct NvencSession(());

#[cfg(any(target_os = "linux", windows))]
impl NvencSession {
    fn new() -> Self {
        NVENC_SESSIONS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(())
    }
}

#[cfg(any(target_os = "linux", windows))]
impl Drop for NvencSession {
    fn drop(&mut self) {
        NVENC_SESSIONS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Whether a thread may still be in an NVENC call: a session is open,
/// opening or closing. The process must not run its exit handlers then:
/// NVENC's own waits for that thread, which waits for it (`crate::end`).
pub fn nvenc_busy() -> bool {
    NVENC_SESSIONS.load(std::sync::atomic::Ordering::SeqCst) > 0
}

const ERR_LEN: usize = 512;

fn message(buf: &[c_char; ERR_LEN]) -> String {
    // SAFETY: the shims always NUL-terminate within the buffer they are
    // given, and the buffer starts zeroed.
    unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 640;
    const H: u32 = 360;
    /// Whether the GPU's encoder (whichever this machine has) or the
    /// software one, and the format.
    const BACKENDS: [(bool, Format); 4] = [
        (true, H264_420),
        (true, HEVC_420),
        (true, HEVC_444),
        (false, H264_420),
    ];

    fn config(format: Format) -> EncoderConfig {
        EncoderConfig {
            width: W,
            height: H,
            fps: 60,
            bitrate_kbps: 4000,
            format,
            preset: PresetChoice::default(),
            source: None,
            h264_baseline: false,
        }
    }

    fn open(choice: (bool, Format)) -> Option<Encoder> {
        open_with(choice, config(choice.1))
    }

    /// Every H.264 encoder here, asked for Constrained Baseline, makes a
    /// stream that says so (`profile_idc` 66), which is what OpenH264's
    /// decoder goes by when it shows a picture at once or holds it back
    /// (`Hello::h264_baseline`). On hardware no build machine has, this is
    /// the check to run: `cargo test -p pace-host --bin pace-host
    /// asked_for_constrained_baseline`.
    #[test]
    fn asked_for_constrained_baseline_h264_says_so() {
        for hardware in [true, false] {
            let choice = (hardware, H264_420);
            let asked = EncoderConfig {
                h264_baseline: true,
                ..config(H264_420)
            };
            let Some(mut enc) = open_with(choice, asked) else {
                continue;
            };
            enc.upload(&pattern(), (W * 4) as usize, FULL).unwrap();
            let name = enc.describe();
            let frame = enc.encode(true).unwrap();
            let sps = nal::units(Codec::H264, frame.data)
                .find(|unit| unit.kind == 7)
                .unwrap_or_else(|| panic!("{name}: a keyframe without an SPS"));
            // Past the start code and the NAL header.
            let body = &frame.data[sps.start..sps.end];
            let header = body.iter().position(|&b| b == 1).unwrap() + 1;
            assert_eq!(body[header + 1], 66, "{name}");
            eprintln!(
                "{name}: profile_idc {}, constraint flags {:#04x}",
                body[header + 1],
                body[header + 2]
            );
            // PACE_TEST_DUMP_BASELINE=DIR writes a stream to replay through
            // OpenH264's decoder (`ffmpeg -c:v libopenh264 -i FILE -f null
            // -`), which rejects a frame whose coefficients pass what
            // CAVLC may write: a still, hard-edged picture at a rate that
            // lets the quantizer fall as far as the encoder allows, with a
            // keyframe asked for once it has.
            let Some(dir) = std::env::var_os("PACE_TEST_DUMP_BASELINE") else {
                continue;
            };
            let mut stream = frame.data.to_vec();
            enc.upload(&edges(), (W * 4) as usize, FULL).unwrap();
            for n in 1..=150 {
                stream.extend_from_slice(enc.encode(n % 50 == 0).unwrap().data);
            }
            let file = name.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
            let path = std::path::Path::new(&dir).join(format!("baseline-{file}.h264"));
            std::fs::write(&path, &stream).unwrap();
            eprintln!("{name}: wrote {}", path.display());
        }
    }

    /// Black and white blocks of several sizes: the largest coefficients a
    /// screen's picture has.
    fn edges() -> Vec<u8> {
        let mut frame = vec![0u8; (W * H * 4) as usize];
        for (i, px) in frame.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (i % W as usize, i / W as usize);
            let size = 1 << (1 + y / 60);
            let white = (x / size + y / size).is_multiple_of(2);
            *px = [if white { 255 } else { 0 }; 4];
        }
        frame
    }

    fn open_with((hardware, format): (bool, Format), config: EncoderConfig) -> Option<Encoder> {
        // Runs only where the backend is present: a GPU encoder needs its
        // GPU and driver (and HEVC 4:4:4 one that has it) and software
        // needs Cisco's OpenH264. Elsewhere the reason is printed and the
        // test passes, since hosted CI has neither. A GPU encoder goes
        // through its trial here, as it does for a session.
        let picks: Vec<Pick> = candidates(EncoderChoice::Auto, &Link::None)
            .into_iter()
            .filter(|p| p.kind.tried() == hardware)
            .collect();
        let (encoder, report) =
            select::open(&picks, config, &Link::None, select::Mode::Afresh, true);
        match encoder {
            Some(enc) => {
                assert_eq!(enc.format(), format);
                Some(enc)
            }
            None => {
                eprintln!(
                    "skipped {} {format}: {}",
                    if hardware { "hardware" } else { "software" },
                    report.reasons()
                );
                None
            }
        }
    }

    fn pattern() -> Vec<u8> {
        let mut frame = vec![0u8; (W * H * 4) as usize];
        for (i, px) in frame.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *px = [(i % 251) as u8, (i / W as usize) as u8, 128, 0];
        }
        frame
    }

    const FULL: Rect = Rect {
        x: 0,
        y: 0,
        width: W,
        height: H,
    };

    /// The NAL unit types in an Annex B stream, in order.
    fn nal_types(codec: Codec, data: &[u8]) -> Vec<u8> {
        let mut types = vec![];
        let mut i = 0;
        while i + 3 < data.len() {
            if data[i..i + 3] == [0, 0, 1] {
                types.push(match codec {
                    Codec::Hevc => (data[i + 3] >> 1) & 0x3F,
                    _ => data[i + 3] & 0x1F,
                });
                i += 3;
            } else {
                i += 1;
            }
        }
        types
    }

    /// NAL types: the first parameter set a keyframe starts with, and the
    /// keyframe's slice types.
    fn keyframe_nals(codec: Codec) -> (u8, &'static [u8]) {
        match codec {
            // VPS; IDR_W_RADL or IDR_N_LP.
            Codec::Hevc => (32, &[19, 20]),
            // SPS; IDR slice.
            _ => (7, &[5]),
        }
    }

    /// Whether a stream carries a sequence parameter set.
    fn has_sps(codec: Codec, data: &[u8]) -> bool {
        let sps = if codec == Codec::Hevc { 33 } else { 7 };
        nal_types(codec, data).contains(&sps)
    }

    #[test]
    fn encodes_a_keyframe_then_small_delta_frames() {
        for choice in BACKENDS {
            let Some(mut enc) = open(choice) else {
                continue;
            };
            let codec = choice.1.codec;
            let (first_nal, idr) = keyframe_nals(codec);
            enc.upload(&pattern(), (W * 4) as usize, FULL).unwrap();
            // As a session starts: it asks for its first frame to be a
            // keyframe (a GPU encoder has been through its trial by now,
            // so its own first frame is behind it).
            let first = enc.encode(true).unwrap();
            assert!(first.keyframe, "{choice:?}: the first frame is a keyframe");
            // Annex B start code, then a parameter set because they repeat
            // on keyframes.
            assert_eq!(&first.data[..4], &[0, 0, 0, 1]);
            assert_eq!(nal_types(codec, first.data)[0], first_nal, "{choice:?}");
            assert!(
                nal_types(codec, first.data).iter().any(|t| idr.contains(t)),
                "{choice:?}: has an IDR slice"
            );
            let key_len = first.data.len();

            // Nothing uploaded: the picture is unchanged. With a one-frame
            // budget the keyframe of this noisy pattern is coarse, and the
            // next frames may spend their whole budget sharpening it; once
            // sharp, an unchanged frame costs little.
            let second = enc.encode(false).unwrap();
            assert!(!second.keyframe, "{choice:?}");
            assert!(!second.data.is_empty(), "{choice:?}");
            assert!(!has_sps(codec, second.data), "{choice:?}: no SPS");
            let mut settled = 0;
            for _ in 0..30 {
                settled = enc.encode(false).unwrap().data.len();
            }
            assert!(
                settled < key_len,
                "{choice:?}: an unchanged frame is smaller than its keyframe: {settled} vs {key_len}"
            );

            let forced = enc.encode(true).unwrap();
            assert!(
                forced.keyframe,
                "{choice:?}: a requested keyframe comes at once"
            );
            assert_eq!(
                nal_types(codec, forced.data)[0],
                first_nal,
                "{choice:?}: with parameter sets"
            );
            for kbps in [2000, 8000] {
                enc.set_bitrate(kbps).unwrap();
                assert!(!enc.encode(false).unwrap().keyframe, "{choice:?}");
            }
            // No keyframe comes unasked, however long the stream runs.
            for _ in 0..120 {
                assert!(!enc.encode(false).unwrap().keyframe, "{choice:?}");
            }
        }
    }

    #[test]
    fn a_partial_upload_changes_the_picture_and_stays_put() {
        for choice in BACKENDS {
            let Some(mut enc) = open(choice) else {
                continue;
            };
            // A flat gray screen: once it has settled, an unchanged frame
            // is only a few bytes, so any change stands out.
            let gray = vec![128u8; (W * H * 4) as usize];
            enc.upload(&gray, (W * 4) as usize, FULL).unwrap();
            let mut still = 0;
            for _ in 0..30 {
                still = enc.encode(false).unwrap().data.len();
            }

            // Paint a textured block in the middle, at odd coordinates. (A
            // flat one can cost a screen-content encoder almost nothing.)
            // It is passed tightly packed, with its own stride, as a grab
            // of that rectangle would be.
            let rect = Rect {
                x: 201,
                y: 101,
                width: 127,
                height: 63,
            };
            let block: Vec<u8> = (0..rect.width * rect.height)
                .flat_map(|i| [(i * 7) as u8, (i * 13 / 5) as u8, 255, 0])
                .collect();
            enc.upload(&block, (rect.width * 4) as usize, rect).unwrap();
            let changed = enc.encode(false).unwrap().data.len();
            assert!(
                changed > still * 4,
                "{choice:?}: a changed block costs bits: {changed} vs {still} bytes"
            );

            // With no further upload the block is still there: frames go
            // back to being tiny instead of paying to remove it.
            let mut after = 0;
            for _ in 0..30 {
                after = enc.encode(false).unwrap().data.len();
            }
            assert!(
                after * 4 < changed,
                "{choice:?}: {after} vs {changed} bytes"
            );
        }
    }

    #[test]
    fn an_upload_outside_the_frame_is_refused() {
        for choice in BACKENDS {
            let Some(mut enc) = open(choice) else {
                continue;
            };
            let pixels = vec![0u8; 64 * 64 * 4];
            let outside = Rect {
                x: W - 32,
                y: 0,
                width: 64,
                height: 64,
            };
            assert!(enc.upload(&pixels, 64 * 4, outside).is_err());
            assert!(enc.upload(&pixels[..16], 64 * 4, FULL).is_err());
        }
    }

    /// Loss recovery: a viewer lost the frames from the 15th on, and has
    /// every frame up to the 10th. An encoder that recovers (HEVC on NVENC
    /// and VideoToolbox) makes a frame that is no keyframe and refers to
    /// none of the lost ones; the others say they cannot, and a keyframe
    /// answers instead.
    #[test]
    fn a_recovery_frame_refers_back_past_the_lost_frames() {
        for choice in BACKENDS {
            let Some(mut enc) = open(choice) else {
                continue;
            };
            enc.upload(&pattern(), (W * 4) as usize, FULL).unwrap();
            // PACE_TEST_DUMP_RECOVERY=DIR writes the stream as a viewer
            // that lost nothing gets it, and as one that lost the frames
            // from the 15th on, to check decoders with: as Annex B, and
            // each frame behind its length (four bytes, little-endian).
            let dump = std::env::var_os("PACE_TEST_DUMP_RECOVERY").map(std::path::PathBuf::from);
            let (mut whole, mut lossy) = (Vec::new(), Vec::new());
            let (mut whole_framed, mut lossy_framed) = (Vec::new(), Vec::new());
            let framed = |out: &mut Vec<u8>, data: &[u8]| {
                out.extend_from_slice(&(data.len() as u32).to_le_bytes());
                out.extend_from_slice(data);
            };
            let first = enc.encode(true).unwrap();
            whole.extend_from_slice(first.data);
            lossy.extend_from_slice(first.data);
            framed(&mut whole_framed, first.data);
            framed(&mut lossy_framed, first.data);
            let mut tokens = vec![first.token];
            for n in 0..24u8 {
                let square = vec![n.wrapping_mul(10); 64 * 64 * 4];
                let at = Rect {
                    x: 8 * n as u32,
                    y: 16,
                    width: 64,
                    height: 64,
                };
                enc.upload(&square, 64 * 4, at).unwrap();
                if n == 12 {
                    enc.acknowledge(tokens[10]);
                }
                let frame = enc.encode(false).unwrap();
                whole.extend_from_slice(frame.data);
                framed(&mut whole_framed, frame.data);
                if n < 14 {
                    lossy.extend_from_slice(frame.data);
                    framed(&mut lossy_framed, frame.data);
                }
                tokens.push(frame.token);
            }
            let name = format!("{}-{}", if choice.0 { "gpu" } else { "cpu" }, choice.1)
                .replace([' ', ':', '.'], "");
            let from = tokens[15];
            if !enc.recover(from) {
                eprintln!("{choice:?} recovers with a keyframe");
                if let Some(dir) = &dump {
                    std::fs::write(dir.join(format!("{name}.whole")), &whole).unwrap();
                }
                continue;
            }
            let frame = enc.encode(false).unwrap();
            assert!(!frame.keyframe, "{choice:?}");
            let skip = frame.recovers_from.expect("a recovery frame");
            assert!(
                skip <= from,
                "{choice:?}: skips from {skip}, lost from {from}"
            );
            whole.extend_from_slice(frame.data);
            lossy.extend_from_slice(frame.data);
            framed(&mut whole_framed, frame.data);
            framed(&mut lossy_framed, frame.data);
            // The frames after it are ordinary ones.
            for n in 0..5u8 {
                let square = vec![200 - n * 20; 32 * 32 * 4];
                let at = Rect {
                    x: 300 + 16 * n as u32,
                    y: 120,
                    width: 32,
                    height: 32,
                };
                enc.upload(&square, 32 * 4, at).unwrap();
                let next = enc.encode(false).unwrap();
                assert!(next.recovers_from.is_none() && !next.keyframe, "{choice:?}");
                whole.extend_from_slice(next.data);
                lossy.extend_from_slice(next.data);
                framed(&mut whole_framed, next.data);
                framed(&mut lossy_framed, next.data);
            }
            if let Some(dir) = &dump {
                std::fs::write(dir.join(format!("{name}.whole")), &whole).unwrap();
                std::fs::write(dir.join(format!("{name}.lossy")), &lossy).unwrap();
                std::fs::write(dir.join(format!("{name}.whole.frames")), &whole_framed).unwrap();
                std::fs::write(dir.join(format!("{name}.lossy.frames")), &lossy_framed).unwrap();
            }
        }
    }

    /// Makes the streams in `crates/pace-client/assets/` a viewer decodes
    /// to learn whether its decoder takes an H.264 recovery frame: 256 by
    /// 256, frames 0 to 21 as a viewer that lost nothing gets them; one that
    /// lost frames 5 to 18 is sent frame 19, made as a recovery frame
    /// skipping them, and its `frame_num` jumps from 4 to 19. One from
    /// NVENC (`h264-recovery-probe.h264`), whose frame 19 refers back 15
    /// frames to frame 4, a short-term reference, as far as NVENC reaches;
    /// and one from OpenH264 (`h264-recovery-probe-ltr.h264`), whose frame
    /// 19 refers to a long-term reference, as VideoToolbox's and AMF's do.
    /// Needs both: `PACE_TEST_DUMP_RECOVERY=DIR cargo test -p pace-host
    /// --bin pace-host make_h264_recovery_probe -- --ignored`.
    #[test]
    #[ignore]
    fn make_h264_recovery_probe() {
        let dir = std::path::PathBuf::from(
            std::env::var_os("PACE_TEST_DUMP_RECOVERY").expect("PACE_TEST_DUMP_RECOVERY=DIR"),
        );
        let side = 256;
        for (choice, file) in [
            (EncoderChoice::Nvenc, "h264-recovery-probe.h264"),
            (EncoderChoice::Software, "h264-recovery-probe-ltr.h264"),
        ] {
            let picks: Vec<Pick> = candidates(choice, &Link::None);
            let config = EncoderConfig {
                width: side,
                height: side,
                fps: 30,
                bitrate_kbps: 400,
                format: H264_420,
                preset: PresetChoice::default(),
                source: None,
                h264_baseline: false,
            };
            let (enc, report) =
                select::open(&picks, config, &Link::None, select::Mode::Afresh, true);
            let mut enc = enc.unwrap_or_else(|| panic!("{choice:?}: {}", report.reasons()));
            let gradient: Vec<u8> = (0..side * side)
                .flat_map(|i| [(i % side) as u8, (i / side) as u8, 96, 0])
                .collect();
            let whole = Rect {
                x: 0,
                y: 0,
                width: side,
                height: side,
            };
            enc.upload(&gradient, (side * 4) as usize, whole).unwrap();
            let mut stream = Vec::new();
            let mut tokens = Vec::new();
            for n in 0..22u32 {
                if n > 0 {
                    let block: Vec<u8> = (0..48 * 48)
                        .flat_map(|i| [(i * 5 + n * 40) as u8, (i * 3) as u8, 200, 0])
                        .collect();
                    let at = Rect {
                        x: 8 + 9 * n,
                        y: 16 + 8 * n,
                        width: 48,
                        height: 48,
                    };
                    enc.upload(&block, 48 * 4, at).unwrap();
                }
                if n == 4 {
                    // Every viewer decoded the keyframe and what followed.
                    enc.acknowledge(tokens[3]);
                }
                if n == 19 {
                    assert!(
                        enc.recover(tokens[5]),
                        "{choice:?} makes H.264 recovery frames"
                    );
                }
                let frame = enc.encode(n == 0).unwrap();
                assert_eq!(frame.keyframe, n == 0);
                match frame.recovers_from {
                    Some(skip) => assert!(n == 19 && skip <= tokens[5], "{choice:?}"),
                    None => assert!(n != 19, "{choice:?}"),
                }
                stream.extend_from_slice(frame.data);
                tokens.push(frame.token);
            }
            std::fs::write(dir.join(file), &stream).unwrap();
        }
    }
}
