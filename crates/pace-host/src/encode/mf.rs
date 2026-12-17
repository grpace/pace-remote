//! H.264, HEVC and AV1 through Media Foundation's encoder transforms: the way
//! in to Intel's Quick Sync, and the second way in to an NVIDIA or AMD GPU
//! when its maker's own interface will not start. Every graphics driver
//! installs a hardware transform for its GPU, so one piece of code drives
//! all of them, and Windows does the finding and loading.
//!
//! The picture is converted to NV12 on the GPU (`d3d::Nv12`), or to AYUV
//! for HEVC 4:4:4 (Main 4:4:4, which Intel's Quick Sync encodes from Ice
//! Lake on; a transform that refuses it is passed over), and handed to
//! the transform as the Direct3D texture it is, when the transform takes
//! textures; otherwise it is read back and handed over in system memory.
//! The settings are the ones every encoder here has: constant bitrate, a
//! low-latency mode that returns each frame before the next goes in, no
//! B-frames, and keyframes only when asked.
//!
//! A hardware transform is asynchronous (it says when it wants a frame and
//! when it has one); Microsoft's own H.264 encoder, which runs on the CPU,
//! is not. Both are driven here. The software one is never chosen by
//! itself: `--encoder mf` with `PACE_MF_SOFTWARE=1` asks for it, so this
//! whole path can carry a real session on a computer with no GPU encoder
//! (docs/development.md). That is how it was run; no hardware transform
//! has been (docs/verification.md).
//!
//! Media Foundation is not linked: an N edition of Windows has none until
//! its Media Feature Pack is installed, and a program that imports
//! mfplat.dll would not start there at all. Its few plain functions are
//! looked up at run time; everything else is a COM call.

use super::{
    Chroma, Codec, Encoded, EncoderConfig, Format, Kind, Link, Pick, Rect,
    d3d::{Nv12, Picture},
    ltr::{self, Slots},
    nal::{self, Contents, ParameterSets},
};
use anyhow::{Context, anyhow, bail, ensure};
use std::{
    ffi::c_void,
    mem::ManuallyDrop,
    sync::{
        OnceLock,
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{E_NOTIMPL, VARIANT_FALSE, VARIANT_TRUE},
        Graphics::Direct3D11::ID3D11Texture2D,
        Media::MediaFoundation::{
            CODECAPI_AVEncCommonAllowFrameDrops, CODECAPI_AVEncCommonBufferSize,
            CODECAPI_AVEncCommonLowLatency, CODECAPI_AVEncCommonMaxBitRate,
            CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonQualityVsSpeed,
            CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncCommonRealTime,
            CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPOpen,
            CODECAPI_AVEncMPVGOPSize, CODECAPI_AVEncVideoForceKeyFrame,
            CODECAPI_AVEncVideoLTRBufferControl, CODECAPI_AVEncVideoMarkLTRFrame,
            CODECAPI_AVEncVideoUseLTRFrame, CODECAPI_AVLowLatencyMode, ICodecAPI, IMF2DBuffer,
            IMFActivate, IMFAsyncCallback, IMFAsyncCallback_Impl, IMFAsyncResult, IMFAttributes,
            IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaEventGenerator, IMFMediaType, IMFSample,
            IMFShutdown, IMFTransform, MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT,
            MF_E_TRANSFORM_STREAM_CHANGE, MF_LOW_LATENCY, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
            MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG_SEQUENCE_HEADER,
            MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION,
            MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX, MF_SA_D3D11_AWARE,
            MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK, MFMediaType_Video,
            MFSampleExtension_CleanPoint, MFSampleExtension_LongTermReferenceFrameInfo,
            MFSampleExtension_VideoEncodeQP, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_ADAPTER_LUID,
            MFT_ENUM_HARDWARE_VENDOR_ID_Attribute, MFT_FRIENDLY_NAME_Attribute,
            MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
            MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER, MFT_REGISTER_TYPE_INFO,
            MFVideoFormat_AV1, MFVideoFormat_AYUV, MFVideoFormat_H264, MFVideoFormat_HEVC,
            MFVideoFormat_NV12,
        },
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree},
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BOOL, VT_UI4},
        },
    },
    core::{BOOL, GUID, HRESULT, IUnknownImpl, Interface, PCSTR, Ref, implement, s, w},
};

// Numbers from Media Foundation's headers (mfapi.h, mftransform.h,
// codecapi.h, mfobjects.h) that the bindings carry as typed constants of
// several kinds; plain numbers keep the calls below readable.
const MF_VERSION: u32 = 0x0002_0070;
const MFSTARTUP_LITE: u32 = 1;
const MFT_ENUM_FLAG_SYNCMFT: u32 = 0x1;
const MFT_ENUM_FLAG_HARDWARE: u32 = 0x4;
const MFT_ENUM_FLAG_SORTANDFILTER: u32 = 0x40;
const MFT_OUTPUT_STREAM_PROVIDES_SAMPLES: u32 = 0x100;
const MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES: u32 = 0x200;
const ME_ERROR: u32 = 1;
const ME_TRANSFORM_NEED_INPUT: u32 = 601;
const ME_TRANSFORM_HAVE_OUTPUT: u32 = 602;
const PROGRESSIVE: u32 = 2; // MFVideoInterlace_Progressive
const NOMINAL_RANGE_16_235: u32 = 2;
const MATRIX_BT709: u32 = 1;
const PRIMARIES_BT709: u32 = 2;
const TRANSFER_709: u32 = 5;
const RATE_CONTROL_CBR: u32 = 0;
const H264_PROFILE_HIGH: u32 = 100;
/// `eAVEncH264VProfile_Base`: what hardware encoders make of it is
/// Constrained Baseline, having no other.
const H264_PROFILE_BASE: u32 = 66;
const HEVC_PROFILE_MAIN: u32 = 1;
/// `eAVEncH265VProfile_Main_444_8`.
const HEVC_PROFILE_MAIN_444: u32 = 6;
/// `eAVEncAV1VProfile_Main_420_8`.
const AV1_PROFILE_MAIN: u32 = 1;

