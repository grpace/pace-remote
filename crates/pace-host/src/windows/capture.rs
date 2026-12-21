//! Screen capture on Windows: DXGI Desktop Duplication, with GDI as the
//! fallback where duplication is unavailable.
//!
//! Desktop Duplication hands over each new desktop image along with where
//! it changed (dirty rectangles) and what moved (move rectangles). Only the
//! smallest box holding those is copied, into a mirror of the screen kept
//! either in a CPU-readable staging texture or, when the driver keeps the
//! desktop in system memory, in a plain buffer. A grab copies the changed
//! box out of the mirror as packed BGRX, the same contract as the Linux
//! host's `X11Capture`.
//!
//! When the session's encoder is on the GPU that shows the screen
//! (`ScreenCapture::link`), the mirror is instead a texture on that GPU
//! which the encoder reads in place: the changed box is copied from the
//! desktop image to it without leaving the GPU, and grabs carry no pixels
//! (`Grab::in_place`). One monitor on a GPU-kept desktop image has such a
//! picture; every monitor as one picture and GDI do not.
//!
//! GDI cannot say what changed, so the fallback copies the whole screen
//! with `BitBlt` at most once a frame and compares it with the last copy.
//!
//! Each monitor is a DXGI output, and a duplication reads one output. The
//! capture shows one monitor (the primary one unless the viewer chose
//! another; choosing another reopens the capture on that output) or every
//! monitor as one picture: a duplication per output, each on its own
//! adapter's device, composed at the outputs' desktop coordinates (which
//! can be negative; the process is per-monitor DPI aware, so they are
//! physical pixels) by `crate::composite`, which copies only each output's
//! changed box and scales the picture down on the CPU when it is larger
//! than the encoders take or the viewer's screen. Where an output cannot
//! be duplicated (a rotated one, a driver without duplication), GDI copies
//! the whole virtual screen in one `BitBlt` instead. The monitors are listed
//! again every two seconds, so one plugged in, unplugged, turned or
//! resized shows up in the viewer's list; when the one shown goes away,
//! the primary one takes its place.
//!
//! A change of display mode takes access away from the duplication;
//! starting it again reports the desktop image's new size, which the
//! capture holds back as a pending resize until the session has restarted
//! its encoder (`resize`). GDI's copy carries no size of its own, so the
//! fallback compares the screen's size in physical pixels (the process is
//! per-monitor DPI aware) at each copy.

use super::convert::{bounding_box, changed_box};
use crate::{
    composite::{self, Composite, Pixels},
    encode::{Link, d3d},
    platform::{DesktopArea, Grab, Monitor, Monitors, Piece, Rect, Screen, ScreenCapture, Shown},
};
use anyhow::{Context, bail};
use pace_protocol::monitor::Area;
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Devices::Display::{
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
            DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo,
            GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
        },
        Foundation::{E_ACCESSDENIED, E_OUTOFMEMORY, ERROR_SUCCESS, HMODULE, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::{
                D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ,
                D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
                ID3D11Texture2D,
            },
            Dxgi::{
                Common::{
                    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
                    DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED, DXGI_SAMPLE_DESC,
                },
                CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_DEVICE_HUNG,
                DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
                DXGI_ERROR_DRIVER_INTERNAL_ERROR, DXGI_ERROR_INVALID_CALL,
                DXGI_ERROR_NOT_CURRENTLY_AVAILABLE, DXGI_ERROR_NOT_FOUND,
                DXGI_ERROR_SESSION_DISCONNECTED, DXGI_ERROR_UNSUPPORTED, DXGI_ERROR_WAIT_TIMEOUT,
                DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_MOVE_RECT, IDXGIAdapter1, IDXGIFactory1,
                IDXGIOutput1, IDXGIOutput5, IDXGIOutputDuplication, IDXGIResource,
            },
            Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
                DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, HGDIOBJ,
                ReleaseDC, SRCCOPY, SelectObject,
            },
        },
        UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
            SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        },
    },
    core::{HRESULT, Interface},
};

mod dxgi;
mod gdi;
mod outputs;

use dxgi::*;
use gdi::*;
use outputs::*;

/// The monitors as a capture lists them, for the test commands.
pub fn monitor_list() -> anyhow::Result<Vec<Monitor>> {
    list_monitors()
}

/// How the screen is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    DesktopDuplication,
    Gdi,
}

impl std::fmt::Display for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Backend::DesktopDuplication => "DXGI Desktop Duplication",
            Backend::Gdi => "GDI BitBlt",
        })
    }
}

