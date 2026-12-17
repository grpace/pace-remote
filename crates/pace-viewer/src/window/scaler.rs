//! The picture drawn through the sharp scaler when it is shown at another
//! size than the stream's (`pace_viewer::scale`); at one to one, or with
//! `--scaler linear`, SDL draws it as before.
//!
//! SDL's renderers filter only bilinearly and run no shader of ours, so
//! each renderer has its own way:
//!
//! - **Vulkan** (the presenter's pictures): the presenter runs the scaler
//!   into a picture of exactly the size shown (`shim/present_vk.c`), which
//!   SDL draws one to one.
//! - **OpenGL and OpenGL ES, Direct3D 11** (any texture SDL holds): SDL
//!   draws the picture at its own size into a texture of ours, which turns
//!   YUV into RGB, and the scaler draws that over the window with the
//!   renderer's own API (`shim/scale_gl.c`, `shim/scale_d3d11.c`).
//! - **Metal**: the presenter's own shader scales (`present.rs`).
//!
//! A way that fails is said once in the log and given up: bilinear from
//! then on, as before.

use super::*;
use pace_viewer::scale::{Scaler, resampled};
use std::ffi::{c_char, c_int, c_void};

#[repr(C)]
struct RawGl {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn pace_gl_scaler_new(
        lookup: unsafe extern "C" fn(*const c_char) -> *mut c_void,
        vertex: *const c_char,
        fragment: *const c_char,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut RawGl;
    fn pace_gl_scaler_free(scaler: *mut RawGl);
    #[allow(clippy::too_many_arguments)]
    fn pace_gl_scaler_draw(
        scaler: *mut RawGl,
        texture: u32,
        tex_w: f32,
        tex_h: f32,
        width: c_int,
        height: c_int,
        x: c_int,
        y: c_int,
        w: c_int,
        h: c_int,
        out_h: c_int,
    );
}

/// A GL function by name, for the shim: SDL's lookup on the renderer's
/// context.
unsafe extern "C" fn gl_lookup(name: *const c_char) -> *mut c_void {
    // SAFETY: `name` is the shim's NUL-terminated function name; SDL looks
    // it up in the current context's library.
    unsafe { sys::SDL_GL_GetProcAddress(name) }.map_or(std::ptr::null_mut(), |f| f as *mut c_void)
}

const ERR_LEN: usize = 512;

/// How this window's renderer draws through the scaler.
enum Native {
    /// Not yet tried.
    Untried,
    /// The renderer has no way, or its way failed: bilinear.
    None,
    Gl(*mut RawGl),
    #[cfg(windows)]
    D3d11(scale_d3d11::Scaler),
}

pub(super) struct Scaling {
    choice: Scaler,
    /// SDL's name for the window's renderer, which decides the way.
    renderer_name: String,
    /// The rasterizer's name when the CPU does the GPU's work
    /// (`texture::software_rasterizer`): bilinear there, unless `forced`.
    software: Option<String>,
    /// The sharp scaler was asked for by name (`ConnectArgs::sharp_forced`).
    forced: bool,
    /// The active preset prefers fast bilinear scaling (Games), bypassed
    /// only when `forced` is true.
    prefer_bilinear: bool,
    native: Native,
    /// The picture at its own size, in RGB, for the scaler to draw from.
    target: *mut sys::SDL_Texture,
    target_size: (usize, usize),
    /// Vulkan: the presenter's scaled pictures as textures, and what the
    /// last one holds: the picture's serial and the size shown.
    pub(super) shown: Option<GpuTextures>,
    shown_for: Option<(u64, (u32, u32))>,
    shown_index: usize,
    /// The presenter's scaling failed once: bilinear from then on.
    vulkan_failed: bool,
}

/// `dst` on whole pixels: what a picture at another size is drawn over.
fn whole(dst: &sys::SDL_FRect) -> (i32, i32, i32, i32) {
    (
        dst.x.round() as i32,
        dst.y.round() as i32,
        (dst.w.round() as i32).max(1),
        (dst.h.round() as i32).max(1),
    )
}

impl Scaling {
    pub(super) fn new(
        choice: Scaler,
        forced: bool,
        renderer_name: String,
        software: Option<String>,
    ) -> Self {
        Self {
            choice,
            renderer_name,
            software,
            forced,
            prefer_bilinear: false,
            native: Native::Untried,
            target: std::ptr::null_mut(),
            target_size: (0, 0),
            shown: None,
            shown_for: None,
            shown_index: 0,
            vulkan_failed: false,
        }
    }

