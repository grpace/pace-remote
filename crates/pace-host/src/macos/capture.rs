//! Screen capture on macOS with ScreenCaptureKit.
//!
//! The stream runs at the display's full pixel size (twice its points on a
//! Retina display), in BGRA, without the pointer, and delivers a frame
//! only when something changed, with the rectangles that did. The shim
//! keeps the newest frame and the union of the rectangles since the last
//! grab, so a grab hands out what changed since the last grab even when
//! several frames came in between. The frame is read in place: its
//! IOSurface is locked for reading until the next grab.
//!
//! A session can ask for smaller frames to fit the viewer's screen
//! (`fit_within`): ScreenCaptureKit then scales on the GPU, and the frames
//! it sends are the stream's pixels. The desktop area input is placed in
//! stays the screen's own pixels, and the pointer's image is drawn at the
//! stream's scale (`super::stream_scale`).
//!
//! The capture shows one display (the main one unless the viewer chose
//! another; choosing another reopens the stream on that display, and the
//! display shown is recorded, `super::set_shown_display`, so input and the
//! pointer's scale follow it) or every display as one picture.
//! ScreenCaptureKit captures one display per stream, so every display has
//! a stream of its own, each scaled on the GPU by the same factor when the
//! whole is larger than the encoders take or the viewer's screen, and the
//! frames are placed side by side at the displays' places
//! (`crate::composite::place`): displays that touch in points touch in
//! the picture, and each keeps its own pixels, so a
//! Retina display beside a standard one is shown at its full detail and
//! the standard one at its own (rule 1 of "Scaling and Display Density":
//! sizes come from the captured pixels; resampling the standard display up
//! to the Retina one's density would invent pixels and cost bandwidth).
//! The displays are listed again every second; when the one shown goes
//! away, the main display takes its place.
//!
//! A viewer that asks for a screen of its own size (`Shown::Fitted`) gets
//! a display made for it (`crate::display::mac`), which this capture then
//! shows like any other, turned or resized in place when the viewer's
//! screen turns or changes size; and the privacy screen blanks the Mac's
//! own displays while their streams go on as before. Both live in `More`,
//! which is carried across the reopening a `resize` is. While a display
//! asked for cannot be made the capture rests: it reads no display at all
//! and says why, and the session is sent black (`crate::display::withhold`).

