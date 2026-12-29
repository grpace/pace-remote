//! Keys and the pointer for the screens the app shows, taken from the
//! event loop as they arrive and sent to the session at once. Waiting for
//! the next frame would add up to a refresh to every key and every move.
//!
//! The app says, after each frame, which session has the keyboard and
//! where each picture is ([`Target`]); the event loop ([`Tap`], around
//! eframe's own) sends what happens there. The pointer goes to the picture
//! it is over; keys go to the session last clicked. A point in a picture
//! travels as a fraction of it, from the same rectangle the picture was
//! drawn in, so drawing and input cannot disagree.
//!
//! A few chords are the app's own, as in the viewer's window: Ctrl+Alt+
//! Shift with a letter, and Ctrl+Alt+End for Ctrl+Alt+Del. Their keys
//! stop here, and what was held is let go on the host.

use pace_client::{
    CursorImage, Moment, MouseButton as Button, Session, says,
    touch::{RawTouch, TouchAction, TouchGestures, TouchPhase, TouchPoint},
};
use pace_network::lock::Locked;
use pace_protocol::input::InputEvent;
use pace_viewer::{
    touch_pad_view::{DeskPad, MOUSE_FINGER},
    touch_prefs::TouchPrefs,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow},
    keyboard::{KeyCode, PhysicalKey},
    window::{CustomCursor, Window, WindowId},
};

/// The session that has the keyboard.
pub struct Keys {
    pub id: u64,
    pub session: Arc<Session>,
    /// Input reaches the host: the link is up and a picture shows.
    pub live: bool,
    /// Every key goes, the ones this computer's desktop keeps included.
    pub capture: bool,
    /// The mouse is locked to the picture and moves the host's pointer by
    /// how far it moved.
    pub mouse_locked: bool,
}

/// One picture the pointer acts on.
pub struct Tile {
    pub id: u64,
    pub session: Arc<Session>,
    /// Where the picture is drawn, in the window's physical pixels: left,
    /// top, width, height. Zoomed in, it is larger than `view`.
    pub rect: [f32; 4],
    /// The part of it that shows, in the same pixels.
    pub view: [f32; 4],
    pub live: bool,
    /// The touch controller over this picture, while it is shown.
    pub pad: Option<TilePad>,
}

/// A touch controller over a picture, and the area it is laid out in.
pub struct TilePad {
    pub pad: Arc<Mutex<DeskPad>>,
    /// The picture's whole area, letterbox included, in the window's
    /// physical pixels: left, top, width, height.
    pub area: [f32; 4],
    /// Physical pixels to a point: the pad works in points.
    pub ppp: f32,
}

impl TilePad {
    /// A point of the window, in physical pixels, in the pad's points, if
    /// it is in the area.
    fn local(&self, x: f64, y: f64) -> Option<(f32, f32)> {
        let [l, t, w, h] = self.area;
        let (x, y) = (x as f32, y as f32);
        (x >= l && x < l + w && y >= t && y < t + h)
            .then_some(((x - l) / self.ppp, (y - t) / self.ppp))
    }
}

impl Tile {
    fn contains(&self, x: f64, y: f64) -> bool {
        let inside = |[l, t, w, h]: [f32; 4]| {
            let [l, t, w, h] = [l, t, w, h].map(f64::from);
            x >= l && x < l + w && y >= t && y < t + h
        };
        inside(self.rect) && inside(self.view)
    }

    /// A point in window pixels as fractions of the picture, clamped to it.
    fn fraction(&self, x: f64, y: f64) -> (f64, f64) {
        let [l, t, w, h] = self.rect.map(f64::from);
        (
            ((x - l) / w.max(1.0)).clamp(0.0, 1.0),
            ((y - t) / h.max(1.0)).clamp(0.0, 1.0),
        )
    }
}

/// What the app showed in its last frame.
#[derive(Default)]
pub struct Target {
    pub keys: Option<Keys>,
    pub tiles: Vec<Tile>,
    /// A dialog or a menu of the app's is open: the pointer is its own,
    /// wherever it is.
    pub blocked: bool,
    /// The app's own controls floating over pictures (the bar, a touch
    /// controller's edit bar), in the window's physical pixels: left, top,
    /// width, height. The pointer is the app's there.
    pub over: Vec<[f32; 4]>,
    /// The pointer wears a remote pointer's shape over one of them.
    pub wears: bool,
}

/// What the event loop asks of the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    /// A press on this session's picture: it has the keyboard now.
    Pressed(u64),
    Chord(Chord),
    /// The keys or the mouse could not be had, in words for the person.
    Said(Vec<String>),
    /// Zoom this session's picture: a pinch on a touchscreen or a
    /// trackpad, at a point in the window's physical pixels.
    Zoom(u64, Zoom),
}

/// A step of a pinch on a picture, at a point in the window's physical
/// pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Zoom {
    /// Fingers came down: what is under them stays under them.
    Begin(f64, f64),
    /// The zoom since `Begin` is multiplied by this, and what was under
    /// the fingers then is at this point now.
    Pinch(f64, f64, f64),
    /// The fingers lifted.
    End,
    /// A trackpad's pinch: multiply the zoom by this, around this point.
    By(f64, f64, f64),
    /// Move the zoomed picture by this much, to keep a pointer steered as
    /// a trackpad in view (`pace_client::touch::follow_pointer`).
    Pan(f64, f64),
}

/// The app's own shortcuts while a screen has the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chord {
    Disconnect,
    NextMonitor,
    Sound,
    Capture,
    LockMouse,
    FullScreen,
    PopOut,
    CtrlAltDel,
    PreviousTab,
    NextTab,
    /// One at a Time, or Side by Side.
    Layout,
    /// Open the Command Palette.
    Palette,
    /// Open the Session Bar, its buttons taking the keyboard.
    Bar,
}

/// The pointer the window wears over a picture.
pub enum Pointer {
    /// The remote pointer's shape.
    Remote(CursorImage),
    /// The app's own, as egui sets it.
    Own,
}

/// A touchscreen on a picture: the fingers go through the gestures every
/// device shares (`pace_client::touch`), landing where they are.
struct Fingers {
    gestures: Arc<TouchGestures>,
    /// The picture the fingers came down on, and the ids still down.
    tile: Option<(u64, Arc<Session>)>,
    down: Vec<u64>,
    wake: Option<Instant>,
    /// What the gestures were last set for: the window's scale and the
    /// person's touch settings.
    set_for: Option<(f64, TouchPrefs)>,
    /// The fingers a touch controller holds: the finger, and whose
    /// picture's controller.
    on_pad: Vec<(u64, Arc<Mutex<DeskPad>>)>,
    /// The mouse holds a control while a layout is edited.
    mouse_on_pad: Option<(Arc<Mutex<DeskPad>>, [f32; 4], f32)>,
    /// What they draw, in the window's physical pixels: the hold's ring
    /// (where, how full) and where clicks landed.
    ring: Option<(f32, f32, f32)>,
    marks: Vec<(f32, f32, Instant)>,
}

impl Default for Fingers {
    fn default() -> Self {
        Self {
            gestures: TouchGestures::new(touch_prefs().gestures(1.0, true)),
            tile: None,
            down: Vec::with_capacity(5),
            wake: None,
            set_for: None,
            on_pad: Vec::new(),
            mouse_on_pad: None,
            ring: None,
            marks: Vec::new(),
        }
    }
}

/// Where this device's touch settings are kept: the viewer's data folder,
/// shared with the viewer's window (`pace_viewer::touch_prefs`).
static TOUCH_DIR: OnceLock<PathBuf> = OnceLock::new();
static TOUCH_PREFS: Mutex<Option<TouchPrefs>> = Mutex::new(None);

