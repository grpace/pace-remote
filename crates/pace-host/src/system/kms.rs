//! Reading a framebuffer the keeper handed over, in the service's own
//! account: its memory is mapped to read when the driver keeps it as
//! plain rows of pixels (a virtual machine, a server's management chip,
//! any buffer whose layout is `linear`), and otherwise the graphics
//! driver itself is asked to read it, through EGL (`shim/kms_egl.c`),
//! which is the only reader of a GPU's own tiled and compressed layouts.
//!
//! Every size and offset is checked against the file's real length before
//! a byte is read: the numbers come from the kernel by way of the keeper,
//! and a row past the end of a mapping would be read all the same.

use super::{
    drm::{Framebuffer, Screen},
    gpu::Fb,
    guarded::{Guarded, Serve},
};
use anyhow::{Context, bail};
use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_int, c_void},
    os::fd::{AsRawFd, OwnedFd, RawFd},
    time::Duration,
};

/// `fourcc` codes of the formats a desktop is drawn in.
pub(super) const XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
const ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
const XBGR8888: u32 = u32::from_le_bytes(*b"XB24");
const ABGR8888: u32 = u32::from_le_bytes(*b"AB24");
const XRGB2101010: u32 = u32::from_le_bytes(*b"XR30");
const ARGB2101010: u32 = u32::from_le_bytes(*b"AR30");
const XBGR2101010: u32 = u32::from_le_bytes(*b"XB30");
const ABGR2101010: u32 = u32::from_le_bytes(*b"AB30");
const RGB565: u32 = u32::from_le_bytes(*b"RG16");
/// Half floats a channel, which KWin draws in for HDR and wide color.
const FLOAT_FORMATS: [u32; 4] = [
    u32::from_le_bytes(*b"AB4H"),
    u32::from_le_bytes(*b"XB4H"),
    u32::from_le_bytes(*b"AR4H"),
    u32::from_le_bytes(*b"XR4H"),
];

/// OpenGL's types for reading a framebuffer's channels.
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_FLOAT: u32 = 0x1406;
/// Rows read at once from a framebuffer of floats: a 4K one whole would be
/// 130 MB of floats.
const FLOAT_BAND: u32 = 128;

/// The layout modifier that means plain rows.
const LINEAR: u64 = 0;

/// Drivers that keep every framebuffer as plain rows and say nothing
/// about its layout: virtual machines' and servers' display chips, and
/// the kernel's own simple framebuffers.
const PLAIN_DRIVERS: [&str; 13] = [
    "virtio_gpu",
    "qxl",
    "bochs-drm",
    "simpledrm",
    "vkms",
    "vboxvideo",
    "vmwgfx",
    "hyperv_drm",
    "cirrus",
    "ast",
    "mgag200",
    "gm12u320",
    "udl",
];

/// Whether `driver` keeps every framebuffer as plain rows in memory the
/// computer's processor reads well (a virtual machine's display, a
/// server's management chip): no GPU to draw them with.
pub fn plain_driver(driver: &str) -> bool {
    PLAIN_DRIVERS.contains(&driver)
}

/// Whether a framebuffer of `format` holds floats (HDR's, or wide color's).
pub fn is_float(format: u32) -> bool {
    FLOAT_FORMATS.contains(&format)
}

/// A format's four characters, for a person.
pub fn name(fourcc: u32) -> String {
    String::from_utf8_lossy(&fourcc.to_le_bytes()).into_owned()
}

/// Bytes per pixel of a format read as plain rows, or `None` for one that
/// is not.
fn bytes_per_pixel(format: u32) -> Option<usize> {
    match format {
        XRGB8888 | ARGB8888 | XBGR8888 | ABGR8888 | XRGB2101010 | ARGB2101010 | XBGR2101010
        | ABGR2101010 => Some(4),
        RGB565 => Some(2),
        _ => None,
    }
}

