//! A touchscreen on the picture: the recognizer every device shares
//! (`pace_client::touch`), fed from SDL's finger events, and what it draws.
//! Touches land where they are (direct mode), as they do on a tablet, or
//! steer the pointer as a trackpad does, as the person chose
//! (`pace_viewer::touch_prefs`, shared with the app). The touch
//! controller, when shown, takes the fingers that land on it first
//! (`pace_viewer::touch_pad_view`).

use crate::overlay::{Painter, Rect};
use pace_client::{
    Session,
    touch::{RawTouch, TouchAction, TouchGestures, TouchOutput, TouchPhase},
};
use pace_viewer::{
    touch_pad_view::{BarButton, DeskPad, MOUSE_FINGER, PadShape},
    touch_prefs::TouchPrefs,
};
use sdl3::{event::Event, sys::everything as sys};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

/// How long the mark where a click landed stays.
const MARK: Duration = Duration::from_millis(pace_brand::motion::ENTER as u64);
/// The ring around a held touch, and the mark, in window units.
const RING_RADIUS: f32 = 34.0;
const MARK_RADIUS: f32 = 20.0;
/// How often the marks are drawn while they move.
const FRAME: Duration = Duration::from_millis(16);

pub struct Touchscreen {
    gestures: Arc<TouchGestures>,
    wake: Option<Instant>,
    /// The fingers this owns: those that landed on the picture.
    down: Vec<u64>,
    /// In output pixels: where, and how full.
    ring: Option<(f32, f32, f32)>,
    marks: Vec<(f32, f32, Instant)>,
    drawn: Instant,
    /// The viewer's data folder, where the touch settings and the touch
    /// controller's layouts are kept.
    data_dir: Option<PathBuf>,
    prefs: TouchPrefs,
    /// The window's units to a point, as the gestures were last set.
    units_per_point: f32,
    /// The touch controller, while it is shown, and the fingers (or the
    /// mouse, editing its layout) it holds.
    pad: Option<DeskPad>,
    on_pad: Vec<u64>,
}

/// A finger's change, from an SDL event: its id, where in the window (0 to
/// 1), and what happened.
pub fn finger(event: &Event) -> Option<(u64, f32, f32, TouchPhase)> {
    match *event {
        Event::FingerDown {
            finger_id, x, y, ..
        } => Some((finger_id, x, y, TouchPhase::Down)),
        Event::FingerMotion {
            finger_id, x, y, ..
        } => Some((finger_id, x, y, TouchPhase::Moved)),
        Event::FingerUp {
            finger_id, x, y, ..
        } => Some((finger_id, x, y, TouchPhase::Up)),
        Event::FingerCanceled {
            finger_id, x, y, ..
        } => Some((finger_id, x, y, TouchPhase::Canceled)),
        _ => None,
    }
}

/// When a finger's change happened, in milliseconds on SDL's clock
/// (`sdl3::timer::ticks`): the event's own time, which a finger's speed is
/// read by, not when the window got round to it.
pub fn finger_time(event: &Event) -> Option<f64> {
    match *event {
        Event::FingerDown { timestamp, .. }
        | Event::FingerMotion { timestamp, .. }
        | Event::FingerUp { timestamp, .. }
        | Event::FingerCanceled { timestamp, .. } => Some(timestamp as f64 / 1e6),
        _ => None,
    }
}

/// Whether a mouse event is the one the system made up from a finger.
pub fn made_from_touch(event: &Event) -> bool {
    let which = match event {
        Event::MouseMotion { which, .. }
        | Event::MouseButtonDown { which, .. }
        | Event::MouseButtonUp { which, .. }
        | Event::MouseWheel { which, .. } => *which,
        _ => return false,
    };
    which == sys::SDL_TOUCH_MOUSEID.0
}