/// Reads this device's touch settings from `dir`, the viewer's data
/// folder, where the touch controller's layouts are kept too.
pub fn init_touch(dir: &Path) {
    let _ = TOUCH_DIR.set(dir.to_path_buf());
    *TOUCH_PREFS.locked() = Some(TouchPrefs::load(dir));
}

/// The folder the touch settings and the controller's layouts are in.
pub fn touch_dir() -> Option<&'static Path> {
    TOUCH_DIR.get().map(PathBuf::as_path)
}

/// This device's touch settings, as last read or changed.
/// The fingers' clock, in milliseconds: the times the gestures are given,
/// and the frame times the pointer is drawn at
/// (`Session::pointer_drawn`).
pub fn finger_ms() -> f64 {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

pub fn touch_prefs() -> TouchPrefs {
    TOUCH_PREFS.locked().unwrap_or_default()
}

/// Changes the touch settings, as the viewer's window may have left them,
/// and keeps them.
pub fn change_touch_prefs(change: impl FnOnce(&mut TouchPrefs)) -> TouchPrefs {
    let prefs = match touch_dir() {
        Some(dir) => TouchPrefs::change(dir, change),
        None => {
            let mut prefs = touch_prefs();
            change(&mut prefs);
            prefs
        }
    };
    *TOUCH_PREFS.locked() = Some(prefs);
    prefs
}

/// Reads the touch settings again: the viewer's window may have changed
/// them.
pub fn reload_touch_prefs() {
    if let Some(dir) = touch_dir() {
        *TOUCH_PREFS.locked() = Some(TouchPrefs::load(dir));
    }
}

/// How long the mark where a click landed takes to fade: an arrival's
/// time (brand/README.md, "Motion").
pub const MARK_TIME: Duration = Duration::from_millis(pace_brand::motion::ENTER as u64);

/// What the gestures draw over a picture, in the window's physical pixels.
#[derive(Default)]
pub struct TouchMarks {
    pub ring: Option<(f32, f32, f32)>,
    /// Where, and how far through its fade (0 to 1).
    pub marks: Vec<(f32, f32, f32)>,
}

#[derive(Default)]
struct State {
    target: Target,
    fingers: Fingers,
    /// Keys down on the host, of the session that has the keyboard.
    keys: Vec<u16>,
    keys_of: Option<(u64, Arc<Session>)>,
    /// Buttons down on a host: the button, and whose picture took it.
    buttons: Vec<(u8, u64, Arc<Session>)>,
    asks: Vec<Ask>,
    pointer: Option<Pointer>,
    at: (f64, f64),
    wheel_rest: (f32, f32),
    mods: winit::keyboard::ModifiersState,
    nudged: Option<Instant>,
    /// The app's window, held weakly: the app closes by letting go of it,
    /// and the event loop ends once it is gone.
    window: Option<(WindowId, std::sync::Weak<Window>)>,
    /// The session the mouse is locked to, while it is.
    locked: Option<(u64, Arc<Session>)>,
    /// Where the pointer is put back to while it is locked on a system
    /// that only confines it (X11, Windows), in window pixels. How far it
    /// strays from there is the motion. `None` where the system locks it
    /// and reports the mouse's raw motion instead (Wayland, macOS).
    warp: Option<(f64, f64)>,
    /// Files dragged out of a picture, onto this device.
    drag: pace_viewer::drag::DragOut,
    /// The window as a drag starts from it.
    drag_surface: Option<pace_viewer::drag::Surface>,
}

/// Shared between the app and the event loop.
#[derive(Default)]
pub struct Taps {
    state: Mutex<State>,
}

impl State {
    /// Lets go of every key on the host.
    fn release_keys(&mut self) {
        if let Some((_, session)) = self.keys_of.take() {
            for usage in self.keys.drain(..) {
                session.input(InputEvent::Key { usage, down: false });
            }
        }
        self.keys.clear();
    }

    fn release_buttons(&mut self) {
        for (button, _, session) in self.buttons.drain(..) {
            session.input(InputEvent::Button {
                button,
                down: false,
            });
        }
    }

    /// The person is at the keyboard or the mouse while `session` waits to
    /// reconnect: it tries now, asked at most twice a second.
    fn nudge(&mut self, session: &Session) {
        if self
            .nudged
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(500))
        {
            self.nudged = Some(Instant::now());
            session.nudge();
        }
    }

    fn key(&mut self, code: KeyCode, down: bool, repeat: bool) {
        let Some(keys) = &self.target.keys else {
            return;
        };
        let (id, session, live, capture) = (keys.id, keys.session.clone(), keys.live, keys.capture);
        if down && !repeat {
            if let Some(chord) = chord(code, self.mods) {
                // The shortcut's own keys stop here, and the modifiers it
                // took, held back until now, never reach the host.
                session.chord_taken();
                self.release_keys();
                self.asks.push(Ask::Chord(chord));
                return;
            }
            if !live {
                self.nudge(&session);
            }
        }
        let Some(usage) = usage(code) else {
            return;
        };
        // The Super (Windows) keys are this computer's until the keyboard
        // is captured: its desktop opens its own launcher on one, so sent
        // on, it opened both. A Mac's Command keys are its shortcuts, and
        // go.
        if !capture && cfg!(not(target_os = "macos")) && matches!(usage, 0xE3 | 0xE7) {
            return;
        }
        self.send_key(id, &session, live, usage, down, repeat);
    }

    /// Sends a key to the session that has the keyboard.
    fn send_key(
        &mut self,
        id: u64,
        session: &Arc<Session>,
        live: bool,
        usage: u16,
        down: bool,
        repeat: bool,
    ) {
        if self.keys_of.as_ref().is_some_and(|(of, _)| *of != id) {
            self.release_keys();
        }
        if down {
            // Held keys repeat on the host, by its own settings.
            if repeat || !live || self.keys.contains(&usage) {
                return;
            }
            self.keys.push(usage);
            self.keys_of = Some((id, session.clone()));
        } else if let Some(i) = self.keys.iter().position(|k| *k == usage) {
            // Only what went down here is released.
            self.keys.swap_remove(i);
        } else {
            return;
        }
        session.input(InputEvent::Key { usage, down });
    }

    /// The tile the pointer acts on: the one a button is held on, else
    /// the one under it.
    fn tile(&self) -> Option<&Tile> {
        if let Some((id, _)) = &self.locked {
            return self.target.tiles.iter().find(|t| t.id == *id);
        }
        match self.buttons.first() {
            Some((_, id, _)) => self.target.tiles.iter().find(|t| t.id == *id),
            None if self.target.blocked || self.on_controls() => None,
            None => self
                .target
                .tiles
                .iter()
                .find(|t| t.contains(self.at.0, self.at.1)),
        }
    }

    /// The pointer is on something of the app's over a picture.
    fn on_controls(&self) -> bool {
        self.on_controls_at(self.at.0, self.at.1)
    }

    /// This point is on something of the app's over a picture.
    fn on_controls_at(&self, x: f64, y: f64) -> bool {
        let (x, y) = (x as f32, y as f32);
        self.target
            .over
            .iter()
            .any(|[l, t, w, h]| x >= *l && x < l + w && y >= *t && y < t + h)
    }

    /// The window draws again: a touch controller changed.
    fn redraw(&self) {
        if let Some(window) = self.window.as_ref().and_then(|(_, w)| w.upgrade()) {
            window.request_redraw();
        }
    }

    /// The mouse on a touch controller whose layout is edited: it moves
    /// and picks controls as one finger does. True when the pad took it.
    fn mouse_on_pad(&mut self, phase: TouchPhase) -> bool {
        let (x, y) = self.at;
        if phase != TouchPhase::Down {
            let Some((pad, [l, t, _, _], ppp)) = self.fingers.mouse_on_pad.clone() else {
                return false;
            };
            if phase == TouchPhase::Up {
                self.fingers.mouse_on_pad = None;
            }
            let (px, py) = ((x as f32 - l) / ppp, (y as f32 - t) / ppp);
            pad.locked().touch(MOUSE_FINGER, px, py, phase);
            self.redraw();
            return true;
        }
        if self.target.blocked || self.on_controls() {
            return false;
        }
        let found = self.target.tiles.iter().find_map(|t| {
            let p = t.pad.as_ref()?;
            let local = p.local(x, y)?;
            let pad = p.pad.locked();
            (pad.editing() && pad.takes(local.0, local.1)).then_some((p, local))
        });
        let Some((p, local)) = found else {
            return false;
        };
        let held = (p.pad.clone(), p.area, p.ppp);
        held.0
            .locked()
            .touch(MOUSE_FINGER, local.0, local.1, TouchPhase::Down);
        self.fingers.mouse_on_pad = Some(held);
        self.redraw();
        true
    }

    fn moved(&mut self) {
        if self.locked.is_some() {
            return;
        }
        let Some(tile) = self.tile() else { return };
        let (x, y) = tile.fraction(self.at.0, self.at.1);
        let (session, live) = (tile.session.clone(), tile.live);
        if live {
            session.pointer(x, y);
        } else {
            self.nudge(&session);
        }
        // Past the window's edge with the left button held on this picture:
        // is that a file being dragged out?
        let held = self
            .buttons
            .iter()
            .any(|(button, _, on)| *button == 1 && Arc::ptr_eq(on, &session));
        if live && self.drag_surface.is_some() {
            let outside = self
                .window
                .as_ref()
                .and_then(|(_, w)| w.upgrade())
                .is_some_and(|w| {
                    let size = w.inner_size();
                    let (x, y) = self.at;
                    x < 0.0 || y < 0.0 || x >= f64::from(size.width) || y >= f64::from(size.height)
                });
            self.drag.pointer(&session, held, outside);
        }
    }

    fn button(&mut self, button: u8, down: bool) {
        if !down {
            // Wherever the pointer is now: the host that saw it go down.
            let mut i = 0;
            while i < self.buttons.len() {
                if self.buttons[i].0 == button {
                    let (button, _, session) = self.buttons.swap_remove(i);
                    session.input(InputEvent::Button {
                        button,
                        down: false,
                    });
                } else {
                    i += 1;
                }
            }
            return;
        }
        let Some(tile) = self.tile() else { return };
        let (id, session, live) = (tile.id, tile.session.clone(), tile.live);
        let (x, y) = tile.fraction(self.at.0, self.at.1);
        self.asks.push(Ask::Pressed(id));
        if !live {
            return self.nudge(&session);
        }
        // Position first, so the click lands where it was made even if no
        // motion came before it. A locked mouse clicks where the pointer
        // already is.
        if self.locked.is_none() {
            session.pointer(x, y);
        }
        session.input(InputEvent::Button { button, down: true });
        self.buttons.push((button, id, session));
    }

    fn wheel(&mut self, dx: f32, dy: f32) {
        let Some(tile) = self.tile().filter(|t| t.live) else {
            return;
        };
        let session = tile.session.clone();
        // A trackpad's fine scroll comes in fractions of a notch, a Mac's
        // coasting included: what is too small for a 1/120th is carried.
        self.wheel_rest.0 += dx;
        self.wheel_rest.1 += dy;
        let (x, y) = (self.wheel_rest.0.trunc(), self.wheel_rest.1.trunc());
        self.wheel_rest = (self.wheel_rest.0 - x, self.wheel_rest.1 - y);
        if x != 0.0 || y != 0.0 {
            session.wheel(x as i32, y as i32);
        }
    }

    /// A finger on the window. One that lands on a picture goes through
    /// the gestures until it lifts; one that lands anywhere else is the
    /// app's own.
    fn touch(&mut self, touch: &winit::event::Touch, window: Option<&Window>) {
        use winit::event::TouchPhase as Phase;
        let (x, y) = (touch.location.x, touch.location.y);
        let phase = match touch.phase {
            Phase::Started => TouchPhase::Down,
            Phase::Moved => TouchPhase::Moved,
            Phase::Ended => TouchPhase::Up,
            Phase::Cancelled => TouchPhase::Canceled,
        };
        // A touch came: this device has a touchscreen, whatever its
        // system said, and the touch settings are offered from now on.
        if !touch_prefs().touchscreen {
            change_touch_prefs(|p| p.touchscreen = true);
        }
        // A finger on a touch controller is the controller's until it
        // lifts; none of it reaches the gestures or the app.
        if let Some(i) = self.fingers.on_pad.iter().position(|(f, _)| *f == touch.id) {
            let pad = self.fingers.on_pad[i].1.clone();
            if matches!(phase, TouchPhase::Up | TouchPhase::Canceled) {
                self.fingers.on_pad.swap_remove(i);
            }
            let area = self
                .target
                .tiles
                .iter()
                .filter_map(|t| t.pad.as_ref())
                .find(|p| Arc::ptr_eq(&p.pad, &pad))
                .map(|p| (p.area, p.ppp));
            if let Some(([l, t, _, _], ppp)) = area {
                let (px, py) = ((x as f32 - l) / ppp, (y as f32 - t) / ppp);
                pad.locked().touch(touch.id, px, py, phase);
            }
            self.redraw();
            return;
        }
        if phase == TouchPhase::Down
            && !self.target.blocked
            && !self.on_controls_at(x, y)
            && let Some((pad, local)) = self.target.tiles.iter().filter(|t| t.live).find_map(|t| {
                let p = t.pad.as_ref()?;
                let local = p.local(x, y)?;
                p.pad
                    .locked()
                    .takes(local.0, local.1)
                    .then(|| (p.pad.clone(), local))
            })
        {
            pad.locked().touch(touch.id, local.0, local.1, phase);
            self.fingers.on_pad.push((touch.id, pad));
            self.redraw();
            return;
        }
        if phase == TouchPhase::Down {
            if self.fingers.down.is_empty() {
                self.at = (x, y);
                let Some(tile) = self.tile().filter(|t| t.live) else {
                    return;
                };
                let (id, session, view) = (tile.id, tile.session.clone(), tile.view);
                self.asks.push(Ask::Pressed(id));
                self.fingers.tile = Some((id, session));
                self.fingers
                    .gestures
                    .set_surface(f64::from(view[2]), f64::from(view[3]));
                let scale = window.map_or(1.0, |w| w.scale_factor());
                let now = (scale, touch_prefs());
                if self.fingers.set_for != Some(now) {
                    self.fingers.set_for = Some(now);
                    let at = finger_ms();
                    let _ = self
                        .fingers
                        .gestures
                        .set_settings(now.1.gestures(scale, true), at);
                }
            }
            self.fingers.down.push(touch.id);
        } else if !self.fingers.down.contains(&touch.id) {
            return;
        }
        let at = finger_ms();
        let raw = RawTouch {
            id: touch.id,
            x,
            y,
            phase,
        };
        let output = self.fingers.gestures.touches(vec![raw], at);
        if matches!(phase, TouchPhase::Up | TouchPhase::Canceled) {
            self.fingers.down.retain(|d| *d != touch.id);
        }
        self.finger_actions(output);
    }

    /// What has come due for the gestures; when they next want waking.
    fn finger_tick(&mut self, now: Instant) -> Option<Instant> {
        if self.fingers.wake.is_some_and(|w| now >= w) {
            let at = finger_ms();
            let output = self.fingers.gestures.tick(at);
            self.finger_actions(output);
        }
        self.fingers.wake
    }

    /// Zoomed in, the picture follows a pointer steered toward the edge
    /// of tile `id`'s view: it is at `at` after moving `by`, in the
    /// window's physical pixels.
    fn follow(&mut self, id: u64, at: (f64, f64), by: (f64, f64)) {
        let Some(tile) = self.target.tiles.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let area = |[x, y, width, height]: [f32; 4]| pace_client::touch::ViewArea {
            x: x.into(),
            y: y.into(),
            width: width.into(),
            height: height.into(),
        };
        let pan = pace_client::touch::follow_pointer(
            area(tile.view),
            area(tile.rect),
            TouchPoint { x: at.0, y: at.1 },
            TouchPoint { x: by.0, y: by.1 },
        );
        if pan.x == 0.0 && pan.y == 0.0 {
            return;
        }
        // Moved here too, so another move before the next frame starts
        // from where the picture now is.
        tile.rect[0] += pan.x as f32;
        tile.rect[1] += pan.y as f32;
        self.asks.push(Ask::Zoom(id, Zoom::Pan(pan.x, pan.y)));
    }

    /// Does what the gestures said, to the picture the fingers are on.
    fn finger_actions(&mut self, output: pace_client::touch::TouchOutput) {
        self.fingers.wake = output
            .wake_after_ms
            .map(|ms| Instant::now() + Duration::from_millis(u64::from(ms)));
        let Some((id, session)) = self.fingers.tile.clone() else {
            return;
        };
        let wire = |button: Button| match button {
            Button::Left => 1,
            Button::Middle => 2,
            Button::Right => 3,
            Button::Back => 4,
            Button::Forward => 5,
        };
        let rect = self
            .target
            .tiles
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.rect);
        let to = |at: TouchPoint| {
            let [l, t, w, h] = rect.unwrap_or([0.0, 0.0, 1.0, 1.0]).map(f64::from);
            (
                ((at.x - l) / w.max(1.0)).clamp(0.0, 1.0),
                ((at.y - t) / h.max(1.0)).clamp(0.0, 1.0),
            )
        };
        for action in output.actions {
            match action {
                TouchAction::PointerTo { at } => {
                    let (x, y) = to(at);
                    session.pointer(x, y);
                }
                // A touchscreen used as a trackpad: the movement, in the
                // window's pixels, moves the pointer from where it is.
                TouchAction::PointerBy {
                    dx,
                    dy,
                    since_ms,
                    at_ms,
                } => {
                    let scale = self.fingers.set_for.map_or(1.0, |(s, _)| s).max(0.1);
                    // Where the picture is now: a pan for the last move
                    // may have moved it since this batch began.
                    let rect = self
                        .target
                        .tiles
                        .iter()
                        .find(|t| t.id == id)
                        .map(|t| t.rect);
                    let [l, t, w, h] = rect.unwrap_or([0.0, 0.0, 1.0, 1.0]).map(f64::from);
                    let p = session.trackpad_move(
                        dx / scale,
                        dy / scale,
                        w / scale,
                        h / scale,
                        since_ms,
                        at_ms,
                    );
                    self.follow(id, (l + p.x * w, t + p.y * h), (dx, dy));
                }
                TouchAction::Press { button } => {
                    let button = wire(button);
                    session.input(InputEvent::Button { button, down: true });
                    self.buttons.push((button, id, session.clone()));
                }
                TouchAction::Release { button } => self.button(wire(button), false),
                TouchAction::Click { button, at } => {
                    if let Some(at) = at {
                        let (x, y) = to(at);
                        session.pointer(x, y);
                    }
                    let button = wire(button);
                    session.input(InputEvent::Button { button, down: true });
                    session.input(InputEvent::Button {
                        button,
                        down: false,
                    });
                }
                TouchAction::Scroll { dx, dy } => session.wheel(dx, dy),
                TouchAction::Mark { at: Some(at) } => {
                    self.fingers
                        .marks
                        .push((at.x as f32, at.y as f32, Instant::now()));
                }
                TouchAction::Ring { at, progress } => {
                    self.fingers.ring = Some((at.x as f32, at.y as f32, progress as f32));
                }
                TouchAction::RingEnd => self.fingers.ring = None,
                // A pinch zooms this device's view of the picture, as on
                // a phone; the app moves the picture.
                TouchAction::ZoomBegin { at } => {
                    self.asks.push(Ask::Zoom(id, Zoom::Begin(at.x, at.y)));
                }
                TouchAction::Zoom { scale, at } => {
                    self.asks
                        .push(Ask::Zoom(id, Zoom::Pinch(scale, at.x, at.y)));
                }
                TouchAction::ZoomEnd => self.asks.push(Ask::Zoom(id, Zoom::End)),
                _ => {}
            }
        }
        if self.fingers.down.is_empty() && self.fingers.wake.is_none() {
            self.fingers.tile = None;
        }
    }

    /// Lets go of what the fingers hold: the window lost the focus, or the
    /// picture went away.
    fn drop_fingers(&mut self) {
        for (_, pad) in self.fingers.on_pad.drain(..) {
            pad.locked().release_all();
        }
        if let Some((pad, ..)) = self.fingers.mouse_on_pad.take() {
            pad.locked().release_all();
        }
        let _ = self.fingers.gestures.release_all();
        self.fingers.tile = None;
        self.fingers.down.clear();
        self.fingers.wake = None;
        self.fingers.ring = None;
    }
}