/// One row of `format` as BGRA: `to` is four bytes a pixel. Alpha is kept
/// where the format has it (a pointer's image) and is opaque otherwise.
fn convert_row(format: u32, from: &[u8], to: &mut [u8]) {
    match format {
        XRGB8888 | ARGB8888 => to.copy_from_slice(from),
        XBGR8888 | ABGR8888 => {
            for (t, f) in to
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(from.as_chunks::<4>().0.iter())
            {
                t.copy_from_slice(&[f[2], f[1], f[0], f[3]]);
            }
        }
        XRGB2101010 | ARGB2101010 | XBGR2101010 | ABGR2101010 => {
            let red_low = matches!(format, XBGR2101010 | ABGR2101010);
            for (t, f) in to
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(from.as_chunks::<4>().0.iter())
            {
                let v = u32::from_le_bytes([f[0], f[1], f[2], f[3]]);
                let (low, mid, high) = ((v >> 2) as u8, (v >> 12) as u8, (v >> 22) as u8);
                let alpha = ((v >> 30) * 85) as u8;
                let (b, r) = if red_low { (high, low) } else { (low, high) };
                t.copy_from_slice(&[b, mid, r, alpha]);
            }
        }
        RGB565 => {
            for (t, f) in to
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(from.as_chunks::<2>().0.iter())
            {
                let v = u16::from_le_bytes([f[0], f[1]]);
                let (r, g, b) = ((v >> 11) as u8, ((v >> 5) & 0x3f) as u8, (v & 0x1f) as u8);
                t.copy_from_slice(&[b << 3 | b >> 2, g << 2 | g >> 4, r << 3 | r >> 2, 255]);
            }
        }
        _ => to.fill(0),
    }
}

/// From PQ-coded light (SMPTE ST 2084, BT.2020 colors) to sRGB, for a
/// monitor that is sent HDR: the picture as a monitor that is not would
/// show it, with SDR's white (203 nits) as white and brighter light
/// clipped.
struct Pq {
    /// A 12-bit PQ code to linear light, 1.0 being SDR's white.
    linear: Vec<f32>,
    /// Linear light, in 4096 steps from 0 to 1, to an 8-bit sRGB code.
    srgb: Vec<u8>,
}

impl Pq {
    fn new() -> Self {
        const M1: f64 = 0.159_301_757_812_5;
        const M2: f64 = 78.843_75;
        const C1: f64 = 0.835_937_5;
        const C2: f64 = 18.851_562_5;
        const C3: f64 = 18.6875;
        const WHITE: f64 = 203.0;
        let linear = (0..4096)
            .map(|i| {
                let e = (i as f64 / 4095.0).powf(1.0 / M2);
                let nits = ((e - C1).max(0.0) / (C2 - C3 * e)).powf(1.0 / M1) * 10_000.0;
                (nits / WHITE) as f32
            })
            .collect();
        let srgb = (0..4096)
            .map(|i| {
                let l = i as f64 / 4095.0;
                let v = if l <= 0.003_130_8 {
                    12.92 * l
                } else {
                    1.055 * l.powf(1.0 / 2.4) - 0.055
                };
                (v * 255.0).round().clamp(0.0, 255.0) as u8
            })
            .collect();
        Self { linear, srgb }
    }

    fn pixel(&self, rgb: [f32; 3]) -> [u8; 3] {
        let code = |v: f32| (v.clamp(0.0, 1.0) * 4095.0) as usize;
        let [r, g, b] = rgb.map(|v| self.linear[code(v)]);
        // BT.2020's primaries to sRGB's.
        let out = [
            1.6605 * r - 0.5876 * g - 0.0728 * b,
            -0.1246 * r + 1.1329 * g - 0.0083 * b,
            -0.0182 * r - 0.1006 * g + 1.1187 * b,
        ];
        out.map(|v| self.srgb[code(v)])
    }
}

/// RGBA floats as OpenGL reads them, into RGBA bytes: coded light as it
/// is when the monitor is not sent HDR (`pq` is `None`), else decoded.
fn light(floats: &[f32], pq: Option<&Pq>, out: &mut [u8]) {
    for (to, from) in out
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(floats.as_chunks::<4>().0)
    {
        let rgb = match pq {
            Some(pq) => pq.pixel([from[0], from[1], from[2]]),
            None => [from[0], from[1], from[2]].map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8),
        };
        *to = [rgb[0], rgb[1], rgb[2], 255];
    }
}

