//! Decoded pictures drawn straight from the GPU that decoded them, on a
//! Mac and on Windows, with the window's own renderer.
//!
//! - **A Mac** (`Metal`): VideoToolbox decodes onto surfaces any GPU
//!   program can read. Their planes are wrapped as Metal textures and drawn
//!   by a shader of the viewer's own (`shaders/picture.metal`), inside
//!   SDL's Metal pass, through the sharp filter at another size than the
//!   stream's (`--scaler`). No copy at all, 4:2:0 and 4:4:4.
//! - **Windows** (`D3d11`): Direct3D copies only within one device, and
//!   SDL's renderer makes its own, so the window is made before the
//!   decoders are tried, and they are tried on the renderer's device
//!   (`renderer_device`). Where that device decodes nothing, a decoder
//!   found elsewhere is replaced by one on the renderer's device at the
//!   next keyframe, which is asked for. Each picture is copied once, on the
//!   GPU, into a texture SDL draws like any other; a 4:4:4 one is converted
//!   to RGB on the way by the GPU's video processor.
//!
//! Linux's way (Vulkan Video, with SDL's renderer made on the decoder's
//! device) is in `window.rs`. Whatever fails here falls back to copying
//! pictures through system memory, which is what every platform did first.

use crate::Handoff;
use pace_viewer::decode::{ColorInfo, GpuFrame, PresentDevice};
use sdl3::sys::everything as sys;

/// Draws pictures that stayed on the GPU. Used from the window's thread.
pub trait Direct {
    /// Makes `frame`, a picture of `size` pixels, the one to draw. Its
    /// chroma may change between two pictures: the host changes format at
    /// a keyframe when the network does.
    fn take(
        &mut self,
        frame: GpuFrame,
        size: (usize, usize),
        color: ColorInfo,
        chroma: pace_protocol::control::Chroma,
    ) -> anyhow::Result<()>;

    /// Draws the picture last taken over `dst`, in output pixels. Called
    /// after the renderer's clear and before anything drawn over the
    /// picture.
    fn draw(&mut self, dst: &sys::SDL_FRect) -> anyhow::Result<()>;

    /// Whether the active preset prefers fast bilinear scaling over the
    /// sharp filter (unless sharp was forced by CLI/env).
    fn set_prefer_bilinear(&mut self, _on: bool) {}

    /// The picture last taken as a texture the window's renderer draws
    /// like any other, and its size, when this presenter has one: the
    /// window then draws it, through the sharp scaler when it is shown at
    /// another size, and `draw` is not called.
    fn texture(&self) -> Option<(*mut sys::SDL_Texture, (usize, usize))> {
        None
    }

    /// Drawing this way has failed, or its device is gone: whatever the
    /// decode thread set up for it is undone, and the host is asked for a
    /// keyframe, so the picture this held is replaced at once by one that
    /// comes through system memory.
    fn give_up(&mut self, handoff: &Handoff);

    /// When pictures start to come this way, for the log.
    fn starts(&self) -> &'static str;
}

/// What the session is, for choosing a presenter.
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Session<'a> {
    pub renderer: *mut sys::SDL_Renderer,
    /// SDL's name for the renderer.
    pub renderer_name: &'a str,
    /// The device the session's decoder is on; `None` in software.
    pub device: Option<&'a PresentDevice>,
    /// The renderer's own device, where the decoder may be already
    /// (`renderer_device`).
    pub renderer_device: Option<&'a PresentDevice>,
    pub codec: pace_protocol::control::Codec,
    pub chroma: pace_protocol::control::Chroma,
    pub decode_threads: usize,
    /// The filter for a picture shown at another size (`--scaler`), for
    /// the Mac's presenter; Direct3D's picture goes through the window's
    /// own scaler (`window/scaler.rs`).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub scaler: pace_viewer::scale::Scaler,
    /// True when the user explicitly forced `--scaler sharp` or `PACE_SCALER=sharp`.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub sharp_forced: bool,
}