/// Whether Microsoft's software encoder may stand in for a GPU's: only
/// when `PACE_MF_SOFTWARE` is set, for running this path without one.
pub fn software_allowed() -> bool {
    std::env::var_os("PACE_MF_SOFTWARE").is_some_and(|v| !v.is_empty())
}

type EnumEx = unsafe extern "system" fn(
    GUID,
    u32,
    *const MFT_REGISTER_TYPE_INFO,
    *const MFT_REGISTER_TYPE_INFO,
    *mut *mut *mut c_void,
    *mut u32,
) -> HRESULT;
type Enum2 = unsafe extern "system" fn(
    GUID,
    u32,
    *const MFT_REGISTER_TYPE_INFO,
    *const MFT_REGISTER_TYPE_INFO,
    *mut c_void,
    *mut *mut *mut c_void,
    *mut u32,
) -> HRESULT;

type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type CreateMediaType = unsafe extern "system" fn(*mut Option<IMFMediaType>) -> HRESULT;
type CreateSample = unsafe extern "system" fn(*mut Option<IMFSample>) -> HRESULT;
type CreateMemoryBuffer = unsafe extern "system" fn(u32, *mut Option<IMFMediaBuffer>) -> HRESULT;
type CreateDxgiBuffer = unsafe extern "system" fn(
    *const GUID,
    *mut c_void,
    u32,
    BOOL,
    *mut Option<IMFMediaBuffer>,
) -> HRESULT;
type CreateDeviceManager =
    unsafe extern "system" fn(*mut u32, *mut Option<IMFDXGIDeviceManager>) -> HRESULT;
type CreateAttributes = unsafe extern "system" fn(*mut Option<IMFAttributes>, u32) -> HRESULT;
/// A function as `GetProcAddress` returns it, before it is given its type.
type Found = unsafe extern "system" fn() -> isize;

/// Media Foundation's plain functions, from mfplat.dll in System32.
struct Api {
    enum_ex: EnumEx,
    /// Windows 10 1703 and later: enumeration for one GPU.
    enum2: Option<Enum2>,
    create_media_type: CreateMediaType,
    create_sample: CreateSample,
    create_memory_buffer: CreateMemoryBuffer,
    create_dxgi_buffer: CreateDxgiBuffer,
    create_device_manager: CreateDeviceManager,
    create_attributes: CreateAttributes,
}

impl Api {
    /// Loads and starts Media Foundation, once per process.
    fn get() -> anyhow::Result<&'static Api> {
        static API: OnceLock<Result<Api, String>> = OnceLock::new();
        API.get_or_init(|| Self::load().map_err(|e| format!("{e:#}")))
            .as_ref()
            .map_err(|why| anyhow!("{why}"))
    }

    fn load() -> anyhow::Result<Api> {
        // SAFETY: a constant library name, searched for in System32 only.
        let library =
            unsafe { LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
                .context(
                    "Media Foundation is not installed (an N edition of Windows needs the Media \
                     Feature Pack)",
                )?;
        let find = |name: PCSTR| -> Option<Found> {
            // SAFETY: a live module and a NUL-terminated constant name.
            unsafe { GetProcAddress(library, name) }
        };
        macro_rules! function {
            ($name:literal, $signature:ty) => {{
                let found = find(s!($name)).context(concat!("mfplat.dll has no ", $name))?;
                // SAFETY: the function has had this signature since the
                // Windows version that introduced it (mfapi.h).
                unsafe { std::mem::transmute::<Found, $signature>(found) }
            }};
        }
        let startup = function!("MFStartup", Startup);
        let api = Api {
            enum_ex: function!("MFTEnumEx", EnumEx),
            // SAFETY: as above.
            enum2: find(s!("MFTEnum2")).map(|f| unsafe { std::mem::transmute::<Found, Enum2>(f) }),
            create_media_type: function!("MFCreateMediaType", CreateMediaType),
            create_sample: function!("MFCreateSample", CreateSample),
            create_memory_buffer: function!("MFCreateMemoryBuffer", CreateMemoryBuffer),
            create_dxgi_buffer: function!("MFCreateDXGISurfaceBuffer", CreateDxgiBuffer),
            create_device_manager: function!("MFCreateDXGIDeviceManager", CreateDeviceManager),
            create_attributes: function!("MFCreateAttributes", CreateAttributes),
        };
        // SAFETY: plain values. Never shut down: the process uses it until
        // it ends.
        unsafe { startup(MF_VERSION, MFSTARTUP_LITE) }
            .ok()
            .context("Media Foundation would not start")?;
        Ok(api)
    }

    fn media_type(&self) -> anyhow::Result<IMFMediaType> {
        let mut made = None;
        // SAFETY: a valid out-pointer.
        unsafe { (self.create_media_type)(&mut made) }.ok()?;
        made.context("Media Foundation returned no media type")
    }

    fn sample(&self) -> anyhow::Result<IMFSample> {
        let mut made = None;
        // SAFETY: a valid out-pointer.
        unsafe { (self.create_sample)(&mut made) }.ok()?;
        made.context("Media Foundation returned no sample")
    }

    fn memory_buffer(&self, bytes: u32) -> anyhow::Result<IMFMediaBuffer> {
        let mut made = None;
        // SAFETY: a valid out-pointer.
        unsafe { (self.create_memory_buffer)(bytes, &mut made) }.ok()?;
        made.context("Media Foundation returned no buffer")
    }
}