/// Whether `e` is the GPU giving out under a capture: out of memory, or
/// its driver removed, reset or hung.
fn gpu_gave_out(e: &anyhow::Error) -> bool {
    e.chain()
        .filter_map(|c| c.downcast_ref::<windows::core::Error>())
        .any(|w| {
            matches!(
                w.code(),
                E_OUTOFMEMORY
                    | DXGI_ERROR_DEVICE_REMOVED
                    | DXGI_ERROR_DEVICE_RESET
                    | DXGI_ERROR_DEVICE_HUNG
                    | DXGI_ERROR_DRIVER_INTERNAL_ERROR
            )
        })
}

/// What a session keeps of the screens beside what it captures.
#[derive(Default)]
struct More {
    /// The viewer's own screen, once it said.
    viewer: Option<crate::platform::ViewerScreen>,
    /// The monitor given the viewer's size, while the picture shows it,
    /// and why none could be when one was asked.
    made: Option<crate::display::windows::Resized>,
    not_made: Option<String>,
    /// One Screen: the other monitors left out of the desktop, put back
    /// first as this is dropped.
    one: crate::display::one::Keeper,
    /// The privacy screen: whether the viewer wants it, the windows that
    /// cover the monitors for it, and why they could not.
    private: bool,
    shield: Option<crate::display::windows::Shield>,
    not_blanked: Option<String>,
    /// How the screen made for the viewer joins the desktop.
    joins: crate::display::join::Joins,
}

/// Captures one monitor (the primary one, or the one the viewer chose) or
/// every monitor as one picture.
pub struct WinCapture {
    inner: Inner,
    /// How the screen is read when it works: duplication, unless it failed
    /// at the start.
    preferred: Backend,
    /// The viewer's screen (or less, for the network), which every monitor
    /// as one picture is fitted within.
    limit: Option<(u32, u32)>,
    /// The monitors as last listed, in DXGI's order.
    monitors: Vec<Monitor>,
    /// The monitor shown (its device name), and what the viewer asked for.
    shown: Shown,
    wanted: Shown,
    /// The capture is to move to `wanted` (or what stands in for it) at
    /// the next `resize`.
    switch: bool,
    epoch: u32,
    /// When the monitors were last listed.
    listed: Instant,
    /// The screen made for the viewer and the privacy screen
    /// (`crate::display::windows`).
    more: More,
    /// The pointer, while the picture carries it (`draw_pointer`).
    pointer: Option<super::cursor::InPicture>,
}

/// How often the pointer is looked at while the picture carries it: a
/// pointer that moved is a change of the picture, and Windows says nothing
/// of it to another process.
const POINTER_EVERY: Duration = Duration::from_millis(4);

/// The part of a pointer at `p` (in a capture's pixels) inside that
/// capture's `area`.
fn pointer_box(p: &crate::composite::Pointer, area: DesktopArea) -> Option<Rect> {
    let x0 = p.x.max(0);
    let y0 = p.y.max(0);
    let x1 = (p.x + p.width as i32).min(area.width as i32);
    let y1 = (p.y + p.height as i32).min(area.height as i32);
    (x1 > x0 && y1 > y0).then(|| Rect {
        x: x0 as u32,
        y: y0 as u32,
        width: (x1 - x0) as u32,
        height: (y1 - y0) as u32,
    })
}

/// How often the monitors are listed again, to notice one plugged in,
/// unplugged, turned or resized.
const RELIST: Duration = Duration::from_secs(2);

enum Inner {
    Dxgi(Box<DxgiCapture>),
    Gdi(GdiCapture),
    All(Box<AllCapture>),
}

impl WinCapture {
    /// Desktop Duplication when it works here, GDI otherwise. Must run in
    /// the signed-in user's session (not as a service in session 0).
    pub fn open() -> anyhow::Result<Self> {
        pace_network::frame_path::gpu_first();
        match Self::open_backend(Backend::DesktopDuplication) {
            Ok(capture) => Ok(capture),
            Err(e) => {
                tracing::warn!("Desktop Duplication is unavailable, so capture uses GDI: {e:#}");
                Self::open_backend(Backend::Gdi)
            }
        }
    }

    pub fn open_backend(backend: Backend) -> anyhow::Result<Self> {
        super::prepare_process();
        // A desktop DXGI cannot list (a remote session's display driver)
        // still has the primary monitor, which GDI can copy.
        let monitors = list_monitors().unwrap_or_else(|e| {
            tracing::warn!("cannot list the monitors: {e:#}");
            Vec::new()
        });
        let primary = monitors.iter().find(|m| m.primary).or(monitors.first());
        let shown = Shown::Monitor(primary.map_or_else(String::new, |m| m.id.clone()));
        let inner = match backend {
            Backend::DesktopDuplication => {
                Inner::Dxgi(Box::new(DxgiCapture::open(primary.map(|m| m.id.as_str()))?))
            }
            Backend::Gdi => Inner::Gdi(GdiCapture::open(primary.map(area_of))?),
        };
        Ok(Self {
            inner,
            preferred: backend,
            limit: None,
            monitors,
            wanted: shown.clone(),
            shown,
            switch: false,
            epoch: 0,
            listed: Instant::now(),
            more: More::default(),
            pointer: None,
        })
    }