/// The renderer's own GPU device as a decoding device: on Windows, its
/// Direct3D 11 device, so the decoders can be tried there before the
/// session starts. `None` elsewhere, and where it decodes nothing.
pub fn renderer_device(renderer: *mut sys::SDL_Renderer, name: &str) -> Option<PresentDevice> {
    #[cfg(windows)]
    {
        if name != "direct3d11" {
            return None;
        }
        // SAFETY: the renderer is live; SDL returns its own device, which
        // lives as long as the renderer, or NULL.
        let device = unsafe {
            sys::SDL_GetPointerProperty(
                sys::SDL_GetRendererProperties(renderer),
                sys::SDL_PROP_RENDERER_D3D11_DEVICE_POINTER,
                std::ptr::null_mut(),
            )
        };
        // SAFETY: NULL or SDL's live device, of which the decoding device
        // takes a reference of its own.
        match unsafe { PresentDevice::from_d3d11(device) } {
            Ok(found) => Some(found),
            Err(e) => {
                tracing::debug!("the renderer's device cannot decode: {e:#}");
                None
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (renderer, name);
        None
    }
}

/// A presenter for this session, where this platform has one and the
/// session can use it. `Ok(None)` on a platform that has none here
/// (Linux); an error says why pictures will be copied instead.
pub fn direct(session: &Session, handoff: &Handoff) -> anyhow::Result<Option<Box<dyn Direct>>> {
    #[cfg(target_os = "macos")]
    {
        metal::open(session, handoff).map(Some)
    }
    #[cfg(windows)]
    {
        d3d11::open(session, handoff).map(Some)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (session, handoff);
        Ok(None)
    }
}

#[cfg(target_os = "macos")]
mod metal {
    use super::{Direct, Session};
    use crate::Handoff;
    use anyhow::{anyhow, ensure};
    use pace_viewer::decode::{Backend, ColorInfo, GpuFrame, MetalPresenter};
    use pace_viewer::scale::{self, Scaler};
    use sdl3::sys::everything as sys;
    use std::sync::atomic::Ordering;

    struct Metal {
        renderer: *mut sys::SDL_Renderer,
        presenter: MetalPresenter,
        color: ColorInfo,
        scaler: Scaler,
        sharp_forced: bool,
        prefer_bilinear: bool,
        /// The picture's size in stream pixels.
        size: (usize, usize),
    }

    pub fn open(session: &Session, handoff: &Handoff) -> anyhow::Result<Box<dyn Direct>> {
        ensure!(
            session
                .device
                .is_some_and(|d| d.backend() == Backend::Videotoolbox),
            "the decoder is not VideoToolbox"
        );
        ensure!(
            session.renderer_name == "metal",
            "the window is not drawn with Metal"
        );
        // SAFETY: the renderer is live; SDL returns its own layer, which
        // lives as long as the renderer, or NULL.
        let layer = unsafe { sys::SDL_GetRenderMetalLayer(session.renderer) };
        ensure!(!layer.is_null(), "SDL's renderer has no Metal layer");
        // SAFETY: the layer is the live renderer's, and the window drops
        // this presenter before its renderer.
        let presenter = unsafe { MetalPresenter::new(layer) }
            .map_err(|e| anyhow!("Metal would not draw them ({e:#})"))?;
        // VideoToolbox's pictures are on surfaces already: every one from
        // here on can stay there.
        handoff.control.keep_on_gpu.store(true, Ordering::Relaxed);
        Ok(Box::new(Metal {
            renderer: session.renderer,
            presenter,
            color: ColorInfo::default(),
            scaler: session.scaler,
            sharp_forced: session.sharp_forced,
            prefer_bilinear: false,
            size: (0, 0),
        }))
    }

    impl Direct for Metal {
        fn take(
            &mut self,
            frame: GpuFrame,
            size: (usize, usize),
            color: ColorInfo,
            _chroma: pace_protocol::control::Chroma,
        ) -> anyhow::Result<()> {
            self.color = color;
            self.size = size;
            self.presenter.take(frame)
        }

        fn draw(&mut self, dst: &sys::SDL_FRect) -> anyhow::Result<()> {
            // What SDL has queued (the clear) runs first, then this hands
            // over the pass it left open. SDL closes that pass by itself
            // before drawing anything more, so none of its state is
            // disturbed.
            // SAFETY: the renderer is live and this is its thread.
            let encoder = unsafe { sys::SDL_GetRenderMetalCommandEncoder(self.renderer) };
            if encoder.is_null() {
                // No drawable: a window minimized or fully covered. SDL
                // draws nothing then either.
                return Ok(());
            }
            // One stream pixel on one screen pixel is never resampled,
            // whichever filter was chosen.
            let sharp = self.scaler == Scaler::Sharp
                && (self.sharp_forced || !self.prefer_bilinear)
                && scale::resampled(self.size, (dst.w, dst.h));
            // SAFETY: `encoder` is the renderer's live pass on its layer's
            // drawable, used before the renderer is called again.
            unsafe {
                self.presenter
                    .draw(encoder, [dst.x, dst.y, dst.w, dst.h], self.color, sharp)
            }
            .map(|_| ())
        }

        fn set_prefer_bilinear(&mut self, on: bool) {
            self.prefer_bilinear = on;
        }

        fn give_up(&mut self, handoff: &Handoff) {
            handoff.control.keep_on_gpu.store(false, Ordering::Relaxed);
            // The picture this held is gone with it: a fresh one, now,
            // through system memory.
            handoff.want_keyframe();
        }

        fn starts(&self) -> &'static str {
            "with the next picture"
        }
    }
}

#[cfg(windows)]
mod d3d11 {
    use super::{Direct, Session};
    use crate::Handoff;
    use anyhow::{anyhow, ensure};
    use pace_protocol::control::Chroma;
    use pace_viewer::{
        decode::{self, Backend, ColorInfo, D3d11Rgb, Decoder, GpuFrame, PresentDevice},
        pipeline::Swap,
    };
    use sdl3::sys::everything as sys;
    use std::sync::atomic::Ordering;

    const D3D11_SLOTS: usize = 2;

    struct D3d11 {
        renderer: *mut sys::SDL_Renderer,
        /// The renderer's `ID3D11Device`.
        device: *mut std::ffi::c_void,
        /// Two textures taking turns so the copy of the next picture does not
        /// stall on the GPU still reading the last one. For 4:4:4, SDL's
        /// wrapping of `rgb`.
        textures: [*mut sys::SDL_Texture; D3D11_SLOTS],
        /// 4:4:4: the RGB textures the video processor writes, which
        /// `textures` wrap. Dropped after them.
        rgb: [Option<D3d11Rgb>; D3D11_SLOTS],
        shown: usize,
        next: usize,
        chroma: Chroma,
        size: (usize, usize),
        color: ColorInfo,
        /// The decoder was on the renderer's device from the start.
        already: bool,
    }

    pub fn open(session: &Session, handoff: &Handoff) -> anyhow::Result<Box<dyn Direct>> {
        ensure!(
            session
                .device
                .is_some_and(|d| d.backend() == Backend::D3d11va),
            "the decoder is not D3D11VA"
        );
        ensure!(
            session.renderer_name == "direct3d11",
            "the window is not drawn with Direct3D 11"
        );
        // SAFETY: the renderer is live; SDL returns its own device, which
        // lives as long as the renderer, or NULL.
        let device = unsafe {
            sys::SDL_GetPointerProperty(
                sys::SDL_GetRendererProperties(session.renderer),
                sys::SDL_PROP_RENDERER_D3D11_DEVICE_POINTER,
                std::ptr::null_mut(),
            )
        };
        ensure!(!device.is_null(), "SDL's renderer has no Direct3D device");
        let already = session
            .device
            .zip(session.renderer_device)
            .is_some_and(|(decoder, renderer)| decoder.same(renderer));
        if already {
            // The decoders were tried on this device: pictures stay on the
            // GPU from the first, with no move and no keyframe asked for.
            handoff.control.keep_on_gpu.store(true, Ordering::Relaxed);
        } else {
            // SAFETY: SDL's renderer just gave this device, and keeps it
            // alive for as long as the renderer.
            let shared = unsafe { PresentDevice::from_d3d11(device) }?;
            let decoder = Decoder::open_shared(&shared, session.codec, session.decode_threads)
                .map_err(|e| {
                    anyhow!(
                        "the renderer's GPU device does not decode {} ({e:#})",
                        session.codec.label()
                    )
                })?;
            // The decode thread takes it at the next keyframe, which this
            // asks for, and leaves pictures on the GPU from then on.
            handoff.ask(Swap::To(decoder));
        }
        Ok(Box::new(D3d11 {
            renderer: session.renderer,
            device,
            textures: [std::ptr::null_mut(); D3D11_SLOTS],
            rgb: [None, None],
            shown: 0,
            next: 0,
            chroma: session.chroma,
            size: (0, 0),
            color: ColorInfo::default(),
            already,
        }))
    }

    impl D3d11 {
        fn forget_texture(&mut self) {
            for texture in &mut self.textures {
                if !texture.is_null() {
                    // SAFETY: a texture this struct made, destroyed only here,
                    // before the renderer.
                    unsafe { sys::SDL_DestroyTexture(*texture) };
                    *texture = std::ptr::null_mut();
                }
            }
            // After SDL's textures, which wrap them.
            self.rgb = [None, None];
            self.shown = 0;
            self.next = 0;
        }

        /// SDL's textures over new RGB ones the video processor writes.
        fn make_rgb(&mut self, size: (usize, usize)) -> anyhow::Result<()> {
            for slot in 0..D3D11_SLOTS {
                // SAFETY: the renderer's own device, alive while it is.
                let rgb = unsafe { D3d11Rgb::new(self.device, size) }?;
                // SAFETY: the renderer is live and `rgb`'s texture is on its
                // device; SDL takes a reference of its own to it, and the
                // texture is destroyed before `rgb` (forget_texture). The
                // property set is made and destroyed here.
                let texture = unsafe {
                    let props = sys::SDL_CreateProperties();
                    let set = |name, value: i64| sys::SDL_SetNumberProperty(props, name, value);
                    // Already converted with the stream's own matrix.
                    set(
                        sys::SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
                        sys::SDL_COLORSPACE_SRGB.0 as i64,
                    );
                    // B8G8R8A8: what the shim makes.
                    set(
                        sys::SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER,
                        sys::SDL_PIXELFORMAT_ARGB8888.0 as i64,
                    );
                    set(
                        sys::SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
                        sys::SDL_TEXTUREACCESS_STATIC.0 as i64,
                    );
                    set(sys::SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER, size.0 as i64);
                    set(sys::SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER, size.1 as i64);
                    sys::SDL_SetPointerProperty(
                        props,
                        sys::SDL_PROP_TEXTURE_CREATE_D3D11_TEXTURE_POINTER,
                        rgb.texture(),
                    );
                    let texture = sys::SDL_CreateTextureWithProperties(self.renderer, props);
                    sys::SDL_DestroyProperties(props);
                    texture
                };
                if texture.is_null() {
                    self.forget_texture();
                    return Err(anyhow!(
                        "cannot wrap a {}x{} texture for them: {}",
                        size.0,
                        size.1,
                        sdl3::get_error()
                    ));
                }
                // SAFETY: the texture was just made.
                unsafe {
                    sys::SDL_SetTextureScaleMode(texture, sys::SDL_SCALEMODE_LINEAR);
                    sys::SDL_SetTextureBlendMode(texture, sys::SDL_BLENDMODE_NONE);
                }
                self.textures[slot] = texture;
                self.rgb[slot] = Some(rgb);
            }
            Ok(())
        }
    }

    impl Direct for D3d11 {
        fn take(
            &mut self,
            frame: GpuFrame,
            size: (usize, usize),
            color: ColorInfo,
            chroma: Chroma,
        ) -> anyhow::Result<()> {
            if chroma != self.chroma {
                // Another kind of texture: RGB for 4:4:4, two-plane else.
                self.forget_texture();
                self.chroma = chroma;
            }
            if self.chroma == Chroma::Yuv444 {
                if self.textures[0].is_null() || self.size != size {
                    self.forget_texture();
                    self.make_rgb(size)?;
                    self.size = size;
                }
                self.color = color;
                let slot = self.next;
                let rgb = self.rgb[slot].as_mut().expect("made with the texture");
                rgb.convert(&frame, color)?;
                self.shown = slot;
                self.next = (slot + 1) % D3D11_SLOTS;
                return Ok(());
            }
            if self.textures[0].is_null() || self.size != size || self.color != color {
                self.forget_texture();
                for slot in 0..D3D11_SLOTS {
                    // SAFETY: the renderer is live; the property set is made
                    // and destroyed here.
                    let texture = unsafe {
                        let props = sys::SDL_CreateProperties();
                        let set = |name, value: i64| sys::SDL_SetNumberProperty(props, name, value);
                        set(
                            sys::SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
                            crate::window::colorspace(color).0 as i64,
                        );
                        set(
                            sys::SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER,
                            sys::SDL_PIXELFORMAT_NV12.0 as i64,
                        );
                        // Never written from this side: filled by copies on
                        // the GPU.
                        set(
                            sys::SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
                            sys::SDL_TEXTUREACCESS_STATIC.0 as i64,
                        );
                        set(sys::SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER, size.0 as i64);
                        set(sys::SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER, size.1 as i64);
                        let texture = sys::SDL_CreateTextureWithProperties(self.renderer, props);
                        sys::SDL_DestroyProperties(props);
                        texture
                    };
                    if texture.is_null() {
                        self.forget_texture();
                        return Err(anyhow!(
                            "cannot make a {}x{} texture for them: {}",
                            size.0,
                            size.1,
                            sdl3::get_error()
                        ));
                    }
                    // SAFETY: the texture was just made.
                    unsafe { sys::SDL_SetTextureScaleMode(texture, sys::SDL_SCALEMODE_LINEAR) };
                    self.textures[slot] = texture;
                }
                (self.size, self.color) = (size, color);
            }
            let slot = self.next;
            let texture = self.textures[slot];
            // SAFETY: the texture is live; SDL returns the Direct3D texture
            // behind it, which lives as long as it does, or NULL.
            let target = unsafe {
                sys::SDL_GetPointerProperty(
                    sys::SDL_GetTextureProperties(texture),
                    sys::SDL_PROP_TEXTURE_D3D11_TEXTURE_POINTER,
                    std::ptr::null_mut(),
                )
            };
            ensure!(!target.is_null(), "SDL's texture has no Direct3D texture");
            // SAFETY: `target` is the live `ID3D11Texture2D` of a texture
            // this struct owns.
            unsafe { decode::d3d11_copy(&frame, target) }?;
            self.shown = slot;
            self.next = (slot + 1) % D3D11_SLOTS;
            Ok(())
        }

        fn texture(&self) -> Option<(*mut sys::SDL_Texture, (usize, usize))> {
            let texture = self.textures[self.shown];
            (!texture.is_null()).then_some((texture, self.size))
        }

        fn draw(&mut self, dst: &sys::SDL_FRect) -> anyhow::Result<()> {
            let texture = self.textures[self.shown];
            if !texture.is_null() {
                // SAFETY: renderer and texture are live and belong
                // together.
                unsafe { sys::SDL_RenderTexture(self.renderer, texture, std::ptr::null(), dst) };
            }
            Ok(())
        }

        fn give_up(&mut self, handoff: &Handoff) {
            handoff.control.keep_on_gpu.store(false, Ordering::Relaxed);
            // The decoder goes back to a device of its own: one that is
            // lost, or whose pictures cannot be drawn, is no place for it.
            // The keyframe this asks for brings the next picture.
            handoff.ask(Swap::Away);
            self.forget_texture();
        }

        fn starts(&self) -> &'static str {
            if self.already {
                "with the first picture"
            } else {
                "once the decoder has moved to the renderer's device, at the next keyframe"
            }
        }
    }

    impl Drop for D3d11 {
        fn drop(&mut self) {
            self.forget_texture();
        }
    }
}