use super::LocalFailure;
use crate::{
    composite::{self, Composite, Pixels},
    display::{self, ViewerScreen, mac as screens},
    platform::{DesktopArea, Grab, Monitor, Monitors, Piece, Rect, Screen, ScreenCapture, Shown},
};
use pace_protocol::monitor::{Area, Join, Offer, Privacy};
use std::{
    cell::Cell,
    ffi::{c_char, c_int, c_void},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const ERR_LEN: usize = 256;

/// Set when macOS has refused a capture for want of the Screen Recording
/// permission in this run of the host.
static REFUSED: AtomicBool = AtomicBool::new(false);

/// This program is known to lack the permission: no capture is tried, and
/// so no dialog raised, until it reads as given.
pub fn note_refused() {
    REFUSED.store(true, Ordering::Relaxed);
}

/// Leaves an AI agent's mark out of every screen stream from now on
/// (`crate::overlay`): asked when an agent's session starts, and a few
/// times after, as the sign's windows appear. Returns at once.
pub fn exclude_marks() {
    std::thread::spawn(|| {
        for wait in [0, 300, 1000, 2000, 4000] {
            std::thread::sleep(std::time::Duration::from_millis(wait));
            // SAFETY: no arguments; the shim works on its own queue.
            unsafe { pace_sck_exclude_marks() };
        }
    });
}

unsafe extern "C" {
    fn pace_sck_open(
        display: u32,
        fps: u32,
        want_width: u32,
        want_height: u32,
        width: *mut u32,
        height: *mut u32,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut c_void;
    fn pace_sck_wait(
        handle: *mut c_void,
        timeout_us: i64,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_sck_take(
        handle: *mut c_void,
        all: c_int,
        read: c_int,
        base: *mut *const u8,
        stride: *mut usize,
        rect: *mut u32,
    ) -> c_int;
    fn pace_sck_set_size(
        handle: *mut c_void,
        width: u32,
        height: u32,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_sck_set_rate(handle: *mut c_void, fps: u32, err: *mut c_char, errlen: usize) -> c_int;
    fn pace_sck_retain(handle: *mut c_void) -> *mut c_void;
    fn pace_sck_release(handle: *mut c_void);
    fn pace_sck_frame(handle: *mut c_void) -> *mut c_void;
    fn pace_sck_frame_release(frame: *mut c_void);
    fn pace_sck_close(handle: *mut c_void);
    fn pace_sck_exclude_marks();
    fn pace_sck_shows_cursor(on: c_int);
    fn pace_sck_stand_in(width: u32, height: u32, fps: u32, move_ms: u32, rest_ms: u32);
}

/// Whether this host shows a made-up screen in place of the Mac's
/// (`$PACE_TEST_CONSOLE`, only for a stand-in host): "1776x1152@60", or
/// "1776x1152@60:150/350" to move for 150 ms and rest for 350 in turn, as
/// a pointer under a hand does. Nothing a viewer does reaches the Mac then
/// either (`super::input`).
pub fn stand_in() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        let Some((w, h, fps, moves, rests)) = std::env::var("PACE_TEST_CONSOLE")
            .ok()
            .filter(|_| pace_network::standin::only())
            .and_then(|asked| {
                let (screen, pace) = asked.split_once(':').unwrap_or((&asked, "0/0"));
                let (size, fps) = screen.split_once('@').unwrap_or((screen, "60"));
                let (w, h) = size.split_once('x')?;
                let (moves, rests) = pace.split_once('/')?;
                Some((
                    w.parse::<u32>().ok()?.max(2),
                    h.parse::<u32>().ok()?.max(2),
                    fps.parse::<u32>().ok()?.clamp(1, 240),
                    moves.parse().ok()?,
                    rests.parse().ok()?,
                ))
            })
        else {
            return false;
        };
        // SAFETY: plain numbers, stored before any capture opens.
        unsafe { pace_sck_stand_in(w, h, fps, moves, rests) };
        tracing::info!("showing a stand-in screen of {w}x{h}, not this Mac's");
        true
    });
    *ON
}

/// A capture's frames, for an encoder that reads them where they are
/// (`crate::encode::Link::Surface`): ScreenCaptureKit's own IOSurfaces,
/// handed to VideoToolbox with nothing copied. It holds the capture's
/// state, so it stays sound however long the encoder outlives the stream.
pub struct Surface(*mut c_void);

// SAFETY: the shim guards the frame it hands out with its own lock, and
// the hold taken in `new` is released once, in `Drop`.
unsafe impl Send for Surface {}
// SAFETY: as above: `frame` only takes that lock.
unsafe impl Sync for Surface {}

impl Surface {
    fn new(raw: *mut c_void) -> Self {
        // SAFETY: `raw` is a live capture; the hold is let go in `Drop`.
        Self(unsafe { pace_sck_retain(raw) })
    }

    /// The newest frame, held until the `Frame` is dropped; `None` while
    /// there is none.
    pub fn frame(&self) -> Option<Frame> {
        // SAFETY: the capture is held by this `Surface`.
        let frame = unsafe { pace_sck_frame(self.0) };
        (!frame.is_null()).then_some(Frame(frame))
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: taken in `new`, let go once.
        unsafe { pace_sck_release(self.0) }
    }
}

/// One of ScreenCaptureKit's frames (a `CVPixelBufferRef`), held.
pub struct Frame(*mut c_void);

impl Frame {
    pub fn as_ptr(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: retained by `pace_sck_frame`, released once.
        unsafe { pace_sck_frame_release(self.0) }
    }
}

/// The fastest the screen is read. Frames come only on change, so a
/// still screen costs nothing; this only bounds a busy one.
const MAX_FPS: u32 = 120;

/// How fast the screen is read for a stream of `fps`: twice as fast, so
/// the newest frame at each of the stream's slots is at most half a slot
/// old, as it was at 120 for 60, and in three steps, so the stream's rate
/// moving a little does not reconfigure the capture. A game drawn faster
/// than the stream is then not read back by WindowServer for nothing.
fn read_rate(fps: u32) -> u32 {
    match fps.saturating_mul(2) {
        0..=30 => 30,
        31..=60 => 60,
        _ => MAX_FPS,
    }
}

fn message(buf: &[c_char; ERR_LEN]) -> String {
    // SAFETY: the shim NUL-terminates within the buffer, which starts zeroed.
    unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

pub struct MacCapture {
    raw: *mut c_void,
    /// The display `raw` reads.
    display: u32,
    /// How many times a second the screen is read (`read_rate`).
    rate: u32,
    /// The encoder reads the frames in place (`link`): grabs say what
    /// changed and read nothing.
    direct: bool,
    width: u32,
    height: u32,
    area: DesktopArea,
    /// The display's mode when the capture opened, in pixels and points,
    /// to notice a change of resolution or scale.
    mode: DisplayMode,
    /// When the display's mode was last looked at, and what it was.
    checked: Cell<(Instant, DisplayMode)>,
    /// The viewer's screen, which frames are scaled to fit.
    limit: Option<(u32, u32)>,
    /// The displays as last listed, the one shown and the one asked for.
    monitors: Vec<Monitor>,
    shown: Shown,
    wanted: Shown,
    /// The capture is to move to `wanted` at the next `resize`.
    switch: bool,
    epoch: u32,
    listed: Instant,
    /// Every display as one picture, when shown; `raw` is null then.
    all: Option<AllDisplays>,
    /// The screen made for the viewer and the privacy screen.
    more: More,
}

/// What a session keeps of the screens beside what it captures: carried
/// from one opening of the capture to the next.
#[derive(Default)]
struct More {
    /// The viewer's own screen, once it said.
    viewer: Option<ViewerScreen>,
    /// Why no display could be made for the viewer, when one was asked.
    not_made: Option<String>,
    /// One Screen: the other displays mirroring the one kept, put back
    /// first as this is dropped.
    one: crate::display::one::Keeper,
    /// The privacy screen: whether the viewer wants it, the displays
    /// blanked for it (shown again when dropped, so before `made` goes),
    /// and why they could not be.
    private: bool,
    blanked: Option<screens::Blanked>,
    not_blanked: Option<String>,
    /// The display made for the viewer, while it is shown.
    made: Option<screens::Virtual>,
    /// How it joins the desktop.
    joins: crate::display::join::Joins,
}

impl More {
    fn made_id(&self) -> Option<u32> {
        self.made.as_ref().map(|m| m.id)
    }

    fn can_fit(&self) -> Offer {
        match (&self.not_made, screens::offer()) {
            (Some(why), _) => Offer::No(why.clone()),
            (None, Err(why)) => Offer::No(why),
            (None, Ok(())) => Offer::Yes,
        }
    }

    fn privacy(&self) -> Privacy {
        Privacy {
            on: self.blanked.is_some(),
            can: match (&self.blanked, &self.not_blanked) {
                (Some(_), _) => Offer::Yes,
                (None, Some(why)) => Offer::No(why.clone()),
                (None, None) => match screens::can_blank(self.made_id()) {
                    Ok(()) => Offer::Yes,
                    Err(why) => Offer::No(why),
                },
            },
        }
    }

    /// Makes the viewer's display and joins it to the desktop. `again`:
    /// one was made before, for a screen that turned or changed size.
    fn make(&mut self, fit: display::Fit, again: bool) -> anyhow::Result<screens::Virtual> {
        display::forced_failure(again)?;
        let how = self.joins.settle(
            self.private,
            &Offer::Yes,
            &Offer::Yes,
            crate::display::join::read_mac,
        );
        // Beside displays that are not lit it would be the only one, with
        // the whole desktop on it: not made until asked for as the main
        // screen, which a viewer does once its person has agreed.
        if how == Join::Beside && screens::only_screen(None) {
            anyhow::bail!(display::ONLY_SCREEN);
        }
        let made = screens::Virtual::make(fit)?;
        let joined = made.join(how);
        self.joins.did(how, joined);
        Ok(made)
    }

    /// Blanks the Mac's own displays, or shows them again, as the viewer
    /// last asked and for the displays as they are now: the one made for
    /// the viewer is never one of them.
    fn apply_privacy(&mut self) {
        if !self.private {
            self.blanked = None;
            self.not_blanked = None;
            return;
        }
        // Already blank: the displays stay so, whatever made display came
        // or went (or failed to), and the one made now is left lit.
        let made = self.made_id();
        if let Some(blanked) = &mut self.blanked {
            blanked.retarget(made);
            return;
        }
        self.not_blanked = None;
        match screens::blank(self.made_id()) {
            Ok(blanked) => self.blanked = Some(blanked),
            Err(e) => {
                tracing::warn!("the privacy screen stays off: {e:#}");
                self.not_blanked = Some(format!("{e:#}"));
            }
        }
    }
}

/// Every display as one picture: a stream per display, composed.
struct AllDisplays {
    /// Each display's ID and stream.
    streams: Vec<(u32, *mut c_void)>,
    composite: Composite,
    /// Where the picture is on the desktop, at full size.
    desktop: Area,
    /// The stream waited on next, in turn.
    next: usize,
}

impl Drop for AllDisplays {
    fn drop(&mut self) {
        for (_, raw) in &self.streams {
            // SAFETY: each came from pace_sck_open and is closed once, here.
            unsafe { pace_sck_close(*raw) }
        }
    }
}

/// How long one display's stream is waited on before the next is looked
/// at: a change on any display is seen within this.
const ALL_WAIT_US: i64 = 2_000;

/// How often the displays are listed again.
const RELIST: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq)]
struct DisplayMode {
    pixels: (u32, u32),
    points: (f64, f64),
}

