//! How the computer's monitors are arranged, for the system service.
//!
//! The kernel knows each monitor's size and picture but not where a desktop
//! put it, and the service's pointer names a place across all of them. So
//! the arrangement is asked of whoever knows:
//!
//! - **X11** scans every monitor out of one framebuffer, so each monitor's
//!   place in that framebuffer is its place on the desktop.
//! - **The owner's desktop** on Wayland: their helper reads it from the
//!   desktop's own tools. Its word is the owner's, so it is used only while
//!   the screen is the owner's, and every number is bounded first.
//! - **The sign-in screen** on GNOME: the display manager's `monitors.xml`,
//!   which only the keeper can read and which it reduces to numbers.
//! - Anywhere else, left to right in the kernel's order, which is what a
//!   desktop does with monitors nobody has arranged.
//!
//! Places are in the desktop's own units: on a scaled Wayland desktop a
//! monitor's place is in logical pixels, and a pointer's axes span the
//! box around all of them in those units. A viewer is told of the monitors
//! on one grid of physical pixels, each at its own pixels, as every other
//! host tells of them ([`crate::composite::place`]), and of the desktop's
//! own places beside, to draw them as the person arranged them.
//!
//! A reading that fails keeps the arrangement read last, while the screen
//! is still the one it was read for: forgetting it would have every click
//! land by the kernel's order until the next reading.

use super::{
    drm::{Kind, Screen},
    keeper::Keeper,
    policy::Console,
};
use crate::platform::{DesktopArea, Monitor};
use pace_protocol::monitor::Area;
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Mutex, Once,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// One monitor's place, in the desktop's units.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// The connector, as the kernel names it (`DP-1`).
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// How the desktop turned the monitor: quarter turns as Wayland counts
    /// them (`wl_output`'s transform: 1 is 90 degrees, KDE's and GNOME's
    /// "left"), and so the way its framebuffer must be turned back to be
    /// upright ([`upright`]). Its size above is upright, as the desktop
    /// lays it out.
    #[serde(default)]
    pub turn: u8,
    /// Whether the desktop calls it its primary monitor.
    #[serde(default)]
    pub primary: bool,
}

/// The quarter turns clockwise that make a monitor's framebuffer upright,
/// from how its desktop turned it (`turn`, as in [`Place`]) and how its
/// plane turns the framebuffer as it is shown (`plane`, the kernel's
/// `rotation` in quarter turns counter-clockwise). A desktop that turns
/// the monitor by its plane draws the framebuffer upright already.
pub fn upright(turn: u8, plane: u8) -> u8 {
    (turn % 4 + (4 - plane % 4)) % 4
}

/// Where pixel (`x`, `y`) of a `w` by `h` picture lands once the picture
/// is turned `cw` quarter turns clockwise.
pub fn turned(cw: u8, (w, h): (u32, u32), (x, y): (i32, i32)) -> (i32, i32) {
    let (w, h) = (w as i32, h as i32);
    match cw % 4 {
        0 => (x, y),
        1 => (h - 1 - y, x),
        2 => (w - 1 - x, h - 1 - y),
        _ => (y, w - 1 - x),
    }
}