/// A framebuffer's memory, mapped to read.
struct Map {
    at: *mut u8,
    len: usize,
    /// The reader's count when it was last read: a map not read for a
    /// while belongs to a buffer the desktop let go of.
    used: u64,
}

// SAFETY: the mapping is read-only memory this process owns until it is
// unmapped on drop; nothing about it is tied to a thread.
unsafe impl Send for Map {}

impl Drop for Map {
    fn drop(&mut self) {
        // SAFETY: `at` and `len` are what mmap returned for this map.
        unsafe {
            libc::munmap(self.at as *mut c_void, self.len);
        }
    }
}

#[repr(C)]
struct DmaBufSync {
    flags: u64,
}
const DMA_BUF_IOCTL_SYNC: u64 = (1 << 30) | (8 << 16) | ((b'b' as u64) << 8);
const DMA_BUF_SYNC_READ: u64 = 1;
const DMA_BUF_SYNC_END: u64 = 4;

/// Tells the driver a read of the mapped buffer starts or ends, which a
/// few need to keep its memory consistent. Refusals are ignored: plain
/// memory needs no telling.
fn sync(fd: RawFd, end: bool) {
    let mut arg = DmaBufSync {
        flags: DMA_BUF_SYNC_READ | if end { DMA_BUF_SYNC_END } else { 0 },
    };
    // SAFETY: the ioctl's argument is this structure, valid for the call.
    unsafe {
        libc::ioctl(fd, DMA_BUF_IOCTL_SYNC as _, &mut arg);
    }
}

unsafe extern "C" {
    fn pace_kms_egl_open(node: *const c_char, err: *mut c_char, err_len: usize) -> *mut c_void;
    fn pace_kms_egl_read(
        egl: *mut c_void,
        width: u32,
        height: u32,
        fourcc: u32,
        has_modifier: c_int,
        modifier: u64,
        layers: c_int,
        fds: *const c_int,
        offsets: *const u32,
        pitches: *const u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        kind: u32,
        out: *mut u8,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn pace_kms_egl_close(egl: *mut c_void);
}

/// The graphics driver of one card, opened to read framebuffers, on a
/// thread of its own ([`super::guarded`]).
struct Driver(*mut c_void);

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: the handle came from pace_kms_egl_open and is closed
        // once.
        unsafe { pace_kms_egl_close(self.0) }
    }
}

impl Driver {
    fn open(node: &str) -> anyhow::Result<Self> {
        let node_c = CString::new(node)?;
        let mut err = [0u8; 256];
        // SAFETY: a NUL-terminated path and a buffer of the length given;
        // the handle returned is owned by `Driver`.
        let egl = unsafe {
            pace_kms_egl_open(node_c.as_ptr(), err.as_mut_ptr() as *mut c_char, err.len())
        };
        anyhow::ensure!(!egl.is_null(), "{} ({node})", shim_error(&err));
        Ok(Self(egl))
    }
}

/// Where the driver reads a band of a framebuffer into: bytes, or floats
/// for a framebuffer of floats (OpenGL reads those only as floats).
enum Band {
    Bytes(Vec<u8>),
    Floats(Vec<f32>),
}

/// A band of rows the driver's thread is asked for: `rows` rows from `at`,
/// `width` pixels from `left`, into `out`, which goes there and back.
struct ReadBand {
    fb: Fb,
    left: u32,
    at: u32,
    width: u32,
    rows: u32,
    out: Band,
}

impl Serve for Driver {
    type Ask = ReadBand;
    type Answer = (Band, anyhow::Result<()>);