impl Taps {
    /// What the app showed in the frame just drawn. Keys held on a session
    /// that no longer has the keyboard, or whose link dropped, are let go
    /// (a dropped link's host let go of them itself).
    pub fn set_target(&self, target: Target) {
        let mut s = self.state.locked();
        let now = target.keys.as_ref().filter(|k| k.live).map(|k| k.id);
        if s.keys_of.as_ref().map(|(id, _)| *id) != now {
            match &target.keys {
                // Its link dropped: nothing to tell the host.
                Some(k) if !k.live && s.keys_of.as_ref().is_some_and(|(id, _)| *id == k.id) => {
                    s.keys.clear();
                    s.keys_of = None;
                }
                _ => s.release_keys(),
            }
        }
        // A picture that went away, or whose link dropped, holds no button.
        let gone = |id: u64| !target.tiles.iter().any(|t| t.id == id && t.live);
        if s.fingers.tile.as_ref().is_some_and(|(id, _)| gone(*id)) {
            s.drop_fingers();
        }
        if s.buttons.iter().any(|(_, id, _)| gone(*id)) {
            s.buttons.retain(|(_, id, _)| !gone(*id));
        }
        s.target = target;
    }

    /// Whether a session has the keyboard: the app's own widgets then see
    /// no key.
    pub fn keys_taken(&self) -> bool {
        self.state.locked().target.keys.is_some()
    }