/// A rectangle (`x`, `y`, `w`, `h`) of a `size` picture, once the picture
/// is turned `cw` quarter turns clockwise.
pub fn turned_rect(
    cw: u8,
    size: (u32, u32),
    (x, y, w, h): (i32, i32, u32, u32),
) -> (i32, i32, u32, u32) {
    let a = turned(cw, size, (x, y));
    let b = turned(cw, size, (x + w as i32 - 1, y + h as i32 - 1));
    let (x0, y0) = (a.0.min(b.0), a.1.min(b.1));
    let (x1, y1) = (a.0.max(b.0), a.1.max(b.1));
    (x0, y0, (x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32)
}

/// The size of a `size` picture turned `cw` quarter turns.
pub fn turned_size(cw: u8, (w, h): (u32, u32)) -> (u32, u32) {
    if cw % 2 == 1 { (h, w) } else { (w, h) }
}

/// The most monitors, and the largest numbers, an arrangement is believed
/// to have: it may come from a program running as the owner, or from a
/// file a display manager's account wrote.
const MOST: usize = 16;
const FAR: i32 = 1 << 20;
const WIDE: u32 = 1 << 16;

/// Keeps only what could be a real arrangement.
pub fn bounded(places: Vec<Place>) -> Option<Vec<Place>> {
    let fits = places.len() <= MOST
        && places.iter().all(|p| {
            !p.name.is_empty()
                && p.name.len() <= 64
                && p.x.abs() <= FAR
                && p.y.abs() <= FAR
                && (1..=WIDE).contains(&p.width)
                && (1..=WIDE).contains(&p.height)
                && p.turn < 4
        });
    (fits && !places.is_empty()).then_some(places)
}

/// One lit screen where the desktop put it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Laid {
    /// The monitor as a viewer is told of it: its corner on the grid of
    /// physical pixels every monitor shares, its size upright in its own
    /// pixels, and the desktop's own place for it (`arranged`) where the
    /// desktop is laid out in other units.
    pub monitor: Monitor,
    /// Where the desktop put it, in the desktop's own units: the box a
    /// pointer's axes span is made of these.
    pub at: Area,
    /// The quarter turns clockwise that make its framebuffer upright
    /// ([`upright`]). `monitor`'s size is upright.
    pub turn: u8,
    /// A screen the desktop made for a viewer: no kernel connector stands
    /// behind it, and its size is the desktop's units.
    pub made: bool,
}

/// What is known of the arrangement now, and a count of its changes.
static KNOWN: Mutex<Option<Vec<Place>>> = Mutex::new(None);
static CHANGES: AtomicU32 = AtomicU32::new(0);

/// The arrangement is to be read at the next look, not when it is due.
static SOON: AtomicBool = AtomicBool::new(false);

/// Where the owner's helper has the screen it made for a viewer in the
/// picture it sends (`console::OwnerDesktop`), in the helper's places:
/// they are not the arrangement's, so the pointer finds that screen by
/// this and not by its corner.
static OWNER_MADE: Mutex<Option<DesktopArea>> = Mutex::new(None);

/// The owner's picture shows a screen made for a viewer at `area` (in the
/// picture's places), or none. A new one is read into the arrangement at
/// once: the desktop has just added it.
pub fn owner_made(area: Option<DesktopArea>) {
    let mut known = OWNER_MADE.lock().unwrap_or_else(|e| e.into_inner());
    if *known != area {
        *known = area;
        SOON.store(true, Ordering::Relaxed);
    }
}

/// [`owner_made`]'s word now.
pub fn made_shown() -> Option<DesktopArea> {
    *OWNER_MADE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Counts changes of the arrangement, so a session can see one.
pub fn changes() -> u32 {
    CHANGES.load(Ordering::Relaxed)
}

fn learn(places: Option<Vec<Place>>) {
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if *known != places {
        tracing::debug!("the monitors' arrangement is now {places:?}");
        *known = places;
        CHANGES.fetch_add(1, Ordering::Relaxed);
    }
}

fn picture_of(screen: &Screen) -> Option<&super::drm::Plane> {
    screen.planes.iter().find(|p| p.kind == Kind::Picture)
}

/// Whether `screens` is every monitor the arrangement names: a screen left
/// out for a moment (a console changing hands) would shrink the box the
/// pointer's axes span.
pub fn covers(screens: &[Screen]) -> bool {
    KNOWN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_none_or(|places| {
            // A screen made for a viewer is in the desktop's list and not
            // the kernel's.
            screens.len() <= places.len()
                && places
                    .iter()
                    .filter(|p| !is_made(&p.name))
                    .all(|p| screens.iter().any(|s| s.name == p.name))
        })
}

/// The screens' places when they all show one framebuffer: X11's.
fn in_one_framebuffer(screens: &[Screen]) -> Option<Vec<(i32, i32, u32, u32)>> {
    if screens.len() < 2 {
        return None;
    }
    let pictures: Option<Vec<_>> = screens.iter().map(picture_of).collect();
    let pictures = pictures?;
    let first = pictures.first()?.fb.id;
    pictures.iter().all(|p| p.fb.id == first).then(|| {
        pictures
            .iter()
            .map(|p| (p.src.0 as i32, p.src.1 as i32, p.src.2, p.src.3))
            .collect()
    })
}

/// Whether a desktop's output is one made for a viewer: no kernel
/// connector stands behind it (KDE's `Virtual-`, GNOME's `Meta-`).
fn is_made(name: &str) -> bool {
    name.starts_with("Virtual-") || name.starts_with("Meta-")
}

/// The lit screens as the desktop arranged them, as far as that is known,
/// and after them any screen the desktop made for a viewer. In the
/// kernel's order, the made ones last.
pub fn lay_out(screens: &[Screen]) -> Vec<Laid> {
    let known = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).clone();
    arranged(screens, known.as_deref())
}