    fn serve(&mut self, ask: ReadBand) -> Self::Answer {
        let ReadBand {
            fb,
            left,
            at,
            width,
            rows,
            mut out,
        } = ask;
        let (kind, ptr, room) = match &mut out {
            Band::Bytes(b) => (GL_UNSIGNED_BYTE, b.as_mut_ptr(), b.len() / 4),
            Band::Floats(f) => (GL_FLOAT, f.as_mut_ptr() as *mut u8, f.len() / 4),
        };
        if room < width as usize * rows as usize {
            return (
                out,
                Err(anyhow::anyhow!("too little room for the band read")),
            );
        }
        let fds = fb.raw_fds();
        let mut err = [0u8; 256];
        // SAFETY: the arrays hold `layers` valid entries whose files `fb`
        // keeps open, `out` holds `width * rows` pixels of `kind` (checked
        // above), and the rectangle was checked to be inside the
        // framebuffer by the caller.
        let read = unsafe {
            pace_kms_egl_read(
                self.0,
                fb.width,
                fb.height,
                fb.format,
                fb.modifier.is_some() as c_int,
                fb.modifier.unwrap_or(0),
                fb.layers as c_int,
                fds.as_ptr(),
                fb.offsets.as_ptr(),
                fb.pitches.as_ptr(),
                left,
                at,
                width,
                rows,
                kind,
                ptr,
                err.as_mut_ptr() as *mut c_char,
                err.len(),
            )
        };
        let read = match read {
            0 => Ok(()),
            _ => Err(anyhow::anyhow!("{}", shim_error(&err))),
        };
        (out, read)
    }
}

/// How long the driver may take to open, and to read a band: as long as
/// the GPU's drawing is given ([`super::gpu`]).
const DRIVER_OPENS_WITHIN: Duration = Duration::from_secs(3);
const BAND_WITHIN: Duration = Duration::from_secs(2);

fn shim_error(buf: &[u8]) -> String {
    CStr::from_bytes_until_nul(buf)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The render node of a display card: the node every account may open to
/// compute on that GPU.
pub fn render_node(card: &str) -> Option<String> {
    let name = std::path::Path::new(card).file_name()?.to_str()?;
    let dir = format!("/sys/class/drm/{name}/device/drm");
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .find(|n| n.starts_with("renderD"))
        .map(|n| format!("/dev/dri/{n}"))
}

/// How one framebuffer was read, for the log and `doctor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    Mapped,
    Driver,
}

/// `PACE_KMS_READ`: `driver` reads every framebuffer through its driver,
/// `map` fails rather than fall back to the driver. Read once, not each
/// frame.
fn forced_read() -> Option<&'static str> {
    static FORCED: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    FORCED
        .get_or_init(|| std::env::var("PACE_KMS_READ").ok())
        .as_deref()
}

/// Reads framebuffers, keeping what it opened between frames.
#[derive(Default)]
pub struct Reader {
    maps: HashMap<u64, Map>,
    /// One per card; `Err` once a card's driver refused, so it is not
    /// tried again for every frame.
    /// `Err` with whether it stalled: then that is all there is to say.
    drivers: HashMap<String, Result<Guarded<Driver>, (String, bool)>>,
    count: u64,
    rgba: Vec<u8>,
    row: Vec<u8>,
    /// A band of a framebuffer of floats, as OpenGL reads it.
    floats: Vec<f32>,
    /// Light coded as PQ (HDR's signal), from its 12-bit code to the
    /// 8-bit sRGB of a monitor that is not HDR, made the first time one
    /// is read.
    pq: Option<Box<Pq>>,
    /// How the last framebuffer was read.
    pub how: Option<How>,
}

impl Reader {
    /// Whether `fb` on `screen` is plain rows that can be read from a
    /// mapping.
    pub fn plain(screen: &Screen, fb: &Framebuffer) -> bool {
        if fb.layers.len() != 1 || bytes_per_pixel(fb.format).is_none() {
            return false;
        }
        match fb.modifier {
            Some(modifier) => modifier == LINEAR,
            None => PLAIN_DRIVERS.contains(&screen.driver.as_str()),
        }
    }