impl Touchscreen {
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        let prefs = data_dir
            .as_deref()
            .map(TouchPrefs::load)
            .unwrap_or_default();
        Self {
            gestures: TouchGestures::new(prefs.gestures(1.0, false)),
            wake: None,
            down: Vec::with_capacity(5),
            ring: None,
            marks: Vec::new(),
            drawn: Instant::now(),
            data_dir,
            prefs,
            units_per_point: 1.0,
            pad: None,
            on_pad: Vec::new(),
        }
    }

    /// This device has a touchscreen: the touch rows are offered.
    pub fn present(&self) -> bool {
        self.prefs.has_touchscreen()
    }

    /// The touchscreen steers the pointer as a trackpad.
    pub fn trackpad(&self) -> bool {
        self.prefs.trackpad
    }

    /// The touch controller is shown.
    pub fn pad_shown(&self) -> bool {
        self.pad.is_some()
    }

    /// Reads the settings again: the app may have changed them.
    pub fn reload(&mut self) {
        if let Some(dir) = &self.data_dir {
            let now = TouchPrefs::load(dir);
            if now != self.prefs {
                self.prefs = now;
                self.apply();
            }
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut TouchPrefs)) {
        self.prefs = match &self.data_dir {
            Some(dir) => TouchPrefs::change(dir, change),
            None => {
                let mut prefs = self.prefs;
                change(&mut prefs);
                prefs
            }
        };
        self.apply();
    }

    fn apply(&self) {
        let _ = self.gestures.set_settings(
            self.prefs
                .gestures(f64::from(self.units_per_point.max(0.5)), false),
            Self::now_ms(),
        );
    }

    /// Trackpad, or touching where it lands; returns what to say.
    pub fn toggle_trackpad(&mut self) -> Vec<String> {
        self.reset();
        self.change(|p| p.trackpad = !p.trackpad);
        pace_client::says(pace_client::Moment::TouchMode {
            trackpad: self.prefs.trackpad,
        })
    }

    /// Shows the touch controller on `session`'s computer, or takes it
    /// away. The notice to show when `host`, the computer, takes none.
    pub fn set_pad(&mut self, on: bool, session: &Arc<Session>, host: &str) -> Option<Vec<String>> {
        self.on_pad.clear();
        if !on {
            self.pad = None;
            return None;
        }
        let dir = self.data_dir.clone().unwrap_or_else(std::env::temp_dir);
        match DeskPad::show(session, &dir, host) {
            Ok(pad) => {
                self.pad = Some(pad);
                None
            }
            Err(lines) => Some(lines),
        }
    }

    pub fn edit_layout(&mut self) {
        if let Some(pad) = &mut self.pad {
            self.on_pad.clear();
            pad.begin_edit();
        }
    }

    /// A finger on the touch controller, or on its edit bar: true when it
    /// was the controller's, and goes no further. `takes` says the window
    /// takes new fingers now.
    pub fn pad_feed(
        &mut self,
        (id, x, y, phase): (u64, f32, f32, TouchPhase),
        window: (u32, u32),
        takes: bool,
    ) -> bool {
        let Some(pad) = &mut self.pad else {
            return false;
        };
        let (x, y) = (x * window.0 as f32, y * window.1 as f32);
        if pad.bar_input(id, x, y, phase) {
            return true;
        }
        if let Some(i) = self.on_pad.iter().position(|f| *f == id) {
            if matches!(phase, TouchPhase::Up | TouchPhase::Canceled) {
                self.on_pad.swap_remove(i);
            }
            pad.touch(id, x, y, phase);
            return true;
        }
        if phase == TouchPhase::Down && takes && pad.takes(x, y) {
            self.on_pad.push(id);
            pad.touch(id, x, y, phase);
            return true;
        }
        false
    }

    /// The mouse while the controller's layout is edited: it picks and
    /// moves controls as a finger does, and presses the edit bar's
    /// buttons. True when it was the controller's.
    pub fn pad_mouse(&mut self, event: &Event) -> bool {
        let Some(pad) = &mut self.pad else {
            return false;
        };
        if !pad.editing() && !self.on_pad.contains(&MOUSE_FINGER) {
            return false;
        }
        let (x, y, phase) = match *event {
            Event::MouseButtonDown {
                mouse_btn: sdl3::mouse::MouseButton::Left,
                x,
                y,
                ..
            } => (x, y, TouchPhase::Down),
            Event::MouseButtonUp {
                mouse_btn: sdl3::mouse::MouseButton::Left,
                x,
                y,
                ..
            } => (x, y, TouchPhase::Up),
            Event::MouseMotion { x, y, .. } if self.on_pad.contains(&MOUSE_FINGER) => {
                (x, y, TouchPhase::Moved)
            }
            _ => return false,
        };
        if pad.bar_input(MOUSE_FINGER, x, y, phase) {
            return true;
        }
        if let Some(i) = self.on_pad.iter().position(|f| *f == MOUSE_FINGER) {
            if phase == TouchPhase::Up {
                self.on_pad.swap_remove(i);
            }
            pad.touch(MOUSE_FINGER, x, y, phase);
            return true;
        }
        if phase == TouchPhase::Down && pad.takes(x, y) {
            self.on_pad.push(MOUSE_FINGER);
            pad.touch(MOUSE_FINGER, x, y, phase);
            return true;
        }
        false
    }

    /// The window's units, from its top left, are the pad's: it is laid
    /// out over the whole window.
    pub fn draw_pad(&mut self, p: &mut Painter, window: (u32, u32), density: f32) {
        let Some(pad) = &mut self.pad else { return };
        pad.set_surface(window.0 as f32, window.1 as f32);
        let k = density.max(0.01);
        let r = |rect: [f32; 4]| Rect {
            x: rect[0] * k,
            y: rect[1] * k,
            w: rect[2] * k,
            h: rect[3] * k,
        };
        for shape in pad.shapes() {
            match shape {
                PadShape::Backdrop { alpha } => p.fill(
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        w: window.0 as f32 * k,
                        h: window.1 as f32 * k,
                    },
                    [0, 0, 0, alpha],
                ),
                PadShape::Round {
                    rect,
                    radius,
                    fill,
                    line,
                } => {
                    let at = r(rect);
                    p.round_rect(at, radius * k, fill);
                    if line[3] > 0 {
                        p.round_border(at, radius * k, pace_viewer::touch_pad_view::LINE * k, line);
                    }
                }
                PadShape::Line {
                    points,
                    width,
                    color,
                } => {
                    // Closed: back to the first point.
                    let points: Vec<(f32, f32)> = points
                        .iter()
                        .chain(points.first())
                        .map(|(x, y)| (x * k, y * k))
                        .collect();
                    thick_line(p.renderer, &points, width * k, color);
                }
                PadShape::Label {
                    center,
                    text,
                    size,
                    color,
                } => {
                    let size = size * k / p.scale.max(0.01);
                    let style = crate::kit::Style {
                        size,
                        line: size * 1.25,
                        face: crate::text::Face::SemiBold,
                    };
                    let w = p.width_of(&text, style);
                    let h = p.line_of(style);
                    p.say(
                        &text,
                        style,
                        center.0 * k - w / 2.0,
                        center.1 * k - h / 2.0,
                        color,
                    );
                }
            }
        }
        if !pad.bar_shown() {
            pad.bar_drawn(None, Vec::new());
            return;
        }
        // The edit bar: the hint over Reset Layout, Smaller, Larger and
        // Done, on the kit's floating surface, where the controls leave
        // it room.
        let px = |v: f32| (v * p.scale).round();
        let (pad_in, gap) = (px(pace_brand::space::S2), px(pace_brand::space::S1));
        let hint = pad.hint();
        let hint_w = p.width_of(hint, crate::kit::SMALL);
        let hint_h = p.line_of(crate::kit::SMALL);
        let button_h = px(pace_brand::COMFORTABLE.control);
        let widths: Vec<f32> = BarButton::ALL
            .iter()
            .map(|b| p.button_width(b.label(), None))
            .collect();
        let row_w = widths.iter().sum::<f32>() + gap * (widths.len() - 1) as f32;
        let (w, h) = (
            row_w.max(hint_w) + pad_in * 2.0,
            pad_in * 2.0 + hint_h + gap * 2.0 + button_h,
        );
        let (bx, by) = pad.bar_place(w / k, h / k, pace_brand::space::S2 * p.scale / k);
        let (bx, by) = (bx * k, by * k);
        let radius = px(pace_brand::radius::CARD);
        p.float(Rect { x: bx, y: by, w, h }, radius, crate::kit::color::BAR);
        p.say(
            hint,
            crate::kit::SMALL,
            bx + (w - hint_w) / 2.0,
            by + pad_in,
            crate::kit::color::MUTED,
        );
        let mut x = bx + (w - row_w) / 2.0;
        let y = by + pad_in + hint_h + gap * 2.0;
        let pressed = pad.pressed();
        let mut buttons = Vec::with_capacity(4);
        for (button, bw) in BarButton::ALL.iter().zip(&widths) {
            let kind = match button {
                BarButton::Done => crate::kit::Kind::Primary,
                BarButton::Reset => crate::kit::Kind::Quiet,
                _ => crate::kit::Kind::Secondary,
            };
            let on = pad.enabled(*button);
            let drawn = p.with(if on { 1.0 } else { 0.4 }, 0.0, |p| {
                p.button(
                    button.label(),
                    kind,
                    x,
                    y,
                    pressed == Some(*button),
                    false,
                    None,
                )
            });
            buttons.push((
                *button,
                [drawn.x / k, drawn.y / k, drawn.w / k, drawn.h / k],
            ));
            x += bw + gap;
        }
        pad.bar_drawn(Some([bx / k, by / k, w / k, h / k]), buttons);
    }

    /// Whether the pad has something on its way, to be drawn again soon.
    pub fn pad_moving(&self) -> bool {
        self.pad.as_ref().is_some_and(DeskPad::moving)
    }

    /// The gestures' clock: SDL's, which its events' times are on, and
    /// the frame times the pointer is drawn at (`Session::pointer_drawn`).
    pub fn now_ms() -> f64 {
        sdl3::timer::ticks() as f64
    }

    /// Whether any finger is on the picture, or on the touch controller.
    pub fn touching(&self) -> bool {
        !self.down.is_empty() || !self.on_pad.is_empty()
    }

    /// The window's size in its own units, and how many of them make a
    /// point (a 160th of an inch), as they change.
    pub fn set_window(&mut self, size: (u32, u32), units_per_point: f32) {
        self.gestures
            .set_surface(f64::from(size.0), f64::from(size.1));
        self.units_per_point = units_per_point;
        self.apply();
    }

    /// The window's units to a point, as last set.
    pub fn units_per_point(&self) -> f32 {
        self.units_per_point
    }

    /// A finger's change, at `time` (`finger_time`). `takes` says the
    /// picture takes new fingers now; one that landed elsewhere (on the
    /// bar) stays the mouse's.
    pub fn feed(
        &mut self,
        (id, x, y, phase): (u64, f32, f32, TouchPhase),
        time: Option<f64>,
        window: (u32, u32),
        takes: bool,
    ) -> Option<TouchOutput> {
        // A touch came: this device has a touchscreen, whatever its
        // system said, and the touch rows are offered from now on.
        if !self.prefs.touchscreen {
            self.change(|p| p.touchscreen = true);
        }
        match phase {
            TouchPhase::Down if !takes => return None,
            TouchPhase::Down => self.down.push(id),
            _ if !self.down.contains(&id) => return None,
            TouchPhase::Up | TouchPhase::Canceled => self.down.retain(|d| *d != id),
            _ => {}
        }
        let raw = RawTouch {
            id,
            x: f64::from(x) * f64::from(window.0),
            y: f64::from(y) * f64::from(window.1),
            phase,
        };
        let at = time.unwrap_or_else(Self::now_ms);
        let output = self.gestures.touches(vec![raw], at);
        self.woken(&output);
        Some(output)
    }

    /// What has come due, if anything.
    pub fn tick(&mut self, now: Instant) -> Option<TouchOutput> {
        if self.wake.is_none_or(|w| now < w) {
            return None;
        }
        let output = self.gestures.tick(Self::now_ms());
        self.woken(&output);
        Some(output)
    }

    fn woken(&mut self, output: &TouchOutput) {
        self.wake = output
            .wake_after_ms
            .map(|ms| Instant::now() + Duration::from_millis(u64::from(ms)));
    }

    /// Lets go of what is under way. The caller releases what the host
    /// holds, so what this would have said goes unsaid.
    pub fn reset(&mut self) {
        if let Some(pad) = &mut self.pad {
            pad.release_all();
        }
        self.on_pad.clear();
        let _ = self.gestures.release_all();
        self.down.clear();
        self.wake = None;
        self.ring = None;
    }

    /// What the recognizer says to draw, in the window's units.
    pub fn draws(&mut self, action: &TouchAction, density: (f32, f32)) {
        match action {
            TouchAction::Mark { at: Some(at) } => self.marks.push((
                at.x as f32 * density.0,
                at.y as f32 * density.1,
                Instant::now(),
            )),
            TouchAction::Ring { at, progress } => {
                self.ring = Some((
                    at.x as f32 * density.0,
                    at.y as f32 * density.1,
                    *progress as f32,
                ));
            }
            TouchAction::RingEnd => self.ring = None,
            _ => {}
        }
    }

    /// When this next has something to do: a gesture coming due, or
    /// something drawn to move on.
    pub fn next_due(&self) -> Option<Instant> {
        let drawing = (self.ring.is_some() || !self.marks.is_empty()).then(|| self.drawn + FRAME);
        match (self.wake, drawing) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Whether something drawn is moving and it is time to draw it again.
    pub fn wants_frame(&mut self, now: Instant) -> bool {
        self.marks.retain(|m| now - m.2 < MARK);
        if (self.ring.is_some() || !self.marks.is_empty()) && now - self.drawn >= FRAME {
            self.drawn = now;
            return true;
        }
        false
    }

    pub fn draw(&self, renderer: *mut sys::SDL_Renderer, scale: f32) {
        let now = Instant::now();
        for (x, y, at) in &self.marks {
            // There at once and fading on the kit's curve; nothing grows.
            let t = (now - *at).as_secs_f32() / MARK.as_secs_f32();
            let alpha = ((1.0 - pace_brand::motion::ease(t)) * 200.0) as u8;
            let radius = MARK_RADIUS * scale;
            circle(renderer, (*x, *y), radius, 1.0, [255, 255, 255, alpha]);
        }
        if let Some((x, y, progress)) = self.ring {
            let radius = RING_RADIUS * scale;
            circle(renderer, (x, y), radius + scale, progress, [0, 0, 0, 150]);
            circle(renderer, (x, y), radius, progress, [255, 255, 255, 255]);
        }
    }
}

