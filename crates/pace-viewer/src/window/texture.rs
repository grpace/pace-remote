//! Where the picture is drawn from: SDL textures for decoded frames, and
//! the GPU's own images where the decoder hands them over in place.

use super::*;

/// A streaming YUV texture created with an explicit colorspace, which the
/// safe wrapper cannot express.
pub(super) struct VideoTexture {
    pub(super) raw: *mut sys::SDL_Texture,
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) color: ColorInfo,
    pub(super) layout: Layout,
    /// Sampled without filtering (`filter`); linear from the start.
    nearest: bool,
}

impl VideoTexture {
    pub(super) fn new(
        renderer: *mut sys::SDL_Renderer,
        width: usize,
        height: usize,
        color: ColorInfo,
        layout: Layout,
    ) -> anyhow::Result<Self> {
        let format = match layout {
            Layout::I420 => sys::SDL_PIXELFORMAT_IYUV,
            Layout::Nv12 => sys::SDL_PIXELFORMAT_NV12,
            // Bytes B, G, R, X in memory on little-endian machines.
            Layout::Bgrx => sys::SDL_PIXELFORMAT_XRGB8888,
        };
        let colorspace = match layout {
            // Already converted with the stream's own matrix.
            Layout::Bgrx => sys::SDL_COLORSPACE_SRGB,
            _ => colorspace(color),
        };
        // SAFETY: `renderer` is the live renderer of the canvas that outlives
        // this texture; the property set is created and destroyed here.
        let raw = unsafe {
            let props = sys::SDL_CreateProperties();
            let set = |name, value: i64| sys::SDL_SetNumberProperty(props, name, value);
            set(
                sys::SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
                colorspace.0 as i64,
            );
            set(sys::SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER, format.0 as i64);
            set(
                sys::SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
                sys::SDL_TEXTUREACCESS_STREAMING.0 as i64,
            );
            set(sys::SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER, width as i64);
            set(sys::SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER, height as i64);
            let raw = sys::SDL_CreateTextureWithProperties(renderer, props);
            sys::SDL_DestroyProperties(props);
            raw
        };
        if raw.is_null() {
            return Err(anyhow!(
                "couldn't create a {width}x{height} video texture: {}",
                sdl3::get_error()
            ));
        }
        // SAFETY: `raw` was just created.
        unsafe { sys::SDL_SetTextureScaleMode(raw, sys::SDL_SCALEMODE_LINEAR) };
        Ok(Self {
            raw,
            width,
            height,
            color,
            layout,
            nearest: false,
        })
    }

    /// Samples the picture without filtering, or with. Drawn pixel for
    /// pixel the two show the same brightness, and the color, kept at half
    /// size in 4:2:0, is repeated rather than blended between samples. A
    /// GPU filters for nothing; a software rasterizer spends most of the
    /// viewer's CPU on it (`View::software`).
    pub(super) fn filter(&mut self, nearest: bool) {
        if self.nearest != nearest {
            self.nearest = nearest;
            let mode = if nearest {
                sys::SDL_SCALEMODE_NEAREST
            } else {
                sys::SDL_SCALEMODE_LINEAR
            };
            // SAFETY: `raw` is a live texture this struct owns.
            unsafe { sys::SDL_SetTextureScaleMode(self.raw, mode) };
        }
    }

    /// Whether `dst` puts each of the picture's pixels on one of the
    /// window's: its size, at a whole-pixel place.
    pub(super) fn pixel_for_pixel(&self, dst: &sys::SDL_FRect) -> bool {
        dst.w == self.width as f32
            && dst.h == self.height as f32
            && dst.x.fract() == 0.0
            && dst.y.fract() == 0.0
    }