    /// Updates whether the active picture preset prefers bilinear scaling.
    pub(super) fn set_prefer_bilinear(&mut self, on: bool) {
        self.prefer_bilinear = on;
    }

    /// Whether a picture of `size` drawn over `dst` goes through the
    /// scaler.
    fn wanted(&self, size: (usize, usize), dst: &sys::SDL_FRect) -> bool {
        self.choice == Scaler::Sharp
            && (self.forced || !self.prefer_bilinear)
            && resampled(size, (dst.w, dst.h))
    }

    /// Draws the presenter's picture `index`, `size` stream pixels of it,
    /// over `dst` through the scaler, when it is shown at another size.
    /// `serial` changes with every picture taken. Returns false to have
    /// SDL draw it as before.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_vulkan(
        &mut self,
        renderer: *mut sys::SDL_Renderer,
        presenter: &mut VulkanPresenter,
        index: usize,
        serial: u64,
        size: (usize, usize),
        color: ColorInfo,
        dst: &sys::SDL_FRect,
    ) -> bool {
        if self.vulkan_failed || !self.wanted(size, dst) {
            return false;
        }
        let (x, y, w, h) = whole(dst);
        let out = (w as u32, h as u32);
        if self.shown_for != Some((serial, out)) || self.shown.is_none() {
            let scaled = presenter.scale(index, size, out, color).and_then(|taken| {
                if let Some(images) = taken.remade {
                    drop(self.shown.take());
                    self.shown = Some(GpuTextures::new(
                        renderer,
                        images,
                        (out.0 as usize, out.1 as usize),
                        ColorInfo::default(),
                        true,
                    )?);
                }
                anyhow::ensure!(self.shown.is_some(), "no scaled pictures to draw from");
                Ok(taken.index)
            });
            match scaled {
                Ok(shown) => {
                    self.shown_index = shown;
                    self.shown_for = Some((serial, out));
                }
                Err(e) => {
                    tracing::warn!(
                        "the picture could not be scaled on the GPU ({e:#}); it is drawn \
                         with bilinear filtering from here on"
                    );
                    self.vulkan_failed = true;
                    drop(self.shown.take());
                    return false;
                }
            }
        }
        let Some(textures) = &self.shown else {
            return false;
        };
        let at = sys::SDL_FRect {
            x: x as f32,
            y: y as f32,
            w: w as f32,
            h: h as f32,
        };
        // SAFETY: renderer and texture are live and belong together; the
        // texture is exactly `at`'s size, so it lands one to one.
        unsafe {
            sys::SDL_RenderTexture(
                renderer,
                textures.raw[self.shown_index],
                std::ptr::null(),
                &at,
            )
        };
        true
    }

    /// Draws `picture` (`src` of it, or all of it, `size` pixels) over
    /// `dst`: through the scaler when that is another size and the
    /// renderer has a way, else with SDL as before. `out` is the window's
    /// size in pixels.
    pub(super) fn draw_texture(
        &mut self,
        renderer: *mut sys::SDL_Renderer,
        picture: *mut sys::SDL_Texture,
        src: Option<&sys::SDL_FRect>,
        size: (usize, usize),
        dst: &sys::SDL_FRect,
        out: (u32, u32),
    ) {
        if self.wanted(size, dst) {
            let renderer_name = self.renderer_name.clone();
            let renderer_name = renderer_name.as_str();
            if matches!(self.native, Native::Untried) {
                self.native = self.open(renderer, renderer_name);
            }
            if !matches!(self.native, Native::None) {
                match self.draw_native(renderer, picture, src, size, dst, out) {
                    Ok(()) => return,
                    Err(e) => {
                        tracing::warn!(
                            "the picture could not be scaled with the {renderer_name} \
                             renderer ({e:#}); it is drawn with bilinear filtering from here on"
                        );
                        self.forget_native();
                        self.native = Native::None;
                    }
                }
            }
        }
        let src = src.map_or(std::ptr::null(), |s| s as *const _);
        // SAFETY: renderer and texture are live and belong together; `src`
        // is null or lives to the end of the call.
        unsafe { sys::SDL_RenderTexture(renderer, picture, src, dst) };
    }

