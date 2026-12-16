//! Direct3D 11 for the Windows GPU encoders: which GPUs this computer has,
//! the picture an encoder reads (`Picture`), and its conversion to NV12 on
//! the GPU for the encoders that take that (`Nv12`).
//!
//! The picture is a BGRA texture that persists between frames, the same
//! contract every encoder has. It gets its pixels one of two ways:
//!
//! - **Linked**: the texture is the capture's own (`Shared`), on the GPU
//!   that shows the screen. Desktop Duplication's changed boxes are copied
//!   into it on that GPU (`crate::windows::capture`), and the encoder
//!   reads it there: the picture never passes through system memory.
//! - **Uploaded**: the encoder makes the texture on its own device and
//!   `upload` copies each changed rectangle into it from system memory.
//!   That is the way for a GPU other than the one showing the screen (a
//!   laptop's second GPU), and for a capture that has no picture on a GPU
//!   (every monitor as one picture, GDI, a display driver that keeps the
//!   desktop in system memory).
//!
//! Colors are converted here, by two small shaders with BT.709
//! limited-range arithmetic (the same numbers as `yuv.rs`), rather than by
//! each vendor's video processor, so every encoder is handed the same
//! NV12 picture and the viewer shows the same colors from all of them.
//!
//! A picture smaller than the source (`EncoderConfig::source`, the screen
//! fitted to the viewer's or scaled for the network) is scaled down the
//! same way, by a shader running the box filter every scaler here uses
//! (`shrink`), from the source texture (the capture's, or the uploaded
//! one) into the texture the encoder reads. Microsoft's software device
//! runs it too, so it works and is the same on every GPU, and in a
//! virtual machine with none.

use super::{EncoderConfig, Link, Pick, Rect, select::Device};
use anyhow::{Context, bail, ensure};
use std::{ffi::c_void, time::Instant};
use windows::{
    Win32::{
        Foundation::{HMODULE, LUID},
        Graphics::{
            Direct3D::{
                D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
                ID3DBlob,
            },
            Direct3D11::{
                D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
                D3D11_BOX, D3D11_BUFFER_DESC, D3D11_CPU_ACCESS_READ,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG,
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
                D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_RENDER_TARGET_VIEW_DESC,
                D3D11_RENDER_TARGET_VIEW_DESC_0, D3D11_RTV_DIMENSION_TEXTURE2D, D3D11_SAMPLER_DESC,
                D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA, D3D11_TEX2D_RTV,
                D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
                D3D11_USAGE_IMMUTABLE, D3D11_USAGE_STAGING, D3D11_VIEWPORT, D3D11CreateDevice,
                ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
                ID3D11PixelShader, ID3D11RenderTargetView, ID3D11SamplerState,
                ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
            },
            Dxgi::{
                Common::{
                    DXGI_FORMAT, DXGI_FORMAT_AYUV, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12,
                    DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM,
                    DXGI_SAMPLE_DESC,
                },
                CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter, IDXGIAdapter1,
                IDXGIDevice, IDXGIFactory1,
            },
        },
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    core::{HRESULT, Interface, PCSTR, s, w},
};

/// A LUID as the one number a `Device` is told by.
pub fn luid(l: LUID) -> u64 {
    ((l.HighPart as u32 as u64) << 32) | l.LowPart as u64
}

/// Microsoft's software adapter, which every Windows has and which has no
/// encoder.
const MICROSOFT: u32 = 0x1414;

fn each_adapter() -> Vec<(IDXGIAdapter1, Device, bool)> {
    let mut out = Vec::new();
    // SAFETY: plain COM enumeration; every result is checked.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return out;
        };
        for i in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(i) else {
                break;
            };
            let Ok(desc) = adapter.GetDesc1() else {
                continue;
            };
            let end = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            // The user-mode driver's version, which is what a driver's
            // release notes and Device Manager show (the last four digits
            // of an NVIDIA one are its release, 32.0.15.6094 being 560.94).
            let driver = adapter
                .CheckInterfaceSupport(&IDXGIDevice::IID)
                .map(|v| {
                    let v = v as u64;
                    format!(
                        "{}.{}.{}.{}",
                        v >> 48,
                        (v >> 32) & 0xffff,
                        (v >> 16) & 0xffff,
                        v & 0xffff
                    )
                })
                .unwrap_or_default();
            let software =
                desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || desc.VendorId == MICROSOFT;
            let device = Device {
                id: luid(desc.AdapterLuid),
                name: String::from_utf16_lossy(&desc.Description[..end])
                    .trim()
                    .to_owned(),
                vendor: desc.VendorId,
                driver,
            };
            out.push((adapter, device, software));
        }
    }
    out
}