    /// Calls `each` with every row of the rectangle `src` (left, top,
    /// width, height) of `fb`, top first, as BGRA.
    pub fn rows(
        &mut self,
        screen: &Screen,
        fb: &Framebuffer,
        files: &[OwnedFd],
        src: (u32, u32, u32, u32),
        mut each: impl FnMut(u32, &[u8]),
    ) -> anyhow::Result<()> {
        let (left, top, width, height) = src;
        anyhow::ensure!(
            width > 0
                && height > 0
                && left.checked_add(width).is_some_and(|r| r <= fb.width)
                && top.checked_add(height).is_some_and(|b| b <= fb.height)
                && fb.width <= 16384
                && fb.height <= 16384,
            "the screen shows a part of its framebuffer that is not in it"
        );
        self.count += 1;
        // A buffer the desktop stopped using is let go a few seconds on.
        let now = self.count;
        self.maps.retain(|_, m| now - m.used < 600);
        let forced = forced_read();
        let try_map = forced != Some("driver") && Self::plain(screen, fb);
        if try_map {
            match self.rows_mapped(fb, files, src, &mut each) {
                Ok(()) => {
                    self.how = Some(How::Mapped);
                    return Ok(());
                }
                Err(e) if forced == Some("map") => return Err(e),
                Err(e) => {
                    tracing::debug!("mapping the framebuffer failed, asking its driver: {e:#}")
                }
            }
        }
        self.rows_driver(screen, fb, files, src, &mut each)?;
        self.how = Some(How::Driver);
        Ok(())
    }