    /// The renderer's way to draw through the scaler, made on its context
    /// or device.
    fn open(&self, renderer: *mut sys::SDL_Renderer, renderer_name: &str) -> Native {
        #[cfg(not(windows))]
        let _ = renderer;
        let made = match renderer_name {
            _ if self.software.is_some() && !self.forced => Err(anyhow!(
                "the window is drawn in software ({}), where bilinear is the cheapest \
                 filter for it",
                self.software.as_deref().unwrap_or_default()
            )),
            "opengl" | "opengles2" => {
                let (vertex, fragment) = pace_viewer::scale::glsl(
                    renderer_name == "opengles2",
                    false,
                    pace_viewer::scale::GLSL_OPAQUE,
                );
                let (vertex, fragment) = (
                    std::ffi::CString::new(vertex).expect("no NUL in the shader"),
                    std::ffi::CString::new(fragment).expect("no NUL in the shader"),
                );
                let mut err = [0 as c_char; ERR_LEN];
                // SAFETY: the renderer's GL context is current on this
                // thread (SDL made it so and draws only here); the sources
                // and buffers are valid for the call.
                let raw = unsafe {
                    pace_gl_scaler_new(
                        gl_lookup,
                        vertex.as_ptr(),
                        fragment.as_ptr(),
                        err.as_mut_ptr(),
                        ERR_LEN,
                    )
                };
                if raw.is_null() {
                    Err(anyhow!("{}", message(&err)))
                } else {
                    Ok(Native::Gl(raw))
                }
            }
            #[cfg(windows)]
            "direct3d11" => scale_d3d11::Scaler::new(renderer).map(Native::D3d11),
            _ => Err(anyhow!(
                "SDL's {renderer_name} renderer has no way to run it"
            )),
        };
        match made {
            Ok(native) => {
                tracing::info!(
                    "a picture shown at another size is drawn with the sharp scaler \
                     ({renderer_name})"
                );
                native
            }
            Err(e) => {
                tracing::info!(
                    "a picture shown at another size is drawn with bilinear filtering: {e:#}"
                );
                Native::None
            }
        }
    }