    /// Looks at the pointer, for a picture that carries it. Returns whether
    /// the picture changed.
    fn note_pointer(&mut self) -> bool {
        let area = self.area();
        let Self { pointer, inner, .. } = self;
        let Some(look) = pointer.as_mut().and_then(|p| p.look()) else {
            return false;
        };
        use super::cursor::Look;
        let (over, pending, own) = match inner {
            Inner::Dxgi(c) => (&mut c.over, &mut c.pending, c.area),
            Inner::Gdi(c) => (&mut c.over, &mut c.pending, c.area),
            Inner::All(a) => {
                // The composite takes it on the desktop, and keeps its own
                // note of what changed.
                let p = match look {
                    Look::Shape(p) => Some(p.clone()),
                    Look::Moved(at) => {
                        let mut p = pointer.as_ref().and_then(|p| p.last()).cloned();
                        if let Some(p) = &mut p {
                            (p.x, p.y) = at;
                        }
                        p
                    }
                    Look::Hidden => None,
                };
                a.composite.set_pointer(p);
                return true;
            }
        };
        let before = over.as_ref().and_then(|p| pointer_box(p, own));
        match look {
            Look::Shape(p) => {
                *over = Some(crate::composite::Pointer {
                    x: p.x - area.left,
                    y: p.y - area.top,
                    ..p.clone()
                })
            }
            Look::Moved((x, y)) => {
                if let Some(o) = over.as_mut() {
                    (o.x, o.y) = (x - area.left, y - area.top);
                }
            }
            Look::Hidden => *over = None,
        }
        let after = over.as_ref().and_then(|p| pointer_box(p, own));
        for r in [before, after].into_iter().flatten() {
            *pending = Some(pending.map_or(r, |p| p.union(r)));
        }
        true
    }

    /// The monitor given the viewer's size, by its device name.
    fn made(&self) -> Option<&str> {
        self.more.made.as_ref().map(|m| m.device.as_str())
    }

    /// Covers the computer's own monitors, or uncovers them, as the viewer
    /// last asked and for the monitors as they are now: the one made the
    /// viewer's size is never covered.
    fn apply_privacy(&mut self) {
        self.more.not_blanked = None;
        if !self.more.private {
            self.more.shield = None;
        } else {
            let made = self.made().map(str::to_owned);
            let own = self
                .monitors
                .iter()
                .filter(|m| Some(m.id.as_str()) != made.as_deref())
                .map(|m| (m.x, m.y, m.width as i32, m.height as i32))
                .collect();
            // The new cover goes up before the old one comes down, and a
            // cover that fails leaves the old one up: the monitors are
            // never shown in between.
            match crate::display::windows::shield(own) {
                Ok(shield) => self.more.shield = Some(shield),
                Err(e) if self.more.shield.is_some() => {
                    tracing::warn!("the privacy screen keeps its old cover: {e:#}");
                }
                Err(e) => {
                    tracing::warn!("the privacy screen stays off: {e:#}");
                    self.more.not_blanked = Some(format!("{e:#}"));
                }
            }
        }
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn listed(&self) -> Monitors {
        let all = self.monitors.len() > 1;
        let d = Area::bounding(self.monitors.iter().map(Monitor::area));
        let sent = composite::all_size((d.width, d.height), self.limit);
        Monitors {
            monitors: self.monitors.clone(),
            shown: self.shown.clone(),
            all,
            chosen_on_host: false,
            all_size: (all && sent != (d.width & !1, d.height & !1)).then_some([sent.0, sent.1]),
            added: None,
            join: None,
            fitted: None,
            privacy: None,
            one_screen: None,
            withheld: None,
            only_screen: false,
        }
    }

    /// Lets go of every duplication, before new ones start.
    fn release(&mut self) {
        match &mut self.inner {
            Inner::Dxgi(c) => c.dupl = None,
            Inner::Gdi(_) => {}
            Inner::All(a) => {
                for part in &mut a.parts {
                    if let Part::Dxgi(c) = part {
                        c.dupl = None;
                    }
                }
            }
        }
    }

    /// Lists the monitors again; a change to the one shown is a switch.
    fn relist(&mut self) {
        self.listed = Instant::now();
        let Ok(monitors) = list_monitors() else {
            return;
        };
        if monitors == self.monitors {
            return;
        }
        let before = self.listed().current().cloned();
        self.monitors = monitors;
        self.epoch = self.epoch.wrapping_add(1);
        let now = self.listed().current().cloned();
        if before != now {
            self.switch = true;
        }
    }

    /// The GPU whose encoder can read this capture's picture in place, as
    /// `select::Device::id` names it: one monitor, duplicated, with the
    /// desktop image kept on the GPU.
    pub fn gpu(&self) -> Option<u64> {
        match &self.inner {
            Inner::Dxgi(c) if matches!(c.mirror, Mirror::Gpu(_)) => Some(c.luid),
            _ => None,
        }
    }

    pub fn backend(&self) -> Backend {
        match &self.inner {
            Inner::Dxgi(_) => Backend::DesktopDuplication,
            Inner::Gdi(_) => Backend::Gdi,
            Inner::All(a) => match a.parts.first() {
                Some(Part::Gdi(_)) => Backend::Gdi,
                _ => Backend::DesktopDuplication,
            },
        }
    }

    /// Time spent reading new desktop images (for Desktop Duplication,
    /// copying each frame's changed box into the mirror; for GDI, copying
    /// the screen and finding what changed) since the last call. That work
    /// happens in `wait_for_change` as frames arrive, so grab timings alone
    /// leave it out.
    pub fn take_read_time(&mut self) -> Duration {
        match &mut self.inner {
            Inner::Dxgi(c) => std::mem::take(&mut c.read_time),
            Inner::Gdi(c) => std::mem::take(&mut c.read_time),
            Inner::All(a) => a
                .parts
                .iter_mut()
                .map(|p| match p {
                    Part::Dxgi(c) => std::mem::take(&mut c.read_time),
                    Part::Gdi(c) => std::mem::take(&mut c.read_time),
                })
                .sum(),
        }
    }
}

impl ScreenCapture for WinCapture {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        WinCapture::open()
    }