/// This computer's GPUs, in the system's order, without Microsoft's
/// software adapter.
pub fn adapters() -> Vec<Device> {
    each_adapter()
        .into_iter()
        .filter(|(_, _, software)| !software)
        .map(|(_, device, _)| device)
        .collect()
}

/// Every display adapter's name, software ones included, for saying what
/// a computer with no GPU encoder has instead.
pub fn adapter_names() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    // Windows lists its software adapter more than once: each name once.
    for (_, device, _) in each_adapter() {
        if !names.contains(&device.name) {
            names.push(device.name);
        }
    }
    names
}

/// "Windows 11 Pro 25H2, build 26200.1234", from the registry.
pub fn windows_version() -> String {
    use windows::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    let key = w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let text = |name| {
        let mut buf = [0u16; 128];
        let mut len = (buf.len() * 2) as u32;
        // SAFETY: a buffer of the stated size in bytes, and NUL-terminated
        // constant names.
        let read = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key,
                name,
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            )
        };
        read.is_ok().then(|| {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..end])
        })
    };
    let mut revision = 0u32;
    let mut len = 4u32;
    // SAFETY: a four-byte buffer for a DWORD.
    let _ = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            w!("UBR"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut revision).cast()),
            Some(&mut len),
        )
    };
    let build = text(w!("CurrentBuild")).unwrap_or_default();
    // Windows 11 still calls itself Windows 10 in ProductName.
    let product = text(w!("ProductName")).unwrap_or_else(|| "Windows".to_owned());
    let product = match build.parse::<u32>() {
        Ok(b) if b >= 22000 => product.replace("Windows 10", "Windows 11"),
        _ => product,
    };
    format!(
        "{product} {}, build {build}.{revision}",
        text(w!("DisplayVersion")).unwrap_or_default()
    )
}

/// A Direct3D 11 device on one adapter, set up for an encoder to share:
/// calls from several threads are serialized, since every vendor's
/// encoder uses the device from threads of its own.
fn create_device(
    adapter: Option<&IDXGIAdapter1>,
) -> anyhow::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut made = None;
    // Video support is what Media Foundation's transforms need of a
    // device; a driver without it still serves the other encoders.
    for video in [
        D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        D3D11_CREATE_DEVICE_FLAG(0),
    ] {
        let (mut device, mut context) = (None, None);
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | video;
        // SAFETY: out-pointers to locals that live across the call.
        let created = unsafe {
            match adapter {
                Some(adapter) => D3D11CreateDevice(
                    adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    flags,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                ),
                // Microsoft's software device, which every Windows has.
                None => D3D11CreateDevice(
                    None::<&IDXGIAdapter>,
                    D3D_DRIVER_TYPE_WARP,
                    HMODULE::default(),
                    flags,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                ),
            }
        };
        match (created, device, context) {
            (Ok(()), Some(device), Some(context)) => {
                made = Some(Ok((device, context)));
                break;
            }
            (Err(e), ..) => made = Some(Err(e)),
            _ => {}
        }
    }
    let (device, context) = made
        .context("Direct3D returned no device")?
        .context("cannot create a Direct3D 11 device on this GPU")?;
    protect(&device);
    Ok((device, context))
}

/// Has Direct3D serialize calls on `device` from several threads.
pub fn protect(device: &ID3D11Device) {
    if let Some(multithread) = multithread(device) {
        // SAFETY: a live interface; the call only sets a flag.
        let _ = unsafe { multithread.SetMultithreadProtected(true) };
    } else {
        tracing::debug!("this Direct3D device has no multithread interface");
    }
}

/// The device's multithread interface: Windows hands it out from the
/// immediate context, and from the device on some versions.
fn multithread(device: &ID3D11Device) -> Option<ID3D11Multithread> {
    // SAFETY: a plain getter on a live device.
    unsafe { device.GetImmediateContext() }
        .ok()
        .and_then(|c| c.cast::<ID3D11Multithread>().ok())
        .or_else(|| device.cast::<ID3D11Multithread>().ok())
}

/// Holds the device's lock (`ID3D11Multithread::Enter`) until dropped, so
/// several calls on the immediate context run as one: protection makes
/// each call whole, not a sequence of them, and an encoder's own threads
/// use the same context (an Intel or AMD transform, AMF). A draw's state
/// is set, used and cleared with nothing of theirs in between.
struct Exclusive<'a>(Option<&'a ID3D11Multithread>);