/// A line through `points`, `width` wide, in output pixels: each segment a
/// quad, with a square at each joint.
fn thick_line(renderer: *mut sys::SDL_Renderer, points: &[(f32, f32)], width: f32, color: [u8; 4]) {
    let c = sys::SDL_FColor {
        r: f32::from(color[0]) / 255.0,
        g: f32::from(color[1]) / 255.0,
        b: f32::from(color[2]) / 255.0,
        a: f32::from(color[3]) / 255.0,
    };
    let vertex = |x: f32, y: f32| sys::SDL_Vertex {
        position: sys::SDL_FPoint { x, y },
        color: c,
        tex_coord: sys::SDL_FPoint { x: 0.0, y: 0.0 },
    };
    let half = width / 2.0;
    let mut vertices = Vec::with_capacity(points.len() * 6);
    for pair in points.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        let len = (x1 - x0).hypot(y1 - y0).max(0.001);
        // Along the segment and across it, each half the width; the ends
        // reach past the points by half, so joints close.
        let (ux, uy) = ((x1 - x0) / len * half, (y1 - y0) / len * half);
        let (nx, ny) = (-uy, ux);
        let a = vertex(x0 - ux + nx, y0 - uy + ny);
        let b = vertex(x1 + ux + nx, y1 + uy + ny);
        let cc = vertex(x1 + ux - nx, y1 + uy - ny);
        let d = vertex(x0 - ux - nx, y0 - uy - ny);
        vertices.extend([a, b, cc, a, cc, d]);
    }
    // SAFETY: the renderer is live while the window draws, and the
    // vertices are initialized; no texture and no indices.
    unsafe {
        sys::SDL_SetRenderDrawBlendMode(renderer, sys::SDL_BLENDMODE_BLEND);
        sys::SDL_RenderGeometry(
            renderer,
            std::ptr::null_mut(),
            vertices.as_ptr(),
            vertices.len() as i32,
            std::ptr::null(),
            0,
        );
    }
}

