//! Input injection on macOS with CGEvent, posted where the hardware's
//! events enter the system (the HID event tap).
//!
//! Keys go in as virtual key codes, which name positions, so the Mac's own
//! layout decides what they type. Modifier state is set on every event
//! from the keys the viewer holds, rather than left to the system, which
//! does not apply the flags of posted modifier keys to later events in
//! every application. Text goes in as Unicode strings on key events.
//!
//! The pointer is placed in points, the unit of the global display space:
//! a stream pixel becomes a fraction of a point on a Retina display, so
//! the pointer lands on the exact pixel aimed at. macOS recognizes a
//! double click by a count carried on the event, not by timing, so clicks
//! are counted here the way the system counts a real mouse's.
//!
//! Without the Accessibility permission macOS drops posted events without
//! a word, so the injector checks for it and refuses with the reason; the
//! session goes on, view-only.

use super::{CGPoint, CGRect, keycode, may_post_events, shown_display};
use crate::platform::{DesktopArea, InputInjector, Piece, Screen, pointer_to_piece};
use anyhow::bail;
use pace_protocol::input::{InputEvent, wire_to_pixel};
use std::{
    collections::{BTreeSet, HashSet},
    ffi::c_void,
    time::{Duration, Instant},
};

type EventRef = *mut c_void;
type SourceRef = *mut c_void;

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const std::ffi::c_char) -> *mut c_void;
    fn sel_registerName(name: *const std::ffi::c_char) -> *mut c_void;
    fn objc_msgSend();
}

/// Posts a media key as the system event a Mac's keyboard makes: an
/// `NSEvent` of type "system defined", subtype 8, carrying the `NX_KEYTYPE`
/// and whether it went down, handed to the HID tap as a `CGEvent`.
fn post_media_key(key: i64, down: bool) {
    const SYSTEM_DEFINED: u64 = 14;
    const AUX_CONTROL_BUTTONS: i16 = 8;
    let state: i64 = if down { 0xA } else { 0xB };
    let data1 = (key << 16) | (state << 8);
    let flags: u64 = (state as u64) << 8;
    type Make = unsafe extern "C" fn(
        *mut c_void,
        *mut c_void,
        u64,
        CGPoint,
        u64,
        f64,
        i64,
        *mut c_void,
        i16,
        i64,
        i64,
    ) -> *mut c_void;
    type Get = unsafe extern "C" fn(*mut c_void, *mut c_void) -> EventRef;
    // SAFETY: the class and selectors are AppKit's, spelled as it declares
    // them, and `objc_msgSend` is called through the exact signature of
    // each method. The event returned is autoreleased and its CGEvent is
    // owned by it, so it is posted before anything could release it.
    unsafe {
        let class = objc_getClass(c"NSEvent".as_ptr());
        if class.is_null() {
            return;
        }
        let make: Make = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let event = make(
            class,
            sel_registerName(
                c"otherEventWithType:location:modifierFlags:timestamp:windowNumber:context:subtype:data1:data2:"
                    .as_ptr(),
            ),
            SYSTEM_DEFINED,
            CGPoint { x: 0.0, y: 0.0 },
            flags,
            0.0,
            0,
            std::ptr::null_mut(),
            AUX_CONTROL_BUTTONS,
            data1,
            -1,
        );
        if event.is_null() {
            return;
        }
        let get: Get = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let cg = get(event, sel_registerName(c"CGEvent".as_ptr()));
        if !cg.is_null() {
            CGEventPost(HID_TAP, cg);
        }
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceCreate(state: i32) -> SourceRef;
    fn CGEventSourceSetLocalEventsSuppressionInterval(source: SourceRef, seconds: f64);
    fn CGEventCreate(source: SourceRef) -> EventRef;
    fn CGEventGetLocation(event: EventRef) -> CGPoint;
    fn CGEventCreateMouseEvent(
        source: SourceRef,
        kind: u32,
        position: CGPoint,
        button: u32,
    ) -> EventRef;
    fn CGEventCreateKeyboardEvent(source: SourceRef, key: u16, down: bool) -> EventRef;
    fn CGEventCreateScrollWheelEvent2(
        source: SourceRef,
        units: u32,
        wheels: u32,
        wheel1: i32,
        wheel2: i32,
        wheel3: i32,
    ) -> EventRef;
    fn CGEventSetIntegerValueField(event: EventRef, field: u32, value: i64);
    fn CGEventSetFlags(event: EventRef, flags: u64);
    fn CGEventSetType(event: EventRef, kind: u32);
    fn CGEventKeyboardSetUnicodeString(event: EventRef, length: usize, text: *const u16);
    fn CGEventPost(tap: u32, event: EventRef);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *const c_void);
}