/// Makes this thread able to use COM objects that live on any thread, as
/// Media Foundation's do. Harmless when the thread already is.
fn join_com() {
    // SAFETY: no pointers; a thread that already chose otherwise is left
    // as it is.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

fn pack(high: u32, low: u32) -> u64 {
    ((high as u64) << 32) | low as u64
}

/// An unsigned 32-bit number as the variant encoder properties take.
fn variant_u32(value: u32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_UI4,
                Anonymous: VARIANT_0_0_0 { ulVal: value },
                ..Default::default()
            }),
        },
    }
}

/// "True" as a variant.
fn variant_true() -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_BOOL,
                Anonymous: VARIANT_0_0_0 {
                    boolVal: VARIANT_TRUE,
                },
                ..Default::default()
            }),
        },
    }
}

/// "False" as a variant.
fn variant_false() -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_BOOL,
                Anonymous: VARIANT_0_0_0 {
                    boolVal: VARIANT_FALSE,
                },
                ..Default::default()
            }),
        },
    }
}

/// Sets one encoder property. Returns whether the transform took it.
fn set(api: &ICodecAPI, key: &GUID, value: VARIANT) -> bool {
    // SAFETY: a live interface and a variant that holds a plain number,
    // with nothing in it to release.
    unsafe { api.SetValue(key, &value) }.is_ok()
}

/// One attribute's text, or nothing.
fn text(attributes: &IMFAttributes, key: &GUID) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut len = 0u32;
    // SAFETY: a live interface and a buffer whose length the binding
    // passes along.
    unsafe { attributes.GetString(key, &mut buf, Some(&mut len)) }.ok()?;
    Some(String::from_utf16_lossy(
        &buf[..(len as usize).min(buf.len())],
    ))
}

/// The encoder transforms Windows lists for `subtype`: the GPU's for a
/// hardware pick, Microsoft's software one otherwise.
fn transforms(api: &Api, pick: &Pick, subtype: GUID) -> anyhow::Result<Vec<IMFActivate>> {
    let wanted = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtype,
    };
    let software = pick.kind == Kind::MediaFoundationSoftware;
    let flags = if software {
        MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER
    } else {
        MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER
    };
    let (mut list, mut count) = (std::ptr::null_mut::<*mut c_void>(), 0u32);
    // Asked for this GPU's alone where Windows can (1703 and later).
    let mut by_gpu = false;
    if !software && let Some(enum2) = api.enum2 {
        let mut attributes = None;
        // SAFETY: a valid out-pointer.
        unsafe { (api.create_attributes)(&mut attributes, 1) }.ok()?;
        let attributes = attributes.context("Media Foundation returned no attributes")?;
        // A LUID is its low part, then its high part.
        // SAFETY: a live interface and a slice the binding measures.
        unsafe { attributes.SetBlob(&MFT_ENUM_ADAPTER_LUID, &pick.device.id.to_le_bytes()) }?;
        // SAFETY: valid pointers to locals; the attribute store is live.
        let listed = unsafe {
            enum2(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                std::ptr::null(),
                &wanted,
                attributes.as_raw(),
                &mut list,
                &mut count,
            )
        };
        by_gpu = listed.is_ok();
    }
    if !by_gpu {
        // SAFETY: valid pointers to locals.
        unsafe {
            (api.enum_ex)(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                std::ptr::null(),
                &wanted,
                &mut list,
                &mut count,
            )
        }
        .ok()
        .context("Windows would not list its encoder transforms")?;
    }
    let mut out = Vec::new();
    if !list.is_null() {
        for i in 0..count as usize {
            // SAFETY: the list holds `count` owned interface pointers,
            // each taken over here exactly once.
            let activate = unsafe { IMFActivate::from_raw(*list.add(i)) };
            out.push(activate);
        }
        // SAFETY: the array itself is the caller's to free.
        unsafe { CoTaskMemFree(Some(list.cast())) };
    }
    if !software && !by_gpu {
        // Told apart by the GPU maker's number instead.
        let vendor = format!("VEN_{:04X}", pick.device.vendor);
        out.retain(|a| {
            text(a, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute)
                .is_none_or(|id| id.to_uppercase().contains(&vendor))
        });
    }
    Ok(out)
}

/// What an asynchronous transform said: it wants a frame, it has one, or
/// it failed.
enum Said {
    NeedInput,
    HaveOutput,
    Failed(HRESULT),
}

/// Receives a transform's events on Media Foundation's threads and passes
/// them to the thread that encodes.
#[implement(IMFAsyncCallback)]
struct Events {
    generator: IMFMediaEventGenerator,
    said: Sender<Said>,
}

