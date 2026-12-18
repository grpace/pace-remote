//! GDI: the fallback that copies the screen with BitBlt, for a desktop
//! Desktop Duplication cannot read (the sign-in screen, some drivers).

use super::*;

/// GDI capture, for displays Desktop Duplication cannot read.
pub(super) struct GdiCapture {
    pub(super) screen: HDC,
    pub(super) memory: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *const u8,
    pub(super) area: DesktopArea,
    /// Whether `area` is the whole virtual screen (every monitor), whose
    /// size is checked at each copy.
    pub(super) whole: bool,
    /// The screen is no longer `area`'s size.
    pub(super) resized: bool,
    /// The screen as of the last snapshot.
    pub(super) mirror: Vec<u8>,
    pub(super) primed: bool,
    pub(super) pending: Option<Rect>,
    /// The pointer drawn over each grab, in this capture's pixels, while
    /// the picture carries it.
    pub(super) over: Option<crate::composite::Pointer>,
    last_snap: Option<Instant>,
    pub(super) read_time: Duration,
    pub(super) buf: Vec<u8>,
}

/// GDI is a full-screen copy each time, so it is not repeated more often
/// than a frame at 60 Hz.
pub(super) const GDI_INTERVAL: Duration = Duration::from_micros(16_667);

impl GdiCapture {
    /// Copies `monitor`'s part of the desktop, or the primary monitor's.
    pub(super) fn open(monitor: Option<DesktopArea>) -> anyhow::Result<Self> {
        let area = match monitor {
            Some(area) if area.width >= 2 && area.height >= 2 => DesktopArea {
                width: area.width & !1,
                height: area.height & !1,
                ..area
            },
            _ => {
                // SAFETY: plain metrics queries.
                let (w, h) =
                    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
                if w < 2 || h < 2 {
                    bail!("Windows reports no usable primary screen ({w}x{h})");
                }
                DesktopArea {
                    left: 0,
                    top: 0,
                    width: w as u32 & !1,
                    height: h as u32 & !1,
                }
            }
        };
        // SAFETY: GDI object creation; each result is checked and, on
        // failure, what was created before it is released.
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() {
                bail!("cannot open the screen for GDI capture");
            }
            let memory = CreateCompatibleDC(Some(screen));
            if memory.is_invalid() {
                ReleaseDC(None, screen);
                bail!("cannot create a GDI memory context");
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: area.width as i32,
                    biHeight: -(area.height as i32), // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap =
                match CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                    Ok(bitmap) if !bits.is_null() => bitmap,
                    _ => {
                        let _ = DeleteDC(memory);
                        ReleaseDC(None, screen);
                        bail!("cannot create a bitmap for GDI capture");
                    }
                };
            let previous = SelectObject(memory, bitmap.into());
            Ok(Self {
                screen,
                memory,
                bitmap,
                previous,
                bits: bits as *const u8,
                area,
                whole: false,
                resized: false,
                mirror: vec![0; area.width as usize * area.height as usize * 4],
                primed: false,
                pending: None,
                over: None,
                last_snap: None,
                read_time: Duration::ZERO,
                buf: Vec::new(),
            })
        }
    }

    /// Copies the whole virtual screen: every monitor, at its desktop
    /// coordinates, in one `BitBlt`.
    pub(super) fn open_virtual_screen() -> anyhow::Result<Self> {
        let mut c = Self::open(Some(virtual_screen()))?;
        c.whole = true;
        Ok(c)
    }

    /// Hands rectangle `r` of the last copy to source `i` of `composite`.
    pub(super) fn put_into(&mut self, composite: &mut Composite, i: usize, r: Rect) {
        let px = Pixels {
            data: &self.mirror,
            stride: self.area.width as usize * 4,
            origin: (0, 0),
            swap: false,
        };
        composite.put(i, &px, r);
    }

    /// Copies the screen and records what changed since the last copy.
    pub(super) fn snap(&mut self) -> anyhow::Result<bool> {
        let started = Instant::now();
        let changed = self.snap_now();
        self.read_time += started.elapsed();
        changed
    }

    fn snap_now(&mut self) -> anyhow::Result<bool> {
        let (w, h) = (self.area.width, self.area.height);
        // The primary monitor's size is cheap to ask for at each copy;
        // another monitor's change is noticed when the monitors are listed
        // again.
        if self.whole {
            let now = virtual_screen();
            if (now.left, now.top, now.width, now.height) != (self.area.left, self.area.top, w, h) {
                self.resized = true;
                return Ok(true);
            }
        } else if (self.area.left, self.area.top) == (0, 0) {
            // SAFETY: plain metrics queries.
            let now = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
            if (now.0 as u32 & !1, now.1 as u32 & !1) != (w, h) {
                self.resized = true;
                return Ok(true);
            }
        }
        // SAFETY: both contexts and the selected bitmap are live; GdiFlush
        // makes sure the copy has landed before the bits are read.
        unsafe {
            BitBlt(
                self.memory,
                0,
                0,
                w as i32,
                h as i32,
                Some(self.screen),
                self.area.left,
                self.area.top,
                SRCCOPY,
            )
            .context("GDI could not copy the screen (is the secure desktop showing?)")?;
            let _ = GdiFlush();
        }
        self.last_snap = Some(Instant::now());
        // SAFETY: the DIB section holds `w * h` 32-bit pixels and lives as
        // long as self.
        let now = unsafe { std::slice::from_raw_parts(self.bits, w as usize * h as usize * 4) };
        let changed = if self.primed {
            changed_box(&self.mirror, now, w, h)
        } else {
            Some(Rect {
                x: 0,
                y: 0,
                width: w,
                height: h,
            })
        };
        let Some(r) = changed else {
            return Ok(false);
        };
        let row = w as usize * 4;
        let rows = r.y as usize * row..(r.y + r.height) as usize * row;
        self.mirror[rows.clone()].copy_from_slice(&now[rows]);
        self.primed = true;
        self.pending = Some(self.pending.map_or(r, |p| p.union(r)));
        Ok(true)
    }

    pub(super) fn snap_if_due(&mut self) -> anyhow::Result<bool> {
        if self.last_snap.is_some_and(|t| t.elapsed() < GDI_INTERVAL) {
            return Ok(false);
        }
        self.snap()
    }

    pub(super) fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        loop {
            if self.pending.is_some() || self.snap_if_due()? {
                return Ok(true);
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(false);
            }
            let due = self.last_snap.map_or(now, |t| t + GDI_INTERVAL);
            std::thread::sleep(due.min(deadline).saturating_duration_since(now));
        }
    }

    pub(super) fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        if self.pending.is_none() {
            self.snap()?;
        }
        match self.pending.take() {
            Some(r) => Ok(Some(self.copy_out(r))),
            None => Ok(None),
        }
    }

    pub(super) fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        self.snap()?;
        self.pending = None;
        let all = Rect {
            x: 0,
            y: 0,
            width: self.area.width,
            height: self.area.height,
        };
        Ok(self.copy_out(all))
    }

    pub(super) fn copy_out(&mut self, r: Rect) -> Grab<'_> {
        let len = r.width as usize * 4;
        let row = self.area.width as usize * 4;
        self.buf.resize(len * r.height as usize, 0);
        for (i, y) in (r.y as usize..(r.y + r.height) as usize).enumerate() {
            self.buf[i * len..][..len]
                .copy_from_slice(&self.mirror[y * row + r.x as usize * 4..][..len]);
        }
        if let Some(p) = &self.over {
            crate::composite::blend_pointer(&mut self.buf, len, r, p);
        }
        Grab {
            rect: r,
            pixels: &self.buf,
            stride: len,
        }
    }
}

impl Drop for GdiCapture {
    fn drop(&mut self) {
        // SAFETY: the objects were created in `open` and are released once.
        unsafe {
            SelectObject(self.memory, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.memory);
            ReleaseDC(None, self.screen);
        }
    }
}
