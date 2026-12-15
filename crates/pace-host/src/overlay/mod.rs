//! An AI agent's mark on the computer's own screen, while it uses it: an
//! outline around what it looks at, its pointer where it last pointed
//! (with a ring sent out once on each click), and a chip that says who is
//! using the computer, with Stop. Drawn by the connected sign's process
//! (`crate::sign`), in the session of the person at the computer, from
//! what the host tells it (`crate::sign::AgentMark`).
//!
//! The mark is for the person at the computer only: it must never be in
//! the picture any device is sent, the agent's included. Each system's
//! windows are left out of the capture where the system allows it, and
//! covered over where it does not:
//!
//! - **Windows**: `WDA_EXCLUDEFROMCAPTURE`, which Desktop Duplication and
//!   every other capture honors.
//! - **macOS**: the windows' `sharingType` is none, and the host's capture
//!   leaves out every window of the sign's process by name
//!   (ScreenCaptureKit no longer honors the first by itself).
//! - **KDE Plasma (Wayland)**: KWin's own Exclude From Capture, set on the
//!   mark's windows through a KWin script.
//! - **X11**: nothing leaves a window out of a grab of the screen, so the
//!   sign copies what is under each piece before showing it, and the
//!   host's capture puts those pixels back over the piece in every grab
//!   (`x11::Marks`).
//! - **Other Wayland desktops** (GNOME, wlroots) have no way to leave a
//!   window out, and the host reads their picture where it cannot change
//!   it: the mark shows in the picture there (docs/agents.md says so).
//!
//! Places come as fractions of the host's monitors, so each system draws
//! them in its own units: physical pixels on X11 and Windows, logical
//! pixels on Wayland, points on a Mac.

mod art;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
pub mod x11;

use crate::sign::{AgentMark, Person, Place};
use art::Faces;
use pace_protocol::monitor::Monitor;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tiny_skia::Pixmap;

/// How long the pointer stays after the agent last moved or clicked, and
/// how long it then takes to fade (the kit's Leave).
const POINTER_STAYS: Duration = Duration::from_secs(4);
const FADE: Duration = Duration::from_millis(120);
/// How long a click's ring takes to go out.
const CLICK: Duration = Duration::from_millis(280);
/// How long a stopped agent's mark stays away while the host ends it.
const STOPPED: Duration = Duration::from_secs(3);
/// The chip's place below the outline's top edge, and between chips.
const CHIP_IN: f64 = 12.0;
const CHIP_GAP: f64 = 8.0;

/// Which piece of which agent's mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Slot {
    pub agent: u16,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// One side of the outline on the `place`th monitor it covers: top,
    /// bottom, left, right.
    Strip {
        place: u8,
        side: u8,
    },
    Pointer,
    Chip,
}

/// Where one of the host's monitors is on this system's screen, in its own
/// units, and how its pixels relate to them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Located {
    /// What the system needs to put a window there: a Wayland output's
    /// number; 0 where the desktop is one space.
    pub screen: u32,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// Units per point of the mark: the monitor's scale where the units
    /// are physical pixels, 1 where they are logical.
    pub art: f64,
    /// Pixels per unit: the backing scale where the units are logical.
    pub buffer: f64,
}

impl Located {
    fn px(&self) -> f32 {
        (self.art * self.buffer) as f32
    }
}

/// A rectangle in a system's units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// What a clickable piece heard.
#[derive(Clone, Copy, Debug)]
pub enum Heard {
    /// The pointer is over it at this place, in its units from its corner,
    /// with the button down or not.
    Pointer {
        slot: Slot,
        x: f64,
        y: f64,
        down: bool,
    },
    /// The button went up over it here.
    Release { slot: Slot, x: f64, y: f64 },
    /// The pointer left it.
    Left { slot: Slot },
}

/// What each system does for the mark.
pub trait Backend {
    /// Where the host's `monitor` is here; `None` when this system has no
    /// such monitor (or can't put a window on it).
    fn locate(&mut self, monitor: &Monitor) -> Option<Located>;
    /// Shows `pixels` (premultiplied RGBA, the rectangle's size times
    /// `located.buffer`) at `rect`, above everything, taking clicks only
    /// when `clickable`.
    fn put(&mut self, slot: Slot, located: &Located, rect: Rect, pixels: &Pixmap, clickable: bool);
    fn remove(&mut self, slot: Slot);
    /// What the clickable pieces heard since the last call.
    fn heard(&mut self) -> Vec<Heard>;
}