    fn rows_mapped(
        &mut self,
        fb: &Framebuffer,
        files: &[OwnedFd],
        (left, top, width, height): (u32, u32, u32, u32),
        each: &mut impl FnMut(u32, &[u8]),
    ) -> anyhow::Result<()> {
        let layer = fb.layers[0];
        let file = layer
            .file
            .and_then(|i| files.get(i))
            .context("the framebuffer came without its memory")?;
        let bpp = bytes_per_pixel(fb.format).context("not a format of plain rows")?;
        let pitch = layer.pitch as usize;
        anyhow::ensure!(
            pitch >= fb.width as usize * bpp,
            "a framebuffer whose rows are shorter than its width"
        );
        // SAFETY: fstat on a descriptor this process owns, into a valid
        // out-parameter.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        anyhow::ensure!(
            unsafe { libc::fstat(file.as_raw_fd(), &mut stat) } == 0,
            "cannot look at the framebuffer's file"
        );
        let key = stat.st_ino;
        if !self.maps.contains_key(&key) {
            // SAFETY: lseek on a descriptor this process owns.
            let len = unsafe { libc::lseek(file.as_raw_fd(), 0, libc::SEEK_END) };
            anyhow::ensure!(len > 0, "the framebuffer's file has no size");
            // SAFETY: a new read-only shared mapping of the whole file;
            // the result is checked before use.
            let at = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    len as usize,
                    libc::PROT_READ,
                    libc::MAP_SHARED,
                    file.as_raw_fd(),
                    0,
                )
            };
            if at == libc::MAP_FAILED {
                bail!(
                    "the framebuffer's memory cannot be mapped: {}",
                    std::io::Error::last_os_error()
                );
            }
            self.maps.insert(
                key,
                Map {
                    at: at as *mut u8,
                    len: len as usize,
                    used: self.count,
                },
            );
        }
        let count = self.count;
        let map = self.maps.get_mut(&key).expect("inserted above");
        map.used = count;
        // The last byte read must be inside the mapping.
        let end = layer.offset as usize
            + (top + height - 1) as usize * pitch
            + (left + width) as usize * bpp;
        anyhow::ensure!(
            end <= map.len,
            "the framebuffer says it is larger than its memory"
        );
        self.row.resize(width as usize * 4, 0);
        sync(file.as_raw_fd(), false);
        for y in 0..height {
            let start = layer.offset as usize + (top + y) as usize * pitch + left as usize * bpp;
            // SAFETY: `start + width * bpp <= end <= map.len`, checked
            // above, and the mapping lives as long as `map`. The memory
            // may change under the read (the screen is being drawn on),
            // which yields a torn picture and nothing worse: it is only
            // ever copied as bytes.
            let from =
                unsafe { std::slice::from_raw_parts(map.at.add(start), width as usize * bpp) };
            convert_row(fb.format, from, &mut self.row);
            each(y, &self.row);
        }
        sync(file.as_raw_fd(), true);
        Ok(())
    }

    fn rows_driver(
        &mut self,
        screen: &Screen,
        fb: &Framebuffer,
        files: &[OwnedFd],
        (left, top, width, height): (u32, u32, u32, u32),
        each: &mut impl FnMut(u32, &[u8]),
    ) -> anyhow::Result<()> {
        let driver = self.drivers.entry(screen.card.clone()).or_insert_with(|| {
            let node = render_node(&screen.card)
                .ok_or_else(|| (format!("{} has no render node", screen.card), false))?;
            let opened = Guarded::open(
                "console reader",
                &screen.card,
                "opening the graphics driver",
                DRIVER_OPENS_WITHIN,
                move || {
                    super::guarded::test_call()?;
                    Driver::open(&node)
                },
            );
            match opened {
                Ok(driver) => {
                    tracing::info!("reading {} through its graphics driver", screen.name);
                    Ok(driver)
                }
                Err(e) => Err((format!("{e:#}"), e.is::<super::guarded::Stalled>())),
            }
        });
        let driver = match driver {
            Ok(driver) => driver,
            Err((why, true)) => bail!("{} cannot be read: {why}", screen.name),
            Err((why, false)) => bail!(
                "{} keeps its picture in its graphics driver's own layout ({}, {}), and the \
                 driver cannot be asked to read it: {why}",
                screen.name,
                name(fb.format),
                match fb.modifier {
                    Some(m) => format!("modifier 0x{m:x}"),
                    None => "no modifier named".to_owned(),
                }
            ),
        };
        // Each band read on the driver's own thread, its buffer handed
        // there and back; one that does not come back in time leaves the
        // driver behind, and this card is not read through it again.
        let mut read = |at: u32, rows: u32, out: Band| -> anyhow::Result<Band> {
            let ask = ReadBand {
                fb: Fb::of(fb, files)?,
                left,
                at,
                width,
                rows,
                out,
            };
            let (out, read) = driver
                .ask(ask, "reading the screen", BAND_WITHIN)
                .with_context(|| screen.name.clone())?;
            read.with_context(|| screen.name.clone())?;
            Ok(out)
        };
        self.rgba.resize(width as usize * height as usize * 4, 0);
        if FLOAT_FORMATS.contains(&fb.format) {
            // OpenGL reads floats only as floats: a band at a time, made
            // 8 bits a channel here.
            let pq = screen
                .hdr
                .then(|| &**self.pq.get_or_insert_with(|| Box::new(Pq::new())));
            let band = FLOAT_BAND.min(height);
            let mut floats = std::mem::take(&mut self.floats);
            floats.resize(width as usize * band as usize * 4, 0.0);
            let mut y = 0;
            while y < height {
                let rows = band.min(height - y);
                floats = match read(top + y, rows, Band::Floats(floats))? {
                    Band::Floats(f) => f,
                    Band::Bytes(_) => bail!("the driver's thread answered another question"),
                };
                let n = width as usize * rows as usize * 4;
                let at = y as usize * width as usize * 4;
                light(&floats[..n], pq, &mut self.rgba[at..at + n]);
                y += rows;
            }
            self.floats = floats;
        } else {
            let rgba = std::mem::take(&mut self.rgba);
            self.rgba = match read(top, height, Band::Bytes(rgba))? {
                Band::Bytes(b) => b,
                Band::Floats(_) => bail!("the driver's thread answered another question"),
            };
        }
        // The driver hands back RGBA; the encoders take BGRA.
        for px in self.rgba.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        let stride = width as usize * 4;
        for (y, row) in self.rgba.chunks_exact(stride).enumerate() {
            each(y as u32, row);
        }
        Ok(())
    }
}