    pub(super) fn upload(&mut self, frame: &Decoded) -> anyhow::Result<()> {
        let chroma_w = frame.width.div_ceil(2);
        // SAFETY: the planes hold width x height (and half-size chroma)
        // tightly packed bytes, or 4 bytes a pixel for BGRX, matching the
        // pitches given, and the texture has the same dimensions and layout
        // (the caller recreates it when they change).
        let ok = unsafe {
            match self.layout {
                Layout::I420 => sys::SDL_UpdateYUVTexture(
                    self.raw,
                    std::ptr::null(),
                    frame.y.as_ptr(),
                    frame.width as i32,
                    frame.u.as_ptr(),
                    chroma_w as i32,
                    frame.v.as_ptr(),
                    chroma_w as i32,
                ),
                Layout::Nv12 => sys::SDL_UpdateNVTexture(
                    self.raw,
                    std::ptr::null(),
                    frame.y.as_ptr(),
                    frame.width as i32,
                    frame.u.as_ptr(),
                    (chroma_w * 2) as i32,
                ),
                Layout::Bgrx => sys::SDL_UpdateTexture(
                    self.raw,
                    std::ptr::null(),
                    frame.y.as_ptr().cast(),
                    (frame.width * 4) as i32,
                ),
            }
        };
        if !ok {
            return Err(anyhow!(
                "couldn't upload a video frame: {}",
                sdl3::get_error()
            ));
        }
        Ok(())
    }
}

impl Drop for VideoTexture {
    fn drop(&mut self) {
        // SAFETY: `raw` is a texture this struct owns, destroyed only here,
        // and dropped before the renderer (declared after the canvas).
        unsafe { sys::SDL_DestroyTexture(self.raw) }
    }
}

/// The renderer's name for the rasterizer it draws with, when that is
/// the CPU doing a GPU's work: Mesa's llvmpipe on a computer or virtual
/// machine without a GPU driver, Windows' WARP (its Basic Render Driver),
/// or SDL's own software renderer. `None` on a GPU, and when it cannot be
/// told. Must be called on the window's thread, where SDL's OpenGL
/// renderer left its context current.
pub(super) fn software_rasterizer(renderer: *mut sys::SDL_Renderer, name: &str) -> Option<String> {
    match name {
        "software" => Some("SDL's software renderer".to_owned()),
        "opengl" | "opengles2" => {
            // SAFETY: plain queries of SDL's current context, which is the
            // renderer's when its window is current on this thread (checked
            // first); `glGetString` takes no pointers and returns NULL or a
            // static string, copied at once.
            unsafe {
                let window = sys::SDL_GetRenderWindow(renderer);
                if window.is_null()
                    || sys::SDL_GL_GetCurrentWindow() != window
                    || sys::SDL_GL_GetCurrentContext().is_null()
                {
                    return None;
                }
                let get = sys::SDL_GL_GetProcAddress(c"glGetString".as_ptr())?;
                let get: unsafe extern "system" fn(u32) -> *const std::ffi::c_char =
                    std::mem::transmute(get);
                const GL_RENDERER: u32 = 0x1F01;
                let said = get(GL_RENDERER);
                if said.is_null() {
                    return None;
                }
                let said = std::ffi::CStr::from_ptr(said)
                    .to_string_lossy()
                    .into_owned();
                let lower = said.to_lowercase();
                [
                    "llvmpipe",
                    "softpipe",
                    "software rasterizer",
                    "swrast",
                    "swiftshader",
                    "gdi generic",
                    "basic render",
                ]
                .iter()
                .any(|s| lower.contains(s))
                .then_some(said)
            }
        }
        #[cfg(windows)]
        "direct3d11" => {
            // SAFETY: the renderer is live; SDL returns its own device,
            // which lives as long as the renderer, or NULL, which the shim
            // takes as not software.
            let software = unsafe {
                let device = sys::SDL_GetPointerProperty(
                    sys::SDL_GetRendererProperties(renderer),
                    sys::SDL_PROP_RENDERER_D3D11_DEVICE_POINTER,
                    std::ptr::null_mut(),
                );
                pace_viewer::decode::d3d11_software(device)
            };
            software.then(|| "WARP".to_owned())
        }
        _ => None,
    }
}