unsafe extern "C" {
    fn pace_double_click_interval() -> f64;
}

/// Where the pointer is, as fractions of the width and height of the
/// display the picture shows: what macOS says, whoever moved it.
pub fn pointer_in_picture() -> Option<(f64, f64)> {
    // SAFETY: an empty event made to read the pointer's location, released
    // straight after.
    let at = unsafe {
        let probe = CGEventCreate(std::ptr::null_mut());
        if probe.is_null() {
            return None;
        }
        let at = CGEventGetLocation(probe);
        CFRelease(probe);
        at
    };
    let (bounds, _) = shown_display();
    if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
        return None;
    }
    Some((
        (at.x - bounds.origin.x) / bounds.size.width,
        (at.y - bounds.origin.y) / bounds.size.height,
    ))
}

// CGEventType values.
const LEFT_DOWN: u32 = 1;
const LEFT_UP: u32 = 2;
const RIGHT_DOWN: u32 = 3;
const RIGHT_UP: u32 = 4;
const MOVED: u32 = 5;
const LEFT_DRAGGED: u32 = 6;
const RIGHT_DRAGGED: u32 = 7;
const FLAGS_CHANGED: u32 = 12;
const OTHER_DOWN: u32 = 25;
const OTHER_UP: u32 = 26;
const OTHER_DRAGGED: u32 = 27;
// CGEventField values.
const CLICK_STATE: u32 = 1;
const BUTTON_NUMBER: u32 = 3;
const DELTA_X: u32 = 4;
const DELTA_Y: u32 = 5;
/// kCGEventSourceStateHIDSystemState.
const HID_STATE: i32 = 1;
/// kCGEventSourceStateCombinedSessionState.
const SESSION_STATE: i32 = 0;
/// kCGHIDEventTap.
const HID_TAP: u32 = 0;
/// kCGScrollEventUnitPixel.
const SCROLL_PIXELS: u32 = 0;
/// Pixels scrolled per wheel notch: three lines of about ten.
const PIXELS_PER_NOTCH: f64 = 30.0;
/// A Unicode string on one key event holds at most this many UTF-16 units.
const MAX_TEXT_UNITS: usize = 20;
/// How far the pointer may move, in points, between two clicks that count
/// as a double click.
const CLICK_SLOP: f64 = 4.0;

/// An event made and posted here, released when dropped.
struct Event(EventRef);

impl Event {
    fn new(raw: EventRef) -> anyhow::Result<Self> {
        if raw.is_null() {
            bail!(super::LocalFailure(
                "macOS would not make an input event".to_owned()
            ));
        }
        Ok(Self(raw))
    }

    fn set(&self, field: u32, value: i64) -> &Self {
        // SAFETY: a live event; the field is one of CGEventField's.
        unsafe { CGEventSetIntegerValueField(self.0, field, value) };
        self
    }

    fn flags(&self, flags: u64) -> &Self {
        // SAFETY: a live event.
        unsafe { CGEventSetFlags(self.0, flags) };
        self
    }

    fn post(&self) {
        // SAFETY: a live event; posting does not take ownership.
        unsafe { CGEventPost(HID_TAP, self.0) };
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: made by a CGEventCreate* call and released only here.
        unsafe { CFRelease(self.0) };
    }
}

/// The clicks counted so far: which button, where and when the last went
/// down, and how many came in a row.
struct Clicks {
    button: u8,
    at: CGPoint,
    when: Instant,
    count: i64,
}

pub struct MacInput {
    source: SourceRef,
    /// The shared screen, in desktop pixels, and where it is in points
    /// (every display's bounds together when all are shown).
    area: DesktopArea,
    bounds: CGRect,
    /// The displays the picture shows, and where each is in points.
    pieces: Vec<(Piece, CGRect)>,
    /// Where the pointer was last put, in points.
    position: Option<CGPoint>,
    held_keys: HashSet<u16>,
    held_buttons: BTreeSet<u8>,
    caps_lock: bool,
    clicks: Option<Clicks>,
    double_click: Duration,
    allowed: bool,
    /// The virtual keyboard keys go to while Secure Event Input drops
    /// posted ones, in a copy entitled to make one; `Some(None)` once it
    /// could not be made.
    secure_keyboard: Option<Option<super::hid_keyboard::HidKeyboard>>,
}

// SAFETY: the event source is only used from the thread that owns the
// injector; CoreGraphics event sources are not tied to a thread.
unsafe impl Send for MacInput {}