impl<'a> Exclusive<'a> {
    fn enter(multithread: Option<&'a ID3D11Multithread>) -> Self {
        if let Some(m) = multithread {
            // SAFETY: a live interface; `Drop` leaves as often as this enters.
            unsafe { m.Enter() };
        }
        Self(multithread)
    }
}

impl Drop for Exclusive<'_> {
    fn drop(&mut self) {
        if let Some(m) = self.0 {
            // SAFETY: entered in `enter`, on this thread.
            unsafe { m.Leave() };
        }
    }
}

/// The capture's picture of the screen, on the GPU that shows it: what
/// `Link::Gpu` carries to an encoder on the same GPU.
#[derive(Clone)]
pub struct Shared {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    /// BGRA, `width` by `height`, kept current by the capture.
    pub texture: ID3D11Texture2D,
    /// The adapter, as `Device::id` names it.
    pub luid: u64,
    pub width: u32,
    pub height: u32,
}

// SAFETY: the device is free-threaded and multithread-protected; the
// context and texture are only used by the capture thread, which owns both
// the capture and the encoder that holds this.
unsafe impl Send for Shared {}
// SAFETY: as above; shared references are only read for their pointers.
unsafe impl Sync for Shared {}

/// A BGRA texture usable as an encoder's input and as a shader's source.
pub fn bgra_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> anyhow::Result<ID3D11Texture2D> {
    texture(
        device,
        width,
        height,
        DXGI_FORMAT_B8G8R8A8_UNORM,
        (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        false,
    )
    .context("cannot make the picture's texture on the GPU")
}

fn texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    bind: u32,
    staging: bool,
) -> anyhow::Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: if staging {
            D3D11_USAGE_STAGING
        } else {
            D3D11_USAGE_DEFAULT
        },
        BindFlags: bind,
        CPUAccessFlags: if staging {
            D3D11_CPU_ACCESS_READ.0 as u32
        } else {
            0
        },
        MiscFlags: 0,
    };
    let mut made = None;
    // SAFETY: desc and the out-pointer are locals that outlive the call.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut made)) }?;
    made.context("Direct3D returned no texture")
}

/// The picture an encoder encodes: a BGRA texture that persists between
/// frames, the capture's own or one this encoder uploads into, or one
/// scaled down from either.
pub struct Picture {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    /// What the encoder reads: `width` by `height`.
    pub texture: ID3D11Texture2D,
    pub width: u32,
    pub height: u32,
    /// What uploads go to, or the capture keeps current: `texture`
    /// itself, or the larger source it is scaled from.
    source: ID3D11Texture2D,
    source_size: (u32, u32),
    /// The pass that scales `source` into `texture`, when they differ.
    shrink: Option<Box<Shrink>>,
    /// Whether the texture is the capture's, kept current there.
    linked: bool,
    upload_us: u32,
    /// Whether something was uploaded since the last `ready`.
    uploaded: bool,
    /// Whether the source changed since the last `ready`: uploaded, or
    /// changed by the capture where it keeps it (`touched`). A new
    /// picture has changed.
    changed: bool,
    multithread: Option<ID3D11Multithread>,
}

// SAFETY: the device is free-threaded and multithread-protected; the
// context is used through `&mut self`, from one thread at a time.
unsafe impl Send for Picture {}

impl Picture {
    /// The capture's picture when it is on the GPU `pick` names and of
    /// this size; otherwise a texture of this encoder's own, on a device
    /// made on that GPU (or on Microsoft's software device, for a pick
    /// that names no GPU).
    ///
    /// The picture is `config.width` by `config.height`; a larger
    /// `config.source` is scaled down to it on the GPU before each encode
    /// (`ready`).
    pub fn open(pick: &Pick, link: &Link, config: &EncoderConfig) -> anyhow::Result<Self> {
        let (width, height) = (config.width, config.height);
        ensure!(
            width >= 16 && height >= 16 && width.is_multiple_of(2) && height.is_multiple_of(2),
            "a {width}x{height} picture cannot be encoded: both sides must be even"
        );
        let source_size = config.scaled_from().unwrap_or((width, height));
        let (device, context, source, linked) = Self::source(pick, link, source_size)?;
        let (texture, shrink) = if source_size == (width, height) {
            (source.clone(), None)
        } else {
            let texture = bgra_texture(&device, width, height)?;
            let shrink = Shrink::new(&device, &source, &texture, source_size, (width, height))
                .context("cannot scale the picture on the GPU")?;
            (texture, Some(Box::new(shrink)))
        };
        Ok(Self {
            multithread: multithread(&device),
            device,
            context,
            texture,
            width,
            height,
            source,
            source_size,
            shrink,
            linked,
            upload_us: 0,
            uploaded: false,
            changed: true,
        })
    }