    pub fn asks(&self) -> Vec<Ask> {
        std::mem::take(&mut self.state.locked().asks)
    }

    /// The pointer the window wears from now on.
    pub fn set_pointer(&self, pointer: Pointer) {
        self.state.locked().pointer = Some(pointer);
    }

    pub fn set_window(&self, window: Option<&Arc<Window>>) {
        #[cfg(target_os = "macos")]
        if let Some(window) = window {
            mac_touches::watch(window);
        }
        let mut s = self.state.locked();
        s.window = window.map(|w| (w.id(), Arc::downgrade(w)));
        s.drag_surface = window.and_then(|w| drag_surface(w));
    }

    /// A screen's session answered what is being dragged on its computer:
    /// takes the drag over when it is files, and says why not when it
    /// cannot tell. On the app's main thread, where a Mac's drag must start.
    pub fn dragged(
        &self,
        session: &Arc<Session>,
        host: &str,
        serial: u64,
        items: Vec<pace_client::DraggedItem>,
        why_not: Option<String>,
    ) {
        use pace_viewer::drag::{Answer, ESCAPE};
        let mut s = self.state.locked();
        let held = s
            .buttons
            .iter()
            .any(|(button, _, on)| *button == 1 && Arc::ptr_eq(on, session));
        match s.drag.answered(host, serial, items, why_not, held) {
            Answer::TakeOver { serial, items } => {
                // The computer's drag ends without a drop: Escape cancels
                // one on every desktop, and only then does the button come
                // up. The release of the real button finds nothing to do.
                session.input(InputEvent::Key {
                    usage: ESCAPE,
                    down: true,
                });
                session.input(InputEvent::Key {
                    usage: ESCAPE,
                    down: false,
                });
                s.buttons
                    .retain(|(button, _, on)| !(*button == 1 && Arc::ptr_eq(on, session)));
                session.input(InputEvent::Button {
                    button: 1,
                    down: false,
                });
                let Some(surface) = s.drag_surface.clone() else {
                    return;
                };
                if let Err(why) = s.drag.take_over(surface, session.clone(), serial, items) {
                    s.asks.push(Ask::Said(says(Moment::DragWontStart {
                        why: why.to_string(),
                    })));
                }
            }
            Answer::Say(line) => s.asks.push(Ask::Said(vec![line])),
            Answer::Nothing => {}
        }
    }