impl IMFAsyncCallback_Impl for Events_Impl {
    fn GetParameters(&self, _: *mut u32, _: *mut u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Invoke(&self, result: Ref<IMFAsyncResult>) -> windows::core::Result<()> {
        // SAFETY: live interfaces; Media Foundation calls this with the
        // result of the `BeginGetEvent` below.
        unsafe {
            let event = self.generator.EndGetEvent(result.as_ref())?;
            let kind = event.GetType()?;
            let status = event.GetStatus()?;
            let said = match kind {
                _ if status.is_err() => Some(Said::Failed(status)),
                ME_ERROR => Some(Said::Failed(status)),
                ME_TRANSFORM_NEED_INPUT => Some(Said::NeedInput),
                ME_TRANSFORM_HAVE_OUTPUT => Some(Said::HaveOutput),
                _ => None,
            };
            // The encoder gone means nobody listens: stop asking.
            if let Some(said) = said
                && self.said.send(said).is_err()
            {
                return Ok(());
            }
            let me: IMFAsyncCallback = self.to_object().to_interface();
            self.generator.BeginGetEvent(&me, None)
        }
    }
}

/// How the transform is handed each picture.
enum Input {
    /// As the NV12 texture it is, wrapped once per texture, in a sample of
    /// its own that is handed in again each time that texture comes round.
    Texture(Vec<Option<IMFSample>>),
    /// Read back to system memory, into one buffer used again each frame,
    /// in one sample likewise.
    Memory(IMFMediaBuffer, IMFSample),
}

/// H.264, HEVC or AV1 through a Media Foundation encoder transform.
pub struct MediaFoundation {
    api: &'static Api,
    transform: IMFTransform,
    codec_api: Option<ICodecAPI>,
    /// Kept alive for the transform, which holds the device through it.
    _manager: Option<IMFDXGIDeviceManager>,
    /// An asynchronous transform's events, and how many of each wait.
    said: Option<Receiver<Said>>,
    need_input: u32,
    have_output: u32,
    input: Input,
    /// Where coded frames land, for a transform that does not make its
    /// own output samples, and the sample that carries it in, each used
    /// again every frame.
    output_buffer: Option<(IMFMediaBuffer, IMFSample)>,
    nv12: Nv12,
    picture: Picture,
    name: String,
    config: EncoderConfig,
    frames: u64,
    out: Vec<u8>,
    sets: ParameterSets,
    encode_us: u32,
    /// Frames made so far: the next frame's token.
    made: u64,
    /// Recovery from long-term references, where the transform keeps them.
    ltr: Slots,
    /// An H.264 keyframe with its SPS rewritten to allow gaps in
    /// `frame_num`, which recovery frames make.
    gaps_allowed: Vec<u8>,
}

// SAFETY: Media Foundation's objects live in the multithreaded apartment
// and may be called from any thread that has joined it (`join_com`); each
// method takes `&mut self`, so calls never overlap.
unsafe impl Send for MediaFoundation {}

/// The bytes of one picture as the transform takes it from memory: NV12,
/// or AYUV's four a pixel for 4:4:4.
fn picture_bytes(width: u32, height: u32, full: bool) -> u32 {
    if full {
        width * height * 4
    } else {
        width * height * 3 / 2
    }
}

/// The longest wait for an asynchronous transform to take a frame or
/// return one. A hardware encoder answers in milliseconds.
const ANSWER: Duration = Duration::from_millis(1000);

impl MediaFoundation {
    pub fn open(pick: &Pick, config: EncoderConfig, link: &Link) -> anyhow::Result<Self> {
        let full = config.format.chroma == Chroma::Yuv444;
        ensure!(
            !full || config.format.codec == Codec::Hevc,
            "{} 4:4:4 through Media Foundation is not built",
            config.format.codec.label()
        );
        let subtype = match config.format.codec {
            Codec::H264 => MFVideoFormat_H264,
            Codec::Hevc => MFVideoFormat_HEVC,
            Codec::Av1 => MFVideoFormat_AV1,
        };
        join_com();
        let api = Api::get()?;
        let listed = transforms(api, pick, subtype)?;
        ensure!(
            !listed.is_empty(),
            "Windows lists no {} encoder transform for {}",
            config.format.codec.label(),
            if pick.device.name.is_empty() {
                "this computer"
            } else {
                &pick.device.name
            }
        );
        let picture = Picture::open(pick, link, &config)?;
        let mut nv12 = Some(Nv12::new(&picture, full)?);
        let mut picture = Some(picture);
        // The first transform that starts is used; the rest say why not.
        let mut refused = Vec::new();
        for activate in listed {
            let friendly = text(&activate, &MFT_FRIENDLY_NAME_Attribute)
                .unwrap_or_else(|| "an unnamed transform".to_owned());
            let started = Self::start(
                api,
                &activate,
                picture.as_ref().expect("still here"),
                config,
                subtype,
            );
            match started {
                Ok(started) => {
                    let Started {
                        transform,
                        codec_api,
                        manager,
                        said,
                        input,
                        output_buffer,
                        ltr_slots,
                    } = started;
                    // Windows' name for the transform and how it is fed,
                    // for whoever reads the log to tell what ran.
                    tracing::info!(
                        "Media Foundation transform \"{friendly}\": {}, pictures handed over {}",
                        if said.is_some() {
                            "asynchronous"
                        } else {
                            "synchronous"
                        },
                        match input {
                            Input::Texture(_) => "as textures",
                            Input::Memory(..) => "in system memory",
                        }
                    );
                    let name = pick.short();
                    return Ok(Self {
                        api,
                        transform,
                        codec_api,
                        _manager: manager,
                        said,
                        need_input: 0,
                        have_output: 0,
                        input,
                        output_buffer,
                        nv12: nv12.take().expect("still here"),
                        picture: picture.take().expect("still here"),
                        name,
                        config,
                        frames: 0,
                        out: Vec::new(),
                        sets: ParameterSets::default(),
                        encode_us: 0,
                        made: 0,
                        ltr: Slots::new(ltr_slots, config.fps),
                        gaps_allowed: Vec::new(),
                    });
                }
                Err(e) => {
                    // SAFETY: a live activation object; shutting down what
                    // it made lets go of the transform.
                    let _ = unsafe { activate.ShutdownObject() };
                    refused.push(format!("{friendly}: {e:#}"));
                }
            }
        }
        bail!("{}", refused.join("; "))
    }