    /// The source's texture, its device and whether it is the capture's.
    fn source(
        pick: &Pick,
        link: &Link,
        (width, height): (u32, u32),
    ) -> anyhow::Result<(ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, bool)> {
        // A pick that names no GPU (Microsoft's software encoder, which
        // stands in for a GPU's in a test) takes whichever the capture is
        // on.
        if let Link::Gpu(shared) = link
            && (shared.luid == pick.device.id || pick.device.id == 0)
            && (shared.width, shared.height) == (width, height)
        {
            return Ok((
                shared.device.clone(),
                shared.context.clone(),
                shared.texture.clone(),
                true,
            ));
        }
        let (device, context) = if pick.device.id == 0 {
            create_device(None)?
        } else {
            let adapter = each_adapter()
                .into_iter()
                .find(|(_, device, _)| device.id == pick.device.id)
                .map(|(adapter, ..)| adapter)
                .with_context(|| format!("{} is no longer in this computer", pick.device.name))?;
            create_device(Some(&adapter))?
        };
        let texture = bgra_texture(&device, width, height)?;
        Ok((device, context, texture, false))
    }

    /// Scales the source into the picture, when it is larger and has
    /// changed since the last encode. Returns whether the picture changed:
    /// a frame that only sharpens a still picture draws nothing on the
    /// GPU, which a game is using.
    pub fn ready(&mut self) -> bool {
        let changed = std::mem::take(&mut self.changed);
        if let Some(shrink) = &self.shrink
            && changed
        {
            let started = Instant::now();
            shrink.run(&self.context, self.multithread.as_ref());
            // The scaling counts with the upload before it, if there was one.
            let upload = if std::mem::take(&mut self.uploaded) {
                self.upload_us
            } else {
                0
            };
            self.upload_us = upload + started.elapsed().as_micros() as u32;
        }
        changed
    }

    /// The capture changed the source where it keeps it (a linked
    /// picture): the next `ready` takes it.
    pub fn touched(&mut self) {
        self.changed = true;
    }

    /// Whether the capture keeps this picture current on the GPU, so
    /// nothing is uploaded.
    pub fn linked(&self) -> bool {
        self.linked
    }

    /// Copies `rect` into the texture from system memory.
    pub fn upload(&mut self, pixels: &[u8], stride: usize, rect: Rect) -> anyhow::Result<()> {
        ensure!(
            !self.linked,
            "this encoder reads the capture's picture on the GPU and takes no uploads"
        );
        ensure!(rect.width > 0 && rect.height > 0, "empty upload");
        ensure!(
            rect.x + rect.width <= self.source_size.0 && rect.y + rect.height <= self.source_size.1,
            "upload rectangle {}x{} at {},{} is outside the frame",
            rect.width,
            rect.height,
            rect.x,
            rect.y
        );
        let needed = stride * (rect.height as usize - 1) + rect.width as usize * 4;
        ensure!(
            pixels.len() >= needed && stride >= rect.width as usize * 4,
            "{} bytes is too few for a {}x{} upload",
            pixels.len(),
            rect.width,
            rect.height
        );
        let started = Instant::now();
        let region = D3D11_BOX {
            left: rect.x,
            top: rect.y,
            front: 0,
            right: rect.x + rect.width,
            bottom: rect.y + rect.height,
            back: 1,
        };
        // SAFETY: the texture is live, the box lies within it, and
        // `pixels` covers every row the copy reads (checked above).
        unsafe {
            self.context.UpdateSubresource(
                &self.source,
                0,
                Some(&region),
                pixels.as_ptr().cast(),
                stride as u32,
                0,
            )
        };
        self.upload_us = started.elapsed().as_micros() as u32;
        self.uploaded = true;
        self.changed = true;
        Ok(())
    }

    pub fn upload_us(&self) -> u32 {
        self.upload_us
    }

    /// Whether the GPU went away under this device (a driver restart, a
    /// GPU unplugged), and why.
    pub fn lost(&self) -> Option<String> {
        // SAFETY: a plain getter on a live device.
        unsafe { self.device.GetDeviceRemovedReason() }
            .err()
            .map(|e| format!("the GPU's device was lost ({e})"))
    }
}