    fn draw_native(
        &mut self,
        renderer: *mut sys::SDL_Renderer,
        picture: *mut sys::SDL_Texture,
        src: Option<&sys::SDL_FRect>,
        size: (usize, usize),
        dst: &sys::SDL_FRect,
        out: (u32, u32),
    ) -> anyhow::Result<()> {
        if self.target.is_null() || self.target_size != size {
            self.forget_target();
            // SAFETY: `renderer` is live; the texture is destroyed before it.
            self.target = unsafe {
                sys::SDL_CreateTexture(
                    renderer,
                    sys::SDL_PIXELFORMAT_ARGB8888,
                    sys::SDL_TEXTUREACCESS_TARGET,
                    size.0 as i32,
                    size.1 as i32,
                )
            };
            anyhow::ensure!(
                !self.target.is_null(),
                "no texture to convert it into: {}",
                sdl3::get_error()
            );
            self.target_size = size;
        }
        let src = src.map_or(std::ptr::null(), |s| s as *const _);
        // SAFETY: renderer and textures are live and belong together; `src`
        // is null or lives to the end of the call. The picture fills the
        // target, one to one, then the window is the target again and
        // SDL's queue is run, so what follows is drawn after it.
        unsafe {
            anyhow::ensure!(
                sys::SDL_SetRenderTarget(renderer, self.target),
                "SDL would not draw into the texture: {}",
                sdl3::get_error()
            );
            let drawn = sys::SDL_RenderTexture(renderer, picture, src, std::ptr::null());
            sys::SDL_SetRenderTarget(renderer, std::ptr::null_mut());
            anyhow::ensure!(drawn, "SDL would not convert it: {}", sdl3::get_error());
            anyhow::ensure!(
                sys::SDL_FlushRenderer(renderer),
                "SDL's queue would not run: {}",
                sdl3::get_error()
            );
        }
        let (x, y, w, h) = whole(dst);
        // SAFETY: as above; SDL returns the live texture's properties.
        let props = unsafe { sys::SDL_GetTextureProperties(self.target) };
        match &mut self.native {
            Native::Gl(raw) => {
                // SAFETY: `props` is the live texture's.
                let (texture, target, tex_w, tex_h) = unsafe {
                    let gl = sys::SDL_GetNumberProperty(
                        props,
                        sys::SDL_PROP_TEXTURE_OPENGL_TEXTURE_NUMBER,
                        0,
                    );
                    let gles = sys::SDL_GetNumberProperty(
                        props,
                        sys::SDL_PROP_TEXTURE_OPENGLES2_TEXTURE_NUMBER,
                        0,
                    );
                    let target = sys::SDL_GetNumberProperty(
                        props,
                        if gl != 0 {
                            sys::SDL_PROP_TEXTURE_OPENGL_TEXTURE_TARGET_NUMBER
                        } else {
                            sys::SDL_PROP_TEXTURE_OPENGLES2_TEXTURE_TARGET_NUMBER
                        },
                        0,
                    );
                    // How much of a power-of-two texture the picture fills,
                    // where the driver wants those.
                    let u = sys::SDL_GetFloatProperty(
                        props,
                        sys::SDL_PROP_TEXTURE_OPENGL_TEX_W_FLOAT,
                        1.0,
                    );
                    let v = sys::SDL_GetFloatProperty(
                        props,
                        sys::SDL_PROP_TEXTURE_OPENGL_TEX_H_FLOAT,
                        1.0,
                    );
                    (
                        if gl != 0 { gl } else { gles },
                        target,
                        size.0 as f32 / u,
                        size.1 as f32 / v,
                    )
                };
                const GL_TEXTURE_2D: i64 = 0x0DE1;
                anyhow::ensure!(
                    texture != 0 && target == GL_TEXTURE_2D,
                    "SDL's texture is not a plain 2D one"
                );
                // SAFETY: the renderer's context is current with its window
                // framebuffer bound and SDL's queue run (above); the
                // texture is SDL's live one, of the size given.
                unsafe {
                    pace_gl_scaler_draw(
                        *raw,
                        texture as u32,
                        tex_w,
                        tex_h,
                        size.0 as c_int,
                        size.1 as c_int,
                        x,
                        y,
                        w,
                        h,
                        out.1 as c_int,
                    )
                };
                Ok(())
            }
            #[cfg(windows)]
            Native::D3d11(scaler) => scaler.draw(renderer, props, size, (x, y, w, h)),
            Native::Untried | Native::None => Ok(()),
        }
    }

    fn forget_target(&mut self) {
        if !self.target.is_null() {
            // SAFETY: a texture this struct made, destroyed only here,
            // before the renderer.
            unsafe { sys::SDL_DestroyTexture(self.target) };
            self.target = std::ptr::null_mut();
        }
    }

    fn forget_native(&mut self) {
        if let Native::Gl(raw) = self.native {
            // SAFETY: made by pace_gl_scaler_new on the renderer's context,
            // which is current here, and freed only here.
            unsafe { pace_gl_scaler_free(raw) };
        }
        self.native = Native::Untried;
    }

    /// The device under the renderer was replaced: everything made on it
    /// is made again when next needed.
    pub(super) fn reset(&mut self) {
        self.forget_target();
        self.forget_native();
        drop(self.shown.take());
        self.shown_for = None;
    }
}

impl Drop for Scaling {
    fn drop(&mut self) {
        self.forget_target();
        self.forget_native();
    }
}