    /// How a drag out of a picture ended, in words, when one did.
    pub fn drag_ended(&self, host: &str) -> Option<Vec<String>> {
        use pace_viewer::drag::Ended;
        let host = host.to_owned();
        match self.state.locked().drag.poll()? {
            Ended::Delivered(what) => Some(says(Moment::DragArrived { host, what })),
            Ended::Failed(why) => Some(says(Moment::DragMissed { host, why })),
            Ended::Canceled => None,
        }
    }

    /// The app's window, while it is open.
    pub fn window(&self) -> Option<Arc<Window>> {
        let s = self.state.locked();
        s.window.as_ref().and_then(|(_, w)| w.upgrade())
    }

    /// What the touchscreen's gestures draw now, while the picture `id`
    /// has the fingers.
    pub fn touch_marks(&self, id: u64) -> Option<TouchMarks> {
        let mut s = self.state.locked();
        let now = Instant::now();
        s.fingers.marks.retain(|m| now - m.2 < MARK_TIME);
        if s.fingers.ring.is_none() && s.fingers.marks.is_empty() {
            return None;
        }
        if s.fingers.tile.as_ref().is_some_and(|(of, _)| *of != id) {
            return None;
        }
        Some(TouchMarks {
            ring: s.fingers.ring,
            marks: s
                .fingers
                .marks
                .iter()
                .map(|(x, y, at)| (*x, *y, (now - *at).as_secs_f32() / MARK_TIME.as_secs_f32()))
                .collect(),
        })
    }

    /// A key the system would have kept (`crate::grab`), sent to the
    /// session that has the keyboard.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn system_key(&self, usage: u16, down: bool) {
        let mut s = self.state.locked();
        let Some((id, session, live)) = s
            .target
            .keys
            .as_ref()
            .map(|k| (k.id, k.session.clone(), k.live))
        else {
            return;
        };
        s.send_key(id, &session, live, usage, down, false);
    }

    /// The session is closing: nothing of it is held anymore.
    pub fn forget(&self, id: u64) {
        let mut s = self.state.locked();
        if s.fingers.tile.as_ref().is_some_and(|(of, _)| *of == id) {
            s.drop_fingers();
        }
        if s.keys_of.as_ref().is_some_and(|(of, _)| *of == id) {
            s.release_keys();
        }
        s.buttons.retain(|(_, of, _)| *of != id);
        s.target.tiles.retain(|t| t.id != id);
        if s.target.keys.as_ref().is_some_and(|k| k.id == id) {
            s.target.keys = None;
        }
    }
}

/// The shortcut a key press makes, if any.
fn chord(code: KeyCode, mods: winit::keyboard::ModifiersState) -> Option<Chord> {
    if !(mods.control_key() && mods.alt_key()) {
        return None;
    }
    Some(match (mods.shift_key(), code) {
        (true, KeyCode::KeyQ) => Chord::Disconnect,
        (true, KeyCode::KeyN) => Chord::NextMonitor,
        (true, KeyCode::KeyS) => Chord::Sound,
        (true, KeyCode::KeyG) => Chord::Capture,
        (true, KeyCode::KeyR) => Chord::LockMouse,
        (true, KeyCode::KeyF) => Chord::FullScreen,
        (true, KeyCode::KeyB) => Chord::PopOut,
        (true, KeyCode::KeyA) => Chord::Layout,
        (true, KeyCode::KeyK) => Chord::Palette,
        (true, KeyCode::KeyM) => Chord::Bar,
        (true, KeyCode::PageUp) => Chord::PreviousTab,
        (true, KeyCode::PageDown) => Chord::NextTab,
        (false, KeyCode::End) => Chord::CtrlAltDel,
        _ => return None,
    })
}

/// A physical key as its USB HID usage, which is what the wire carries.
fn usage(code: KeyCode) -> Option<u16> {
    use KeyCode as K;
    let letters = [
        K::KeyA,
        K::KeyB,
        K::KeyC,
        K::KeyD,
        K::KeyE,
        K::KeyF,
        K::KeyG,
        K::KeyH,
        K::KeyI,
        K::KeyJ,
        K::KeyK,
        K::KeyL,
        K::KeyM,
        K::KeyN,
        K::KeyO,
        K::KeyP,
        K::KeyQ,
        K::KeyR,
        K::KeyS,
        K::KeyT,
        K::KeyU,
        K::KeyV,
        K::KeyW,
        K::KeyX,
        K::KeyY,
        K::KeyZ,
        K::Digit1,
        K::Digit2,
        K::Digit3,
        K::Digit4,
        K::Digit5,
        K::Digit6,
        K::Digit7,
        K::Digit8,
        K::Digit9,
        K::Digit0,
        K::Enter,
        K::Escape,
        K::Backspace,
        K::Tab,
        K::Space,
        K::Minus,
        K::Equal,
        K::BracketLeft,
        K::BracketRight,
        K::Backslash,
    ];
    if let Some(i) = letters.iter().position(|k| *k == code) {
        return Some(0x04 + i as u16);
    }
    let from_semicolon = [
        K::Semicolon,
        K::Quote,
        K::Backquote,
        K::Comma,
        K::Period,
        K::Slash,
        K::CapsLock,
        K::F1,
        K::F2,
        K::F3,
        K::F4,
        K::F5,
        K::F6,
        K::F7,
        K::F8,
        K::F9,
        K::F10,
        K::F11,
        K::F12,
        K::PrintScreen,
        K::ScrollLock,
        K::Pause,
        K::Insert,
        K::Home,
        K::PageUp,
        K::Delete,
        K::End,
        K::PageDown,
        K::ArrowRight,
        K::ArrowLeft,
        K::ArrowDown,
        K::ArrowUp,
        K::NumLock,
        K::NumpadDivide,
        K::NumpadMultiply,
        K::NumpadSubtract,
        K::NumpadAdd,
        K::NumpadEnter,
        K::Numpad1,
        K::Numpad2,
        K::Numpad3,
        K::Numpad4,
        K::Numpad5,
        K::Numpad6,
        K::Numpad7,
        K::Numpad8,
        K::Numpad9,
        K::Numpad0,
        K::NumpadDecimal,
        K::IntlBackslash,
        K::ContextMenu,
        K::Power,
        K::NumpadEqual,
        K::F13,
        K::F14,
        K::F15,
        K::F16,
        K::F17,
        K::F18,
        K::F19,
        K::F20,
        K::F21,
        K::F22,
        K::F23,
        K::F24,
    ];
    if let Some(i) = from_semicolon.iter().position(|k| *k == code) {
        return Some(0x33 + i as u16);
    }
    Some(match code {
        K::IntlRo => 0x87,
        K::KanaMode => 0x88,
        K::IntlYen => 0x89,
        K::Convert => 0x8A,
        K::NonConvert => 0x8B,
        K::Lang1 => 0x90,
        K::Lang2 => 0x91,
        K::ControlLeft => 0xE0,
        K::ShiftLeft => 0xE1,
        K::AltLeft => 0xE2,
        K::SuperLeft => 0xE3,
        K::ControlRight => 0xE4,
        K::ShiftRight => 0xE5,
        K::AltRight => 0xE6,
        K::SuperRight => 0xE7,
        K::AudioVolumeMute => 0x7F,
        K::AudioVolumeUp => 0x80,
        K::AudioVolumeDown => 0x81,
        K::MediaPlayPause => pace_protocol::input::media::PLAY_PAUSE,
        K::MediaStop => pace_protocol::input::media::STOP,
        K::MediaTrackPrevious => pace_protocol::input::media::PREVIOUS,
        K::MediaTrackNext => pace_protocol::input::media::NEXT,
        _ => return None,
    })
}