    /// Activates one transform and sets it up for this stream.
    fn start(
        api: &'static Api,
        activate: &IMFActivate,
        picture: &Picture,
        config: EncoderConfig,
        subtype: GUID,
    ) -> anyhow::Result<Started> {
        let (width, height, fps) = (config.width, config.height, config.fps.max(1));
        let bps = config.bitrate_kbps.saturating_mul(1000);
        let full = config.format.chroma == Chroma::Yuv444;
        let (picture_format, picture_words) = if full {
            (MFVideoFormat_AYUV, "AYUV")
        } else {
            (MFVideoFormat_NV12, "NV12")
        };
        // SAFETY (for every call in this function): live COM interfaces,
        // constant keys, and out-pointers to locals.
        let transform: IMFTransform =
            unsafe { activate.ActivateObject() }.context("it would not load")?;
        let attributes = unsafe { transform.GetAttributes() }.ok();
        let flag = |key: &GUID| {
            attributes
                .as_ref()
                .and_then(|a| unsafe { a.GetUINT32(key) }.ok())
                .unwrap_or(0)
                != 0
        };
        let asynchronous = flag(&MF_TRANSFORM_ASYNC);
        if let Some(a) = &attributes {
            if asynchronous {
                unsafe { a.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) }
                    .context("it would not be unlocked for use")?;
            }
            let _ = unsafe { a.SetUINT32(&MF_LOW_LATENCY, 1) };
        }

        // A transform that knows Direct3D 11 is given this GPU's device and
        // then takes the picture as a texture.
        let mut manager = None;
        if flag(&MF_SA_D3D11_AWARE) {
            let (mut token, mut made) = (0u32, None);
            unsafe { (api.create_device_manager)(&mut token, &mut made) }.ok()?;
            let made = made.context("Media Foundation returned no device manager")?;
            unsafe { made.ResetDevice(&picture.device, token) }
                .context("the device manager would not take the GPU's device")?;
            match unsafe {
                transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, made.as_raw() as usize)
            } {
                Ok(()) => manager = Some(made),
                Err(e) => tracing::debug!("the transform would not take the GPU's device: {e}"),
            }
        }

        // The encoder's settings, before the stream's types, as Windows'
        // own callers set them.
        let codec_api = transform.cast::<ICodecAPI>().ok();
        if let Some(c) = &codec_api {
            set(
                c,
                &CODECAPI_AVEncCommonRateControlMode,
                variant_u32(RATE_CONTROL_CBR),
            );
            set(c, &CODECAPI_AVEncCommonMeanBitRate, variant_u32(bps));
            set(c, &CODECAPI_AVEncCommonMaxBitRate, variant_u32(bps));
            // A buffer of one frame, in bytes.
            set(
                c,
                &CODECAPI_AVEncCommonBufferSize,
                variant_u32((bps / fps / 8).max(1)),
            );
            // Set both low-latency flags: Microsoft/NVIDIA/AMD MFTs read
            // AVLowLatencyMode while Intel QSV checks AVEncCommonLowLatency.
            let low_lat = set(c, &CODECAPI_AVLowLatencyMode, variant_true());
            let common_low_lat = set(c, &CODECAPI_AVEncCommonLowLatency, variant_true());
            if !low_lat && !common_low_lat {
                tracing::warn!(
                    "Media Foundation transform refused low-latency mode, continuing with defaults"
                );
            }
            if !set(c, &CODECAPI_AVEncCommonRealTime, variant_true()) {
                tracing::debug!("Media Foundation transform refused real-time mode");
            }
            // UINT32 per codecapi.h: 0 disables rate-control frame drops.
            set(c, &CODECAPI_AVEncCommonAllowFrameDrops, variant_u32(0));
            set(c, &CODECAPI_AVEncMPVDefaultBPictureCount, variant_u32(0));
            set(c, &CODECAPI_AVEncMPVGOPOpen, variant_false());
            // No keyframes but the ones asked for: the longest run of
            // pictures the transform accepts.
            if !set(c, &CODECAPI_AVEncMPVGOPSize, variant_u32(4_000_000)) {
                set(c, &CODECAPI_AVEncMPVGOPSize, variant_u32(30_000));
            }
            // 0 = fastest (lowest latency), 100 = highest quality per codecapi.h.
            let quality_vs_speed = match config.preset {
                super::PresetChoice::Auto | super::PresetChoice::P1 => 0,
                super::PresetChoice::P2 => 33,
                super::PresetChoice::P3 => 66,
            };
            set(
                c,
                &CODECAPI_AVEncCommonQualityVsSpeed,
                variant_u32(quality_vs_speed),
            );
        }
        // Long-term references, for recovery frames (`ltr`): how many, and
        // in the upper half trust mode 1, the only one Windows defines.
        // A transform that does not take them recovers with a keyframe.
        let ltr_slots = codec_api.as_ref().map_or(0, |c| {
            if set(
                c,
                &CODECAPI_AVEncVideoLTRBufferControl,
                variant_u32(1 << 16 | ltr::MOST as u32),
            ) {
                ltr::MOST
            } else {
                0
            }
        });

