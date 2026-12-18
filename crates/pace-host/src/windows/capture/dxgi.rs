//! Desktop Duplication: one monitor's picture from DXGI, on the GPU where
//! the driver keeps it, with what changed and where the pointer is.

use super::*;

/// What a failed duplication call means, in words a user can act on.
fn explain(code: HRESULT) -> &'static str {
    match code {
        E_ACCESSDENIED => {
            "Windows refused access to the screen: the secure desktop (sign-in, \
             lock or a UAC prompt) is showing, or this process is not in the \
             signed-in user's session"
        }
        DXGI_ERROR_UNSUPPORTED => {
            "the display driver does not support Desktop Duplication (common for \
             basic and virtual display adapters)"
        }
        DXGI_ERROR_NOT_CURRENTLY_AVAILABLE => {
            "too many programs are already duplicating this screen (Windows allows four)"
        }
        DXGI_ERROR_SESSION_DISCONNECTED => "the session is disconnected (Remote Desktop?)",
        E_OUTOFMEMORY => "the graphics card is out of memory",
        DXGI_ERROR_DEVICE_REMOVED | DXGI_ERROR_DEVICE_RESET | DXGI_ERROR_DEVICE_HUNG => {
            "the graphics card stopped answering (its driver was reset)"
        }
        _ => "Desktop Duplication failed",
    }
}

/// Failures that pass by themselves: wait and try again.
fn transient(code: HRESULT) -> bool {
    matches!(
        code,
        E_ACCESSDENIED
            | DXGI_ERROR_ACCESS_LOST
            | DXGI_ERROR_NOT_CURRENTLY_AVAILABLE
            | DXGI_ERROR_SESSION_DISCONNECTED
            | DXGI_ERROR_INVALID_CALL
    )
}

/// Where the duplicated desktop's pixels are kept between grabs.
pub(super) enum Mirror {
    /// A staging texture the size of the screen, read by mapping it.
    Gpu(ID3D11Texture2D),
    /// The driver keeps the desktop in system memory; copy it directly.
    Cpu { pixels: Vec<u8>, stride: usize },
}

pub(super) struct DxgiCapture {
    pub(super) device: ID3D11Device,
    pub(super) context: ID3D11DeviceContext,
    pub(super) output: IDXGIOutput1,
    pub(super) dupl: Option<IDXGIOutputDuplication>,
    /// The desktop image's part that can be captured (even size) and its
    /// place on the desktop, as of the last duplication.
    pub(super) area: DesktopArea,
    /// The area the session captures: `area` until the screen changes, and
    /// again after `resize`.
    pub(super) used: DesktopArea,
    /// The mirror was made again since the last `resize`, though the area
    /// may be the same: the texture an encoder read in place is gone (the
    /// desktop image moved between video and system memory, or its odd
    /// width or height changed), so the session must open its encoder
    /// again, as for a new size.
    pub(super) remade: bool,
    /// The desktop image's full size, possibly odd.
    pub(super) full: (u32, u32),
    pub(super) mirror: Mirror,
    /// The adapter this output is on, as `select::Device::id` names it.
    pub(super) luid: u64,
    /// The picture as a texture an encoder on this GPU reads in place,
    /// while one might (`link`) or does (`direct`).
    pub(super) live: Option<ID3D11Texture2D>,
    /// Frames go to `live` rather than the staging mirror, and grabs carry
    /// no pixels.
    pub(super) direct: bool,
    /// The staging mirror missed frames that went to `live`.
    staging_stale: bool,
    /// The mirror holds a whole desktop image.
    pub(super) primed: bool,
    /// The next frame replaces the whole mirror (the duplication is new).
    refresh: bool,
    /// Changed since the last grab, in desktop image pixels.
    pub(super) pending: Option<Rect>,
    pub(super) buf: Vec<u8>,
    /// The pointer drawn over each grab, in this capture's pixels, while
    /// the picture carries it.
    pub(super) over: Option<crate::composite::Pointer>,
    pub(super) dirty: Vec<RECT>,
    moves: Vec<DXGI_OUTDUPL_MOVE_RECT>,
    /// When duplication last failed in a way that passes, to retry later.
    unavailable_since: Option<Instant>,
    pub(super) read_time: Duration,
}