    fn describe(&self) -> String {
        match &self.inner {
            Inner::All(a) if a.parts.len() > 1 => {
                format!(
                    "{}, {} monitors as one picture",
                    self.backend(),
                    a.parts.len()
                )
            }
            Inner::All(_) => format!("{}, the whole virtual screen", self.backend()),
            _ => self.backend().to_string(),
        }
    }

    /// Width of what is captured. Even, as H.264 4:2:0 needs: a trailing
    /// odd column is left out. Can change after the display mode changes;
    /// check it after each grab.
    fn width(&self) -> u32 {
        match &self.inner {
            Inner::All(a) => a.composite.width(),
            _ => self.area().width,
        }
    }

    /// Height of what is captured; even, like `width`.
    fn height(&self) -> u32 {
        match &self.inner {
            Inner::All(a) => a.composite.height(),
            _ => self.area().height,
        }
    }

    /// Where the captured screen sits on the Windows desktop, which is what
    /// the input injector needs to place the pointer.
    fn area(&self) -> DesktopArea {
        match &self.inner {
            Inner::Dxgi(c) => c.used,
            Inner::Gdi(c) => c.area,
            Inner::All(a) => DesktopArea::of(a.composite.desktop()),
        }
    }

    fn resized(&self) -> bool {
        self.switch
            || match &self.inner {
                Inner::Dxgi(c) => c.used != c.area || c.remade,
                Inner::Gdi(c) => c.resized,
                Inner::All(a) => a.parts.iter().any(|p| match p {
                    Part::Dxgi(c) => c.used != c.area,
                    Part::Gdi(c) => c.resized,
                }),
            }
    }