impl MacInput {
    fn point(&self, x: u16, y: u16) -> CGPoint {
        if self.pieces.len() > 1 {
            // Every display: the one the pixel is on (or, in a gap, the
            // nearest edge of the nearest), in its own points.
            let pieces: Vec<Piece> = self.pieces.iter().map(|(p, _)| *p).collect();
            let (piece, p) = pointer_to_piece(x, y, self.area, &pieces);
            if let Some(i) = piece.and_then(|piece| pieces.iter().position(|q| q == piece)) {
                let (fx, fy) = pieces[i].fraction(p);
                let b = self.pieces[i].1;
                return CGPoint {
                    x: b.origin.x + fx * b.size.width,
                    y: b.origin.y + fy * b.size.height,
                };
            }
        }
        let (px, py) = (
            wire_to_pixel(x, self.area.width),
            wire_to_pixel(y, self.area.height),
        );
        // A pixel's top left corner, in points.
        CGPoint {
            x: self.bounds.origin.x + px as f64 * self.bounds.size.width / self.area.width as f64,
            y: self.bounds.origin.y + py as f64 * self.bounds.size.height / self.area.height as f64,
        }
    }

    /// Where the pointer is: where it was last put, or where macOS says.
    fn position(&self) -> CGPoint {
        self.position.unwrap_or_else(|| {
            // SAFETY: an empty event made to read the pointer's location,
            // released straight after.
            unsafe {
                let probe = CGEventCreate(std::ptr::null_mut());
                if probe.is_null() {
                    return CGPoint::default();
                }
                let at = CGEventGetLocation(probe);
                CFRelease(probe);
                at
            }
        })
    }

    /// The modifier flags for the keys held now.
    fn flags(&self) -> u64 {
        let held = self
            .held_keys
            .iter()
            .filter_map(|&usage| keycode::modifier_flags(usage))
            .fold(0, |acc, f| acc | f);
        held | if self.caps_lock {
            keycode::CAPS_LOCK_FLAG
        } else {
            0
        }
    }

    fn mouse(&self, kind: u32, at: CGPoint, button: u32) -> anyhow::Result<Event> {
        // SAFETY: a live source; the event is owned by the returned value.
        let event = Event::new(unsafe { CGEventCreateMouseEvent(self.source, kind, at, button) })?;
        event.flags(self.flags());
        Ok(event)
    }

    fn key(&self, code: u16, down: bool) -> anyhow::Result<Event> {
        // SAFETY: as above.
        Event::new(unsafe { CGEventCreateKeyboardEvent(self.source, code, down) })
    }

    fn move_to(&mut self, at: CGPoint) -> anyhow::Result<()> {
        self.position = Some(at);
        // With a button held, macOS expects a drag, not a move.
        let (kind, button) = match self.held_buttons.first() {
            Some(1) => (LEFT_DRAGGED, 0),
            Some(3) => (RIGHT_DRAGGED, 1),
            Some(&b) => (OTHER_DRAGGED, other_button(b)),
            None => (MOVED, 0),
        };
        self.mouse(kind, at, button)?.post();
        Ok(())
    }

    fn button(&mut self, button: u8, down: bool) -> anyhow::Result<()> {
        let at = self.position();
        if down {
            let count = match &self.clicks {
                Some(c)
                    if c.button == button
                        && c.when.elapsed() <= self.double_click
                        && (c.at.x - at.x).abs() <= CLICK_SLOP
                        && (c.at.y - at.y).abs() <= CLICK_SLOP =>
                {
                    c.count + 1
                }
                _ => 1,
            };
            self.clicks = Some(Clicks {
                button,
                at,
                when: Instant::now(),
                count,
            });
            self.held_buttons.insert(button);
        } else if !self.held_buttons.remove(&button) {
            return Ok(()); // never pressed here
        }
        let count = self.clicks.as_ref().map_or(1, |c| c.count);
        let (kind, cg_button) = match (button, down) {
            (1, true) => (LEFT_DOWN, 0),
            (1, false) => (LEFT_UP, 0),
            (3, true) => (RIGHT_DOWN, 1),
            (3, false) => (RIGHT_UP, 1),
            (b, true) => (OTHER_DOWN, other_button(b)),
            (b, false) => (OTHER_UP, other_button(b)),
        };
        self.mouse(kind, at, cg_button)?
            .set(CLICK_STATE, count)
            .set(BUTTON_NUMBER, cg_button as i64)
            .post();
        Ok(())
    }