impl DxgiCapture {
    /// Duplicates the output with this device name, or the primary one.
    pub(super) fn open(device: Option<&str>) -> anyhow::Result<Self> {
        let (adapter, output) = match device {
            Some(device) => find_output(device)?,
            None => primary_output()?,
        };
        let mut device = None;
        let mut context = None;
        // With video support where the driver has it: that is what lets a
        // Media Foundation encoder share this device and read the picture
        // on it. A driver without it gets the device this capture always
        // made.
        let mut created = Ok(());
        for video in [
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            D3D11_CREATE_DEVICE_FLAG(0),
        ] {
            // SAFETY: out-pointers to locals that live across the call.
            created = unsafe {
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT | video,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            };
            if created.is_ok() {
                break;
            }
        }
        created.context("cannot create a Direct3D 11 device on the display adapter")?;
        let device = device.context("Direct3D returned no device")?;
        let context = context.context("Direct3D returned no device context")?;
        // An encoder that shares the device calls it from its own threads.
        d3d::protect(&device);
        // SAFETY: a plain getter on a live adapter.
        let luid = unsafe { adapter.GetDesc1() }.map_or(0, |d| d3d::luid(d.AdapterLuid));

        let none = DesktopArea {
            left: 0,
            top: 0,
            width: 0,
            height: 0,
        };
        let mut this = Self {
            device,
            context,
            output,
            dupl: None,
            area: none,
            used: none,
            remade: false,
            full: (0, 0),
            mirror: Mirror::Cpu {
                pixels: Vec::new(),
                stride: 0,
            },
            luid,
            live: None,
            direct: false,
            staging_stale: false,
            primed: false,
            refresh: true,
            pending: None,
            buf: Vec::new(),
            over: None,
            dirty: Vec::new(),
            moves: Vec::new(),
            unavailable_since: None,
            read_time: Duration::ZERO,
        };
        // Fail now, with the reason, rather than at the first grab.
        this.duplicate()?;
        (this.used, this.remade) = (this.area, false);
        Ok(this)
    }

    /// Starts duplicating the output, after opening or after access was
    /// lost (display mode change, secure desktop, full-screen game).
    fn duplicate(&mut self) -> anyhow::Result<()> {
        self.dupl = None;
        // Newer Windows converts to a listed format itself (an HDR desktop,
        // for one, comes back as 8-bit BGRA); older Windows has only the
        // plain call.
        let formats = [DXGI_FORMAT_B8G8R8A8_UNORM];
        // SAFETY: COM calls on live interfaces owned by self.
        let dupl = unsafe {
            match self.output.cast::<IDXGIOutput5>() {
                Ok(output5) => output5
                    .DuplicateOutput1(&self.device, 0, &formats)
                    .or_else(|_| self.output.DuplicateOutput(&self.device)),
                Err(_) => self.output.DuplicateOutput(&self.device),
            }
        }
        .map_err(|e| {
            let why = explain(e.code());
            anyhow::Error::new(e).context(why)
        })?;

        // SAFETY: plain getters on live interfaces.
        let (desc, out_desc) = unsafe { (dupl.GetDesc(), self.output.GetDesc()?) };
        let format = desc.ModeDesc.Format;
        if format != DXGI_FORMAT_B8G8R8A8_UNORM && format != DXGI_FORMAT_B8G8R8A8_UNORM_SRGB {
            bail!(
                "the screen is in pixel format {} and Desktop Duplication did not convert it \
                 to BGRA",
                format.0
            );
        }
        if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY
            && desc.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED
        {
            bail!("the screen is rotated, which Desktop Duplication capture does not handle yet");
        }
        let (w, h) = (desc.ModeDesc.Width, desc.ModeDesc.Height);
        if w < 2 || h < 2 {
            bail!("the screen reports an unusable size of {w}x{h}");
        }

        // A test switch: read the desktop image as a texture even where the
        // driver keeps it in system memory, so the path a GPU takes can be
        // run on a computer without one (docs/development.md).
        let in_memory = desc.DesktopImageInSystemMemory.as_bool() && !gpu_capture_forced();
        if self.full != (w, h)
            || !matches!(
                (&self.mirror, in_memory),
                (Mirror::Gpu(_), false) | (Mirror::Cpu { .. }, true)
            )
        {
            // A new size or memory: whatever read the old picture in place
            // is let go by the session, which opens its encoder again
            // (`resized`), also when the area it shares is the same.
            self.remade |= self.live.is_some() || self.direct;
            self.live = None;
            self.direct = false;
            self.staging_stale = false;
            self.mirror = if in_memory {
                Mirror::Cpu {
                    pixels: vec![0; w as usize * h as usize * 4],
                    stride: w as usize * 4,
                }
            } else {
                Mirror::Gpu(self.staging(w, h)?)
            };
            self.primed = false;
            self.pending = None;
        }
        self.full = (w, h);
        let coords = out_desc.DesktopCoordinates;
        self.area = DesktopArea {
            left: coords.left,
            top: coords.top,
            width: w & !1,
            height: h & !1,
        };
        self.refresh = true;
        self.unavailable_since = None;
        self.dupl = Some(dupl);
        tracing::info!(
            "duplicating the screen at {w}x{h}, the desktop image in {} memory",
            if in_memory { "system" } else { "video" }
        );
        Ok(())
    }