thread_local! {
    /// Tray icon handed across Wayland hide/show cycles on the main thread
    /// (`TrayIcon` is `!Send` and stays pinned to the main thread).
    static STASHED_TRAY: std::cell::RefCell<Option<crate::tray::Tray>> =
        const { std::cell::RefCell::new(None) };
}

/// Coordinates destroying and recreating the Wayland toplevel window when
/// hiding to and restoring from the system tray on Linux Wayland. On Wayland,
/// `Window::set_visible(false)` cannot unmap a live toplevel, and `eframe`'s
/// `EpiIntegration` holds a clone of `Arc<Window>` across `suspended()`. So on
/// Linux Wayland we exit `run_app_on_demand`, drop `eframe` completely so
/// `xdg_toplevel.destroy()` is sent to the compositor, keep the tray icon and
/// single-instance socket alive, and re-enter `run_app_on_demand` when the
/// user restores the window from the tray or a second launch.
pub struct WindowLifecycle {
    state: std::sync::atomic::AtomicU8,
    proxy: Mutex<Option<winit::event_loop::EventLoopProxy<eframe::UserEvent>>>,
    /// Active window sink for tray/single-instance events while visible.
    active: Mutex<
        Option<(
            std::sync::mpsc::Sender<crate::ops::Event>,
            eframe::egui::Context,
        )>,
    >,
    /// Wake channel used while the Wayland window is destroyed (hidden in tray).
    wake: Mutex<Option<std::sync::mpsc::Sender<crate::tray::Choice>>>,
    /// Choices arriving during the brief hide/restore transition when neither
    /// `active` nor `wake` is attached yet; flushed as soon as either attaches.
    queued: Mutex<Vec<crate::tray::Choice>>,
    /// Whether the single-instance loopback socket (`answer_again`) is running.
    listening: std::sync::atomic::AtomicBool,
}