/// An arc of a circle from the top, clockwise, `part` of the way round.
fn circle(
    renderer: *mut sys::SDL_Renderer,
    (x, y): (f32, f32),
    radius: f32,
    part: f32,
    color: [u8; 4],
) {
    const STEPS: usize = 48;
    let steps = ((STEPS as f32 * part.clamp(0.0, 1.0)).ceil() as usize).max(1);
    let mut points = [sys::SDL_FPoint { x: 0.0, y: 0.0 }; STEPS + 1];
    for (i, point) in points.iter_mut().enumerate().take(steps + 1) {
        let turn = part.clamp(0.0, 1.0) * i as f32 / steps as f32;
        let angle = turn * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        *point = sys::SDL_FPoint {
            x: x + radius * angle.cos(),
            y: y + radius * angle.sin(),
        };
    }
    // SAFETY: the renderer is live while the window draws, and `points`
    // holds at least `steps + 1` initialized points.
    unsafe {
        sys::SDL_SetRenderDrawBlendMode(renderer, sys::SDL_BLENDMODE_BLEND);
        sys::SDL_SetRenderDrawColor(renderer, color[0], color[1], color[2], color[3]);
        sys::SDL_RenderLines(renderer, points.as_ptr(), steps as i32 + 1);
    }
}

/// A Mac's touches (`pace_viewer::mac_touch`), which reach only a
/// recognizer on the window's view: put on SDL's queue as the finger events
/// SDL makes on other systems, with the pretend mouse SDL makes from the
/// first finger, so the bar, the panels and the picture take them as they
/// do there.
#[cfg(target_os = "macos")]
pub mod mac {
    use objc2::{msg_send, runtime::AnyObject};
    use pace_client::touch::TouchPhase;
    use pace_network::lock::Locked;
    use pace_viewer::mac_touch::{self, MacTouch};
    use sdl3::sys::everything as sys;
    use std::sync::Mutex;