/// [`lay_out`] with what is known of the arrangement given.
pub(super) fn arranged(screens: &[Screen], known: Option<&[Place]>) -> Vec<Laid> {
    let shared = in_one_framebuffer(screens);
    let told = known.filter(|places| {
        screens
            .iter()
            .all(|s| places.iter().any(|p| p.name == s.name))
    });
    let made = told
        .into_iter()
        .flatten()
        .filter(|p| is_made(&p.name) && !screens.iter().any(|s| s.name == p.name))
        .map(|p| {
            let at = Area {
                x: p.x,
                y: p.y,
                width: p.width,
                height: p.height,
            };
            Laid {
                monitor: Monitor {
                    id: p.name.clone(),
                    name: p.name.clone(),
                    x: p.x,
                    y: p.y,
                    width: p.width,
                    height: p.height,
                    primary: p.primary,
                    arranged: None,
                },
                at,
                turn: 0,
                made: true,
            }
        });
    let mut next = 0i32;
    let mut laid: Vec<Laid> = screens
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let told = told.and_then(|places| places.iter().find(|p| p.name == s.name));
            let plane = picture_of(s).map_or(0, |p| p.turn);
            let turn = upright(told.map_or(0, |p| p.turn), plane);
            // The picture as it is shown upright, in its own pixels.
            let (width, height) = turned_size(
                turn,
                picture_of(s).map_or((s.width, s.height), |p| (p.src.2, p.src.3)),
            );
            let at = if let Some(all) = &shared {
                let (x, y, width, height) = all[i];
                Area {
                    x,
                    y,
                    width,
                    height,
                }
            } else if let Some(p) = told {
                Area {
                    x: p.x,
                    y: p.y,
                    width: p.width,
                    height: p.height,
                }
            } else {
                Area {
                    x: next,
                    y: 0,
                    width,
                    height,
                }
            };
            next += width as i32;
            Laid {
                monitor: Monitor {
                    id: s.name.clone(),
                    name: s.name.clone(),
                    x: at.x,
                    y: at.y,
                    width,
                    height,
                    primary: told.is_some_and(|p| p.primary),
                    arranged: None,
                },
                at,
                turn,
                made: false,
            }
        })
        .chain(made)
        .collect();
    // X11's places are its framebuffer's pixels already. A desktop laid
    // out in other units (a scaled Wayland desktop's logical pixels) has
    // its monitors put on one grid of pixels, each at its own, and its
    // own places kept beside for a viewer to draw.
    if shared.is_none()
        && laid
            .iter()
            .any(|l| (l.at.width, l.at.height) != (l.monitor.width, l.monitor.height))
    {
        let logical: Vec<Area> = laid.iter().map(|l| l.at).collect();
        let pixels: Vec<(u32, u32)> = laid
            .iter()
            .map(|l| (l.monitor.width, l.monitor.height))
            .collect();
        for (l, a) in laid
            .iter_mut()
            .zip(crate::composite::place(&logical, &pixels))
        {
            (l.monitor.x, l.monitor.y) = (a.x, a.y);
            l.monitor.arranged = Some(l.at);
        }
    }
    // The desktop's primary monitor; where it names none, the first.
    if !laid.iter().any(|l| l.monitor.primary)
        && let Some(first) = laid.first_mut()
    {
        first.monitor.primary = true;
    }
    laid
}

/// Where a pixel of the shown monitor falls on a pointer whose axes span
/// the box around every monitor, as fractions of that box. `None` when
/// `area` is none of the monitors.
pub fn on_axes(laid: &[Laid], area: DesktopArea, px: u32, py: u32) -> Option<(f64, f64)> {
    let shown = laid
        .iter()
        .find(|l| l.monitor.x == area.left && l.monitor.y == area.top)?;
    in_box(laid, shown, area, px, py)
}