/// SDL's name for how a stream's samples map to RGB.
pub(crate) fn colorspace(color: ColorInfo) -> sys::SDL_Colorspace {
    match (color.bt709, color.full_range) {
        (true, false) => sys::SDL_COLORSPACE_BT709_LIMITED,
        (true, true) => sys::SDL_COLORSPACE_BT709_FULL,
        (false, false) => sys::SDL_COLORSPACE_BT601_LIMITED,
        (false, true) => sys::SDL_COLORSPACE_BT601_FULL,
    }
}

/// A Vulkan renderer for `window` on the decoder's own device, so decoded
/// pictures can be drawn without leaving the GPU. The window must have
/// been made for Vulkan. Also returns the surface, which the caller
/// destroys after the renderer.
pub(super) fn vulkan_renderer(
    window: *mut sys::SDL_Window,
    device: &VulkanDevice,
) -> anyhow::Result<(*mut sys::SDL_Renderer, sys::VkSurfaceKHR)> {
    // SAFETY: `window` is a live window made with the Vulkan flag, and the
    // handles are the decoder's live instance and devices, which the
    // caller keeps open for as long as the renderer.
    unsafe {
        let instance = device.instance.cast();
        if !sys::SDL_Vulkan_GetPresentationSupport(
            instance,
            device.physical_device.cast(),
            device.graphics_family,
        ) {
            return Err(anyhow!("its graphics queue cannot present to this display"));
        }
        let mut surface: sys::VkSurfaceKHR = std::mem::zeroed();
        if !sys::SDL_Vulkan_CreateSurface(window, instance, std::ptr::null(), &mut surface) {
            return Err(anyhow!("no surface for the window: {}", sdl3::get_error()));
        }
        let props = sys::SDL_CreateProperties();
        let pointer = |name, value: *mut std::ffi::c_void| {
            sys::SDL_SetPointerProperty(props, name, value);
        };
        let number = |name, value: i64| {
            sys::SDL_SetNumberProperty(props, name, value);
        };
        sys::SDL_SetStringProperty(
            props,
            sys::SDL_PROP_RENDERER_CREATE_NAME_STRING,
            c"vulkan".as_ptr(),
        );
        pointer(sys::SDL_PROP_RENDERER_CREATE_WINDOW_POINTER, window.cast());
        pointer(
            sys::SDL_PROP_RENDERER_CREATE_VULKAN_INSTANCE_POINTER,
            device.instance,
        );
        number(
            sys::SDL_PROP_RENDERER_CREATE_VULKAN_SURFACE_NUMBER,
            surface as usize as i64,
        );
        pointer(
            sys::SDL_PROP_RENDERER_CREATE_VULKAN_PHYSICAL_DEVICE_POINTER,
            device.physical_device,
        );
        pointer(
            sys::SDL_PROP_RENDERER_CREATE_VULKAN_DEVICE_POINTER,
            device.device,
        );
        let family = device.graphics_family as i64;
        number(
            sys::SDL_PROP_RENDERER_CREATE_VULKAN_GRAPHICS_QUEUE_FAMILY_INDEX_NUMBER,
            family,
        );
        number(
            sys::SDL_PROP_RENDERER_CREATE_VULKAN_PRESENT_QUEUE_FAMILY_INDEX_NUMBER,
            family,
        );
        let renderer = sys::SDL_CreateRendererWithProperties(props);
        sys::SDL_DestroyProperties(props);
        if renderer.is_null() {
            let why = sdl3::get_error();
            sys::SDL_Vulkan_DestroySurface(instance, surface, std::ptr::null());
            return Err(anyhow!(
                "SDL's Vulkan renderer would not start on it: {why}"
            ));
        }
        Ok((renderer, surface))
    }
}