    /// The window's SDL id, and the finger the pretend mouse follows.
    static WINDOW: Mutex<(u32, Option<u64>)> = Mutex::new((0, None));
    /// A touch device id of the viewer's own, for SDL's finger events.
    const TOUCH_ID: u64 = 0x7061_6365;

    /// Watches the window's view for touches.
    pub fn watch(window: &sdl3::video::Window) {
        // SAFETY: SDL's property calls and AppKit's `contentView` on the
        // window's own (main) thread, for a live window.
        unsafe {
            let props = sys::SDL_GetWindowProperties(window.raw());
            let ns = sys::SDL_GetPointerProperty(
                props,
                sys::SDL_PROP_WINDOW_COCOA_WINDOW_POINTER,
                std::ptr::null_mut(),
            );
            if ns.is_null() {
                return;
            }
            let view: *mut AnyObject = msg_send![ns.cast::<AnyObject>(), contentView];
            WINDOW.locked().0 = sys::SDL_GetWindowID(window.raw()).0;
            mac_touch::watch(view.cast(), sink);
        }
    }

    fn sink(_view: usize, touches: &[MacTouch]) {
        let mut state = WINDOW.locked();
        let id = sys::SDL_WindowID(state.0);
        // SAFETY: SDL's calls from the main thread, where AppKit delivers
        // touches; each event is zeroed, then its type's fields are set.
        unsafe {
            let window = sys::SDL_GetWindowFromID(id);
            if window.is_null() {
                return;
            }
            let (mut w, mut h) = (0, 0);
            sys::SDL_GetWindowSize(window, &mut w, &mut h);
            let (w, h) = (w.max(1) as f32, h.max(1) as f32);
            for t in touches {
                let (x, y) = (t.x as f32, t.y as f32);
                let mut e: sys::SDL_Event = std::mem::zeroed();
                e.tfinger.r#type = match t.phase {
                    TouchPhase::Down => sys::SDL_EVENT_FINGER_DOWN,
                    TouchPhase::Moved => sys::SDL_EVENT_FINGER_MOTION,
                    TouchPhase::Up => sys::SDL_EVENT_FINGER_UP,
                    TouchPhase::Canceled => sys::SDL_EVENT_FINGER_CANCELED,
                };
                e.tfinger.touchID = sys::SDL_TouchID(TOUCH_ID);
                e.tfinger.fingerID = sys::SDL_FingerID(t.id);
                e.tfinger.x = x / w;
                e.tfinger.y = y / h;
                e.tfinger.pressure = 1.0;
                e.tfinger.windowID = id;
                sys::SDL_PushEvent(&mut e);
                // The pretend mouse: the first finger down, until it lifts.
                if t.phase == TouchPhase::Down && state.1.is_none() {
                    state.1 = Some(t.id);
                }
                if state.1 != Some(t.id) {
                    continue;
                }
                let mut m: sys::SDL_Event = std::mem::zeroed();
                m.motion.r#type = sys::SDL_EVENT_MOUSE_MOTION;
                m.motion.windowID = id;
                m.motion.which = sys::SDL_TOUCH_MOUSEID;
                m.motion.x = x;
                m.motion.y = y;
                sys::SDL_PushEvent(&mut m);
                let down = match t.phase {
                    TouchPhase::Down => true,
                    TouchPhase::Up | TouchPhase::Canceled => false,
                    TouchPhase::Moved => continue,
                };
                let mut b: sys::SDL_Event = std::mem::zeroed();
                b.button.r#type = if down {
                    sys::SDL_EVENT_MOUSE_BUTTON_DOWN
                } else {
                    sys::SDL_EVENT_MOUSE_BUTTON_UP
                };
                b.button.windowID = id;
                b.button.which = sys::SDL_TOUCH_MOUSEID;
                b.button.button = sys::SDL_BUTTON_LEFT as u8;
                b.button.down = down;
                b.button.clicks = 1;
                b.button.x = x;
                b.button.y = y;
                sys::SDL_PushEvent(&mut b);
                if !down {
                    state.1 = None;
                }
            }
        }
    }
}