/// [`on_axes`] for a screen the desktop made for a viewer, shown as
/// `area` of the owner's picture: the made screen of the arrangement, at
/// the same fraction of it. Where there are several, the one nearest the
/// picture's shape. `None` while the arrangement has none yet.
pub fn on_made(laid: &[Laid], area: DesktopArea, px: u32, py: u32) -> Option<(f64, f64)> {
    let shape = |w: u32, h: u32| w.max(1) as f64 / h.max(1) as f64;
    let wanted = shape(area.width, area.height);
    let shown = laid.iter().filter(|l| l.made).min_by(|a, b| {
        let off = |l: &Laid| (shape(l.at.width, l.at.height) - wanted).abs();
        off(a).total_cmp(&off(b))
    })?;
    in_box(laid, shown, area, px, py)
}

/// Where pixel (`px`, `py`) of `area`, which shows `shown`, falls in the
/// box around every monitor, as fractions of it.
fn in_box(laid: &[Laid], shown: &Laid, area: DesktopArea, px: u32, py: u32) -> Option<(f64, f64)> {
    let left = laid.iter().map(|l| l.at.x as i64).min()?;
    let top = laid.iter().map(|l| l.at.y as i64).min()?;
    let right = laid.iter().map(|l| l.at.right() as i64).max()?;
    let bottom = laid.iter().map(|l| l.at.bottom() as i64).max()?;
    let along = |at: u32, pixels: u32, size: u32| at as f64 * size as f64 / pixels.max(1) as f64;
    let x = shown.at.x as f64 + along(px, area.width, shown.at.width);
    let y = shown.at.y as f64 + along(py, area.height, shown.at.height);
    let part = |at: f64, from: i64, to: i64| {
        ((at - from as f64) / ((to - from).max(2) - 1) as f64).clamp(0.0, 1.0)
    };
    Some((part(x, left, right), part(y, top, bottom)))
}

/// The value of one element of a `monitors.xml` block.
fn value<'a>(block: &'a str, tag: &str) -> Option<&'a str> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let from = block.find(&open)? + open.len();
    let len = block[from..].find(&close)?;
    Some(block[from..from + len].trim())
}

/// The blocks of one element in `text`.
fn blocks<'a>(text: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(&open) {
        let body = &rest[start + open.len()..];
        let Some(end) = body.find(&close) else {
            break;
        };
        found.push(&body[..end]);
        rest = &body[end + close.len()..];
    }
    found
}

/// The configuration in a display manager's `monitors.xml` for exactly
/// these connectors. Read as root from a file another account wrote, so
/// it yields numbers and the connector names it was given, and nothing
/// else of the file leaves here.
pub fn from_monitors_xml(text: &str, lit: &[String]) -> Option<Vec<Place>> {
    for configuration in blocks(text, "configuration") {
        let physical = value(configuration, "layoutmode") == Some("physical");
        let mut places = Vec::new();
        for logical in blocks(configuration, "logicalmonitor") {
            let x: i32 = value(logical, "x")?.parse().ok()?;
            let y: i32 = value(logical, "y")?.parse().ok()?;
            let scale: f64 = value(logical, "scale").map_or(Some(1.0), |s| s.parse().ok())?;
            if !scale.is_finite() || !(0.5..=8.0).contains(&scale) {
                return None;
            }
            let by = if physical { 1.0 } else { scale };
            let primary = value(logical, "primary") == Some("yes");
            // GNOME's names for Wayland's quarter turns.
            let turn = match blocks(logical, "transform")
                .first()
                .and_then(|t| value(t, "rotation"))
            {
                Some("left") => 1,
                Some("upside_down") => 2,
                Some("right") => 3,
                _ => 0,
            };
            for monitor in blocks(logical, "monitor") {
                let connector = value(monitor, "connector")?;
                let mode = blocks(monitor, "mode").into_iter().next()?;
                let width: u32 = value(mode, "width")?.parse().ok()?;
                let height: u32 = value(mode, "height")?.parse().ok()?;
                let (width, height) = turned_size(turn, (width, height));
                // Only the connector names the caller already has leave.
                let name = lit.iter().find(|l| l.as_str() == connector)?;
                places.push(Place {
                    name: name.clone(),
                    x,
                    y,
                    width: (width as f64 / by).round() as u32,
                    height: (height as f64 / by).round() as u32,
                    turn,
                    primary,
                });
            }
        }
        if places.len() == lit.len() {
            return bounded(places);
        }
    }
    None
}