fn display_mode() -> DisplayMode {
    let (bounds, scale) = super::shown_display();
    DisplayMode {
        pixels: (
            (bounds.size.width * scale).round() as u32,
            (bounds.size.height * scale).round() as u32,
        ),
        points: (bounds.size.width, bounds.size.height),
    }
}

/// How often `resized` asks the system for the display's mode.
const MODE_CHECK: Duration = Duration::from_millis(500);

/// The display "shown" while the capture rests: none, so the pointer is
/// placed nowhere in the picture.
const NO_DISPLAY: u32 = u32::MAX;

/// Why the capture rests when the made display went away by itself.
const GONE: &str = "the screen made for this device went away";

// SAFETY: the shim's state is guarded by its own lock where the capture
// queue touches it, and everything else is called from one thread at a
// time (`&mut self`).
unsafe impl Send for MacCapture {}

impl MacCapture {
    fn take(&mut self, all: bool) -> anyhow::Result<Option<Grab<'_>>> {
        if self.raw.is_null() {
            return Ok(None);
        }
        let (mut base, mut stride, mut rect) = (std::ptr::null(), 0usize, [0u32; 4]);
        // SAFETY: `raw` is live; the out-pointers are locals.
        let got = unsafe {
            pace_sck_take(
                self.raw,
                all as c_int,
                !self.direct as c_int,
                &mut base,
                &mut stride,
                rect.as_mut_ptr(),
            )
        };
        if got != 1 || (base.is_null() && !self.direct) {
            return Ok(None);
        }
        let [x, y, w, h] = rect;
        anyhow::ensure!(
            w > 0 && h > 0 && x + w <= self.width && y + h <= self.height,
            "the capture's frame changed size"
        );
        let rect = Rect {
            x,
            y,
            width: w,
            height: h,
        };
        if self.direct {
            // The encoder reads the frame where it is.
            return Ok(Some(Grab {
                rect,
                pixels: &[],
                stride: 0,
            }));
        }
        let start = y as usize * stride + x as usize * 4;
        let len = (h as usize - 1) * stride + w as usize * 4;
        tracing::trace!("grabbed {w}x{h} at {x},{y}");
        Ok(Some(Grab {
            rect,
            // SAFETY: the frame is locked for reading until the next take
            // or close, both of which need `&mut self`, which this borrow
            // holds. It is `height` rows of `stride` bytes, and the rectangle
            // lies inside it.
            pixels: unsafe { std::slice::from_raw_parts(base.add(start), len) },
            stride,
        }))
    }
}