    fn resize(&mut self) -> anyhow::Result<()> {
        // A capture opened again draws the pointer from its next look.
        if let Some(p) = &mut self.pointer {
            *p = Default::default();
        }
        if std::mem::take(&mut self.switch) {
            let shown = self.listed().resolve(&self.wanted);
            let monitor = self
                .listed()
                .monitors
                .iter()
                .find(|m| Shown::Monitor(m.id.clone()) == shown)
                .cloned();
            // One duplication of an output at a time: the old ones go
            // before the new ones start.
            self.release();
            self.inner = match (&shown, self.preferred) {
                (Shown::All, _) => {
                    Inner::All(Box::new(AllCapture::open(&self.monitors, self.limit)?))
                }
                (_, Backend::DesktopDuplication) => {
                    match DxgiCapture::open(monitor.as_ref().map(|m| m.id.as_str())) {
                        Ok(c) => Inner::Dxgi(Box::new(c)),
                        // A monitor Desktop Duplication cannot copy (one
                        // turned to portrait) is copied with GDI, which
                        // sees it as the desktop has it, upright.
                        Err(e) if monitor.is_some() => {
                            tracing::info!("this monitor is copied with GDI: {e:#}");
                            Inner::Gdi(GdiCapture::open(monitor.as_ref().map(area_of))?)
                        }
                        Err(e) => return Err(e),
                    }
                }
                (_, Backend::Gdi) => Inner::Gdi(GdiCapture::open(monitor.as_ref().map(area_of))?),
            };
            if shown != self.shown {
                self.shown = shown;
                self.epoch = self.epoch.wrapping_add(1);
            }
            // What stands in for a monitor that went away stays.
            self.wanted = self.shown.clone();
            return Ok(());
        }
        match &mut self.inner {
            Inner::Dxgi(c) => (c.used, c.remade) = (c.area, false),
            // GDI notices a new size only on the primary monitor.
            Inner::Gdi(c) => *c = GdiCapture::open(None)?,
            Inner::All(_) => {}
        }
        // A new mode may move or resize other monitors too.
        self.relist();
        if matches!(self.inner, Inner::All(_)) {
            // Every monitor again, at their new sizes and places.
            self.release();
            self.inner = Inner::All(Box::new(AllCapture::open(&self.monitors, self.limit)?));
        }
        self.switch = false;
        Ok(())
    }

    fn monitors(&self) -> Monitors {
        use pace_protocol::monitor::{Offer, Privacy};
        let mut list = self.listed();
        list.fitted = Some(
            match (&self.more.not_made, crate::display::windows::offer()) {
                (Some(why), _) => Offer::No(why.clone()),
                (None, Err(why)) => Offer::No(why),
                (None, Ok(_)) => Offer::Yes,
            },
        );
        if matches!(list.fitted, Some(Offer::Yes)) {
            let beside = match &self.more.made {
                Some(made) if made.is_added() => Offer::Yes,
                Some(_) => Offer::No(crate::display::windows::NO_DRIVER.to_owned()),
                None => crate::display::windows::beside_offer(),
            };
            list.join = Some(self.more.joins.listed(Offer::Yes, beside));
        }
        list.one_screen = Some(self.more.one.state());
        list.privacy = Some(Privacy {
            on: self.more.shield.is_some(),
            can: match &self.more.not_blanked {
                Some(why) => Offer::No(why.clone()),
                None => Offer::Yes,
            },
        });
        // The monitor made the viewer's size is the screen made for it. An
        // added one is not one of the computer's own, so the menu does not
        // offer it as one; every monitor as one picture still holds it.
        if let Some(made) = self.made() {
            if list.shown == Shown::Monitor(made.to_owned()) {
                list.shown = Shown::Fitted;
            }
            if self.more.made.as_ref().is_some_and(|m| m.is_added()) {
                list.added = list
                    .monitors
                    .iter()
                    .find(|m| m.id == made)
                    .map(Monitor::area);
                list.monitors.retain(|m| m.id != made);
                list.all = !list.monitors.is_empty();
            }
        }
        list
    }

    fn pieces(&self) -> Vec<Piece> {
        match &self.inner {
            Inner::All(_) => self
                .monitors
                .iter()
                .map(|m| Piece::whole(area_of(m)))
                .collect(),
            _ => vec![Piece::whole(self.area())],
        }
    }

    /// Fits every monitor as one picture within `limit`, from the next
    /// `resize` (the picture's memory changes). One monitor is sent as it
    /// is. Returns false: the size changes only then.
    fn fit_within(&mut self, limit: (u32, u32)) -> anyhow::Result<bool> {
        if self.limit != Some(limit) {
            self.limit = Some(limit);
            self.epoch = self.epoch.wrapping_add(1);
            if let Inner::All(a) = &self.inner {
                let d = a.composite.desktop();
                let size = composite::all_size((d.width, d.height), self.limit);
                self.switch |= size != (a.composite.width(), a.composite.height());
            }
        }
        Ok(false)
    }

    fn monitors_epoch(&self) -> u32 {
        self.epoch
    }