fn message(err: &[c_char]) -> String {
    // SAFETY: the shims always leave `err` NUL-terminated.
    unsafe { std::ffi::CStr::from_ptr(err.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

/// Direct3D 11's way (`shim/scale_d3d11.c`).
#[cfg(windows)]
mod scale_d3d11 {
    use super::*;

    #[repr(C)]
    struct Raw {
        _private: [u8; 0],
    }

    unsafe extern "C" {
        fn pace_d3d11_scaler_new(device: *mut c_void, err: *mut c_char, errlen: usize) -> *mut Raw;
        fn pace_d3d11_scaler_free(scaler: *mut Raw);
        #[allow(clippy::too_many_arguments)]
        fn pace_d3d11_scaler_draw(
            scaler: *mut Raw,
            swapchain: *mut c_void,
            texture: *mut c_void,
            width: c_int,
            height: c_int,
            x: c_int,
            y: c_int,
            w: c_int,
            h: c_int,
            err: *mut c_char,
            errlen: usize,
        ) -> c_int;
    }

    /// The scaler made on the renderer's device.
    pub struct Scaler(*mut Raw);

    fn renderer_pointer(renderer: *mut sys::SDL_Renderer, name: *const c_char) -> *mut c_void {
        // SAFETY: the renderer is live; SDL returns its own object, which
        // lives as long as the renderer, or NULL.
        unsafe {
            sys::SDL_GetPointerProperty(
                sys::SDL_GetRendererProperties(renderer),
                name,
                std::ptr::null_mut(),
            )
        }
    }

    impl Scaler {
        pub fn new(renderer: *mut sys::SDL_Renderer) -> anyhow::Result<Self> {
            let device = renderer_pointer(renderer, sys::SDL_PROP_RENDERER_D3D11_DEVICE_POINTER);
            anyhow::ensure!(!device.is_null(), "SDL's renderer has no Direct3D device");
            let mut err = [0 as c_char; ERR_LEN];
            // SAFETY: the renderer's live device; the shim takes a
            // reference of its own. `err` is valid for the call.
            let raw = unsafe { pace_d3d11_scaler_new(device, err.as_mut_ptr(), ERR_LEN) };
            anyhow::ensure!(!raw.is_null(), "{}", message(&err));
            Ok(Self(raw))
        }

        pub fn draw(
            &mut self,
            renderer: *mut sys::SDL_Renderer,
            props: sys::SDL_PropertiesID,
            size: (usize, usize),
            (x, y, w, h): (i32, i32, i32, i32),
        ) -> anyhow::Result<()> {
            let swapchain =
                renderer_pointer(renderer, sys::SDL_PROP_RENDERER_D3D11_SWAPCHAIN_POINTER);
            // SAFETY: `props` is a live texture's; SDL returns its own
            // Direct3D texture, which lives as long as it does, or NULL.
            let texture = unsafe {
                sys::SDL_GetPointerProperty(
                    props,
                    sys::SDL_PROP_TEXTURE_D3D11_TEXTURE_POINTER,
                    std::ptr::null_mut(),
                )
            };
            anyhow::ensure!(
                !swapchain.is_null() && !texture.is_null(),
                "SDL's renderer has no swap chain or texture to give"
            );
            let mut err = [0 as c_char; ERR_LEN];
            // SAFETY: the renderer's live swap chain and a live texture on
            // its device, SDL's queue run (the caller); `err` is valid.
            let drawn = unsafe {
                pace_d3d11_scaler_draw(
                    self.0,
                    swapchain,
                    texture,
                    size.0 as c_int,
                    size.1 as c_int,
                    x,
                    y,
                    w,
                    h,
                    err.as_mut_ptr(),
                    ERR_LEN,
                )
            };
            anyhow::ensure!(drawn != 0, "{}", message(&err));
            Ok(())
        }
    }

    impl Drop for Scaler {
        fn drop(&mut self) {
            // SAFETY: made by pace_d3d11_scaler_new, freed only here.
            unsafe { pace_d3d11_scaler_free(self.0) }
        }
    }
}