/// The arrangement KDE's KWin keeps in `kwinoutputconfig.json` (a
/// person's own, or the sign-in screen's account's) for exactly these
/// connectors: the setup that names every one of them, with each output's
/// mode, scale and turn. Read as root from a file another account wrote,
/// so, as with `monitors.xml`, only numbers and the names given leave.
pub fn from_kwin_config(text: &str, lit: &[String]) -> Option<Vec<Place>> {
    let all: serde_json::Value = serde_json::from_str(text).ok()?;
    let section = |name: &str| {
        all.as_array()?
            .iter()
            .find(|s| s.get("name").and_then(|n| n.as_str()) == Some(name))?
            .get("data")?
            .as_array()
    };
    let outputs = section("outputs")?;
    for setup in section("setups")? {
        let mut places = Vec::new();
        // KWin's priorities: the lowest is the primary (0 with one output,
        // 1 with several).
        let mut priorities = Vec::new();
        for placed in setup.get("outputs")?.as_array()? {
            if placed.get("enabled").and_then(|e| e.as_bool()) == Some(false) {
                continue;
            }
            let output = outputs.get(placed.get("outputIndex")?.as_u64()? as usize)?;
            let connector = output.get("connectorName")?.as_str()?;
            let Some(name) = lit.iter().find(|l| l.as_str() == connector) else {
                places.clear();
                priorities.clear();
                break;
            };
            let mode = output.get("mode")?;
            let (width, height) = match mode.get("basic") {
                Some(basic) => (
                    basic.get("width")?.as_u64()?,
                    basic.get("height")?.as_u64()?,
                ),
                None => {
                    let cvt = mode.get("cvt")?;
                    (
                        cvt.get("hdisplay")?.as_u64()?,
                        cvt.get("vdisplay")?.as_u64()?,
                    )
                }
            };
            let scale = output.get("scale").and_then(|s| s.as_f64()).unwrap_or(1.0);
            if !scale.is_finite() || !(0.5..=8.0).contains(&scale) {
                return None;
            }
            // KWin's names for Wayland's transforms; a flipped one is shown
            // turned as its rotation says.
            let turn = match output.get("transform").and_then(|t| t.as_str()) {
                Some("Rotated90" | "Flipped90") => 1,
                Some("Rotated180" | "Flipped180") => 2,
                Some("Rotated270" | "Flipped270") => 3,
                _ => 0,
            };
            let (width, height) = turned_size(
                turn,
                (
                    width.min(WIDE as u64) as u32,
                    height.min(WIDE as u64) as u32,
                ),
            );
            let at = placed.get("position")?;
            places.push(Place {
                name: name.clone(),
                x: at.get("x")?.as_i64()?.clamp(-(FAR as i64), FAR as i64) as i32,
                y: at.get("y")?.as_i64()?.clamp(-(FAR as i64), FAR as i64) as i32,
                width: (width as f64 / scale).round() as u32,
                height: (height as f64 / scale).round() as u32,
                turn,
                primary: false,
            });
            priorities.push(placed.get("priority").and_then(|p| p.as_u64()));
        }
        if places.len() == lit.len() {
            if let Some(first) = priorities.iter().flatten().min()
                && let Some(i) = priorities.iter().position(|p| *p == Some(*first))
            {
                places[i].primary = true;
            }
            return bounded(places);
        }
    }
    None
}

/// How many sessions are looking at the console.
static WATCHING: AtomicUsize = AtomicUsize::new(0);

/// How many times the arrangement has been read, or failed to be.
static READINGS: AtomicU32 = AtomicU32::new(0);

/// Keeps the arrangement current while a session looks at the console.
pub struct Watching {
    /// The readings before this started the watch, when it did: none
    /// was current then.
    from: Option<u32>,
}