    fn show(&mut self, wanted: &Shown) -> anyhow::Result<bool> {
        let mut wanted = wanted.clone();
        if wanted == Shown::Fitted {
            // A made monitor that went away (the computer slept, the
            // driver restarted) is made anew, as a viewer's Try Again asks.
            if self
                .made()
                .is_some_and(|made| !self.monitors.iter().any(|m| m.id == made))
            {
                self.more.made = None;
                self.more.joins.gone();
            }
            // A monitor of a virtual display driver takes the viewer's
            // size, and is then shown like any other.
            if self.more.made.is_none() {
                let made = self
                    .more
                    .viewer
                    .context("the viewer did not say how large its own screen is")
                    .and_then(|viewer| {
                        crate::display::forced_failure(false)?;
                        // Asked for beside the monitors with no way to add
                        // one: none of the computer's own is resized.
                        if let Some(why) = self
                            .more
                            .joins
                            .refused(&crate::display::windows::beside_offer())
                        {
                            anyhow::bail!(why);
                        }
                        // Windows gives a monitor no scale a program can
                        // set, so the screen is made smaller by the
                        // viewer's instead (`display::plan`).
                        crate::display::windows::Resized::make(crate::display::plan(viewer, false))
                    });
                match made {
                    Ok(mut made) => {
                        let how = self.more.joins.settle(
                            self.more.private,
                            &pace_protocol::monitor::Offer::Yes,
                            &pace_protocol::monitor::Offer::Yes,
                            crate::display::join::read_windows,
                        );
                        let joined = made.join(how);
                        self.more.joins.did(how, joined);
                        (self.more.made, self.more.not_made) = (Some(made), None);
                    }
                    Err(e) => {
                        tracing::warn!("no screen was made for the viewer: {e:#}");
                        self.more.not_made = Some(format!("{e:#}"));
                        self.epoch = self.epoch.wrapping_add(1);
                    }
                }
            }
            wanted = match self.made() {
                Some(made) => Shown::Monitor(made.to_owned()),
                None => self.shown.clone(),
            };
            self.relist();
        } else if !(wanted == Shown::All && self.more.made.as_ref().is_some_and(|m| m.is_added()))
            && self.more.made.take().is_some()
        {
            // One of the computer's own again: the monitor goes back to
            // the mode it had. All Monitors holds an added one, so it
            // stays for that.
            self.more.joins.gone();
            self.relist();
        }
        if self.more.private {
            self.apply_privacy();
        }
        self.wanted = wanted.clone();
        let changes = self.listed().resolve(&wanted) != self.shown;
        self.switch |= changes;
        Ok(changes)
    }

    fn set_viewer(&mut self, viewer: crate::platform::ViewerScreen) -> anyhow::Result<bool> {
        if self.more.viewer == Some(viewer) {
            return Ok(false);
        }
        self.more.viewer = Some(viewer);
        if self.more.made.is_none() {
            return Ok(false);
        }
        // The monitor takes the new size; the mode change is then noticed
        // like any other.
        let how = self.more.joins.now();
        self.more.made = None;
        self.more.joins.gone();
        let made = crate::display::forced_failure(true).and_then(|()| {
            crate::display::windows::Resized::make(crate::display::plan(viewer, false))
        });
        match made {
            Ok(mut made) => {
                let how = how.unwrap_or(pace_protocol::monitor::Join::Beside);
                let joined = made.join(how);
                self.more.joins.did(how, joined);
                (self.more.made, self.more.not_made) = (Some(made), None);
            }
            Err(e) => {
                tracing::warn!("the viewer's screen is not at its new size: {e:#}");
                self.more.not_made = Some(format!("{e:#}"));
            }
        }
        self.relist();
        self.switch = true;
        self.epoch = self.epoch.wrapping_add(1);
        Ok(true)
    }

    fn draw_pointer(&mut self, on: bool) -> bool {
        self.pointer = on.then(Default::default);
        match &mut self.inner {
            Inner::Dxgi(c) => {
                c.over = None;
                // A picture the encoder reads on the GPU is never on the
                // processor to draw on: its viewers draw their own.
                on && !c.direct
            }
            Inner::Gdi(c) => {
                c.over = None;
                on
            }
            Inner::All(a) => {
                a.composite.set_pointer(None);
                on
            }
        }
    }

    fn set_privacy(&mut self, on: bool) {
        self.more.private = on;
        self.apply_privacy();
        if let (Some(how), Some(made)) = (self.more.joins.privacy_changed(on), &mut self.more.made)
        {
            let joined = made.join(how);
            self.more.joins.did(how, joined);
            self.relist();
        }
    }

    fn set_one_screen(&mut self, want: Option<crate::display::one::Want>) {
        let made = self.made().map(str::to_owned);
        let keep = crate::display::one::kept(&self.monitors(), made.as_deref(), want.as_ref());
        self.more
            .one
            .set(want, keep, crate::display::windows::one_screen);
        // The monitors left, or came back: read them again.
        self.relist();
    }

    fn someone_here(&mut self) -> bool {
        crate::display::join::someone_here(crate::display::join::read_windows())
    }