    pub(super) fn staging(&self, width: u32, height: u32) -> anyhow::Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: desc and the out-pointer are locals that outlive the call.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .context("cannot create the capture staging texture")?;
        texture.context("Direct3D returned no texture")
    }

    /// Takes the next desktop frame, waiting up to `timeout_ms` for one, and
    /// copies what changed into the mirror. Returns whether the picture
    /// changed.
    pub(super) fn acquire(&mut self, timeout_ms: u32) -> anyhow::Result<bool> {
        if self.dupl.is_none() {
            // Retry a lost duplication at most every 100 ms: while the
            // secure desktop shows, every attempt fails.
            if let Some(since) = self.unavailable_since
                && since.elapsed() < Duration::from_millis(100)
            {
                std::thread::sleep(Duration::from_millis(timeout_ms.min(100) as u64));
                return Ok(false);
            }
            if let Err(e) = self.duplicate() {
                let code = e.downcast_ref::<windows::core::Error>().map(|e| e.code());
                tracing::debug!("cannot duplicate the screen yet: {e:#}");
                self.unavailable_since = Some(Instant::now());
                if code.is_some_and(transient) {
                    return Ok(false);
                }
                return Err(e);
            }
            tracing::info!("screen capture restarted");
        }
        let dupl = self.dupl.clone().expect("duplication was just created");
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        // SAFETY: out-pointers to locals that live across the call.
        match unsafe { dupl.AcquireNextFrame(timeout_ms, &mut info, &mut resource) } {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
            Err(e) if transient(e.code()) => {
                tracing::info!("screen capture interrupted ({e}); restarting it");
                self.dupl = None;
                return Ok(false);
            }
            Err(e) => return Err(e).context("cannot take the next desktop frame"),
        }
        let started = Instant::now();
        let taken = self.take_frame(&dupl, &info, resource);
        self.read_time += started.elapsed();
        // Hand the frame back at once: Windows does not compose new ones
        // into it while it is held.
        // SAFETY: a frame was acquired above and not yet released.
        if let Err(e) = unsafe { dupl.ReleaseFrame() } {
            if transient(e.code()) {
                tracing::info!("screen capture interrupted ({e}); restarting it");
                self.dupl = None;
            } else {
                return Err(e).context("cannot release the desktop frame");
            }
        }
        taken
    }

    fn take_frame(
        &mut self,
        dupl: &IDXGIOutputDuplication,
        info: &DXGI_OUTDUPL_FRAME_INFO,
        resource: Option<IDXGIResource>,
    ) -> anyhow::Result<bool> {
        // Zero means only the pointer moved or changed shape.
        if info.LastPresentTime == 0 {
            return Ok(false);
        }
        let (w, h) = self.full;
        let whole = Rect {
            x: 0,
            y: 0,
            width: w,
            height: h,
        };
        let changed = if self.refresh || info.TotalMetadataBufferSize == 0 {
            Some(whole)
        } else {
            self.read_metadata(dupl, info.TotalMetadataBufferSize)?;
            let moved = self.moves.iter().map(|m| m.DestinationRect);
            bounding_box(
                self.dirty
                    .iter()
                    .copied()
                    .chain(moved)
                    .map(|r| (r.left, r.top, r.right, r.bottom)),
                w,
                h,
            )
        };
        let Some(r) = changed else {
            return Ok(false);
        };
        match &mut self.mirror {
            Mirror::Gpu(staging) => {
                let texture: ID3D11Texture2D = resource
                    .context("Desktop Duplication returned no image")?
                    .cast()
                    .context("the desktop image is not a texture")?;
                // The picture an encoder reads in place is the part that
                // is shared: the image without an odd last row or column.
                let (target, limit) = match (&self.live, self.direct) {
                    (Some(live), true) => (live, (self.area.width, self.area.height)),
                    _ => (&*staging, (w, h)),
                };
                let region = D3D11_BOX {
                    left: r.x,
                    top: r.y,
                    front: 0,
                    right: (r.x + r.width).min(limit.0),
                    bottom: (r.y + r.height).min(limit.1),
                    back: 1,
                };
                if region.left < region.right && region.top < region.bottom {
                    // SAFETY: both textures are live and the box lies
                    // within both.
                    unsafe {
                        self.context.CopySubresourceRegion(
                            target,
                            0,
                            r.x,
                            r.y,
                            0,
                            &texture,
                            0,
                            Some(&region),
                        )
                    };
                }
                self.staging_stale |= self.direct;
            }
            Mirror::Cpu { pixels, stride } => {
                // SAFETY: the frame is held, which is when mapping is allowed.
                let mapped = unsafe { dupl.MapDesktopSurface() }
                    .context("cannot read the desktop image from system memory")?;
                let pitch = mapped.Pitch as usize;
                for y in r.y as usize..(r.y + r.height) as usize {
                    let at = r.x as usize * 4;
                    let len = r.width as usize * 4;
                    // SAFETY: the mapped surface holds `h` rows of `pitch`
                    // bytes, each with at least `w` pixels; the row and span
                    // lie within those.
                    let src = unsafe {
                        std::slice::from_raw_parts(mapped.pBits.add(y * pitch + at), len)
                    };
                    pixels[y * *stride + at..][..len].copy_from_slice(src);
                }
                // SAFETY: mapped just above, still held.
                unsafe { dupl.UnMapDesktopSurface() }.context("cannot unmap the desktop image")?;
            }
        }
        self.refresh = false;
        self.primed = true;
        self.pending = Some(self.pending.map_or(r, |p| p.union(r)));
        Ok(true)
    }

    fn read_metadata(&mut self, dupl: &IDXGIOutputDuplication, total: u32) -> anyhow::Result<()> {
        // The total covers both lists, so each fits in a buffer that size.
        let moves = total as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>() + 1;
        self.moves.resize(moves, DXGI_OUTDUPL_MOVE_RECT::default());
        let mut used = 0u32;
        // SAFETY: the buffer holds `moves` entries, and its size in bytes is
        // what is passed.
        unsafe {
            dupl.GetFrameMoveRects(
                (moves * size_of::<DXGI_OUTDUPL_MOVE_RECT>()) as u32,
                self.moves.as_mut_ptr(),
                &mut used,
            )
        }
        .context("cannot read what moved on the screen")?;
        self.moves
            .truncate(used as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>());

        let dirty = total as usize / size_of::<RECT>() + 1;
        self.dirty.resize(dirty, RECT::default());
        // SAFETY: as above, for `dirty` rectangles.
        unsafe {
            dupl.GetFrameDirtyRects(
                (dirty * size_of::<RECT>()) as u32,
                self.dirty.as_mut_ptr(),
                &mut used,
            )
        }
        .context("cannot read what changed on the screen")?;
        self.dirty.truncate(used as usize / size_of::<RECT>());
        Ok(())
    }

    pub(super) fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        if self.pending.is_some() {
            return Ok(true);
        }
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let ms = left.as_micros().div_ceil(1000).min(1000) as u32;
            if self.acquire(ms)? {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
        }
    }

    /// Takes whatever arrived since the last call without waiting. A lost
    /// duplication is left for `wait_for_change` to restart, so the size
    /// cannot change under a grab.
    pub(super) fn drain(&mut self) -> anyhow::Result<()> {
        // Frames accumulate in one, so one acquire collects everything.
        if self.dupl.is_some() {
            self.acquire(0)?;
        }
        Ok(())
    }

    pub(super) fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        self.drain()?;
        let Some(pending) = self.pending.take() else {
            return Ok(None);
        };
        // Clip to the even-sized area being shared.
        let clipped = bounding_box(
            [(
                pending.x as i32,
                pending.y as i32,
                (pending.x + pending.width) as i32,
                (pending.y + pending.height) as i32,
            )],
            self.area.width,
            self.area.height,
        );
        match clipped {
            Some(rect) if self.direct => Ok(Some(in_place(rect))),
            Some(r) => self.copy_out(r).map(Some),
            None => Ok(None),
        }
    }

    /// Waits for the whole desktop image a new duplication delivers with
    /// its first frame, which can take a moment to arrive.
    pub(super) fn prime(&mut self) -> anyhow::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !self.primed {
            if Instant::now() >= deadline {
                bail!("Desktop Duplication delivered no picture within two seconds");
            }
            self.acquire(100)?;
        }
        Ok(())
    }

    /// Hands rectangle `r` of the mirror to source `i` of `composite`.
    pub(super) fn put_into(
        &mut self,
        composite: &mut Composite,
        i: usize,
        r: Rect,
    ) -> anyhow::Result<()> {
        match &self.mirror {
            Mirror::Cpu { pixels, stride } => {
                let px = Pixels {
                    data: pixels,
                    stride: *stride,
                    origin: (0, 0),
                    swap: false,
                };
                composite.put(i, &px, r);
            }
            Mirror::Gpu(staging) => {
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                // SAFETY: the staging texture is CPU-readable; Map waits for
                // the copies queued into it to finish.
                unsafe {
                    self.context
                        .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                }
                .context("cannot read the captured screen")?;
                let pitch = mapped.RowPitch as usize;
                // SAFETY: the mapping holds the texture's `full.1` rows,
                // `pitch` bytes apart, until the Unmap below; the composite
                // reads only within the source's size, which is the
                // texture's (made even).
                let data = unsafe {
                    std::slice::from_raw_parts(
                        mapped.pData as *const u8,
                        pitch * self.full.1 as usize,
                    )
                };
                let px = Pixels {
                    data,
                    stride: pitch,
                    origin: (0, 0),
                    swap: false,
                };
                composite.put(i, &px, r);
                // SAFETY: mapped above.
                unsafe { self.context.Unmap(staging, 0) };
            }
        }
        Ok(())
    }

    pub(super) fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        self.drain()?;
        self.prime()?;
        self.pending = None;
        let all = Rect {
            x: 0,
            y: 0,
            width: self.area.width,
            height: self.area.height,
        };
        if self.direct {
            return Ok(in_place(all));
        }
        self.copy_out(all)
    }

    /// The picture as a texture on this GPU for an encoder on it to read
    /// in place, when the desktop image is kept there. The texture holds
    /// the screen as it is now, and from `set_direct(true)` on it is what
    /// each frame's changed box is copied into.
    pub(super) fn link(&mut self) -> Option<d3d::Shared> {
        let Mirror::Gpu(_) = &self.mirror else {
            return None;
        };
        // A new size is taken at the next `resize`: nothing to share yet.
        if self.used != self.area || self.remade {
            return None;
        }
        let (width, height) = (self.area.width, self.area.height);
        if self.live.is_none() {
            match d3d::bgra_texture(&self.device, width, height) {
                Ok(texture) => self.live = Some(texture),
                Err(e) => {
                    tracing::debug!("no picture on the GPU for an encoder to read: {e:#}");
                    return None;
                }
            }
        }
        // The first desktop image usually comes at once; an encoder is
        // tried on whatever the picture holds either way.
        if !self.primed && !self.direct {
            let _ = self.acquire(100);
        }
        self.copy_between(true);
        Some(d3d::Shared {
            device: self.device.clone(),
            context: self.context.clone(),
            texture: self.live.clone()?,
            luid: self.luid,
            width,
            height,
        })
    }

    /// Whether the encoder reads the picture in place (`link`) from now
    /// on. Each way keeps its own copy of the screen current, and the one
    /// taken up is first brought up to date from the other.
    pub(super) fn set_direct(&mut self, direct: bool) {
        let able = self.live.is_some() && matches!(self.mirror, Mirror::Gpu(_));
        if direct && able {
            if !self.direct {
                self.copy_between(true);
            }
            self.direct = true;
            return;
        }
        if self.direct && self.staging_stale {
            self.copy_between(false);
        }
        (self.direct, self.staging_stale) = (false, false);
        self.live = None;
    }

    /// Copies the shared part of the picture from the staging mirror to
    /// the texture an encoder reads (`to_live`), or back.
    fn copy_between(&mut self, to_live: bool) {
        let (Mirror::Gpu(staging), Some(live)) = (&self.mirror, &self.live) else {
            return;
        };
        if !self.primed || (to_live && self.direct) {
            return;
        }
        let region = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: self.area.width,
            bottom: self.area.height,
            back: 1,
        };
        let (target, source) = if to_live {
            (live, staging)
        } else {
            (staging, live)
        };
        // SAFETY: both textures are live, of this device, and at least the
        // shared part's size.
        unsafe {
            self.context
                .CopySubresourceRegion(target, 0, 0, 0, 0, source, 0, Some(&region))
        };
    }

    /// Copies `r` out of the mirror into the packed grab buffer.
    pub(super) fn copy_out(&mut self, r: Rect) -> anyhow::Result<Grab<'_>> {
        let len = r.width as usize * 4;
        self.buf.resize(len * r.height as usize, 0);
        match &self.mirror {
            Mirror::Cpu { pixels, stride } => {
                for (row, y) in (r.y as usize..(r.y + r.height) as usize).enumerate() {
                    self.buf[row * len..][..len]
                        .copy_from_slice(&pixels[y * stride + r.x as usize * 4..][..len]);
                }
            }
            Mirror::Gpu(staging) => {
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                // SAFETY: the staging texture is CPU-readable; Map waits for
                // the copies queued into it to finish.
                unsafe {
                    self.context
                        .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                }
                .context("cannot read the captured screen")?;
                let pitch = mapped.RowPitch as usize;
                let base = mapped.pData as *const u8;
                for (row, y) in (r.y as usize..(r.y + r.height) as usize).enumerate() {
                    // SAFETY: the mapping holds the texture's rows `pitch`
                    // bytes apart; `r` lies within the texture.
                    let src = unsafe {
                        std::slice::from_raw_parts(base.add(y * pitch + r.x as usize * 4), len)
                    };
                    self.buf[row * len..][..len].copy_from_slice(src);
                }
                // SAFETY: mapped above.
                unsafe { self.context.Unmap(staging, 0) };
            }
        }
        if let Some(p) = &self.over {
            crate::composite::blend_pointer(&mut self.buf, len, r, p);
        }
        Ok(Grab {
            rect: r,
            pixels: &self.buf,
            stride: len,
        })
    }
}

/// A grab that says what changed and carries no pixels: the encoder reads
/// them where they are.
pub(super) fn in_place<'a>(rect: Rect) -> Grab<'a> {
    Grab {
        rect,
        pixels: &[],
        stride: 0,
    }
}

/// Whether `PACE_TEST_GPU_CAPTURE` asks for the desktop image as a
/// texture wherever it is kept.
fn gpu_capture_forced() -> bool {
    std::env::var_os("PACE_TEST_GPU_CAPTURE").is_some_and(|v| !v.is_empty())
}