    fn key_event(&mut self, usage: u16, down: bool) -> anyhow::Result<()> {
        // At the login window and the lock screen macOS drops posted keys;
        // a copy entitled to a virtual keyboard types through one there.
        if super::hid_keyboard::entitled() && super::hid_keyboard::secure_input() {
            let keyboard = self.secure_keyboard.get_or_insert_with(|| {
                super::hid_keyboard::HidKeyboard::open()
                    .map_err(|e| tracing::warn!("no virtual keyboard: {e:#}"))
                    .ok()
            });
            if let Some(keyboard) = keyboard {
                return keyboard.key(usage, down);
            }
        }
        if let Some(key) = keycode::media_key(usage) {
            post_media_key(key, down);
            return Ok(());
        }
        let Some(code) = keycode::from_hid(usage) else {
            return Ok(()); // a key a Mac does not have
        };
        if usage == keycode::CAPS_LOCK {
            // Caps Lock toggles on the press; its release changes nothing.
            if down {
                self.caps_lock = !self.caps_lock;
                let event = self.key(code, true)?;
                // SAFETY: a live event.
                unsafe { CGEventSetType(event.0, FLAGS_CHANGED) };
                event.flags(self.flags()).post();
            }
            return Ok(());
        }
        if down {
            self.held_keys.insert(usage);
        } else if !self.held_keys.remove(&usage) {
            return Ok(()); // never pressed here
        }
        let event = self.key(code, down)?;
        if keycode::modifier_flags(usage).is_some() {
            // SAFETY: a live event.
            unsafe { CGEventSetType(event.0, FLAGS_CHANGED) };
            event.flags(self.flags());
        } else {
            event.flags(self.flags() | keycode::key_flags(usage));
        }
        event.post();
        Ok(())
    }

    fn text(&mut self, text: &str) -> anyhow::Result<()> {
        let mut units: Vec<u16> = Vec::with_capacity(MAX_TEXT_UNITS + 1);
        let send = |units: &mut Vec<u16>, this: &Self| -> anyhow::Result<()> {
            if units.is_empty() {
                return Ok(());
            }
            for down in [true, false] {
                let event = this.key(0, down)?;
                // SAFETY: a live event; the string is read during the call.
                unsafe { CGEventKeyboardSetUnicodeString(event.0, units.len(), units.as_ptr()) };
                // The text carries its own case: no modifiers.
                event.flags(0).post();
            }
            units.clear();
            Ok(())
        };
        for ch in text.chars() {
            // Line breaks and tabs are keys, which every application takes.
            let key = match ch {
                '\n' | '\r' => Some(0x28),
                '\t' => Some(0x2B),
                _ => None,
            };
            if let Some(usage) = key {
                send(&mut units, self)?;
                self.key_event(usage, true)?;
                self.key_event(usage, false)?;
                continue;
            }
            let mut buf = [0u16; 2];
            let encoded = ch.encode_utf16(&mut buf);
            if units.len() + encoded.len() > MAX_TEXT_UNITS {
                send(&mut units, self)?;
            }
            units.extend_from_slice(encoded);
        }
        send(&mut units, self)
    }
}

/// CoreGraphics' number for a button other than left and right.
fn other_button(button: u8) -> u32 {
    match button {
        2 => 2,
        4 => 3,
        5 => 4,
        b => b as u32,
    }
}

impl InputInjector for MacInput {
    fn for_screen(_: &Screen, area: DesktopArea) -> anyhow::Result<Self> {
        // As root (the login window's helper), an event made from a source
        // of the HID system's state waits forever on a lock inside SkyLight,
        // seen on macOS 27 at the login window and from a root shell alike;
        // the login session's combined state works there.
        let state = if crate::system::my_uid() == 0 {
            SESSION_STATE
        } else {
            HID_STATE
        };
        // SAFETY: a plain constructor; the source is released in Drop.
        let source = unsafe { CGEventSourceCreate(state) };
        if source.is_null() {
            bail!(super::LocalFailure(
                "macOS would not make an input event source".to_owned()
            ));
        }
        // By default the system ignores the local mouse and keyboard for a
        // quarter second after each posted event, which would freeze the
        // hands of whoever sits at the Mac.
        // SAFETY: a live source.
        unsafe { CGEventSourceSetLocalEventsSuppressionInterval(source, 0.0) };
        let (bounds, _) = shown_display();
        // SAFETY: no arguments; reads a user setting.
        let double_click = unsafe { pace_double_click_interval() };
        let allowed = may_post_events();
        if !allowed {
            tracing::warn!(
                "this program does not have the Accessibility permission, so the viewer's \
                 mouse and keyboard will not reach this Mac. Run `pace doctor` for how \
                 to grant it"
            );
        }
        Ok(Self {
            source,
            area,
            bounds,
            pieces: Vec::new(),
            position: None,
            held_keys: HashSet::new(),
            held_buttons: BTreeSet::new(),
            caps_lock: false,
            clicks: None,
            double_click: Duration::from_secs_f64(double_click.clamp(0.1, 5.0)),
            allowed,
            secure_keyboard: None,
        })
    }

