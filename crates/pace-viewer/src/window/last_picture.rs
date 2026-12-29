//! The computer's last picture, for its card in the app: the rules, and
//! the file, are the shared core's (`pace_client::pictures`); this hands
//! it the picture the window shows.
//!
//! The core is asked about once a second, and says yes about once a
//! minute. Then the picture is drawn once more, small, into a texture of
//! its own and read back, after the window presented and before the next
//! one is due; the rest is done on a thread of its own.
//!
//! On a Mac only the window's own presenter draws what stays on the GPU, so
//! there the pictures come through system memory for that moment.

use super::*;
use pace_client::{PictureMoment, PixelOrder, TakenPicture};

/// How often the core is asked.
const ASK_EVERY: Duration = Duration::from_secs(1);
/// A picture nothing followed for this long is as sharp as its computer
/// makes it: what a change brings first is coarse, and is sharpened by the
/// pictures right after it.
const SHARP_AFTER: Duration = Duration::from_millis(300);
/// The longest pictures come through system memory, waiting for that, while
/// the screen keeps moving.
const THROUGH_MEMORY: Duration = Duration::from_secs(1);
/// The widest it is drawn: the core makes it smaller still, each pixel
/// the average of those it stands for.
const WIDEST: usize = 1920;

/// Where the taking of it stands.
#[derive(Default)]
pub(super) struct Taking {
    asked: Option<Instant>,
    /// The picture is on the GPU where only its own presenter draws it: the
    /// next one was asked for through system memory.
    through_memory: bool,
    /// When the first of those came.
    came: Option<Instant>,
}

impl View<'_> {
    /// The texture the picture is drawn from, the part of it that is the
    /// picture, and the picture's size.
    pub(super) fn picture_texture(
        &self,
    ) -> (
        Option<*mut sys::SDL_Texture>,
        Option<sys::SDL_FRect>,
        (usize, usize),
    ) {
        if self.direct_shown {
            return match self.direct.as_ref().and_then(|d| d.texture()) {
                Some((texture, size)) => (Some(texture), None, size),
                None => (None, None, (0, 0)),
            };
        }
        match (self.gpu_shown, &self.gpu_textures, &self.texture) {
            // It may be held in a texture larger than it (`GpuTextures`).
            (Some(index), Some(textures), _) => (
                Some(textures.raw[index]),
                Some(sys::SDL_FRect {
                    x: 0.0,
                    y: 0.0,
                    w: textures.size.0 as f32,
                    h: textures.size.1 as f32,
                }),
                textures.size,
            ),
            (_, _, Some(texture)) => (Some(texture.raw), None, (texture.width, texture.height)),
            _ => (None, None, (0, 0)),
        }
    }

    /// Once a second, after a drawing: whether the picture is due, and
    /// taking it.
    pub(super) fn keep_picture(&mut self, now: Instant) {
        if self.taking.through_memory {
            // It came: it is a texture now. Taken once it is sharp, and the
            // next ones stay on the GPU again.
            if !self.direct_shown && self.texture.is_some() {
                let came = *self.taking.came.get_or_insert(now);
                if self.recent.quiet_for(now) < SHARP_AFTER
                    && now.duration_since(came) < THROUGH_MEMORY
                {
                    return;
                }
                self.taking.through_memory = false;
                self.taking.came = None;
                self.take_picture();
                if self.direct.is_some() {
                    let keep = &self.handoff.control.keep_on_gpu;
                    keep.store(true, Ordering::Relaxed);
                }
            }
            return;
        }
        if self
            .taking
            .asked
            .is_some_and(|at| now.duration_since(at) < ASK_EVERY)
        {
            return;
        }
        self.taking.asked = Some(now);
        if !self.pictured
            || !matches!(self.link, Link::Up)
            || !self.session.picture_due(PictureMoment::InFront)
        {
            return;
        }
        if self.direct_shown && self.picture_texture().0.is_none() {
            self.taking.through_memory = true;
            let keep = &self.handoff.control.keep_on_gpu;
            keep.store(false, Ordering::Relaxed);
            return;
        }
        self.take_picture();
    }

    /// The last look, as the window closes.
    pub(super) fn keep_last_look(&mut self) {
        if self.pictured
            && matches!(self.link, Link::Up)
            && self.picture_texture().0.is_some()
            && self.session.picture_due(PictureMoment::Leaving)
        {
            self.take_picture();
        }
    }

    fn take_picture(&mut self) {
        let (Some(texture), src, size) = self.picture_texture() else {
            return;
        };
        let Some(taken) = read(self.renderer, texture, src.as_ref(), size) else {
            tracing::debug!("the last picture could not be read: {}", sdl3::get_error());
            return;
        };
        self.session.keep_picture(taken);
    }
}

/// Draws `texture` into one of its own, at most [`WIDEST`] wide, and reads
/// that back.
fn read(
    renderer: *mut sys::SDL_Renderer,
    texture: *mut sys::SDL_Texture,
    src: Option<&sys::SDL_FRect>,
    (width, height): (usize, usize),
) -> Option<TakenPicture> {
    if width == 0 || height == 0 {
        return None;
    }
    let scale = (WIDEST as f64 / width as f64).min(1.0);
    let of = |side: usize| ((side as f64 * scale).round() as i32).max(1);
    let (w, h) = (of(width), of(height));
    // SAFETY: `renderer` and `texture` are the window's live ones, on the
    // thread that made them. What is made here is destroyed here, on every
    // way out, and the render target is the window again before this
    // returns. The surface's rows are read within its own pitch and height.
    unsafe {
        let small = sys::SDL_CreateTexture(
            renderer,
            sys::SDL_PIXELFORMAT_RGBA32,
            sys::SDL_TEXTUREACCESS_TARGET,
            w,
            h,
        );
        if small.is_null() {
            return None;
        }
        let from = src.map_or(std::ptr::null(), std::ptr::from_ref);
        let drawn = sys::SDL_SetRenderTarget(renderer, small)
            && sys::SDL_RenderTexture(renderer, texture, from, std::ptr::null());
        let read = if drawn {
            sys::SDL_RenderReadPixels(renderer, std::ptr::null())
        } else {
            std::ptr::null_mut()
        };
        sys::SDL_SetRenderTarget(renderer, std::ptr::null_mut());
        sys::SDL_DestroyTexture(small);
        if read.is_null() {
            return None;
        }
        let rgba = sys::SDL_ConvertSurface(read, sys::SDL_PIXELFORMAT_RGBA32);
        sys::SDL_DestroySurface(read);
        if rgba.is_null() {
            return None;
        }
        let (width, height, stride) = ((*rgba).w, (*rgba).h, (*rgba).pitch);
        let bytes = stride.max(0) as usize * height.max(0) as usize;
        let pixels = (!(*rgba).pixels.is_null())
            .then(|| std::slice::from_raw_parts((*rgba).pixels.cast::<u8>(), bytes).to_vec());
        sys::SDL_DestroySurface(rgba);
        Some(TakenPicture::Pixels {
            width: width as u32,
            height: height as u32,
            stride: stride as u32,
            order: PixelOrder::Rgba,
            pixels: pixels?,
        })
    }
}