impl Default for WindowLifecycle {
    fn default() -> Self {
        Self {
            state: std::sync::atomic::AtomicU8::new(Self::VISIBLE),
            proxy: Mutex::new(None),
            active: Mutex::new(None),
            wake: Mutex::new(None),
            queued: Mutex::new(Vec::new()),
            listening: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

impl WindowLifecycle {
    const VISIBLE: u8 = 0;
    const HIDE_REQUESTED: u8 = 1;
    const HIDDEN: u8 = 2;

    pub fn is_wayland() -> bool {
        cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
    }

    pub fn set_proxy(&self, proxy: winit::event_loop::EventLoopProxy<eframe::UserEvent>) {
        *self.proxy.locked() = Some(proxy);
    }

    pub fn set_active(
        &self,
        events: std::sync::mpsc::Sender<crate::ops::Event>,
        ctx: eframe::egui::Context,
    ) {
        self.state
            .store(Self::VISIBLE, std::sync::atomic::Ordering::SeqCst);
        let mut active = self.active.locked();
        let drained = std::mem::take(&mut *self.queued.locked());
        for choice in drained {
            let _ = events.send(crate::ops::Event::Tray(choice));
            ctx.request_repaint();
        }
        *active = Some((events, ctx));
    }

    #[cfg(target_os = "linux")]
    pub fn set_wake(&self, tx: Option<std::sync::mpsc::Sender<crate::tray::Choice>>) {
        let mut wake = self.wake.locked();
        if let Some(ref sender) = tx {
            let drained = std::mem::take(&mut *self.queued.locked());
            for choice in drained {
                let _ = sender.send(choice);
            }
        }
        *wake = tx;
    }

    #[cfg(target_os = "linux")]
    pub fn requeue(&self, choice: crate::tray::Choice) {
        self.queued.locked().push(choice);
    }

    pub fn stash_tray(&self, tray: Option<crate::tray::Tray>) {
        STASHED_TRAY.with(|slot| *slot.borrow_mut() = tray);
    }

    pub fn take_tray(&self) -> Option<crate::tray::Tray> {
        STASHED_TRAY.with(|slot| slot.borrow_mut().take())
    }

    pub fn claim_listener(&self) -> bool {
        !self
            .listening
            .swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    /// The window that is open, if any, draws again.
    pub fn look(&self) {
        if let Some((_, ctx)) = &*self.active.locked() {
            ctx.request_repaint();
        }
    }

    /// Delivers a tray or single-instance choice to the active window if open,
    /// to the Wayland hidden-in-tray wait loop while hidden, or buffers it
    /// across the brief transition between the two so no click is ever dropped.
    pub fn dispatch(&self, choice: crate::tray::Choice) {
        let active = self.active.locked();
        if let Some((events, ctx)) = active.as_ref() {
            let _ = events.send(crate::ops::Event::Tray(choice));
            ctx.request_repaint();
            return;
        }
        let wake = self.wake.locked();
        if let Some(tx) = wake.as_ref() {
            let _ = tx.send(choice);
            return;
        }
        self.queued.locked().push(choice);
    }

    pub fn request_hide(&self) {
        use std::sync::atomic::Ordering;
        if self
            .state
            .compare_exchange(
                Self::VISIBLE,
                Self::HIDE_REQUESTED,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_ok()
        {
            // Detach the outgoing App sink immediately so any tray click or
            // single-instance link arriving before `handle_lifecycle()` exits
            // the event loop is buffered in `queued` instead of dropped.
            *self.active.locked() = None;
            if let Some(proxy) = self.proxy.locked().as_ref() {
                let _ = proxy.send_event(eframe::UserEvent::RequestRepaint {
                    viewport_id: eframe::egui::ViewportId::ROOT,
                    when: Instant::now(),
                    cumulative_pass_nr: 0,
                });
            }
        }
    }

    #[cfg(target_os = "linux")]
    pub fn is_hidden(&self) -> bool {
        self.state.load(std::sync::atomic::Ordering::SeqCst) == Self::HIDDEN
    }
}

/// The event loop around eframe's: everything goes on to eframe, and what
/// a session takes goes to it first.
pub struct Tap<A> {
    pub app: A,
    pub taps: Arc<Taps>,
    /// Holds the keyboard for a tab with Capture Keys on.
    pub grab: crate::grab::KeyGrab,
    /// Coordinates Wayland close-to-tray suspend/resume.
    pub lifecycle: Arc<WindowLifecycle>,
    /// Holds back drawings that bring no new picture (`crate::pacing`).
    pub pacer: crate::pacing::Pacer,
}

impl<A> Tap<A> {
    /// Locks the mouse to the window for `lock`'s session, or lets it go.
    fn lock_mouse(&mut self, window: &Window, lock: Option<(u64, Arc<Session>)>) {
        use winit::window::CursorGrabMode as Mode;
        let mut s = self.taps.state.locked();
        if s.locked.as_ref().map(|(id, _)| *id) == lock.as_ref().map(|(id, _)| *id) {
            return;
        }
        if let Some((_, was)) = s.locked.take() {
            was.set_pointer_followed(false);
            let _ = window.set_cursor_grab(Mode::None);
            window.set_cursor_visible(true);
            if s.warp.take().is_some() {
                // Back where it was when it was locked.
                let (x, y) = s.at;
                let _ = window.set_cursor_position(winit::dpi::PhysicalPosition::new(x, y));
            }
        }
        let Some((id, session)) = lock else { return };
        // Locked where the system can. Where it can only keep the pointer
        // inside the window, the pointer is put back at the middle after
        // each move, and how far it strayed is the motion.
        if window.set_cursor_grab(Mode::Locked).is_err() {
            if let Err(e) = window.set_cursor_grab(Mode::Confined) {
                tracing::info!("the mouse cannot be locked: {e}");
                s.asks.push(Ask::Said(says(Moment::MouseNotLocked {
                    why: "this desktop wouldn't lock it to the window".into(),
                })));
                return;
            }
            let size = window.inner_size();
            let middle = (f64::from(size.width / 2), f64::from(size.height / 2));
            let _ =
                window.set_cursor_position(winit::dpi::PhysicalPosition::new(middle.0, middle.1));
            s.warp = Some(middle);
        }
        window.set_cursor_visible(false);
        session.set_pointer_followed(true);
        s.locked = Some((id, session));
    }
}

/// The app's window as a drag out of a picture starts from it.
fn drag_surface(window: &Window) -> Option<pace_viewer::drag::Surface> {
    use pace_viewer::drag::Surface;
    use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawWindowHandle};
    let display = window.display_handle().ok()?;
    let handle = window.window_handle().ok()?;
    let _ = &display;
    match handle.as_raw() {
        #[cfg(target_os = "linux")]
        RawWindowHandle::Xlib(w) => Some(Surface::X11 {
            window: w.window as u32,
        }),
        #[cfg(target_os = "linux")]
        RawWindowHandle::Xcb(w) => Some(Surface::X11 {
            window: w.window.get(),
        }),
        #[cfg(target_os = "linux")]
        RawWindowHandle::Wayland(w) => {
            use winit::raw_window_handle::RawDisplayHandle;
            let RawDisplayHandle::Wayland(d) = display.as_raw() else {
                return None;
            };
            // SAFETY: winit's display and surface, alive with the window;
            // its connection outlives every drag of this process.
            unsafe {
                pace_viewer::drag::WaylandDrags::start(
                    d.display.as_ptr().cast(),
                    w.surface.as_ptr().cast(),
                )
            }
            .map(Surface::Wayland)
        }
        #[cfg(windows)]
        RawWindowHandle::Win32(w) => Some(Surface::Windows {
            window: w.hwnd.get(),
        }),
        #[cfg(target_os = "macos")]
        RawWindowHandle::AppKit(w) => Some(Surface::Mac {
            view: w.ns_view.as_ptr() as usize,
        }),
        _ => None,
    }
}

impl<A: ApplicationHandler<eframe::UserEvent>> Tap<A> {
    /// On Linux Wayland, exits `run_app_on_demand` when close-to-tray is
    /// requested so `main` drops `eframe` (destroying `xdg_toplevel`) while
    /// keeping the tray icon and single-instance listener alive.
    fn handle_lifecycle(&mut self, event_loop: &ActiveEventLoop) -> bool {
        use std::sync::atomic::Ordering;
        match self.lifecycle.state.load(Ordering::SeqCst) {
            WindowLifecycle::HIDE_REQUESTED => {
                self.lifecycle
                    .state
                    .store(WindowLifecycle::HIDDEN, Ordering::SeqCst);
                *self.lifecycle.active.locked() = None;
                self.taps.set_window(None);
                event_loop.exit();
                true
            }
            WindowLifecycle::HIDDEN => true,
            _ => false,
        }
    }
}

impl<A: ApplicationHandler<eframe::UserEvent>> ApplicationHandler<eframe::UserEvent> for Tap<A> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.app.resumed(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let drawing = matches!(event, WindowEvent::RedrawRequested);
        if drawing
            && let Some(window) = self.taps.window().filter(|w| w.id() == id)
            && self.pacer.hold(&window, Instant::now())
        {
            return;
        }
        {
            let mut s = self.taps.state.locked();
            // Only the app's own window shows sessions.
            let ours = s.window.as_ref().is_some_and(|(ours, _)| *ours == id);
            match &event {
                _ if !ours => {}
                WindowEvent::ModifiersChanged(mods) => s.mods = mods.state(),
                WindowEvent::KeyboardInput {
                    event: key,
                    is_synthetic: false,
                    ..
                } => {
                    if let PhysicalKey::Code(code) = key.physical_key {
                        s.key(code, key.state == ElementState::Pressed, key.repeat);
                    }
                }
                // The pretend mouse some systems make from a finger on a
                // picture: the finger is already going through the gestures.
                WindowEvent::CursorMoved { .. } | WindowEvent::MouseInput { .. }
                    if !s.fingers.down.is_empty() || !s.fingers.on_pad.is_empty() => {}
                WindowEvent::Touch(touch) => {
                    let window = s.window.as_ref().and_then(|(_, w)| w.upgrade());
                    s.touch(touch, window.as_deref());
                }
                WindowEvent::CursorMoved { position, .. } if s.fingers.mouse_on_pad.is_some() => {
                    s.at = (position.x, position.y);
                    s.mouse_on_pad(TouchPhase::Moved);
                }
                WindowEvent::MouseInput {
                    state,
                    button: MouseButton::Left,
                    ..
                } if s.locked.is_none()
                    && s.mouse_on_pad(if *state == ElementState::Pressed {
                        TouchPhase::Down
                    } else {
                        TouchPhase::Up
                    }) => {}
                WindowEvent::CursorMoved { position, .. } => {
                    if let Some((cx, cy)) = s.warp {
                        // Locked by putting it back: how far it strayed.
                        let (dx, dy) = (position.x - cx, position.y - cy);
                        if dx != 0.0 || dy != 0.0 {
                            if let Some((_, session)) = &s.locked {
                                session.pointer_motion(dx, dy);
                            }
                            if let Some(window) = s.window.as_ref().and_then(|(_, w)| w.upgrade()) {
                                let _ = window
                                    .set_cursor_position(winit::dpi::PhysicalPosition::new(cx, cy));
                            }
                        }
                    } else {
                        s.at = (position.x, position.y);
                        s.moved();
                    }
                }
                WindowEvent::MouseInput { state, button, .. } => {
                    let button = match button {
                        MouseButton::Left => Some(1),
                        MouseButton::Middle => Some(2),
                        MouseButton::Right => Some(3),
                        MouseButton::Back => Some(4),
                        MouseButton::Forward => Some(5),
                        MouseButton::Other(_) => None,
                    };
                    if let Some(button) = button {
                        s.button(button, *state == ElementState::Pressed);
                    }
                }
                // A trackpad's pinch over a picture zooms this device's
                // view of it, around the pointer.
                WindowEvent::PinchGesture { delta, .. } => {
                    if let Some(id) = s.tile().map(|t| t.id) {
                        let (x, y) = s.at;
                        s.asks.push(Ask::Zoom(id, Zoom::By(1.0 + delta, x, y)));
                    }
                }
                WindowEvent::MouseWheel { delta, .. } => match *delta {
                    // In 1/120ths of a notch. winit's x is the way the
                    // content moves; the wire's, the way the view does.
                    MouseScrollDelta::LineDelta(x, y) => s.wheel(-x * 120.0, y * 120.0),
                    // A touchpad's pixels: about forty to a notch. A Mac's
                    // are ten points to a notch at any display scale, as
                    // the desktop viewer reads them.
                    MouseScrollDelta::PixelDelta(p) => {
                        #[cfg(target_os = "macos")]
                        let per_pixel = 12.0
                            / s.window
                                .as_ref()
                                .and_then(|(_, w)| w.upgrade())
                                .map_or(1.0, |w| w.scale_factor() as f32);
                        #[cfg(not(target_os = "macos"))]
                        let per_pixel = 3.0;
                        s.wheel(-p.x as f32 * per_pixel, p.y as f32 * per_pixel);
                    }
                },
                // The viewer's window may have changed the touch settings.
                WindowEvent::Focused(true) => reload_touch_prefs(),
                // Keys held as focus leaves would never see their key-up
                // here.
                WindowEvent::Focused(false) => {
                    s.drop_fingers();
                    s.release_keys();
                    s.release_buttons();
                    s.mods = Default::default();
                }
                _ => {}
            }
        }
        let pictures = self.pacer.before_drawing();
        self.app.window_event(event_loop, id, event);
        if drawing {
            self.pacer.drew(pictures);
        }
        // Whatever the window drew is presented by now.
        crate::screen::presented();
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: winit::event::StartCause) {
        self.app.new_events(event_loop, cause);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: eframe::UserEvent) {
        if self.handle_lifecycle(event_loop) {
            return;
        }
        self.app.user_event(event_loop, event);
        crate::screen::presented();
    }

    fn device_event(&mut self, event_loop: &ActiveEventLoop, id: DeviceId, event: DeviceEvent) {
        // A locked mouse moves by its raw motion: there is no position.
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event {
            let session = {
                let s = self.taps.state.locked();
                s.locked
                    .as_ref()
                    .filter(|_| s.warp.is_none())
                    .map(|(_, session)| session.clone())
            };
            if let Some(session) = session {
                session.pointer_motion(dx, dy);
            }
        }
        self.app.device_event(event_loop, id, event);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.handle_lifecycle(event_loop) {
            return;
        }
        // A Mac's touches, which reach only a recognizer of the window's
        // view: as winit's own touch events, to the pictures and to egui.
        #[cfg(target_os = "macos")]
        {
            let window = {
                let s = self.taps.state.locked();
                s.window.as_ref().and_then(|(_, w)| w.upgrade())
            };
            if let Some(window) = window {
                for touch in mac_touches::take(&window) {
                    self.window_event(event_loop, window.id(), WindowEvent::Touch(touch));
                }
            }
        }
        self.app.about_to_wait(event_loop);
        crate::screen::presented();
        // App::logic may have just requested hiding to tray on Wayland.
        if self.handle_lifecycle(event_loop) {
            return;
        }
        // The pointer's shape, which only the event loop can make, and what
        // the touchscreen's gestures have come due for.
        let (pointer, window, wake, keys, lock) = {
            let mut s = self.taps.state.locked();
            let window = s.window.as_ref().and_then(|(_, window)| window.upgrade());
            let wake = s.finger_tick(Instant::now());
            let keys = s.target.keys.as_ref().is_some_and(|k| k.capture && k.live);
            let lock = s
                .target
                .keys
                .as_ref()
                .filter(|k| k.mouse_locked && k.live)
                .map(|k| (k.id, k.session.clone()));
            (s.pointer.take(), window, wake, keys, lock)
        };
        if let Some(window) = &window {
            if let Some(said) = self.grab.set(window, &self.taps, keys) {
                self.taps.state.locked().asks.push(Ask::Said(vec![said]));
            }
            self.lock_mouse(window, lock);
            if self.pacer.wake(event_loop, window) {
                self.window_event(event_loop, window.id(), WindowEvent::RedrawRequested);
            }
        }
        // The loop sleeps no longer than the gestures can wait.
        if let Some(wake) = wake {
            match event_loop.control_flow() {
                ControlFlow::Poll => {}
                ControlFlow::WaitUntil(at) if at <= wake => {}
                _ => event_loop.set_control_flow(ControlFlow::WaitUntil(wake)),
            }
        }
        if let (Some(pointer), Some(window)) = (pointer, window) {
            match pointer {
                Pointer::Own => window.set_cursor(winit::window::CursorIcon::Default),
                Pointer::Remote(image) => {
                    match CustomCursor::from_rgba(
                        image.rgba,
                        image.width,
                        image.height,
                        image.hot_x,
                        image.hot_y,
                    ) {
                        Ok(source) => window.set_cursor(event_loop.create_custom_cursor(source)),
                        Err(e) => tracing::debug!("could not use the remote pointer: {e}"),
                    }
                }
            }
        }
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        self.app.suspended(event_loop);
    }

    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        self.app.exiting(event_loop);
    }

    fn memory_warning(&mut self, event_loop: &ActiveEventLoop) {
        self.app.memory_warning(event_loop);
    }
}

/// A Mac's touches (`pace_viewer::mac_touch`), kept until the event loop
/// takes them as winit's own touch events.
#[cfg(target_os = "macos")]
mod mac_touches {
    use pace_client::touch::TouchPhase;
    use pace_network::lock::Locked;
    use pace_viewer::mac_touch::{self, MacTouch};
    use std::sync::{Arc, Mutex};
    use winit::{
        event::{DeviceId, Touch, TouchPhase as Phase},
        raw_window_handle::{HasWindowHandle, RawWindowHandle},
        window::Window,
    };

    static WAITING: Mutex<Vec<MacTouch>> = Mutex::new(Vec::new());

    fn sink(_view: usize, touches: &[MacTouch]) {
        WAITING.locked().extend_from_slice(touches);
    }

    /// Watches the window's view for touches.
    pub fn watch(window: &Arc<Window>) {
        let Ok(handle) = window.window_handle() else {
            return;
        };
        if let RawWindowHandle::AppKit(h) = handle.as_raw() {
            // SAFETY: winit's view, alive with the window, on the main
            // thread, where the app's window is set up.
            unsafe { mac_touch::watch(h.ns_view.as_ptr(), sink) };
        }
    }

    /// The touches waiting, in the window's physical pixels.
    pub fn take(window: &Window) -> Vec<Touch> {
        let scale = window.scale_factor();
        std::mem::take(&mut *WAITING.locked())
            .into_iter()
            .map(|t| Touch {
                device_id: DeviceId::dummy(),
                phase: match t.phase {
                    TouchPhase::Down => Phase::Started,
                    TouchPhase::Moved => Phase::Moved,
                    TouchPhase::Up => Phase::Ended,
                    TouchPhase::Canceled => Phase::Cancelled,
                },
                location: winit::dpi::PhysicalPosition::new(t.x * scale, t.y * scale),
                force: None,
                id: t.id,
            })
            .collect()
    }
}