        let output = api.media_type()?;
        unsafe {
            output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            output.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, bps)?;
            output.SetUINT64(&MF_MT_FRAME_SIZE, pack(width, height))?;
            output.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
            output.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            output.SetUINT32(&MF_MT_INTERLACE_MODE, PROGRESSIVE)?;
            output.SetUINT32(
                &MF_MT_MPEG2_PROFILE,
                if subtype == MFVideoFormat_AV1 {
                    AV1_PROFILE_MAIN
                } else if subtype == MFVideoFormat_HEVC && full {
                    HEVC_PROFILE_MAIN_444
                } else if subtype == MFVideoFormat_HEVC {
                    HEVC_PROFILE_MAIN
                } else if config.h264_baseline {
                    H264_PROFILE_BASE
                } else {
                    H264_PROFILE_HIGH
                },
            )?;
            transform
                .SetOutputType(0, &output, 0)
                .with_context(|| format!("it refused {width}x{height} at {fps} fps"))?;
        }
        let input_type = |colors: bool| -> anyhow::Result<IMFMediaType> {
            let input = api.media_type()?;
            unsafe {
                input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                input.SetGUID(&MF_MT_SUBTYPE, &picture_format)?;
                input.SetUINT64(&MF_MT_FRAME_SIZE, pack(width, height))?;
                input.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
                input.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
                input.SetUINT32(&MF_MT_INTERLACE_MODE, PROGRESSIVE)?;
                if colors {
                    // What the picture is: BT.709, limited range.
                    input.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, NOMINAL_RANGE_16_235)?;
                    input.SetUINT32(&MF_MT_YUV_MATRIX, MATRIX_BT709)?;
                    input.SetUINT32(&MF_MT_VIDEO_PRIMARIES, PRIMARIES_BT709)?;
                    input.SetUINT32(&MF_MT_TRANSFER_FUNCTION, TRANSFER_709)?;
                }
            }
            Ok(input)
        };
        // Some transforms refuse a type that says more than they ask.
        if unsafe { transform.SetInputType(0, &input_type(true)?, 0) }.is_err() {
            unsafe { transform.SetInputType(0, &input_type(false)?, 0) }
                .with_context(|| format!("it refused {picture_words} pictures of this size"))?;
        }

        let info = unsafe { transform.GetOutputStreamInfo(0) }
            .context("it would not describe its output")?;
        let provides_output = info.dwFlags
            & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES)
            != 0;
        let output_buffer = if provides_output {
            None
        } else {
            // Room for a frame that would not compress at all.
            Some((
                api.memory_buffer(info.cbSize.max(width * height * 2))?,
                api.sample()?,
            ))
        };
        let input = if manager.is_some() {
            Input::Texture(Vec::new())
        } else {
            let buffer = api.memory_buffer(picture_bytes(width, height, full))?;
            let sample = api.sample()?;
            // SAFETY: live interfaces.
            unsafe { sample.AddBuffer(&buffer)? };
            Input::Memory(buffer, sample)
        };

        let mut said = None;
        if asynchronous {
            let generator: IMFMediaEventGenerator = transform
                .cast()
                .context("it is asynchronous but reports no events")?;
            let (tx, rx) = channel();
            let callback: IMFAsyncCallback = Events {
                generator: generator.clone(),
                said: tx,
            }
            .into();
            unsafe { generator.BeginGetEvent(&callback, None) }
                .context("it would not report its events")?;
            said = Some(rx);
        }
        unsafe {
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .context("it would not begin streaming")?;
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .context("it would not start the stream")?;
        }
        Ok(Started {
            transform,
            codec_api,
            manager,
            said,
            input,
            output_buffer,
            ltr_slots,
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

    /// Waits for an asynchronous transform to say something, and counts it.
    fn hear(&mut self, deadline: Instant, waiting_for: &str) -> anyhow::Result<()> {
        let said = self.said.as_ref().expect("an asynchronous transform");
        let left = deadline.saturating_duration_since(Instant::now());
        match said.recv_timeout(left) {
            Ok(Said::NeedInput) => self.need_input += 1,
            Ok(Said::HaveOutput) => self.have_output += 1,
            Ok(Said::Failed(status)) => bail!("the transform reported a failure ({status:?})"),
            Err(_) => bail!(
                "the transform did not {waiting_for} within {} ms: it is holding frames back",
                ANSWER.as_millis()
            ),
        }
        Ok(())
    }

    /// The picture as a sample the transform takes. One that has not
    /// `changed` since the last frame is not converted or read back again:
    /// the sample that holds it is handed in again.
    fn input_sample(&mut self, changed: bool) -> anyhow::Result<IMFSample> {
        let (width, height) = (self.config.width, self.config.height);
        let sample = match &mut self.input {
            Input::Texture(wrapped) => {
                let (index, texture) = self.nv12.convert(changed);
                if wrapped.len() <= index {
                    wrapped.resize(index + 1, None);
                }
                match &wrapped[index] {
                    Some(sample) => sample.clone(),
                    None => {
                        let mut made = None;
                        // SAFETY: a live texture of the device the
                        // transform was given, and a valid out-pointer.
                        unsafe {
                            (self.api.create_dxgi_buffer)(
                                &ID3D11Texture2D::IID,
                                texture.as_raw(),
                                0,
                                BOOL(0),
                                &mut made,
                            )
                        }
                        .ok()
                        .context("the picture's texture could not be wrapped for the transform")?;
                        let made = made.context("Media Foundation returned no buffer")?;
                        // A texture's buffer says it holds nothing until
                        // told how much it does.
                        // SAFETY: live interfaces.
                        if let Ok(whole) = made.cast::<IMF2DBuffer>()
                            && let Ok(length) = unsafe { whole.GetContiguousLength() }
                        {
                            let _ = unsafe { made.SetCurrentLength(length) };
                        }
                        let sample = self.api.sample()?;
                        // SAFETY: live interfaces.
                        unsafe { sample.AddBuffer(&made)? };
                        wrapped[index] = Some(sample.clone());
                        sample
                    }
                }
            }
            Input::Memory(buffer, sample) => {
                let bytes =
                    picture_bytes(width, height, self.config.format.chroma == Chroma::Yuv444)
                        as usize;
                let mut data = std::ptr::null_mut();
                // SAFETY: a live buffer made with room for `bytes`; the
                // slice is used only until the Unlock below.
                unsafe {
                    buffer.Lock(&mut data, None, None)?;
                    let converted = self
                        .nv12
                        .convert_to_memory(std::slice::from_raw_parts_mut(data, bytes), changed);
                    buffer.Unlock()?;
                    converted?;
                    buffer.SetCurrentLength(bytes as u32)?;
                }
                sample.clone()
            }
        };
        let fps = self.config.fps.max(1) as u64;
        // SAFETY: live interfaces. The times are made up at the opened
        // frame rate, which is what the rate control was told.
        unsafe {
            sample.SetSampleTime((self.frames * 10_000_000 / fps) as i64)?;
            sample.SetSampleDuration((10_000_000 / fps) as i64)?;
        }
        self.frames += 1;
        Ok(sample)
    }

    /// Takes one coded frame from the transform into `self.out`. Returns
    /// what the transform said of it, or `None` when it has none ready.
    fn output(&mut self) -> anyhow::Result<Option<Produced>> {
        for _ in 0..3 {
            let ours = match &self.output_buffer {
                Some((buffer, sample)) => {
                    // The same sample each frame, emptied: nothing the
                    // transform said of the last frame (a keyframe, its
                    // quantizer) is read as this one's.
                    // SAFETY: live interfaces.
                    unsafe {
                        sample.DeleteAllItems()?;
                        sample.RemoveAllBuffers()?;
                        buffer.SetCurrentLength(0)?;
                        sample.AddBuffer(buffer)?;
                    }
                    Some(sample.clone())
                }
                None => None,
            };
            let mut slot = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(ours),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            // SAFETY: one output slot, as the count says, and a valid
            // status pointer.
            let result = unsafe { self.transform.ProcessOutput(0, &mut slot, &mut status) };
            // What the transform put in the slot is this function's to
            // release, whatever the result.
            // SAFETY: each field is taken exactly once.
            let (sample, _events) = unsafe {
                (
                    ManuallyDrop::take(&mut slot[0].pSample),
                    ManuallyDrop::take(&mut slot[0].pEvents),
                )
            };
            match result {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    // The transform settled on its output type: take the
                    // one it offers and ask again.
                    // SAFETY: live interfaces.
                    unsafe {
                        let offered = self.transform.GetOutputAvailableType(0, 0)?;
                        self.transform.SetOutputType(0, &offered, 0)?;
                    }
                    continue;
                }
                Err(e) => return Err(anyhow!(e).context("the transform failed on a frame")),
            }
            let Some(sample) = sample else {
                return Ok(None);
            };
            // SAFETY: live interfaces; the locked bytes are copied out
            // before the Unlock.
            unsafe {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut data, mut length) = (std::ptr::null_mut(), 0u32);
                buffer.Lock(&mut data, None, Some(&mut length))?;
                self.out.clear();
                if !data.is_null() {
                    self.out
                        .extend_from_slice(std::slice::from_raw_parts(data, length as usize));
                }
                buffer.Unlock()?;
            }
            // SAFETY: live interfaces.
            let keyframe =
                unsafe { sample.GetUINT32(&MFSampleExtension_CleanPoint) }.is_ok_and(|v| v != 0);
            // The luma quantizer is the low 16 bits, from transforms that
            // report it.
            let qp = unsafe { sample.GetUINT64(&MFSampleExtension_VideoEncodeQP) }
                .ok()
                .map(|v| (v & 0xffff).min(51) as u8);
            // The slot it marked the frame into in the low 16 bits (all
            // ones for none), the slots it referred to in the high.
            // SAFETY: a live interface.
            let ltr =
                unsafe { sample.GetUINT32(&MFSampleExtension_LongTermReferenceFrameInfo) }.ok();
            return Ok(Some(Produced { keyframe, qp, ltr }));
        }
        bail!("the transform kept changing its output type")
    }

    /// Encodes the picture as it stands.
    pub fn encode(&mut self, force_key: bool) -> anyhow::Result<Encoded<'_>> {
        join_com();
        let started = Instant::now();
        let deadline = started + ANSWER;
        let changed = self.picture.ready();
        let sample = self.input_sample(changed)?;
        if force_key && let Some(c) = &self.codec_api {
            set(c, &CODECAPI_AVEncVideoForceKeyFrame, variant_u32(1));
        }
        let asked = self.ltr.ask(self.made, force_key);
        if let Some(c) = &self.codec_api {
            if let Some(slot) = asked.mark {
                set(
                    c,
                    &CODECAPI_AVEncVideoMarkLTRFrame,
                    variant_u32(slot as u32),
                );
            }
            if asked.refer != 0 {
                // The slots to refer to, and in the upper half the
                // constraint that it refer to those alone.
                set(
                    c,
                    &CODECAPI_AVEncVideoUseLTRFrame,
                    variant_u32(1 << 16 | asked.refer),
                );
            }
        }
        let produced = if self.said.is_some() {
            while self.need_input == 0 {
                self.hear(deadline, "take a frame")?;
            }
            self.need_input -= 1;
            // SAFETY: live interfaces.
            unsafe { self.transform.ProcessInput(0, &sample, 0) }
                .context("the transform would not take a frame")?;
            // One frame in, one frame out: this frame is waited for.
            while self.have_output == 0 {
                self.hear(deadline, "return a frame")?;
            }
            self.have_output -= 1;
            self.output()?
        } else {
            // SAFETY: live interfaces.
            match unsafe { self.transform.ProcessInput(0, &sample, 0) } {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_NOTACCEPTING => {
                    bail!("the transform is holding frames back and takes no more")
                }
                Err(e) => return Err(anyhow!(e).context("the transform would not take a frame")),
            }
            self.output()?
        };
        // No frame came out: what the last one left in `out` is not
        // this one, and it is not sent twice.
        if produced.is_none() {
            self.out.clear();
        }
        let Produced {
            keyframe,
            qp,
            ltr: ltr_info,
        } = produced.unwrap_or_default();
        let codec = self.config.format.codec;
        // Some transforms mark no frame a keyframe; the stream itself says.
        let keyframe =
            keyframe || (force_key && produced.is_some() && Contents::of(codec, &self.out).idr);
        if keyframe && !Contents::of(codec, &self.out).parameter_sets() {
            // A transform that keeps its parameter sets out of the stream
            // gives them with its output type.
            // SAFETY: live interfaces; the blob is copied before it is
            // freed.
            unsafe {
                if let Ok(current) = self.transform.GetOutputCurrentType(0) {
                    let (mut blob, mut length) = (std::ptr::null_mut(), 0u32);
                    if current
                        .GetAllocatedBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, &mut length)
                        .is_ok()
                        && !blob.is_null()
                    {
                        self.sets
                            .remember(codec, std::slice::from_raw_parts(blob, length as usize));
                        CoTaskMemFree(Some(blob.cast()));
                    }
                }
            }
        }
        let (token, recovers_from) = if produced.is_some() {
            let token = self.made;
            self.made += 1;
            let marked = ltr_info
                .map(|v| (v & 0xffff) as usize)
                .filter(|&slot| slot != 0xffff);
            let referred = ltr_info.map(|v| v >> 16);
            let skip = self.ltr.told(asked, token, keyframe, marked, referred);
            (token, skip)
        } else {
            (0, None)
        };
        self.encode_us = started.elapsed().as_micros() as u32;
        let mut data = self.sets.ensure(codec, &self.out, keyframe);
        if keyframe && codec == Codec::H264 {
            self.ltr.ordered = nal::says_no_reordering(data);
            if nal::allow_frame_num_gaps(data, &mut self.gaps_allowed) {
                data = &self.gaps_allowed;
            }
        }
        Ok(Encoded {
            data,
            keyframe,
            qp,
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

    /// Changes the target bitrate while the transform runs.
    pub fn set_bitrate(&mut self, bitrate_kbps: u32) -> anyhow::Result<()> {
        join_com();
        let bps = bitrate_kbps.saturating_mul(1000);
        let api = self
            .codec_api
            .as_ref()
            .context("the transform has no settings that can change while it runs")?;
        ensure!(
            set(api, &CODECAPI_AVEncCommonMeanBitRate, variant_u32(bps)),
            "the transform refused a new bitrate"
        );
        set(api, &CODECAPI_AVEncCommonMaxBitRate, variant_u32(bps));
        let fps = self.config.fps.max(1);
        set(
            api,
            &CODECAPI_AVEncCommonBufferSize,
            variant_u32((bps / fps / 8).max(1)),
        );
        self.config.bitrate_kbps = bitrate_kbps;
        Ok(())
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        // Shutting the transform down ends its event queue, which lets go
        // of the callback that holds it.
        if let Ok(shutdown) = self.transform.cast::<IMFShutdown>() {
            // SAFETY: a live interface.
            let _ = unsafe { shutdown.Shutdown() };
        }
    }
}

/// A transform set up for a stream, before it becomes an encoder.
/// What the transform said of a frame it made.
#[derive(Default, Clone, Copy)]
struct Produced {
    keyframe: bool,
    /// Its quantizer, from transforms that report it.
    qp: Option<u8>,
    /// What it says of long-term references
    /// (`MFSampleExtension_LongTermReferenceFrameInfo`).
    ltr: Option<u32>,
}

struct Started {
    transform: IMFTransform,
    codec_api: Option<ICodecAPI>,
    manager: Option<IMFDXGIDeviceManager>,
    said: Option<Receiver<Said>>,
    input: Input,
    output_buffer: Option<(IMFMediaBuffer, IMFSample)>,
    /// Long-term references it keeps; 0 when it took none.
    ltr_slots: usize,
}