impl MacCapture {
    /// Captures the display with this ID, or the main one for 0, read at
    /// most `rate` times a second.
    fn open(display: u32, rate: u32) -> anyhow::Result<Self> {
        // macOS shows its permission dialog again on every refused try, so
        // a viewer retrying against a Mac without the permission would
        // put a dialog on its screen every few seconds. One refusal is
        // enough: after it, sessions are declined without trying until
        // the permission reads as given.
        if !stand_in() && REFUSED.load(Ordering::Relaxed) && !super::screen_recording_allowed() {
            anyhow::bail!(LocalFailure(
                "cannot capture the screen: this program does not have the Screen Recording \
                 permission. Turn it on in System Settings, Privacy & Security, Screen & \
                 System Audio Recording, then restart the host. `pace doctor` has the \
                 steps"
                    .to_string()
            ));
        }
        let monitors = super::displays();
        let display = match display {
            0 => monitors
                .iter()
                .find(|m| m.primary)
                .and_then(|m| m.id.parse().ok())
                .unwrap_or(0),
            id => id,
        };
        super::set_shown_display(display);
        let (mut width, mut height) = (0, 0);
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: out-pointers are locals; `err` is writable for its length.
        let raw = unsafe {
            pace_sck_open(
                display,
                rate,
                0,
                0,
                &mut width,
                &mut height,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if raw.is_null() {
            let why = message(&err);
            if super::screen_locked() {
                anyhow::bail!(LocalFailure(format!(
                    "cannot capture the screen ({why}): the Mac's screen is locked. Capture \
                     works once someone signs in at the Mac; reaching the lock screen is planned"
                )));
            }
            if !super::screen_recording_allowed() {
                REFUSED.store(true, Ordering::Relaxed);
                anyhow::bail!(LocalFailure(format!(
                    "cannot capture the screen ({why}): this program does not have the Screen \
                     Recording permission. Run `pace doctor` for how to grant it"
                )));
            }
            anyhow::bail!(LocalFailure(format!("cannot capture the screen: {why}")));
        }
        super::set_stream_scale(1.0);
        let mode = display_mode();
        // The size comes from the frames; H.264 4:2:0 needs even sides,
        // which the shim asked for. The place is the list's.
        let place = monitors
            .iter()
            .find(|m| m.id == display.to_string())
            .map_or((0, 0), |m| (m.x, m.y));
        Ok(Self {
            raw,
            display,
            rate,
            direct: false,
            width: width & !1,
            height: height & !1,
            area: DesktopArea {
                left: place.0,
                top: place.1,
                width,
                height,
            },
            mode,
            checked: Cell::new((Instant::now(), mode)),
            limit: None,
            monitors,
            shown: Shown::Monitor(display.to_string()),
            wanted: Shown::Monitor(display.to_string()),
            switch: false,
            epoch: 0,
            listed: Instant::now(),
            all: None,
            more: More::default(),
        })
    }

    /// Reads no display: the one made for the viewer is not there, and
    /// none of the Mac's own stands in for it. `more` says why.
    fn resting(limit: Option<(u32, u32)>, rate: u32) -> Self {
        super::set_shown_display(NO_DISPLAY);
        let mode = display_mode();
        Self {
            raw: std::ptr::null_mut(),
            display: NO_DISPLAY,
            rate,
            direct: false,
            width: 2,
            height: 2,
            area: DesktopArea {
                left: 0,
                top: 0,
                width: 2,
                height: 2,
            },
            mode,
            checked: Cell::new((Instant::now(), mode)),
            limit,
            monitors: super::displays(),
            shown: Shown::Fitted,
            wanted: Shown::Fitted,
            switch: false,
            epoch: 0,
            listed: Instant::now(),
            all: None,
            more: More::default(),
        }
    }

    /// Starts the stream again with frames of `width` by `height`.
    fn reopen_at(&mut self, width: u32, height: u32) -> anyhow::Result<()> {
        // SAFETY: `raw` came from pace_sck_open; it is closed once, and
        // replaced below (or left null, which Drop and `rests` read).
        unsafe { pace_sck_close(self.raw) };
        self.raw = std::ptr::null_mut();
        let (mut w, mut h) = (0, 0);
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: out-pointers are locals; `err` is writable for its length.
        let raw = unsafe {
            pace_sck_open(
                self.display,
                self.rate,
                width,
                height,
                &mut w,
                &mut h,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if raw.is_null() || (w & !1, h & !1) != (width, height) {
            if !raw.is_null() {
                // SAFETY: just opened, closed once.
                unsafe { pace_sck_close(raw) };
            }
            anyhow::bail!(LocalFailure(format!(
                "cannot capture the screen at {width}x{height}: {}",
                message(&err)
            )));
        }
        tracing::debug!("the capture started again at {width}x{height}: no frame came at it");
        self.raw = raw;
        Ok(())
    }

    /// Whether the capture reads no display (`resting`).
    fn rests(&self) -> bool {
        self.raw.is_null() && self.all.is_none()
    }

    /// Captures every display as one picture, fitted within `limit` and
    /// the encoders' limits by scaling each display's stream on the GPU.
    fn open_all(limit: Option<(u32, u32)>, rate: u32) -> anyhow::Result<Self> {
        let monitors = super::displays();
        let desktop = Area::bounding(monitors.iter().map(Monitor::area));
        let sent = composite::all_size((desktop.width, desktop.height), limit);
        let r = (sent.0 as f64 / desktop.width.max(1) as f64)
            .min(sent.1 as f64 / desktop.height.max(1) as f64)
            .min(1.0);
        let mut streams = Vec::new();
        let mut areas = Vec::new();
        let mut all = AllDisplays {
            streams: Vec::new(),
            composite: Composite::new(&[], false),
            desktop,
            next: 0,
        };
        for m in &monitors {
            let id: u32 = m.id.parse().unwrap_or(0);
            let (mut w, mut h) = (0, 0);
            let mut err = [0 as c_char; ERR_LEN];
            // SAFETY: out-pointers are locals; `err` is writable for its
            // length.
            let raw =
                unsafe { pace_sck_open(id, rate, 0, 0, &mut w, &mut h, err.as_mut_ptr(), ERR_LEN) };
            if raw.is_null() {
                anyhow::bail!(LocalFailure(format!(
                    "cannot capture display {}: {}",
                    m.name,
                    message(&err)
                )));
            }
            all.streams.push((id, raw));
            // Every display by the same factor, on the GPU.
            let (sw, sh) = (
                ((w as f64 * r).round() as u32).max(2) & !1,
                ((h as f64 * r).round() as u32).max(2) & !1,
            );
            if (sw, sh) != (w & !1, h & !1) {
                // SAFETY: `raw` is live; `err` is writable for its length.
                if unsafe { pace_sck_set_size(raw, sw, sh, err.as_mut_ptr(), ERR_LEN) } != 0 {
                    anyhow::bail!(LocalFailure(format!(
                        "cannot scale the capture of display {} to {sw}x{sh}: {}",
                        m.name,
                        message(&err)
                    )));
                }
            }
            streams.push((sw, sh));
            areas.push(Area {
                x: ((m.x - desktop.x) as f64 * r).round() as i32,
                y: ((m.y - desktop.y) as f64 * r).round() as i32,
                width: sw,
                height: sh,
            });
        }
        all.composite = Composite::new(&areas, false);
        all.composite.layout(None, None);
        super::set_shown_display(0);
        super::set_stream_scale(r);
        tracing::info!(
            "every display as one picture: {}x{}, sent at {}x{}",
            desktop.width,
            desktop.height,
            all.composite.width(),
            all.composite.height()
        );
        let mode = display_mode();
        Ok(Self {
            raw: std::ptr::null_mut(),
            display: 0,
            rate,
            direct: false,
            width: all.composite.width(),
            height: all.composite.height(),
            area: DesktopArea::of(desktop),
            mode,
            checked: Cell::new((Instant::now(), mode)),
            limit,
            monitors,
            shown: Shown::All,
            wanted: Shown::All,
            switch: false,
            epoch: 0,
            listed: Instant::now(),
            all: Some(all),
            more: More::default(),
        })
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
            fitted: Some(self.more.can_fit()),
            privacy: None,
            one_screen: None,
            withheld: None,
            only_screen: false,
        }
    }

    /// The display the picture shows, or would for `shown`: the one made
    /// for the viewer has an ID like any other.
    fn display_of(&self, shown: &Shown) -> u32 {
        match shown {
            Shown::Monitor(id) => id.parse().unwrap_or(0),
            Shown::Fitted => self.more.made_id().unwrap_or(0),
            Shown::All => 0,
        }
    }

    /// Lists the displays again; a change to the one shown is a switch.
    fn relist(&mut self) {
        self.listed = Instant::now();
        let monitors = super::displays();
        if monitors.is_empty() || monitors == self.monitors {
            return;
        }
        // The display made for the viewer went away (the Mac slept, or
        // something else took it): the capture rests until it is made
        // again, and the session is told why.
        if let Some(made) = self.more.made_id()
            && !monitors.iter().any(|m| m.id == made.to_string())
        {
            tracing::warn!("the display made for the viewer went away");
            self.more.made = None;
            self.more.joins.gone();
            self.more.not_made = Some(GONE.to_owned());
            if self.more.private {
                self.more.apply_privacy();
            }
            self.wanted = Shown::Fitted;
            self.switch = true;
        }
        let before = self.listed().current().cloned();
        self.monitors = monitors;
        self.epoch = self.epoch.wrapping_add(1);
        // Every display shown: any change to one is a change to the picture.
        if self.listed().current().cloned() != before || self.all.is_some() {
            self.switch = true;
        }
    }
}

impl ScreenCapture for MacCapture {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        Self::open(0, MAX_FPS)
    }

    fn resized(&self) -> bool {
        if self.switch {
            return true;
        }
        if self.all.is_some() {
            // A display's mode change is noticed when they are listed.
            return false;
        }
        let (at, mut mode) = self.checked.get();
        if at.elapsed() >= MODE_CHECK {
            mode = display_mode();
            self.checked.set((Instant::now(), mode));
        }
        mode != self.mode
    }

    fn resize(&mut self) -> anyhow::Result<()> {
        // The stream was set up for the old size: stop it, then start a
        // new one, which takes its size from the display's pixels again.
        if !self.raw.is_null() {
            // SAFETY: `raw` came from pace_sck_open; it is closed once, and
            // the null left behind tells Drop not to close it again.
            unsafe { pace_sck_close(self.raw) };
            self.raw = std::ptr::null_mut();
        }
        // Every display's stream goes before new ones start.
        self.all = None;
        let (limit, rate) = (self.limit, self.rate);
        // Another display when one was chosen or the one shown went away;
        // the same one at its new size otherwise. A display made for the
        // viewer that is not there is stood in for by none of the Mac's
        // own: the capture rests.
        let shown = match self.wanted {
            Shown::Fitted => Shown::Fitted,
            _ => self.listed().resolve(&self.wanted),
        };
        let epoch = self.epoch;
        let mut more = std::mem::take(&mut self.more);
        if shown == Shown::Fitted && more.made.is_none() {
            more.not_made.get_or_insert_with(|| GONE.to_owned());
            *self = Self::resting(limit, rate);
            self.more = more;
            self.epoch = epoch.wrapping_add(1);
            return Ok(());
        }
        if shown == Shown::All {
            *self = Self::open_all(limit, rate)?;
            self.epoch = epoch.wrapping_add(1);
            self.more = more;
            return Ok(());
        }
        let display = match &shown {
            Shown::Fitted => more.made_id().unwrap_or(0),
            other => self.display_of(other),
        };
        *self = Self::open(display, rate)?;
        self.more = more;
        if shown == Shown::Fitted {
            (self.shown, self.wanted) = (Shown::Fitted, Shown::Fitted);
        }
        // The list was read again, and the display or its size changed.
        self.epoch = epoch.wrapping_add(1);
        if let Some(limit) = limit {
            self.fit_within(limit)?;
        }
        Ok(())
    }

    fn monitors(&self) -> Monitors {
        let mut list = self.listed();
        list.privacy = Some(self.more.privacy());
        list.one_screen = Some(self.more.one.state());
        list.only_screen = screens::only_screen(self.more.made_id());
        if self.more.can_fit().is_yes() {
            list.join = Some(self.more.joins.listed(Offer::Yes, Offer::Yes));
        }
        // The display made for the viewer is not one of the Mac's own.
        if let Some(made) = self.more.made_id() {
            list.added = list
                .monitors
                .iter()
                .find(|m| m.id == made.to_string())
                .map(Monitor::area);
            list.monitors.retain(|m| m.id != made.to_string());
            list.all = !list.monitors.is_empty();
        }
        list
    }

    fn pieces(&self) -> Vec<Piece> {
        let piece = |m: &Monitor| Piece {
            area: DesktopArea::of(m.area()),
            key: m.id.parse().unwrap_or(0),
            within: (0, 0),
            source: (m.width, m.height),
        };
        let one = |id: &str| match self.monitors.iter().find(|m| m.id == id) {
            Some(m) => vec![Piece {
                area: self.area,
                source: (self.area.width, self.area.height),
                ..piece(m)
            }],
            None => vec![Piece::whole(self.area)],
        };
        match &self.shown {
            Shown::All => self.monitors.iter().map(piece).collect(),
            Shown::Monitor(id) => one(id),
            Shown::Fitted => one(&self.display_of(&Shown::Fitted).to_string()),
        }
    }

    fn monitors_epoch(&self) -> u32 {
        self.epoch
    }

    fn show(&mut self, wanted: &Shown) -> anyhow::Result<bool> {
        let wanted = wanted.clone();
        let mut displays_changed = false;
        if wanted == Shown::Fitted {
            if self.more.made.is_none() {
                let more = &mut self.more;
                let made = more
                    .viewer
                    .ok_or_else(|| "the viewer did not say how large its own screen is".to_owned())
                    .and_then(|viewer| {
                        screens::offer()?;
                        more.make(display::plan(viewer, true), false)
                            .map_err(|e| format!("{e:#}"))
                    });
                match made {
                    Ok(made) => {
                        (self.more.made, self.more.not_made) = (Some(made), None);
                        displays_changed = true;
                    }
                    Err(why) => {
                        tracing::warn!("no display was made for the viewer: {why}");
                        // Its menu says why, and the capture rests: none
                        // of the Mac's own displays stands in for it.
                        self.more.not_made = Some(why);
                        self.wanted = Shown::Fitted;
                        self.switch = true;
                        self.epoch = self.epoch.wrapping_add(1);
                        return Ok(true);
                    }
                }
            }
        } else if wanted != Shown::All && self.more.made.take().is_some() {
            // One of the Mac's own again: the made display goes. All
            // Monitors holds it, so it stays for that.
            self.more.joins.gone();
            displays_changed = true;
        }
        if displays_changed {
            self.monitors = super::displays();
            // The made display is never blanked.
            if self.more.private {
                self.more.apply_privacy();
            }
            self.wanted = wanted;
            self.switch = true;
            self.epoch = self.epoch.wrapping_add(1);
            return Ok(true);
        }
        self.wanted = wanted.clone();
        let changes = self.listed().resolve(&wanted) != self.shown;
        self.switch |= changes;
        Ok(changes)
    }

    fn set_viewer(&mut self, viewer: ViewerScreen) -> anyhow::Result<bool> {
        if self.more.viewer == Some(viewer) {
            return Ok(false);
        }
        self.more.viewer = Some(viewer);
        let fit = display::plan(viewer, true);
        let more = &mut self.more;
        let Some(made) = more.made.as_mut().filter(|made| made.fit != fit) else {
            return Ok(false);
        };
        // Turned in place first: the display and the windows on it stay.
        let turned = display::forced_failure(true).and_then(|()| made.resize(fit));
        match turned {
            Ok(()) => {
                if let Some(how) = more.joins.now() {
                    let joined = made.join(how);
                    more.joins.did(how, joined);
                }
            }
            Err(e) => {
                tracing::info!("the viewer's display could not take its new size: {e:#}");
                more.made = None;
                more.joins.gone();
                match more.make(fit, true) {
                    Ok(made) => (more.made, more.not_made) = (Some(made), None),
                    Err(e) => {
                        // None of the Mac's own displays stands in for it:
                        // the capture rests, and the session is told why.
                        tracing::warn!("no display of the viewer's new size was made: {e:#}");
                        more.not_made = Some(format!("{e:#}"));
                    }
                }
            }
        }
        self.wanted = Shown::Fitted;
        self.monitors = super::displays();
        if self.more.private {
            self.more.apply_privacy();
        }
        self.switch = true;
        self.epoch = self.epoch.wrapping_add(1);
        Ok(true)
    }

    fn draw_pointer(&mut self, on: bool) -> bool {
        // SAFETY: a plain call; the shim changes its open streams itself.
        unsafe { pace_sck_shows_cursor(on as c_int) };
        on
    }

    fn set_privacy(&mut self, on: bool) {
        self.more.private = on;
        self.more.apply_privacy();
        if let (Some(how), Some(made)) = (self.more.joins.privacy_changed(on), &self.more.made) {
            let joined = made.join(how);
            self.more.joins.did(how, joined);
        }
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn set_one_screen(&mut self, want: Option<display::one::Want>) {
        let made = self.more.made_id().map(|id| id.to_string());
        let keep = display::one::kept(&self.monitors(), made.as_deref(), want.as_ref());
        self.more.one.set(want, keep, |keep, sized| {
            let id: u32 = keep
                .parse()
                .map_err(|_| anyhow::anyhow!("{keep} is no display"))?;
            screens::one_screen(id, sized)
        });
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn someone_here(&mut self) -> bool {
        display::join::someone_here(display::join::read_mac())
    }

    fn made_id(&self) -> Option<String> {
        self.more.made_id().map(|id| id.to_string())
    }

    fn set_join(&mut self, how: Option<Join>, soft: bool, private: bool) {
        let more = &mut self.more;
        more.joins
            .told(how, soft, private, crate::display::join::read_mac);
        if let (Some(how), Some(made)) = (more.joins.change(), &more.made) {
            let joined = made.join(how);
            more.joins.did(how, joined);
        }
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn sized_for(&self, limit: (u32, u32)) -> (u32, u32) {
        match &self.all {
            Some(all) => composite::all_size((all.desktop.width, all.desktop.height), Some(limit)),
            None if self.rests() => (self.width, self.height),
            None => crate::platform::fit_within((self.area.width, self.area.height), limit),
        }
    }

    fn fit_within(&mut self, limit: (u32, u32)) -> anyhow::Result<bool> {
        if let Some(all) = &self.all {
            // Every display: the streams are scaled again at the next
            // `resize`, when the picture's size may change.
            if self.limit != Some(limit) {
                self.limit = Some(limit);
                self.epoch = self.epoch.wrapping_add(1);
                let d = all.desktop;
                self.switch |= composite::all_size((d.width, d.height), self.limit)
                    != (all.composite.width(), all.composite.height());
            }
            return Ok(all.composite.width() < all.desktop.width);
        }
        self.limit = Some(limit);
        if self.rests() {
            return Ok(false);
        }
        let screen = (self.area.width, self.area.height);
        let (w, h) = crate::platform::fit_within(screen, limit);
        if (w, h) != (self.width, self.height) {
            let mut err = [0 as c_char; ERR_LEN];
            // SAFETY: `raw` is live; `err` is writable for its length.
            match unsafe { pace_sck_set_size(self.raw, w, h, err.as_mut_ptr(), ERR_LEN) } {
                0 => {}
                // The stream took the new size but sent nothing at it, as
                // a still screen may not: one started at that size sends
                // its first frame whatever the screen does.
                -2 => self.reopen_at(w, h)?,
                _ => anyhow::bail!(LocalFailure(format!(
                    "cannot scale the capture to {w}x{h}: {}",
                    message(&err)
                ))),
            }
            (self.width, self.height) = (w, h);
        }
        super::set_stream_scale(w as f64 / screen.0.max(1) as f64);
        Ok((w, h) != screen)
    }

    fn describe(&self) -> String {
        if let Some(all) = &self.all {
            return format!(
                "ScreenCaptureKit, {} displays as one picture",
                all.streams.len()
            );
        }
        if self.rests() {
            return "ScreenCaptureKit, reading no display: the one made for the viewer is not there"
                .to_owned();
        }
        match self.listed().current() {
            Some(m) if m.primary => "ScreenCaptureKit, main display".to_owned(),
            Some(m) => format!("ScreenCaptureKit, display {}", m.name),
            None => "ScreenCaptureKit".to_owned(),
        }
    }

    fn width(&self) -> u32 {
        self.all
            .as_ref()
            .map_or(self.width, |a| a.composite.width())
    }

    fn height(&self) -> u32 {
        self.all
            .as_ref()
            .map_or(self.height, |a| a.composite.height())
    }

    fn area(&self) -> DesktopArea {
        self.area
    }

    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        if self.listed.elapsed() >= RELIST {
            self.relist();
        }
        // macOS may have lit a blanked display again.
        if let Some(blanked) = &mut self.more.blanked {
            blanked.keep();
        }
        if self.switch {
            return Ok(true);
        }
        if let Some(all) = &mut self.all {
            return all.wait_for_change(deadline);
        }
        if self.rests() {
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
            return Ok(false);
        }
        let timeout = deadline.saturating_duration_since(Instant::now());
        let mut err = [0 as c_char; ERR_LEN];
        // SAFETY: `raw` is live; `err` is writable for its length.
        match unsafe {
            pace_sck_wait(
                self.raw,
                timeout.as_micros() as i64,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        } {
            1 => Ok(true),
            0 => Ok(false),
            _ => Err(LocalFailure(format!("the screen capture stopped: {}", message(&err))).into()),
        }
    }

    // `if let` here keeps `self` borrowed into the fallback below (the
    // borrow checker's returned-borrow limit), hence the check and expect.
    #[allow(clippy::unnecessary_unwrap)]
    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        if self.all.is_some() {
            let all = self.all.as_mut().expect("checked just above");
            all.take(true)?;
            return Ok(all.composite.grab_all());
        }
        self.take(true)?
            .ok_or_else(|| LocalFailure("the screen capture has no picture".to_owned()).into())
    }

    // `if let` here keeps `self` borrowed into the fallback below (the
    // borrow checker's returned-borrow limit), hence the check and expect.
    #[allow(clippy::unnecessary_unwrap)]
    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        if self.all.is_some() {
            let all = self.all.as_mut().expect("checked just above");
            all.take(false)?;
            return Ok(all.composite.grab_changed());
        }
        self.take(false)
    }

    fn pinnable_memory(&self) -> Option<(*mut u8, usize)> {
        self.all.as_ref().map(|a| a.composite.memory())
    }

    /// One display's frames, read in place by VideoToolbox. Every display
    /// as one picture is put together on the CPU, and has none.
    fn link(&mut self) -> crate::encode::Link {
        if self.raw.is_null() || self.all.is_some() {
            return crate::encode::Link::None;
        }
        crate::encode::Link::Surface(std::sync::Arc::new(Surface::new(self.raw)))
    }

    fn set_direct(&mut self, direct: bool) -> anyhow::Result<()> {
        anyhow::ensure!(
            !direct || (!self.raw.is_null() && self.all.is_none()),
            "this capture's frames are not read in place"
        );
        self.direct = direct;
        Ok(())
    }

    fn pace(&mut self, fps: u32) {
        let rate = read_rate(fps);
        if rate == self.rate {
            return;
        }
        self.rate = rate;
        let streams: Vec<*mut c_void> = match &self.all {
            Some(all) => all.streams.iter().map(|(_, raw)| *raw).collect(),
            None if !self.raw.is_null() => vec![self.raw],
            None => Vec::new(),
        };
        for raw in streams {
            let mut err = [0 as c_char; ERR_LEN];
            // SAFETY: `raw` is a live stream of this capture; `err` is
            // writable for its length.
            if unsafe { pace_sck_set_rate(raw, rate, err.as_mut_ptr(), ERR_LEN) } != 0 {
                tracing::debug!("the capture stays at its rate: {}", message(&err));
            }
        }
        tracing::debug!("reading the screen at most {rate} times a second");
    }
}

impl AllDisplays {
    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        let mut err = [0 as c_char; ERR_LEN];
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            // Each stream at once, then one in turn for a moment: there is
            // no way to wait on several at once.
            self.next = (self.next + 1) % self.streams.len().max(1);
            for (i, (_, raw)) in self.streams.iter().enumerate() {
                let timeout = if i == self.next {
                    (left.as_micros() as i64).min(ALL_WAIT_US)
                } else {
                    0
                };
                // SAFETY: `raw` is live; `err` is writable for its length.
                match unsafe { pace_sck_wait(*raw, timeout, err.as_mut_ptr(), ERR_LEN) } {
                    1 => return Ok(true),
                    0 => {}
                    _ => {
                        return Err(LocalFailure(format!(
                            "the screen capture stopped: {}",
                            message(&err)
                        ))
                        .into());
                    }
                }
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
        }
    }

    /// Takes what changed on each display since the last take (everything
    /// when `all`) into the composite; a display where nothing changed is
    /// not touched.
    fn take(&mut self, all: bool) -> anyhow::Result<()> {
        for (i, (_, raw)) in self.streams.iter().enumerate() {
            let (mut base, mut stride, mut rect) = (std::ptr::null(), 0usize, [0u32; 4]);
            // SAFETY: `raw` is live; the out-pointers are locals.
            let got = unsafe {
                pace_sck_take(
                    *raw,
                    all as c_int,
                    1,
                    &mut base,
                    &mut stride,
                    rect.as_mut_ptr(),
                )
            };
            if got != 1 || base.is_null() {
                if all {
                    anyhow::bail!(LocalFailure(
                        "a display's capture has no picture".to_owned()
                    ));
                }
                continue;
            }
            let [x, y, w, h] = rect;
            // The frame is the stream's whole picture: as tall as the
            // rectangle's bottom at least, which is all that is read.
            let rows = (y + h) as usize;
            // SAFETY: the frame is locked for reading until this stream's
            // next take or close, both of which need `&mut self`; it holds
            // at least `rows` rows of `stride` bytes.
            let data = unsafe { std::slice::from_raw_parts(base, rows * stride) };
            let px = Pixels {
                data,
                stride,
                origin: (0, 0),
                swap: false,
            };
            self.composite.put(
                i,
                &px,
                Rect {
                    x,
                    y,
                    width: w,
                    height: h,
                },
            );
        }
        Ok(())
    }
}

impl Drop for MacCapture {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: `raw` came from pace_sck_open and is closed only
            // here or in `resize`, which leaves it null.
            unsafe { pace_sck_close(self.raw) }
        }
    }
}