    fn made_id(&self) -> Option<String> {
        // A monitor the computer had, put in the viewer's size, is its own.
        self.more
            .made
            .as_ref()
            .filter(|m| m.is_added())
            .map(|m| m.device.clone())
    }

    fn set_join(&mut self, how: Option<pace_protocol::monitor::Join>, soft: bool, private: bool) {
        self.more
            .joins
            .told(how, soft, private, crate::display::join::read_windows);
        if let (Some(how), Some(made)) = (self.more.joins.change(), &mut self.more.made) {
            let joined = made.join(how);
            self.more.joins.did(how, joined);
            self.relist();
        }
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// Waits until the screen changes or `deadline` passes. Returns whether
    /// it changed. A pointer that only moved is not a change, unless the
    /// picture carries it (`draw_pointer`).
    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        if self.listed.elapsed() >= RELIST {
            self.relist();
        }
        if self.switch {
            return Ok(true);
        }
        let waited = loop {
            // Waited on in short steps while the pointer is in the picture,
            // looking at it between them.
            let step = match self.pointer {
                Some(_) => deadline.min(Instant::now() + POINTER_EVERY),
                None => deadline,
            };
            let waited = match &mut self.inner {
                Inner::Dxgi(c) => c.wait_for_change(step),
                Inner::Gdi(c) => c.wait_for_change(step),
                Inner::All(a) => a.wait_for_change(step),
            };
            let moved = self.note_pointer();
            match waited {
                Ok(false) if !moved && Instant::now() < deadline => {}
                Ok(changed) => break Ok(changed || moved),
                Err(e) => break Err(e),
            }
        };
        match waited {
            // The GPU gave out under the duplication (out of memory, or
            // its driver reset): the screen is copied with GDI, which
            // needs none of its memory, from the next resize, and the
            // encoder opens again for it.
            Err(e) if self.preferred == Backend::DesktopDuplication && gpu_gave_out(&e) => {
                tracing::warn!(
                    "Desktop Duplication stopped ({e:#}){}: copying the screen with GDI instead",
                    crate::vram::nearly_full().map_or_else(String::new, |f| format!("; {f}"))
                );
                self.preferred = Backend::Gdi;
                self.switch = true;
                Ok(true)
            }
            waited => waited,
        }
    }

    /// Grabs the whole screen.
    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        match &mut self.inner {
            Inner::Dxgi(c) => c.grab_all(),
            Inner::Gdi(c) => c.grab_all(),
            Inner::All(a) => a.grab_all(),
        }
    }

    /// Grabs the smallest rectangle holding everything that changed since
    /// the last grab. `None` when nothing did.
    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        match &mut self.inner {
            Inner::Dxgi(c) => c.grab_changed(),
            Inner::Gdi(c) => c.grab_changed(),
            Inner::All(a) => a.grab_changed(),
        }
    }

    fn pinnable_memory(&self) -> Option<(*mut u8, usize)> {
        match &self.inner {
            Inner::All(a) => Some(a.composite.memory()),
            _ => None,
        }
    }

    fn link(&mut self) -> Link {
        match &mut self.inner {
            // The pointer is drawn on the processor: an encoder opened while
            // the picture carries it is handed pixels.
            Inner::Dxgi(_) if self.pointer.is_some() => Link::None,
            Inner::Dxgi(c) => c.link().map_or(Link::None, Link::Gpu),
            _ => Link::None,
        }
    }

    fn set_direct(&mut self, direct: bool) -> anyhow::Result<()> {
        match &mut self.inner {
            Inner::Dxgi(c) => c.set_direct(direct),
            _ => anyhow::ensure!(!direct, "this capture has no picture on a GPU"),
        }
        Ok(())
    }
}

/// Every monitor as one picture: a duplication per output (or GDI's copy
/// of the whole virtual screen), composed.
struct AllCapture {
    parts: Vec<Part>,
    composite: Composite,
    /// The part waited on next, in turn.
    next: usize,
}

enum Part {
    Dxgi(Box<DxgiCapture>),
    Gdi(GdiCapture),
}

/// How long one output is waited on before the next is looked at: a
/// change on any monitor is seen within this.
const ALL_WAIT_MS: u32 = 2;