impl Watching {
    pub fn start() -> Self {
        let from = READINGS.load(Ordering::SeqCst);
        let before = WATCHING.fetch_add(1, Ordering::SeqCst);
        static STARTED: Once = Once::new();
        STARTED.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("arrangement".into())
                .spawn(watch);
        });
        Self {
            from: (before == 0).then_some(from),
        }
    }

    /// Waits, up to `most`, for the arrangement to be read once since
    /// this started the watch: a session opens on it, rather than on the
    /// kernel's order for a moment and then on the desktop's. Another
    /// session's watch keeps it current already.
    pub fn read_once(&self, most: Duration) {
        let Some(from) = self.from else {
            return;
        };
        let until = Instant::now() + most;
        while READINGS.load(Ordering::SeqCst) == from && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        WATCHING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How often the console is looked at, and how often an arrangement is
/// read again while the console stays as it is.
const LOOK: Duration = Duration::from_millis(500);
const AGAIN: Duration = Duration::from_secs(3);

fn watch() {
    let Some(service) = super::service() else {
        return;
    };
    let owner = service.marker.owner_uid;
    let mut keeper = None;
    let (mut last, mut read): (Option<Console>, Option<Instant>) = (None, None);
    // The screen the arrangement known now was read for.
    let mut learned: Option<Console> = None;
    let mut first = true;
    loop {
        // A session that just started is read for at once.
        if !std::mem::take(&mut first) {
            std::thread::sleep(LOOK);
        }
        if WATCHING.load(Ordering::SeqCst) == 0 {
            (last, read) = (None, None);
            continue;
        }
        let console = super::seat::console(owner);
        if last == Some(console)
            && read.is_some_and(|at| at.elapsed() < AGAIN)
            && !SOON.swap(false, Ordering::Relaxed)
        {
            continue;
        }
        (last, read) = (Some(console), Some(Instant::now()));
        // Read first and told once: a moment of "not known" between two
        // readings would have a click land by the wrong arrangement. The
        // outer `None` is a reading that failed; the inner one, a screen
        // with nothing to add (X11's, or another account's).
        let reading: Option<Option<Vec<Place>>> = match console {
            Console::Desktop | Console::Locked => super::remote::desktop_layout().map(bounded),
            Console::SignIn => {
                if keeper.is_none() {
                    keeper = Keeper::connect(&service.places).ok();
                }
                match keeper.as_mut().map(Keeper::greeter_layout) {
                    Some(Ok(places)) => Some(bounded(places)),
                    Some(Err(e)) => {
                        tracing::debug!("cannot read the login screen's arrangement: {e:#}");
                        keeper = None;
                        None
                    }
                    None => None,
                }
            }
            Console::Others | Console::Unknown => Some(None),
        };
        match reading {
            Some(places) => {
                learn(places);
                learned = Some(console);
            }
            // What was read for this screen stands; one read for another
            // screen does not.
            None if learned == Some(console) => {}
            None => {
                learn(None);
                learned = Some(console);
            }
        }
        READINGS.fetch_add(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A turned monitor's framebuffer, turned upright, puts every pixel
    /// where the person looking at the monitor sees it, and the pointer's
    /// rectangle and the picture agree: one transform for both. Turned
    /// back, every pixel is where it was.
    #[test]
    fn a_turned_monitor_is_shown_and_pointed_at_upright() {
        let size = (8u32, 4u32);
        for cw in 0..4u8 {
            let up = turned_size(cw, size);
            assert_eq!(up, if cw % 2 == 1 { (4, 8) } else { (8, 4) });
            let mut seen = std::collections::HashSet::new();
            for y in 0..size.1 as i32 {
                for x in 0..size.0 as i32 {
                    let (ux, uy) = turned(cw, size, (x, y));
                    assert!((0..up.0 as i32).contains(&ux) && (0..up.1 as i32).contains(&uy));
                    assert!(seen.insert((ux, uy)), "two pixels landed on one");
                    // Turning the rest of the way round comes back.
                    assert_eq!(turned((4 - cw) % 4, up, (ux, uy)), (x, y));
                    // A one-pixel rectangle lands where its pixel does.
                    assert_eq!(turned_rect(cw, size, (x, y, 1, 1)), (ux, uy, 1, 1));
                }
            }
        }
        // A quarter turn clockwise: the top-left corner goes top-right.
        assert_eq!(turned(1, size, (0, 0)), (3, 0));
        // A rectangle keeps its pixels, turned.
        assert_eq!(turned_rect(1, size, (0, 0, 3, 2)), (2, 0, 2, 3));
        // The desktop's turn, less the one the plane does itself.
        assert_eq!(upright(1, 0), 1);
        assert_eq!(upright(1, 1), 0);
        assert_eq!(upright(3, 0), 3);
        assert_eq!(upright(0, 1), 3);
    }

    /// A lit screen whose framebuffer is `fb` (as wide and tall as the
    /// picture's plane shows it), the plane turning it `plane` quarter
    /// turns.
    pub(in crate::system) fn screen(
        name: &str,
        mode: (u32, u32),
        fb: (u32, u32),
        plane: u8,
        id: u32,
    ) -> Screen {
        Screen {
            card: "card1".into(),
            driver: "amdgpu".into(),
            crtc: id,
            name: name.into(),
            width: mode.0,
            height: mode.1,
            planes: vec![super::super::drm::Plane {
                kind: Kind::Picture,
                fb: super::super::drm::Framebuffer {
                    id,
                    width: fb.0,
                    height: fb.1,
                    format: 0,
                    modifier: None,
                    layers: Vec::new(),
                },
                x: 0,
                y: 0,
                width: mode.0,
                height: mode.1,
                src: (0, 0, fb.0, fb.1),
                hotspot: None,
                turn: plane,
            }],
            hdr: false,
        }
    }

    /// A desk that broke the picker and the pointer: a portrait monitor
    /// each side of a 4K one at 150%, the 4K primary and every one at
    /// another height, as KDE reads it out (`kscreen-doctor -o`: DP-1 at
    /// 0,91 turned right, DP-3 at 1080,329 at 1.5, DP-2 at 3640,0 turned
    /// left). Each monitor is told upright, at its own pixels, on one grid
    /// with no overlap, the primary marked and the desktop's own places
    /// beside; and a touch anywhere on any of them lands where it was aimed,
    /// whether the desktop turns a monitor as it draws it or by its plane.
    #[test]
    fn a_turned_scaled_desk_is_told_and_pointed_at_as_arranged() {
        let place = |name: &str, x, y, width, height, turn, primary| Place {
            name: name.into(),
            x,
            y,
            width,
            height,
            turn,
            primary,
        };
        let known = [
            place("DP-3", 1080, 329, 2560, 1440, 0, true),
            place("DP-2", 3640, 0, 1080, 1920, 1, false),
            place("DP-1", 0, 91, 1080, 1920, 3, false),
        ];
        // KWin draws a turned monitor turned, into a framebuffer the panel's
        // own shape; another desktop may have the plane turn it.
        for by_plane in [false, true] {
            let fb = |turn: u8| {
                if by_plane && turn % 2 == 1 {
                    ((1080, 1920), turn)
                } else {
                    ((1920, 1080), 0)
                }
            };
            let (left, left_plane) = fb(3);
            let (right, right_plane) = fb(1);
            // The kernel's order, which is not the desk's.
            let screens = [
                screen("DP-1", (1920, 1080), left, left_plane, 1),
                screen("DP-2", (1920, 1080), right, right_plane, 2),
                screen("DP-3", (3840, 2160), (3840, 2160), 0, 3),
            ];
            let laid = arranged(&screens, Some(&known));
            let by_name = |name: &str| laid.iter().find(|l| l.monitor.id == name).unwrap();
            let (l, c, r) = (by_name("DP-1"), by_name("DP-3"), by_name("DP-2"));
            // Upright, in their own pixels.
            assert_eq!((l.monitor.width, l.monitor.height), (1080, 1920));
            assert_eq!((c.monitor.width, c.monitor.height), (3840, 2160));
            assert_eq!((r.monitor.width, r.monitor.height), (1080, 1920));
            assert_eq!(l.turn, if by_plane { 0 } else { 3 });
            assert_eq!(r.turn, if by_plane { 0 } else { 1 });
            // Only the 4K is primary.
            assert!(c.monitor.primary && !l.monitor.primary && !r.monitor.primary);
            // Left to right as on the desk, touching, never overlapping.
            assert_eq!(l.monitor.x, 0);
            assert_eq!(c.monitor.x, l.monitor.x + 1080);
            assert_eq!(r.monitor.x, c.monitor.x + 3840);
            // The right one's top is above the left one's, which is above
            // the 4K's.
            assert!(r.monitor.y < l.monitor.y && l.monitor.y < c.monitor.y);
            // The desktop's own places, for the picker.
            assert_eq!(c.monitor.arranged, Some(c.at));
            assert_eq!(
                l.monitor.arranged,
                Some(Area {
                    x: 0,
                    y: 91,
                    width: 1080,
                    height: 1920,
                })
            );
            // A touch on each monitor, at its corners and middle, lands on
            // the desktop where it was aimed: the box around every monitor
            // in KDE's units is 0,0 to 4720,2011.
            for m in [l, c, r] {
                let area = DesktopArea {
                    left: m.monitor.x,
                    top: m.monitor.y,
                    width: m.monitor.width,
                    height: m.monitor.height,
                };
                for (px, py) in [
                    (0, 0),
                    (m.monitor.width - 1, m.monitor.height - 1),
                    (m.monitor.width / 2, m.monitor.height / 2),
                ] {
                    let (fx, fy) = on_axes(&laid, area, px, py).unwrap();
                    let (dx, dy) = (fx * 4719.0, fy * 2010.0);
                    let want_x =
                        m.at.x as f64 + px as f64 * m.at.width as f64 / m.monitor.width as f64;
                    let want_y =
                        m.at.y as f64 + py as f64 * m.at.height as f64 / m.monitor.height as f64;
                    assert!(
                        (dx - want_x).abs() < 1e-6,
                        "{} {px},{py}: x {dx} not {want_x}",
                        m.monitor.id
                    );
                    assert!(
                        (dy - want_y).abs() < 1e-6,
                        "{} {px},{py}: y {dy} not {want_y}",
                        m.monitor.id
                    );
                }
            }
            // The 4K's middle is KDE's 2360,1049.
            let area = DesktopArea {
                left: c.monitor.x,
                top: c.monitor.y,
                width: 3840,
                height: 2160,
            };
            let (fx, fy) = on_axes(&laid, area, 1920, 1080).unwrap();
            assert!((fx * 4719.0 - 2360.0).abs() < 1e-6 && (fy * 2010.0 - 1049.0).abs() < 1e-6);
        }
        // With nothing known, the kernel's order, left to right, and the
        // first is the primary: what the picker showed before.
        let screens = [
            screen("DP-1", (1920, 1080), (1920, 1080), 0, 1),
            screen("DP-2", (1920, 1080), (1920, 1080), 0, 2),
        ];
        let laid = arranged(&screens, None);
        assert_eq!((laid[1].monitor.x, laid[1].monitor.arranged), (1920, None));
        assert!(laid[0].monitor.primary);
    }

    /// A file another account wrote yields only numbers for the connectors
    /// already lit, or nothing.
    #[test]
    fn a_display_managers_file_yields_only_numbers_for_lit_monitors() {
        let file = r#"<monitors version="2"><configuration>
          <logicalmonitor><x>1920</x><y>0</y><scale>2</scale><monitor>
            <monitorspec><connector>DP-1</connector></monitorspec>
            <mode><width>3840</width><height>2160</height></mode>
          </monitor></logicalmonitor>
          <logicalmonitor><x>0</x><y>120</y><monitor>
            <monitorspec><connector>HDMI-1</connector></monitorspec>
            <mode><width>1920</width><height>1080</height></mode>
          </monitor></logicalmonitor>
        </configuration></monitors>"#;
        let lit = ["DP-1".to_owned(), "HDMI-1".to_owned()];
        let places = from_monitors_xml(file, &lit).expect("a configuration for both");
        assert_eq!((places[0].x, places[0].width), (1920, 1920));
        assert_eq!((places[1].y, places[1].height), (120, 1080));
        // Another set of monitors matches nothing.
        assert_eq!(from_monitors_xml(file, &lit[..1]), None);
        // Numbers out of any real range are refused.
        let wild = file.replace("<x>1920</x>", "<x>2000000000</x>");
        assert_eq!(from_monitors_xml(&wild, &lit), None);
    }
}