    fn apply(&mut self, event: &InputEvent) -> anyhow::Result<()> {
        if super::capture::stand_in() {
            return Ok(());
        }
        if !self.allowed {
            // Checked again, so granting it takes effect without a restart.
            self.allowed = may_post_events();
            if !self.allowed {
                bail!(
                    "this program does not have the Accessibility permission. In System \
                     Settings, open Privacy & Security, then Accessibility, and turn on the \
                     program that started pace-host"
                );
            }
        }
        match event {
            InputEvent::PointerAbs { x, y } => {
                let at = self.point(*x, *y);
                self.move_to(at)?;
            }
            InputEvent::PointerRel { dx, dy } => {
                let scale = self.area.width as f64 / self.bounds.size.width.max(1.0);
                let from = self.position();
                let at = CGPoint {
                    x: (from.x + *dx as f64 / scale).clamp(
                        self.bounds.origin.x,
                        self.bounds.origin.x + self.bounds.size.width - 1.0,
                    ),
                    y: (from.y + *dy as f64 / scale).clamp(
                        self.bounds.origin.y,
                        self.bounds.origin.y + self.bounds.size.height - 1.0,
                    ),
                };
                self.position = Some(at);
                let kind = if self.held_buttons.contains(&1) {
                    LEFT_DRAGGED
                } else {
                    MOVED
                };
                // Games read the deltas, not the position.
                self.mouse(kind, at, 0)?
                    .set(DELTA_X, *dx as i64)
                    .set(DELTA_Y, *dy as i64)
                    .post();
            }
            InputEvent::Button { button, down } => self.button(*button, *down)?,
            InputEvent::Wheel { dx, dy } => {
                let pixels = |v: i16| (v as f64 / 120.0 * PIXELS_PER_NOTCH).round() as i32;
                let (y, x) = (pixels(*dy), pixels(*dx));
                if x != 0 || y != 0 {
                    // SAFETY: a live source; the event is owned below.
                    let event = Event::new(unsafe {
                        CGEventCreateScrollWheelEvent2(self.source, SCROLL_PIXELS, 2, y, x, 0)
                    })?;
                    event.flags(self.flags()).post();
                }
            }
            InputEvent::Key { usage, down } => self.key_event(*usage, *down)?,
            InputEvent::Text(text) => self.text(text)?,
            // Game controllers have their own thread (`crate::gamepad`), and
            // the session turns motion marks into motion before they get here.
            InputEvent::GamepadArrived { .. }
            | InputEvent::GamepadLeft { .. }
            | InputEvent::GamepadState { .. }
            | InputEvent::GamepadButtons { .. }
            | InputEvent::MotionMark { .. } => {}
        }
        Ok(())
    }

    fn set_area(&mut self, area: DesktopArea, pieces: Vec<Piece>) {
        self.area = area;
        self.bounds = shown_display().0;
        self.pieces = pieces
            .into_iter()
            .map(|p| (p, super::display_geometry(p.key).0))
            .collect();
        if self.pieces.len() > 1 {
            // Relative motion stays within every display together.
            let (mut l, mut t, mut r, mut b) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for (_, g) in &self.pieces {
                l = l.min(g.origin.x);
                t = t.min(g.origin.y);
                r = r.max(g.origin.x + g.size.width);
                b = b.max(g.origin.y + g.size.height);
            }
            self.bounds = CGRect {
                origin: CGPoint { x: l, y: t },
                size: super::CGSize {
                    width: r - l,
                    height: b - t,
                },
            };
        }
        self.position = None;
    }

    fn flush(&mut self) -> anyhow::Result<()> {
        Ok(()) // every event is posted as it is applied
    }

    fn release_all(&mut self) {
        let buttons: Vec<u8> = self.held_buttons.iter().copied().collect();
        for button in buttons {
            let _ = self.button(button, false);
        }
        let keys: Vec<u16> = self.held_keys.iter().copied().collect();
        // Ordinary keys first, so no shortcut fires as modifiers let go.
        let (modifiers, others): (Vec<u16>, Vec<u16>) = keys
            .into_iter()
            .partition(|&k| keycode::modifier_flags(k).is_some());
        for usage in others.into_iter().chain(modifiers) {
            let _ = self.key_event(usage, false);
        }
    }
}

impl Drop for MacInput {
    fn drop(&mut self) {
        // SAFETY: made by CGEventSourceCreate and released only here.
        unsafe { CFRelease(self.source) };
    }
}
