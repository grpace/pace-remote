//! The decoder's pictures handed to the window: taken from the handoff,
//! kept on the GPU where the presenter or the renderer can draw them from
//! there, and otherwise uploaded from system memory to a texture.

use super::*;
use pace_network::lock::Locked;

impl View<'_> {
    /// The newest picture due, if one came since the last pass: its
    /// arrival woke the loop, or its turn came (`next_due`).
    pub(super) fn take_frame(&self) -> Option<Decoded> {
        let latest = self.handoff.latest.locked();
        if self.spin && latest.is_empty() {
            drop(
                self.handoff
                    .ready
                    .wait_timeout(latest, Duration::from_millis(1))
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0,
            );
        } else {
            drop(latest);
        }
        self.handoff
            .take_due(crate::pacing_ns() + self.pace_lead_ns())
    }

    /// Makes `frame` the picture to draw: held on the GPU, or uploaded.
    /// Gives it back, `None` when it was lost, and whether it is on the
    /// GPU.
    pub(super) fn upload(
        &mut self,
        frame: Option<Decoded>,
    ) -> anyhow::Result<(Option<Decoded>, bool)> {
        // A driver update or a GPU reset replaced the device the renderer
        // draws with (Direct3D): everything made on the old one is gone.
        // The textures are made again as they are needed, and a decoder
        // that shared the device leaves it.
        if std::mem::take(&mut self.device_reset) {
            tracing::warn!("the GPU device was reset; pictures and text are made again");
            if let Some(mut direct) = self.direct.take() {
                direct.give_up(self.handoff);
                self.direct_shown = false;
            }
            drop(self.texture.take());
            self.scaling.reset();
            self.text_cache.clear();
            self.redraw = true;
        }
        let (frame, on_gpu) = self.keep_on_gpu(frame);
        if let Some(frame) = frame.as_ref().filter(|_| !on_gpu) {
            self.gpu_shown = None;
            self.direct_shown = false;
            let stale = self.texture.as_ref().is_none_or(|t| {
                t.width != frame.width
                    || t.height != frame.height
                    || t.color != frame.color
                    || t.layout != frame.layout
            });
            if stale {
                // Free the old texture before making its replacement.
                drop(self.texture.take());
                self.texture = Some(VideoTexture::new(
                    self.renderer,
                    frame.width,
                    frame.height,
                    frame.color,
                    frame.layout,
                )?);
            }
            self.texture.as_mut().expect("just created").upload(frame)?;
            (self.pictured, self.host_no_picture) = (true, None);
            self.redraw = true;
        }
        // Which way pictures come, said once each time it changes.
        if frame.is_some() {
            let now = if on_gpu { Drawn::Gpu } else { Drawn::Memory };
            if self.drawn.replace(now) != Some(now) {
                tracing::info!(
                    "pictures are drawn {}",
                    match now {
                        Drawn::Gpu => "straight from the GPU that decodes them",
                        Drawn::Memory => "from copies in system memory",
                    }
                );
            }
        }
        Ok((frame, on_gpu))
    }

    /// A picture still on the GPU. With Vulkan it is copied there into
    /// one of the presenter's own, and freed for the decoder at once;
    /// elsewhere the window's renderer takes it (`present.rs`). One that
    /// cannot be taken is lost (`None`), and the next come through system
    /// memory.
    fn keep_on_gpu(&mut self, mut frame: Option<Decoded>) -> (Option<Decoded>, bool) {
        let mut on_gpu = false;
        if let Some(picture) = frame.as_mut().and_then(|f| Some((f.gpu.take()?, f.color))) {
            let (gpu, color) = picture;
            let chroma = gpu.chroma();
            let size = (self.video_size.0 as usize, self.video_size.1 as usize);
            let refused = self.fail_after.as_mut().is_some_and(|left| {
                *left -= 1;
                *left == 0
            });
            let renderer = self.renderer;
            let gpu_textures = &mut self.gpu_textures;
            let shown = if refused {
                self.fail_after = None;
                Some(Err(anyhow!("PACE_TEST_PRESENT_FAILS asked for this")))
            } else if let Some(direct) = self.direct.as_mut() {
                Some(direct.take(gpu, size, color, chroma).map(|()| None))
            } else {
                self.presenter
                    .as_mut()
                    .map(|p| p.take(&gpu, color))
                    .map(|taken| {
                        let taken = taken?;
                        let stale = gpu_textures.as_ref().is_none_or(|t| {
                            t.color != color || t.size != size || t.rgba != taken.rgba
                        });
                        if let Some(images) = taken
                            .remade
                            .or(gpu_textures.as_ref().filter(|_| stale).map(|t| t.images))
                        {
                            // The old ones first: they wrap pictures that are gone.
                            drop(gpu_textures.take());
                            *gpu_textures =
                                Some(GpuTextures::new(renderer, images, size, color, taken.rgba)?);
                        }
                        anyhow::ensure!(gpu_textures.is_some(), "no pictures to draw from");
                        Ok(Some(taken.index))
                    })
            };
            match shown {
                Some(Ok(index)) => {
                    self.gpu_shown = index;
                    self.picture_serial += 1;
                    self.direct_shown = index.is_none();
                    on_gpu = true;
                    (self.pictured, self.host_no_picture) = (true, None);
                    self.redraw = true;
                }
                // This picture is lost; the next ones come through system
                // memory, as on any device that cannot do this.
                failed => {
                    self.handoff
                        .control
                        .keep_on_gpu
                        .store(false, Ordering::Relaxed);
                    // The presenter may have let its pictures go before it
                    // failed: nothing draws from the textures over them.
                    drop(self.gpu_textures.take());
                    self.gpu_shown = None;
                    match self.direct.take() {
                        Some(mut direct) => {
                            direct.give_up(self.handoff);
                            self.direct_shown = false;
                        }
                        // The lost picture's replacement, even on a
                        // screen that is not changing.
                        None => self.handoff.want_keyframe(),
                    }
                    let why = match failed {
                        Some(Err(e)) => format!("{e:#}"),
                        _ => "no presenter for it".to_owned(),
                    };
                    tracing::warn!(
                        "a picture could not be shown from the GPU ({why}); copying them \
                         through system memory from here on"
                    );
                    frame = None;
                }
            }
        }
        (frame, on_gpu)
    }
}