/// The shaders that turn the BGRA picture into NV12: BT.709, limited
/// range. One triangle covers the target; the luma pass writes one sample
/// a pixel, and the chroma pass, at half the size, averages each 2x2
/// block through the sampler.
const SHADERS: &str = r"
Texture2D picture : register(t0);
SamplerState smooth : register(s0);
struct Corner { float4 at : SV_Position; float2 uv : TEXCOORD0; };
Corner corner(uint id : SV_VertexID) {
    Corner c;
    c.uv = float2((id << 1) & 2, id & 2);
    c.at = float4(c.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return c;
}
float luma(Corner c) : SV_Target {
    float3 rgb = picture.Sample(smooth, c.uv).rgb;
    return dot(rgb, float3(0.2126, 0.7152, 0.0722)) * (219.0 / 255.0) + 16.0 / 255.0;
}
float2 chroma(Corner c) : SV_Target {
    float3 rgb = picture.Sample(smooth, c.uv).rgb;
    float u = dot(rgb, float3(-0.114572, -0.385428, 0.5));
    float v = dot(rgb, float3(0.5, -0.454153, -0.045847));
    return float2(u, v) * (224.0 / 255.0) + 128.0 / 255.0;
}
float4 vuya(Corner c) : SV_Target {
    float3 rgb = picture.Sample(smooth, c.uv).rgb;
    float y = dot(rgb, float3(0.2126, 0.7152, 0.0722)) * (219.0 / 255.0) + 16.0 / 255.0;
    float u = dot(rgb, float3(-0.114572, -0.385428, 0.5)) * (224.0 / 255.0) + 128.0 / 255.0;
    float v = dot(rgb, float3(0.5, -0.454153, -0.045847)) * (224.0 / 255.0) + 128.0 / 255.0;
    return float4(v, u, y, 1);
}
cbuffer Sizes : register(b0) { uint2 source_size; uint2 target_size; };
float4 shrink(Corner c) : SV_Target {
    uint2 p = uint2(c.at.xy);
    uint2 lo = p * source_size / target_size;
    uint2 hi = max((p + 1) * source_size / target_size, lo + 1);
    float3 sum = 0;
    [loop] for (uint y = lo.y; y < hi.y; y++) {
        [loop] for (uint x = lo.x; x < hi.x; x++) {
            sum += picture.Load(int3(x, y, 0)).rgb;
        }
    }
    uint2 n = hi - lo;
    return float4(sum / (n.x * n.y), 1);
}
";

type D3DCompile = unsafe extern "system" fn(
    *const c_void,
    usize,
    PCSTR,
    *const c_void,
    *mut c_void,
    PCSTR,
    PCSTR,
    u32,
    u32,
    *mut Option<ID3DBlob>,
    *mut Option<ID3DBlob>,
) -> HRESULT;

/// Compiles one entry point of `SHADERS` with Windows' own shader
/// compiler, opened at run time from System32, where every Windows since
/// 8.1 has it.
fn compile(entry: PCSTR, target: PCSTR) -> anyhow::Result<Vec<u8>> {
    // SAFETY: a constant library name, searched for in System32 only.
    let library =
        unsafe { LoadLibraryExW(w!("d3dcompiler_47.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .context("Windows' shader compiler (d3dcompiler_47.dll) is not in System32")?;
    // SAFETY: a live module and a constant name.
    let function = unsafe { GetProcAddress(library, s!("D3DCompile")) }
        .context("d3dcompiler_47.dll has no D3DCompile")?;
    // SAFETY: `D3DCompile` has had this signature in every version of the
    // library; the pointer is not null (checked above).
    let function: D3DCompile = unsafe { std::mem::transmute(function) };
    let (mut code, mut errors) = (None, None);
    // SAFETY: the source is a constant of the stated length, the names are
    // NUL-terminated constants, and both out-pointers are valid locals.
    let hr = unsafe {
        function(
            SHADERS.as_ptr().cast(),
            SHADERS.len(),
            PCSTR::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            entry,
            target,
            0,
            0,
            &mut code,
            &mut errors,
        )
    };
    let blob = |b: &ID3DBlob| {
        // SAFETY: a live blob's buffer and its own size.
        unsafe {
            std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize())
                .to_vec()
        }
    };
    match (hr.is_ok(), code) {
        (true, Some(code)) => Ok(blob(&code)),
        _ => bail!(
            "Windows' shader compiler refused the color conversion ({hr:?}: {})",
            errors.map_or_else(String::new, |e| String::from_utf8_lossy(&blob(&e))
                .trim()
                .to_owned())
        ),
    }
}

/// The box filter as a shader pass: from a larger BGRA texture into a
/// smaller one, every pixel of it.
struct Shrink {
    corner: ID3D11VertexShader,
    shader: ID3D11PixelShader,
    source: ID3D11ShaderResourceView,
    target: ID3D11RenderTargetView,
    sizes: ID3D11Buffer,
    size: (u32, u32),
}

impl Shrink {
    fn new(
        device: &ID3D11Device,
        source: &ID3D11Texture2D,
        target: &ID3D11Texture2D,
        from: (u32, u32),
        to: (u32, u32),
    ) -> anyhow::Result<Self> {
        let (corner_code, shader_code) = (
            compile(s!("corner"), s!("vs_4_0"))?,
            compile(s!("shrink"), s!("ps_4_0"))?,
        );
        let sizes = [from.0, from.1, to.0, to.1];
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: std::mem::size_of_val(&sizes) as u32,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: sizes.as_ptr().cast(),
            ..Default::default()
        };
        let (mut corner, mut shader, mut view, mut rtv, mut buffer) =
            (None, None, None, None, None);
        // SAFETY: live interfaces, bytecode the compiler just returned, a
        // description and initial data that outlive the calls, and
        // out-pointers to locals.
        unsafe {
            device.CreateVertexShader(&corner_code, None, Some(&mut corner))?;
            device.CreatePixelShader(&shader_code, None, Some(&mut shader))?;
            device
                .CreateShaderResourceView(source, None, Some(&mut view))
                .context("the source's texture cannot be read by a shader")?;
            device
                .CreateRenderTargetView(target, None, Some(&mut rtv))
                .context("the picture's texture cannot be drawn into")?;
            device.CreateBuffer(&desc, Some(&data), Some(&mut buffer))?;
        }
        Ok(Self {
            corner: corner.context("Direct3D returned no shader")?,
            shader: shader.context("Direct3D returned no shader")?,
            source: view.context("Direct3D returned no view")?,
            target: rtv.context("Direct3D returned no view")?,
            sizes: buffer.context("Direct3D returned no buffer")?,
            size: to,
        })
    }

    /// Draws the whole picture from the source, on `context`, and hands
    /// the draw to the GPU at once, ahead of what the encoder submits.
    fn run(&self, context: &ID3D11DeviceContext, multithread: Option<&ID3D11Multithread>) {
        let viewport = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: self.size.0 as f32,
            Height: self.size.1 as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let whole = Exclusive::enter(multithread);
        // SAFETY: live interfaces of one device; the slices are locals
        // that outlive each call. Set only the pipeline slots this draw
        // uses and unbind our SRV/RTV after so capture and encoders see no
        // hazard, without wiping the entire context state twice a frame.
        unsafe {
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.corner, None);
            context.PSSetShader(&self.shader, None);
            context.PSSetShaderResources(0, Some(&[Some(self.source.clone())]));
            context.PSSetConstantBuffers(0, Some(&[Some(self.sizes.clone())]));
            context.OMSetBlendState(None, None, u32::MAX);
            context.OMSetDepthStencilState(None, 0);
            context.OMSetRenderTargets(Some(&[Some(self.target.clone())]), None);
            context.RSSetState(None);
            context.RSSetViewports(Some(&[viewport]));
            context.Draw(3, 0);
            context.OMSetRenderTargets(Some(&[None]), None);
            context.PSSetShaderResources(0, Some(&[None]));
        }
        drop(whole);
        // SAFETY: a live context; the draw is whole already.
        unsafe { context.Flush() };
    }
}

// SAFETY: as for `Picture`, whose device these are.
unsafe impl Send for Shrink {}

/// How many NV12 textures take turns. An encoder may still be reading the
/// one it was last handed while the next frame is converted, so the same
/// one is not written again until three more have gone by.
const RING: usize = 4;

struct Target {
    texture: ID3D11Texture2D,
    /// NV12's luma plane, or the whole AYUV texture.
    luma: ID3D11RenderTargetView,
    /// NV12's chroma plane; none in AYUV.
    chroma: Option<ID3D11RenderTargetView>,
}

/// Converts a `Picture` to NV12 on its GPU, into textures an encoder
/// takes as input; or, for 4:4:4, to packed AYUV (`DXGI_FORMAT_AYUV`, V
/// U Y A in each pixel's bytes), a chroma sample for every pixel.
pub struct Nv12 {
    /// AYUV instead of NV12.
    full: bool,
    context: ID3D11DeviceContext,
    multithread: Option<ID3D11Multithread>,
    /// The ring's texture last converted into, which holds the picture
    /// until it changes.
    last: Option<usize>,
    source: ID3D11ShaderResourceView,
    corner: ID3D11VertexShader,
    luma: ID3D11PixelShader,
    chroma: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    ring: Vec<Target>,
    next: usize,
    /// For encoders that take their input from system memory.
    staging: Option<ID3D11Texture2D>,
    width: u32,
    height: u32,
}

// SAFETY: as for `Picture`, whose device and context these are.
unsafe impl Send for Nv12 {}

impl Nv12 {
    /// `full` makes AYUV, for 4:4:4.
    pub fn new(picture: &Picture, full: bool) -> anyhow::Result<Self> {
        let device = &picture.device;
        let (width, height) = (picture.width, picture.height);
        let (corner_code, luma_code, chroma_code) = (
            compile(s!("corner"), s!("vs_4_0"))?,
            if full {
                compile(s!("vuya"), s!("ps_4_0"))?
            } else {
                compile(s!("luma"), s!("ps_4_0"))?
            },
            compile(s!("chroma"), s!("ps_4_0"))?,
        );
        let (mut source, mut corner, mut luma, mut chroma, mut sampler) =
            (None, None, None, None, None);
        let sampling = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        // SAFETY: live interfaces, bytecode the compiler just returned,
        // and out-pointers to locals.
        unsafe {
            device
                .CreateShaderResourceView(&picture.texture, None, Some(&mut source))
                .context("the picture's texture cannot be read by a shader")?;
            device.CreateVertexShader(&corner_code, None, Some(&mut corner))?;
            device.CreatePixelShader(&luma_code, None, Some(&mut luma))?;
            device.CreatePixelShader(&chroma_code, None, Some(&mut chroma))?;
            device.CreateSamplerState(&sampling, Some(&mut sampler))?;
        }
        let (format, words) = if full {
            (DXGI_FORMAT_AYUV, "AYUV")
        } else {
            (DXGI_FORMAT_NV12, "NV12")
        };
        let ring = (0..RING)
            .map(|_| {
                let texture = texture(
                    device,
                    width,
                    height,
                    format,
                    (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    false,
                )
                .with_context(|| {
                    format!("this GPU's driver makes no {words} texture a shader can draw into")
                })?;
                let plane = |format| {
                    let desc = D3D11_RENDER_TARGET_VIEW_DESC {
                        Format: format,
                        ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                        Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 {
                            Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 },
                        },
                    };
                    let mut view = None;
                    // SAFETY: a live texture, a local description and a
                    // local out-pointer.
                    unsafe {
                        device.CreateRenderTargetView(&texture, Some(&desc), Some(&mut view))
                    }
                    .with_context(|| format!("this GPU's driver cannot draw into {words}"))?;
                    view.context("Direct3D returned no view")
                };
                // AYUV is drawn as RGBA: V, U, Y, A in R, G, B, A.
                Ok(if full {
                    Target {
                        luma: plane(DXGI_FORMAT_R8G8B8A8_UNORM)?,
                        chroma: None,
                        texture,
                    }
                } else {
                    Target {
                        luma: plane(DXGI_FORMAT_R8_UNORM)?,
                        chroma: Some(plane(DXGI_FORMAT_R8G8_UNORM)?),
                        texture,
                    }
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        Ok(Self {
            full,
            context: picture.context.clone(),
            multithread: picture.multithread.clone(),
            last: None,
            source: source.context("Direct3D returned no view")?,
            corner: corner.context("Direct3D returned no shader")?,
            luma: luma.context("Direct3D returned no shader")?,
            chroma: chroma.context("Direct3D returned no shader")?,
            sampler: sampler.context("Direct3D returned no sampler")?,
            ring,
            next: 0,
            staging: None,
            width,
            height,
        })
    }

    /// Converts the picture as it stands and returns the NV12 texture
    /// that holds it, with its place in the ring. The texture stays
    /// untouched for the next three calls. A picture that has not
    /// `changed` (`Picture::ready`) since the last call is not converted
    /// again: the texture that already holds it is returned.
    pub fn convert(&mut self, changed: bool) -> (usize, &ID3D11Texture2D) {
        if !changed && let Some(index) = self.last {
            return (index, &self.ring[index].texture);
        }
        let index = self.next;
        self.last = Some(index);
        let target = &self.ring[index];
        self.next = (self.next + 1) % self.ring.len();
        let pass =
            |view: &ID3D11RenderTargetView, shader: &ID3D11PixelShader, width: u32, height: u32| {
                let viewport = D3D11_VIEWPORT {
                    TopLeftX: 0.0,
                    TopLeftY: 0.0,
                    Width: width as f32,
                    Height: height as f32,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                };
                // SAFETY: live interfaces of one device; the slices are locals
                // that outlive each call.
                unsafe {
                    self.context
                        .OMSetRenderTargets(Some(&[Some(view.clone())]), None);
                    self.context.RSSetViewports(Some(&[viewport]));
                    self.context.PSSetShader(shader, None);
                    self.context.Draw(3, 0);
                }
            };
        let whole = Exclusive::enter(self.multithread.as_ref());
        // SAFETY: live interfaces of one device. Set only the pipeline
        // slots these two draws use and unbind SRV/RTV after so capture
        // and encoders see no hazard, without wiping the whole context.
        unsafe {
            self.context.IASetInputLayout(None);
            self.context
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&self.corner, None);
            self.context
                .PSSetShaderResources(0, Some(&[Some(self.source.clone())]));
            self.context
                .PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            self.context.OMSetBlendState(None, None, u32::MAX);
            self.context.OMSetDepthStencilState(None, 0);
            self.context.RSSetState(None);
        }
        pass(&target.luma, &self.luma, self.width, self.height);
        if let Some(chroma) = &target.chroma {
            pass(chroma, &self.chroma, self.width / 2, self.height / 2);
        }
        // SAFETY: as above.
        unsafe {
            self.context.OMSetRenderTargets(Some(&[None]), None);
            self.context.PSSetShaderResources(0, Some(&[None]));
        }
        drop(whole);
        // Flushing hands the draws to the GPU now, ahead of whatever the
        // encoder's own threads submit to read the result.
        // SAFETY: a live context.
        unsafe { self.context.Flush() };
        (index, &target.texture)
    }

    /// Converts the picture and copies the result to system memory as
    /// NV12: the luma rows, then the interleaved chroma rows, each `width`
    /// bytes with no padding. For an encoder that takes its input from
    /// memory. Whether it did: a picture that has not `changed` since the
    /// last call is still in `out` from then, and nothing is read back.
    pub fn convert_to_memory(&mut self, out: &mut [u8], changed: bool) -> anyhow::Result<bool> {
        let (width, height) = (self.width as usize, self.height as usize);
        // NV12 maps as the luma rows, then the chroma rows, at one pitch;
        // AYUV as rows of four bytes a pixel.
        let (row_bytes, rows) = if self.full {
            (width * 4, height)
        } else {
            (width, height * 3 / 2)
        };
        ensure!(
            out.len() >= row_bytes * rows,
            "the picture's buffer is too small"
        );
        if !changed && self.last.is_some() {
            return Ok(false);
        }
        if self.staging.is_none() {
            // SAFETY: a plain getter on a live context.
            let device =
                unsafe { self.context.GetDevice() }.context("the context has no device")?;
            let format = if self.full {
                DXGI_FORMAT_AYUV
            } else {
                DXGI_FORMAT_NV12
            };
            self.staging = Some(
                texture(&device, self.width, self.height, format, 0, true)
                    .context("this GPU's driver makes no texture the CPU can read it from")?,
            );
        }
        let converted = self.convert(true).1.clone();
        let staging = self.staging.as_ref().expect("made above");
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both textures are live, of one device, format and size;
        // the staging texture is CPU-readable, and Map waits for the copy.
        unsafe {
            self.context.CopyResource(staging, &converted);
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }
        .context("cannot read the converted picture")?;
        let pitch = mapped.RowPitch as usize;
        let ok = pitch >= row_bytes && !mapped.pData.is_null();
        if ok {
            for row in 0..rows {
                // SAFETY: the mapping holds `rows` rows of `pitch` bytes,
                // of which the first `row_bytes` are the picture's.
                let src = unsafe {
                    std::slice::from_raw_parts(
                        (mapped.pData as *const u8).add(row * pitch),
                        row_bytes,
                    )
                };
                out[row * row_bytes..][..row_bytes].copy_from_slice(src);
            }
        }
        // SAFETY: mapped above.
        unsafe { self.context.Unmap(staging, 0) };
        ensure!(ok, "the driver mapped the picture with too short a row");
        Ok(true)
    }
}