/// The marks, as the sign's process holds them: on a thread of their own
/// where windows may live there (Linux, Windows), so a slow tray or
/// notification service never holds them up; on the main thread on a Mac,
/// where AppKit wants every window.
pub enum Handle {
    Thread {
        to: Option<std::sync::mpsc::Sender<Vec<Person>>>,
        stops: std::sync::mpsc::Receiver<String>,
        chips: std::sync::mpsc::Receiver<Vec<[i32; 4]>>,
        thread: Option<std::thread::JoinHandle<()>>,
    },
    Inline(Box<Overlay>),
}

impl Handle {
    /// The marks for this session's desktop, where it can draw them.
    pub fn start() -> Option<Self> {
        if cfg!(target_os = "macos") {
            return Overlay::start().map(|o| Self::Inline(Box::new(o)));
        }
        let (to, from) = std::sync::mpsc::channel::<Vec<Person>>();
        let (stopped, stops) = std::sync::mpsc::channel();
        let (placed, chips) = std::sync::mpsc::channel();
        let (ready, started) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("agent-marks".into())
            .spawn(move || {
                let Some(mut overlay) = Overlay::start() else {
                    let _ = ready.send(false);
                    return;
                };
                let _ = ready.send(true);
                loop {
                    let wait = overlay.step();
                    for id in overlay.take_stops() {
                        let _ = stopped.send(id);
                    }
                    if let Some(now) = overlay.take_chips() {
                        let _ = placed.send(now);
                    }
                    match from.recv_timeout(wait) {
                        Ok(mut people) => {
                            while let Ok(newer) = from.try_recv() {
                                people = newer;
                            }
                            overlay.show(&people);
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
            })
            .ok()?;
        started.recv().unwrap_or(false).then_some(Self::Thread {
            to: Some(to),
            stops,
            chips,
            thread: Some(thread),
        })
    }

    /// The people on the sign now.
    pub fn show(&mut self, people: &[Person]) {
        match self {
            Self::Thread { to: Some(to), .. } => {
                let _ = to.send(people.to_vec());
            }
            Self::Thread { .. } => {}
            Self::Inline(overlay) => overlay.show(people),
        }
    }

    /// Runs what moves, where the marks are on this thread. Returns how
    /// soon to call again.
    pub fn step(&mut self) -> Duration {
        match self {
            Self::Thread { .. } => Duration::from_millis(120),
            Self::Inline(overlay) => overlay.step(),
        }
    }

    /// Where the chips are, in the host's desktop pixels, when that
    /// changed since the last call.
    pub fn take_chips(&mut self) -> Option<Vec<[i32; 4]>> {
        match self {
            Self::Thread { chips, .. } => chips.try_iter().last(),
            Self::Inline(overlay) => overlay.take_chips(),
        }
    }

    /// The ids whose Stop was chosen since the last call.
    pub fn take_stops(&mut self) -> Vec<String> {
        match self {
            Self::Thread { stops, .. } => stops.try_iter().collect(),
            Self::Inline(overlay) => overlay.take_stops(),
        }
    }
}

impl Drop for Handle {
    /// The marks come down before the process ends: on X11 the list the
    /// host's capture reads goes with them.
    fn drop(&mut self) {
        if let Self::Thread { to, thread, .. } = self {
            drop(to.take());
            if let Some(thread) = thread.take() {
                let _ = thread.join();
            }
        }
    }
}

/// The marks on this screen, and the windows that draw them.
pub struct Overlay {
    backend: Box<dyn Backend>,
    faces: Faces,
    agents: Vec<Shown>,
    pieces: HashMap<Slot, Drawn>,
    stops: Vec<String>,
    stopped: HashMap<String, Instant>,
    /// Where the chips are, in the host's desktop pixels, and whether the
    /// host was told.
    chips: Vec<[i32; 4]>,
    chips_said: bool,
}

/// One agent's mark as it is shown.
struct Shown {
    /// The agent and its device: one mark each, whichever of its sessions.
    key: String,
    /// What its Stop says back.
    id: String,
    mark: AgentMark,
    /// When its pointer last moved or clicked.
    pointed: Instant,
    /// When its last click's ring set out.
    clicked: Option<Instant>,
    hover: bool,
    pressed: bool,
}

/// A piece as last put, so an unchanged one is not drawn again.
#[derive(PartialEq)]
struct Drawn {
    rect: Rect,
    look: u64,
}

impl Overlay {
    /// The mark for this session's desktop, where it has a way to draw one.
    pub fn start() -> Option<Self> {
        let backend = backend()?;
        let faces = Faces::new()?;
        Some(Self {
            backend,
            faces,
            agents: Vec::new(),
            pieces: HashMap::new(),
            stops: Vec::new(),
            stopped: HashMap::new(),
            chips: Vec::new(),
            chips_said: true,
        })
    }

    /// The people on the sign now: the agents among them get marks.
    fn show(&mut self, people: &[Person]) {
        let now = Instant::now();
        self.stopped
            .retain(|_, at| now.duration_since(*at) < STOPPED);
        // One mark per agent and device: of its sessions (an agent using
        // the `pace` command opens one per step) the newest.
        let mut newest: Vec<(&Person, &AgentMark, u64)> = Vec::new();
        for person in people {
            let Some(mark) = &person.agent else { continue };
            let number = person
                .id
                .rsplit(':')
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            let key = format!("{}\u{1f}{}", mark.agent, mark.device);
            if self.stopped.contains_key(&key) {
                continue;
            }
            match newest
                .iter_mut()
                .find(|(_, m, _)| format!("{}\u{1f}{}", m.agent, m.device) == key)
            {
                Some(found) if found.2 >= number => {}
                Some(found) => *found = (person, mark, number),
                None => newest.push((person, mark, number)),
            }
        }
        let mut next = Vec::new();
        for (person, mark, _) in newest {
            let key = format!("{}\u{1f}{}", mark.agent, mark.device);
            let before = self.agents.iter().position(|a| a.key == key);
            let shown = match before {
                Some(i) => {
                    let mut a = self.agents.remove(i);
                    if a.mark.pointer != mark.pointer || a.mark.clicks != mark.clicks {
                        a.pointed = now;
                    }
                    if mark.clicks != a.mark.clicks {
                        a.clicked = Some(now);
                    }
                    a.id = person.id.clone();
                    a.mark = mark.clone();
                    a
                }
                None => Shown {
                    key,
                    id: person.id.clone(),
                    mark: mark.clone(),
                    pointed: now,
                    clicked: None,
                    hover: false,
                    pressed: false,
                },
            };
            next.push(shown);
        }
        self.agents = next;
        self.draw();
        tracing::debug!(
            "agent marks: {} shown, {} pieces",
            self.agents.len(),
            self.pieces.len()
        );
    }

    /// Runs what moves and hears the chips. Returns how soon to call again.
    fn step(&mut self) -> Duration {
        let mut redraw = false;
        for heard in self.backend.heard() {
            let (slot, x, y, released, down, left) = match heard {
                Heard::Pointer { slot, x, y, down } => (slot, x, y, false, down, false),
                Heard::Release { slot, x, y } => (slot, x, y, true, false, false),
                Heard::Left { slot } => (slot, -1.0, -1.0, false, false, true),
            };
            if slot.kind != Kind::Chip {
                continue;
            }
            let Some(agent) = self.agents.get_mut(usize::from(slot.agent)) else {
                continue;
            };
            let located = chip_located(&agent.mark, &mut *self.backend);
            let art = located.map_or(1.0, |l| l.art);
            let (_, button) = art::chip_size(&self.faces, &chip_words(&agent.mark), STOP);
            let inside = !left
                && x >= f64::from(button[0]) * art
                && x <= f64::from(button[2]) * art
                && y >= f64::from(button[1]) * art
                && y <= f64::from(button[3]) * art;
            if released && inside {
                tracing::info!(
                    "the person at this computer chose Stop for {}",
                    agent.mark.shown()
                );
                self.stops.push(agent.id.clone());
                self.stopped.insert(agent.key.clone(), Instant::now());
                let gone = self.agents.remove(usize::from(slot.agent));
                drop(gone);
                redraw = true;
                break;
            }
            let pressed = inside && down;
            if agent.hover != inside || agent.pressed != pressed {
                agent.hover = inside;
                agent.pressed = pressed;
                redraw = true;
            }
        }
        let now = Instant::now();
        let mut soonest = Duration::from_secs(1);
        for a in &self.agents {
            if a.clicked.is_some_and(|at| now - at < CLICK) {
                soonest = Duration::from_millis(16);
                redraw = true;
            }
            if a.mark.marks && a.mark.pointer.is_some() {
                let since = now - a.pointed;
                if since < POINTER_STAYS {
                    soonest = soonest.min(POINTER_STAYS - since);
                } else if since < POINTER_STAYS + FADE + Duration::from_millis(40) {
                    soonest = Duration::from_millis(16);
                    redraw = true;
                }
            }
        }
        if redraw {
            self.draw();
        }
        if self.agents.iter().any(|a| a.hover) {
            soonest = soonest.min(Duration::from_millis(30));
        }
        if !self.agents.is_empty() {
            // The chips are heard while they show.
            soonest = soonest.min(Duration::from_millis(50));
        }
        soonest
    }

    /// The ids of the marks whose Stop was chosen since the last call.
    fn take_stops(&mut self) -> Vec<String> {
        std::mem::take(&mut self.stops)
    }

    /// Where the chips are now, when that changed since the last call.
    fn take_chips(&mut self) -> Option<Vec<[i32; 4]>> {
        (!std::mem::replace(&mut self.chips_said, true)).then(|| self.chips.clone())
    }

    /// Puts every piece where the marks have it, and takes away the rest.
    fn draw(&mut self) {
        let now = Instant::now();
        let mut wanted: Vec<Slot> = Vec::new();
        let mut chips_on: HashMap<u32, u32> = HashMap::new();
        let mut chips = Vec::new();
        for (i, a) in self.agents.iter().enumerate() {
            let agent = i as u16;
            if a.mark.marks {
                for (p, place) in a.mark.outline.iter().enumerate().take(8) {
                    let Some(l) = self.backend.locate(&place.monitor) else {
                        continue;
                    };
                    let region = region_of(&l, place);
                    let whole = place.part == [0.0, 0.0, 1.0, 1.0];
                    let t = ((art::OUTLINE_REACH as f64) * l.art).ceil() as i32;
                    let t = t.min(region.w / 2).min(region.h / 2).max(1);
                    let sides = [
                        Rect {
                            x: region.x,
                            y: region.y,
                            w: region.w,
                            h: t,
                        },
                        Rect {
                            x: region.x,
                            y: region.y + region.h - t,
                            w: region.w,
                            h: t,
                        },
                        Rect {
                            x: region.x,
                            y: region.y + t,
                            w: t,
                            h: region.h - 2 * t,
                        },
                        Rect {
                            x: region.x + region.w - t,
                            y: region.y + t,
                            w: t,
                            h: region.h - 2 * t,
                        },
                    ];
                    for (s, side) in sides.into_iter().enumerate() {
                        if side.w <= 0 || side.h <= 0 {
                            continue;
                        }
                        let slot = Slot {
                            agent,
                            kind: Kind::Strip {
                                place: p as u8,
                                side: s as u8,
                            },
                        };
                        wanted.push(slot);
                        let look = hash(&(
                            region,
                            whole,
                            (l.art * 1000.0) as i64,
                            (l.buffer * 1000.0) as i64,
                        ));
                        if self.pieces.get(&slot) == Some(&Drawn { rect: side, look }) {
                            continue;
                        }
                        let b = l.buffer as f32;
                        let size = (
                            (side.w as f32 * b).round() as u32,
                            (side.h as f32 * b).round() as u32,
                        );
                        let at = (
                            (side.x - region.x) as f32 * b,
                            (side.y - region.y) as f32 * b,
                        );
                        let full = (region.w as f32 * b, region.h as f32 * b);
                        if let Some(pixels) = art::outline_strip(full, at, size, l.px(), whole) {
                            self.backend.put(slot, &l, side, &pixels, false);
                            self.pieces.insert(slot, Drawn { rect: side, look });
                        }
                    }
                }
                if let Some(place) = &a.mark.pointer {
                    let since = now - a.pointed;
                    let fade = if since < POINTER_STAYS {
                        1.0
                    } else {
                        1.0 - (since - POINTER_STAYS).as_secs_f32() / FADE.as_secs_f32()
                    };
                    if fade > 0.0
                        && let Some(l) = self.backend.locate(&place.monitor)
                    {
                        let name = a.mark.named();
                        let ((w, h), (cx, cy)) = art::pointer_size(&self.faces, &name);
                        let sx = l.x + f64::from(place.part[0]) * l.w;
                        let sy = l.y + f64::from(place.part[1]) * l.h;
                        let rect = Rect {
                            x: (sx - f64::from(cx) * l.art).round() as i32,
                            y: (sy - f64::from(cy) * l.art).round() as i32,
                            w: (f64::from(w) * l.art).ceil() as i32,
                            h: (f64::from(h) * l.art).ceil() as i32,
                        };
                        let click = a
                            .clicked
                            .map(|at| (now - at).as_secs_f32() / CLICK.as_secs_f32())
                            .filter(|t| *t < 1.0);
                        let slot = Slot {
                            agent,
                            kind: Kind::Pointer,
                        };
                        wanted.push(slot);
                        let look = hash(&(
                            name.as_str(),
                            click.map(|t| (t * 60.0) as i32),
                            (fade * 30.0) as i32,
                            (l.art * 1000.0) as i64,
                            (l.buffer * 1000.0) as i64,
                        ));
                        if self.pieces.get(&slot) != Some(&Drawn { rect, look })
                            && let Some(pixels) =
                                art::pointer(&self.faces, &name, l.px(), click, fade.min(1.0))
                        {
                            self.backend.put(slot, &l, rect, &pixels, false);
                            self.pieces.insert(slot, Drawn { rect, look });
                        }
                    }
                }
            }
            // The chip, whatever the owner's setting.
            let Some((l, region, monitor)) = chip_place(&a.mark, &mut *self.backend) else {
                continue;
            };
            let words = chip_words(&a.mark);
            let ((w, h), _) = art::chip_size(&self.faces, &words, STOP);
            let stacked = chips_on.entry(l.screen).or_default();
            let (w, h) = (f64::from(w) * l.art, f64::from(h) * l.art);
            let step = f64::from(*stacked) * (f64::from(art::CHIP_HEIGHT) + CHIP_GAP);
            let x = (f64::from(region.x) + (f64::from(region.w) - w) / 2.0).round() as i32;
            let top = Rect {
                x,
                y: (f64::from(region.y) + (CHIP_IN + step) * l.art).round() as i32,
                w: w.ceil() as i32,
                h: h.ceil() as i32,
            };
            // Where the agent points, the chip makes way, to the outline's
            // foot: the agent can't see it, and its click there would land
            // on it (the host holds such a click back until it has moved).
            let spot = a.mark.pointer.as_ref().and_then(|p| {
                let lp = self.backend.locate(&p.monitor)?;
                Some((
                    lp.x + f64::from(p.part[0]) * lp.w,
                    lp.y + f64::from(p.part[1]) * lp.h,
                ))
            });
            let near = 24.0 * l.art;
            let under = spot.is_some_and(|(sx, sy)| {
                sx >= f64::from(top.x) - near
                    && sx < f64::from(top.x + top.w) + near
                    && sy >= f64::from(top.y) - near
                    && sy < f64::from(top.y + top.h) + near
            });
            let rect = if under {
                Rect {
                    y: (f64::from(region.y + region.h) - (CHIP_IN + step) * l.art - h).round()
                        as i32,
                    ..top
                }
            } else {
                top
            };
            *stacked += 1;
            chips.push(to_desktop(rect, &l, &monitor));
            let slot = Slot {
                agent,
                kind: Kind::Chip,
            };
            wanted.push(slot);
            let look = hash(&(
                words.as_str(),
                a.hover,
                a.pressed,
                (l.art * 1000.0) as i64,
                (l.buffer * 1000.0) as i64,
            ));
            if self.pieces.get(&slot) != Some(&Drawn { rect, look })
                && let Some(pixels) =
                    art::chip(&self.faces, &words, STOP, l.px(), a.hover, a.pressed)
            {
                self.backend.put(slot, &l, rect, &pixels, true);
                self.pieces.insert(slot, Drawn { rect, look });
            }
        }
        let gone: Vec<Slot> = self
            .pieces
            .keys()
            .filter(|s| !wanted.contains(s))
            .copied()
            .collect();
        for slot in gone {
            self.backend.remove(slot);
            self.pieces.remove(&slot);
        }
        if chips != self.chips {
            self.chips = chips;
            self.chips_said = false;
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        for slot in self.pieces.keys() {
            self.backend.remove(*slot);
        }
    }
}

/// What the chip's button says.
const STOP: &str = "Stop";

/// What the chip says.
fn chip_words(mark: &AgentMark) -> String {
    format!("{} is using this computer", mark.shown())
}

/// The rectangle `place` covers of the monitor at `l`.
fn region_of(l: &Located, place: &Place) -> Rect {
    let [x0, y0, x1, y1] = place.part.map(f64::from);
    let (left, top) = ((l.x + x0 * l.w).round(), (l.y + y0 * l.h).round());
    let (right, bottom) = ((l.x + x1 * l.w).round(), (l.y + y1 * l.h).round());
    Rect {
        x: left as i32,
        y: top as i32,
        w: (right - left).max(1.0) as i32,
        h: (bottom - top).max(1.0) as i32,
    }
}

/// Where the chip goes: at the top of what the agent looks at, else of the
/// monitor it points at, else of the main monitor.
fn chip_place(mark: &AgentMark, backend: &mut dyn Backend) -> Option<(Located, Rect, Monitor)> {
    for place in &mark.outline {
        if let Some(l) = backend.locate(&place.monitor) {
            return Some((l, region_of(&l, place), place.monitor.clone()));
        }
    }
    let monitor = mark
        .pointer
        .as_ref()
        .map(|p| &p.monitor)
        .or(mark.main.as_ref())?;
    let l = backend.locate(monitor)?;
    Some((
        l,
        Rect {
            x: l.x.round() as i32,
            y: l.y.round() as i32,
            w: l.w.round() as i32,
            h: l.h.round() as i32,
        },
        monitor.clone(),
    ))
}

fn chip_located(mark: &AgentMark, backend: &mut dyn Backend) -> Option<Located> {
    chip_place(mark, backend).map(|(l, _, _)| l)
}

/// A rectangle in this system's units on the monitor at `l`, in the host's
/// desktop pixels on `m`.
fn to_desktop(r: Rect, l: &Located, m: &Monitor) -> [i32; 4] {
    let sx = f64::from(m.width) / l.w.max(1.0);
    let sy = f64::from(m.height) / l.h.max(1.0);
    [
        (f64::from(m.x) + (f64::from(r.x) - l.x) * sx).floor() as i32,
        (f64::from(m.y) + (f64::from(r.y) - l.y) * sy).floor() as i32,
        (f64::from(r.w) * sx).ceil() as i32,
        (f64::from(r.h) * sy).ceil() as i32,
    ]
}

fn hash<T: std::hash::Hash>(value: &T) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

/// This desktop's way of drawing the mark.
fn backend() -> Option<Box<dyn Backend>> {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            match wayland::Marks::open() {
                Ok(marks) => return Some(Box::new(marks)),
                Err(e) => tracing::info!("no agent marks through Wayland: {e:#}"),
            }
        }
        if std::env::var_os("DISPLAY").is_some() {
            match x11::Marks::open() {
                Ok(marks) => return Some(Box::new(marks)),
                Err(e) => tracing::warn!("no agent marks through X11: {e:#}"),
            }
        }
        tracing::warn!("this desktop has no way to draw an agent's mark");
        None
    }
    #[cfg(windows)]
    {
        match windows::Marks::open() {
            Ok(marks) => Some(Box::new(marks)),
            Err(e) => {
                tracing::warn!("no agent marks: {e:#}");
                None
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        Some(Box::new(macos::Marks::open()))
    }
}