/// The presenter's two pictures (`decode::VulkanPresenter`), each wrapped
/// in a texture the renderer draws from. Nothing is uploaded to them: the
/// presenter fills them on the GPU. Two-plane 4:2:0, or RGBA the presenter
/// made from 4:4:4. A 4:2:0 picture of odd size is held in one a pixel
/// larger, as Vulkan makes those only at even sizes; `size` is what is
/// drawn of it.
pub(super) struct GpuTextures {
    pub(super) raw: [*mut sys::SDL_Texture; 2],
    pub(super) color: ColorInfo,
    pub(super) images: [u64; 2],
    pub(super) size: (usize, usize),
    pub(super) rgba: bool,
}

impl GpuTextures {
    pub(super) fn new(
        renderer: *mut sys::SDL_Renderer,
        images: [u64; 2],
        size: (usize, usize),
        color: ColorInfo,
        rgba: bool,
    ) -> anyhow::Result<Self> {
        let mut textures = Self {
            raw: [std::ptr::null_mut(); 2],
            color,
            images,
            size,
            rgba,
        };
        let (format, space) = if rgba {
            // Bytes R, G, B, A in memory: VK_FORMAT_R8G8B8A8_UNORM, already
            // converted with the stream's own matrix.
            (sys::SDL_PIXELFORMAT_ABGR8888, sys::SDL_COLORSPACE_SRGB)
        } else {
            (sys::SDL_PIXELFORMAT_NV12, colorspace(color))
        };
        let held = if rgba {
            size
        } else {
            (size.0.next_multiple_of(2), size.1.next_multiple_of(2))
        };
        for (raw, image) in textures.raw.iter_mut().zip(images) {
            // SAFETY: `renderer` is live and draws with the device the
            // images are on; the presenter keeps the images alive and in
            // the layout SDL expects (ready to sample) whenever it draws.
            *raw = unsafe {
                let props = sys::SDL_CreateProperties();
                let set = |name, value: i64| sys::SDL_SetNumberProperty(props, name, value);
                set(
                    sys::SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
                    space.0 as i64,
                );
                set(sys::SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER, format.0 as i64);
                set(
                    sys::SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
                    sys::SDL_TEXTUREACCESS_STATIC.0 as i64,
                );
                set(sys::SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER, held.0 as i64);
                set(sys::SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER, held.1 as i64);
                set(
                    sys::SDL_PROP_TEXTURE_CREATE_VULKAN_TEXTURE_NUMBER,
                    image as i64,
                );
                let raw = sys::SDL_CreateTextureWithProperties(renderer, props);
                sys::SDL_DestroyProperties(props);
                raw
            };
            if raw.is_null() {
                return Err(anyhow!(
                    "couldn't wrap a picture on the GPU: {}",
                    sdl3::get_error()
                ));
            }
            // SAFETY: `raw` was just created.
            unsafe {
                sys::SDL_SetTextureScaleMode(*raw, sys::SDL_SCALEMODE_LINEAR);
                sys::SDL_SetTextureBlendMode(*raw, sys::SDL_BLENDMODE_NONE);
            }
        }
        Ok(textures)
    }
}

impl Drop for GpuTextures {
    fn drop(&mut self) {
        for raw in self.raw {
            if !raw.is_null() {
                // SAFETY: a texture this struct owns, destroyed only here,
                // before the renderer and before the images it wraps.
                unsafe { sys::SDL_DestroyTexture(raw) }
            }
        }
    }
}

/// A Vulkan surface, destroyed after the renderer drawing to it and
/// before the instance (the device's) it was made for.
pub(super) struct GpuSurface {
    pub(super) instance: *mut std::ffi::c_void,
    pub(super) surface: sys::VkSurfaceKHR,
}

impl Drop for GpuSurface {
    fn drop(&mut self) {
        // SAFETY: the surface was made for this instance, which the
        // decoder's device keeps alive until after this, and the renderer
        // drawing to it is gone (`Shell` and `run` drop it first).
        unsafe {
            sys::SDL_Vulkan_DestroySurface(self.instance.cast(), self.surface, std::ptr::null())
        };
    }
}