impl AllCapture {
    fn open(monitors: &[Monitor], limit: Option<(u32, u32)>) -> anyhow::Result<Self> {
        // Each monitor by Desktop Duplication, and one it cannot copy (one
        // turned to portrait) by GDI, upright.
        let area = |a: DesktopArea| Area {
            x: a.left,
            y: a.top,
            width: a.width,
            height: a.height,
        };
        let duplicated: anyhow::Result<Vec<(Part, Area)>> = monitors
            .iter()
            .map(|m| match DxgiCapture::open(Some(&m.id)) {
                Ok(c) => {
                    let a = area(c.area);
                    Ok((Part::Dxgi(Box::new(c)), a))
                }
                Err(e) => {
                    tracing::info!("{} is copied with GDI: {e:#}", m.name);
                    let c = GdiCapture::open(Some(area_of(m)))?;
                    let a = area(c.area);
                    Ok((Part::Gdi(c), a))
                }
            })
            .collect();
        let (parts, areas): (Vec<Part>, Vec<Area>) = match duplicated {
            Ok(outputs) => outputs.into_iter().unzip(),
            Err(e) => {
                tracing::warn!(
                    "every monitor is copied with GDI, as one picture of the virtual screen: \
                     an output cannot be duplicated ({e:#})"
                );
                let gdi = GdiCapture::open_virtual_screen()?;
                let a = gdi.area;
                let area = Area {
                    x: a.left,
                    y: a.top,
                    width: a.width,
                    height: a.height,
                };
                (vec![Part::Gdi(gdi)], vec![area])
            }
        };
        let mut composite = Composite::new(&areas, false);
        composite.layout(None, limit);
        let d = composite.desktop();
        tracing::info!(
            "every monitor as one picture: {}x{} at {},{}{}",
            d.width,
            d.height,
            d.x,
            d.y,
            if composite.scaled() {
                format!(", sent at {}x{}", composite.width(), composite.height())
            } else {
                String::new()
            }
        );
        Ok(Self {
            parts,
            composite,
            next: 0,
        })
    }

    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        loop {
            let mut changed = false;
            for part in &mut self.parts {
                changed |= match part {
                    Part::Dxgi(c) => c.pending.is_some() || c.acquire(0)?,
                    Part::Gdi(c) => c.pending.is_some() || c.snap_if_due()?,
                };
            }
            if changed {
                return Ok(true);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(false);
            }
            // Wait on one output a moment, in turn: duplication has no way
            // to wait on several at once. When DXGI outputs share the desk
            // with a GDI fallback (e.g. a rotated monitor), keep the GDI
            // sleep short so it never stalls the DXGI outputs.
            let has_dxgi = self.parts.iter().any(|p| matches!(p, Part::Dxgi(_)));
            let n = self.parts.len().max(1);
            self.next = (self.next + 1) % n;
            let ms = (left.as_millis() as u32).clamp(1, ALL_WAIT_MS);
            match &mut self.parts[self.next] {
                Part::Dxgi(c) => {
                    if c.acquire(ms)? {
                        return Ok(true);
                    }
                }
                Part::Gdi(_) => {
                    let cap = if has_dxgi {
                        Duration::from_millis(ALL_WAIT_MS as u64)
                    } else {
                        GDI_INTERVAL
                    };
                    std::thread::sleep(left.min(cap));
                }
            }
        }
    }

    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        for (i, part) in self.parts.iter_mut().enumerate() {
            match part {
                Part::Dxgi(c) => {
                    c.drain()?;
                    c.prime()?;
                    c.pending = None;
                    let all = Rect {
                        x: 0,
                        y: 0,
                        width: c.area.width,
                        height: c.area.height,
                    };
                    c.put_into(&mut self.composite, i, all)?;
                }
                Part::Gdi(c) => {
                    c.snap()?;
                    c.pending = None;
                    let all = Rect {
                        x: 0,
                        y: 0,
                        width: c.area.width,
                        height: c.area.height,
                    };
                    c.put_into(&mut self.composite, i, all);
                }
            }
        }
        Ok(self.composite.grab_all())
    }

    /// What changed on each monitor since the last grab, composed; a
    /// monitor where nothing changed is not touched.
    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        for (i, part) in self.parts.iter_mut().enumerate() {
            match part {
                Part::Dxgi(c) => {
                    c.drain()?;
                    if let Some(r) = c.pending.take() {
                        c.put_into(&mut self.composite, i, r)?;
                    }
                }
                Part::Gdi(c) => {
                    if c.pending.is_none() {
                        c.snap()?;
                    }
                    if let Some(r) = c.pending.take() {
                        c.put_into(&mut self.composite, i, r);
                    }
                }
            }
        }
        Ok(self.composite.grab_changed())
    }
}

// SAFETY: the D3D11 device is free-threaded, and the immediate context and
// duplication are only used through `&mut self`, from one thread at a time.
unsafe impl Send for DxgiCapture {}

// SAFETY: the GDI objects are owned by this struct alone and only used
// through `&mut self`; GDI objects are not tied to the creating thread.
unsafe impl Send for GdiCapture {}
