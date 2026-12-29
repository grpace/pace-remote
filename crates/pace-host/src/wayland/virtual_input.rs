//! Input on wlroots desktops, whose portals have no RemoteDesktop: a
//! virtual pointer (`wlr-virtual-pointer`) and a virtual keyboard
//! (`virtual-keyboard-v1`), which Sway, Hyprland, river, labwc and Wayfire
//! all offer to a plain Wayland client.
//!
//! The keyboard is given the desk's own keymap, so a key code means what
//! it means there, and tells the compositor its modifiers itself (a virtual
//! keyboard's keys do not move them): `layout::KeyState` follows them.
//! Typed text is pressed by the key that makes each character in that
//! keymap. Positions go to the compositor as a share of the whole layout.

use super::{
    direct,
    layout::{self, KeyState, Mods, Stroke},
    sharing::{self, Sharing},
};
use crate::{
    keymap,
    platform::{DesktopArea, InputInjector, Piece, Screen, pointer_to_piece},
};
use anyhow::Context;
use pace_protocol::input::InputEvent;
use std::{
    collections::{BTreeSet, HashMap},
    io::Write,
    os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
    sync::Arc,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_keyboard, wl_pointer, wl_registry, wl_seat},
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1 as keyboard_manager, zwp_virtual_keyboard_v1 as vkeyboard,
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1 as pointer_manager, zwlr_virtual_pointer_v1 as vpointer,
};

// From <linux/input-event-codes.h>.
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
const BTN_SIDE: u32 = 0x113;
const BTN_EXTRA: u32 = 0x114;

/// Linux key codes of Shift, Ctrl, Alt and Super, left and right.
const MODIFIERS: [u32; 8] = [42, 54, 29, 97, 56, 100, 125, 126];

/// Parts of a logical pixel the position is sent in, for a display scale
/// that puts a physical pixel between two logical ones.
const SUBPIXEL: f64 = 256.0;

/// Whether the compositor offers both virtual devices.
pub fn offered() -> bool {
    super::globals().is_some_and(|g| {
        g.iter().any(|n| n == "zwlr_virtual_pointer_manager_v1")
            && g.iter().any(|n| n == "zwp_virtual_keyboard_manager_v1")
    })
}

/// Whether the viewer's input goes through virtual devices: the screen is
/// read directly, or the portal session has no remote control.
pub fn wanted() -> bool {
    direct::layout().is_some()
        || (sharing::current().is_some_and(|s| s.devices == 0)
            && matches!(
                super::desktop(),
                super::Desktop::Wlroots | super::Desktop::Other
            )
            && offered())
}

/// Moves the pointer a pixel and back. Sway's portal sends its first frame
/// at the output's next repaint, which on a still screen never comes; this
/// makes one. Does nothing where there is no virtual pointer.
pub fn nudge() {
    move_there_and_back(1.0);
}

/// Moves the pointer by nothing: the compositor counts someone as being
/// here, and the pointer stays where it is.
pub fn stay() {
    move_there_and_back(0.0);
}

fn move_there_and_back(by: f64) {
    let nudged = || -> anyhow::Result<()> {
        let conn = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
        let qh = queue.handle();
        let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=5, ())?;
        let pointers: pointer_manager::ZwlrVirtualPointerManagerV1 =
            globals.bind(&qh, 1..=2, ())?;
        let pointer = pointers.create_virtual_pointer(Some(&seat), &qh, ());
        let mut state = State::default();
        for dx in [by, -by] {
            pointer.motion(0, dx, 0.0);
            pointer.frame();
            queue.roundtrip(&mut state)?;
        }
        pointer.destroy();
        queue.roundtrip(&mut state)?;
        Ok(())
    };
    if let Err(e) = nudged() {
        tracing::debug!("could not move the pointer to wake the compositor: {e:#}");
    }
}

#[derive(Default)]
struct State {
    has_keyboard: bool,
    keymap: Option<(OwnedFd, u32)>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(c),
        } = event
        {
            state.has_keyboard = c.contains(wl_seat::Capability::Keyboard);
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Keymap {
            format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
            fd,
            size,
        } = event
        {
            state.keymap = Some((fd, size));
        }
    }
}

delegate_noop!(State: pointer_manager::ZwlrVirtualPointerManagerV1);
delegate_noop!(State: keyboard_manager::ZwpVirtualKeyboardManagerV1);
delegate_noop!(State: ignore vpointer::ZwlrVirtualPointerV1);
delegate_noop!(State: ignore vkeyboard::ZwpVirtualKeyboardV1);

/// Reads the keymap a compositor sent.
fn read_keymap(fd: &OwnedFd, size: u32) -> Option<String> {
    let mut text = vec![0u8; size as usize];
    // SAFETY: reads into a buffer of `size` bytes from a descriptor this
    // owns; the keymap may be sealed read-only, so it is not mapped.
    let read = unsafe { libc::pread(fd.as_raw_fd(), text.as_mut_ptr().cast(), text.len(), 0) };
    if read <= 0 {
        return None;
    }
    text.truncate(read as usize);
    Some(String::from_utf8_lossy(&text).into_owned())
}

/// `text` in a file a compositor can map, with the NUL it expects.
fn keymap_file(text: &str) -> anyhow::Result<(OwnedFd, u32)> {
    // SAFETY: a NUL-terminated name and a known flag; the descriptor is
    // owned at once.
    let fd = unsafe {
        let raw = libc::memfd_create(c"pace-remote-keymap".as_ptr(), libc::MFD_CLOEXEC);
        anyhow::ensure!(raw >= 0, "cannot make a file for the keymap");
        OwnedFd::from_raw_fd(raw)
    };
    let mut file = std::fs::File::from(fd);
    file.write_all(text.trim_end_matches('\0').as_bytes())?;
    file.write_all(&[0])?;
    let size = file.metadata()?.len() as u32;
    Ok((file.into(), size))
}

/// Where the shared monitors are in the compositor's coordinates.
enum Places {
    Direct(Arc<Vec<direct::Placed>>),
    Portal(Arc<Sharing>),
}

impl Places {
    fn now() -> anyhow::Result<Self> {
        if let Some(layout) = direct::layout() {
            return Ok(Self::Direct(layout));
        }
        sharing::current()
            .map(Self::Portal)
            .context("the screen-sharing session the input belongs to is not open")
    }

    /// The monitor `key` names: its corner and size.
    fn of(&self, key: u32) -> Option<(f64, f64, f64, f64)> {
        match self {
            Self::Direct(list) => list
                .iter()
                .find(|p| p.key == key)
                .map(|p| (p.x as f64, p.y as f64, p.width as f64, p.height as f64)),
            Self::Portal(session) => {
                let stream = session.stream(key as usize)?;
                let g = stream.geometry();
                let (x, y) = g.position();
                let (w, h) = g.size()?;
                Some((x as f64, y as f64, w as f64, h as f64))
            }
        }
    }

    /// The box around every output.
    fn bounds(&self) -> Option<(f64, f64, f64, f64)> {
        let boxes: Vec<(f64, f64, f64, f64)> = match self {
            Self::Direct(list) => list
                .iter()
                .map(|p| (p.x as f64, p.y as f64, p.width as f64, p.height as f64))
                .collect(),
            Self::Portal(session) if !session.outputs().is_empty() => session
                .outputs()
                .iter()
                .filter_map(|o| {
                    let (x, y) = o.position?;
                    let (w, h) = o.size?;
                    Some((x as f64, y as f64, w as f64, h as f64))
                })
                .collect(),
            Self::Portal(session) => (0..session.streams().len() as u32)
                .filter_map(|i| self.of(i))
                .collect(),
        };
        let left = boxes.iter().map(|b| b.0).reduce(f64::min)?;
        let top = boxes.iter().map(|b| b.1).reduce(f64::min)?;
        let right = boxes.iter().map(|b| b.0 + b.2).reduce(f64::max)?;
        let bottom = boxes.iter().map(|b| b.1 + b.3).reduce(f64::max)?;
        Some((left, top, right - left, bottom - top))
    }
}

pub struct VirtualInput {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    pointer: vpointer::ZwlrVirtualPointerV1,
    keyboard: vkeyboard::ZwpVirtualKeyboardV1,
    keys: KeyState,
    mods: Mods,
    strokes: HashMap<u32, Stroke>,
    /// The desk's keymap, which a character no key makes is added to.
    keymap_text: String,
    keyboards: keyboard_manager::ZwpVirtualKeyboardManagerV1,
    seat: wl_seat::WlSeat,
    places: Places,
    area: DesktopArea,
    pieces: Vec<Piece>,
    held_keys: BTreeSet<u32>,
    held_buttons: BTreeSet<u32>,
    wheel: (i32, i32),
    started: Instant,
}

// SAFETY: `KeyState` is `Send` and the rest are Wayland proxies and plain
// data, used from the one thread that holds `&mut self`.
unsafe impl Send for VirtualInput {}

impl VirtualInput {
    pub fn open(area: DesktopArea) -> anyhow::Result<Self> {
        let places = Places::now()?;
        let conn = Connection::connect_to_env().context("cannot reach the Wayland compositor")?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
        let qh = queue.handle();
        let seat: wl_seat::WlSeat = globals
            .bind(&qh, 1..=5, ())
            .context("the compositor has no seat")?;
        let pointers: pointer_manager::ZwlrVirtualPointerManagerV1 =
            globals
                .bind(&qh, 1..=2, ())
                .context("the compositor has no wlr-virtual-pointer")?;
        let keyboards: keyboard_manager::ZwpVirtualKeyboardManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .context("the compositor has no virtual-keyboard")?;
        let mut state = State::default();
        queue.roundtrip(&mut state)?;
        // The desk's own layout, when it has a keyboard to say it.
        let real = state.has_keyboard.then(|| seat.get_keyboard(&qh, ()));
        if real.is_some() {
            queue.roundtrip(&mut state)?;
        }
        let text = state
            .keymap
            .take()
            .and_then(|(fd, size)| read_keymap(&fd, size));
        if let Some(keyboard) = real
            && keyboard.version() >= 3
        {
            keyboard.release();
        }
        let text = match text {
            Some(text) => text,
            None => layout::default_keymap()
                .map_err(|e| anyhow::anyhow!("no keyboard layout to type with: {e}"))?,
        };
        let strokes = layout::strokes(&text).map_err(|e| anyhow::anyhow!(e))?;
        let keys = KeyState::new(&text).map_err(|e| anyhow::anyhow!(e))?;
        let pointer = pointers.create_virtual_pointer(Some(&seat), &qh, ());
        let keyboard = keyboards.create_virtual_keyboard(&seat, &qh, ());
        let (fd, size) = keymap_file(&text)?;
        keyboard.keymap(wl_keyboard::KeymapFormat::XkbV1 as u32, fd.as_fd(), size);
        queue.roundtrip(&mut state)?;
        tracing::info!("the viewer's input goes through a virtual keyboard and pointer");
        Ok(Self {
            conn,
            queue,
            state,
            pointer,
            keyboard,
            keys,
            mods: (0, 0, 0, 0),
            strokes,
            keymap_text: text,
            keyboards,
            seat,
            places,
            area,
            pieces: vec![Piece::whole(area)],
            held_keys: BTreeSet::new(),
            held_buttons: BTreeSet::new(),
            wheel: (0, 0),
            started: Instant::now(),
        })
    }

    fn time(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }

    fn key(&mut self, code: u32, down: bool) {
        if down {
            self.held_keys.insert(code);
        } else {
            self.held_keys.remove(&code);
        }
        self.press(code, down);
    }

    /// One key to the compositor, with the modifiers it leaves in effect.
    fn press(&mut self, code: u32, down: bool) {
        let time = self.time();
        let mods = self.keys.key(code, down);
        self.keyboard.key(time, code, down as u32);
        if mods != self.mods {
            self.mods = mods;
            self.keyboard.modifiers(mods.0, mods.1, mods.2, mods.3);
        }
    }

    fn button(&mut self, code: u32, down: bool) {
        if down {
            self.held_buttons.insert(code);
        } else {
            self.held_buttons.remove(&code);
        }
        let state = if down {
            wl_pointer::ButtonState::Pressed
        } else {
            wl_pointer::ButtonState::Released
        };
        self.pointer.button(self.time(), code, state);
        self.pointer.frame();
    }

    fn scroll(&mut self, dx: i16, dy: i16) {
        self.wheel.0 += dx as i32;
        self.wheel.1 += dy as i32;
        let (steps_x, steps_y) = (self.wheel.0 / 120, self.wheel.1 / 120);
        self.wheel.0 -= steps_x * 120;
        self.wheel.1 -= steps_y * 120;
        let time = self.time();
        // The wire's positive dy scrolls up, Wayland's positive axis down.
        for (axis, steps) in [
            (wl_pointer::Axis::VerticalScroll, -steps_y),
            (wl_pointer::Axis::HorizontalScroll, steps_x),
        ] {
            if steps != 0 {
                self.pointer.axis_source(wl_pointer::AxisSource::Wheel);
                self.pointer
                    .axis_discrete(time, axis, steps as f64 * 15.0, steps);
                self.pointer.frame();
            }
        }
    }

    fn move_to(&mut self, x: u16, y: u16) {
        let (piece, p) = pointer_to_piece(x, y, self.area, &self.pieces);
        let Some(piece) = piece else { return };
        let (fx, fy) = piece.fraction(p);
        let (Some((mx, my, mw, mh)), Some((bx, by, bw, bh))) =
            (self.places.of(piece.key), self.places.bounds())
        else {
            return;
        };
        let at = |v: f64| (v * SUBPIXEL).round().max(0.0) as u32;
        self.pointer.motion_absolute(
            self.time(),
            at(mx + fx * mw - bx),
            at(my + fy * mh - by),
            at(bw).max(1),
            at(bh).max(1),
        );
        self.pointer.frame();
    }

    /// Types a character no key of the layout makes, on a virtual keyboard
    /// of its own whose keymap has a key for it. A compositor keeps
    /// keyboards with one keymap together as a group and types with the
    /// group's, so giving the usual keyboard another keymap changes nothing.
    fn type_on_own_key(&mut self, c: char) {
        let Some((with, code)) = layout::keymap_with_char(&self.keymap_text, c) else {
            tracing::debug!("no key of this keyboard layout types {c:?}, and none could be added");
            return;
        };
        let Ok((fd, size)) = keymap_file(&with) else {
            return;
        };
        let held: Vec<u32> = self
            .held_keys
            .iter()
            .copied()
            .filter(|k| MODIFIERS.contains(k))
            .collect();
        for &k in &held {
            self.press(k, false);
        }
        let qh = self.queue.handle();
        let keyboard = self.keyboards.create_virtual_keyboard(&self.seat, &qh, ());
        keyboard.keymap(wl_keyboard::KeymapFormat::XkbV1 as u32, fd.as_fd(), size);
        // The program in focus is told of the keymap before the key.
        let _ = self.queue.roundtrip(&mut self.state);
        std::thread::sleep(Duration::from_millis(12));
        let time = self.time();
        keyboard.key(time, code as u32, 1);
        keyboard.key(time, code as u32, 0);
        let _ = self.queue.roundtrip(&mut self.state);
        std::thread::sleep(Duration::from_millis(12));
        keyboard.destroy();
        let _ = self.queue.roundtrip(&mut self.state);
        for &k in &held {
            self.press(k, true);
        }
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            let Some(keysym) = keymap::char_to_keysym(c) else {
                continue;
            };
            let stroke =
                self.strokes.get(&keysym).copied().or_else(|| {
                    layout::keysym_for_char(c).and_then(|k| self.strokes.get(&k).copied())
                });
            let Some(stroke) = stroke else {
                self.type_on_own_key(c);
                continue;
            };
            // Modifiers the viewer holds would change the character: let go
            // for it and pressed again.
            let held: Vec<u32> = self
                .held_keys
                .iter()
                .copied()
                .filter(|k| MODIFIERS.contains(k))
                .collect();
            for &k in &held {
                self.press(k, false);
            }
            if stroke.shift {
                self.press(layout::LEFT_SHIFT as u32, true);
            }
            if stroke.altgr {
                self.press(layout::RIGHT_ALT as u32, true);
            }
            self.press(stroke.code as u32, true);
            self.press(stroke.code as u32, false);
            if stroke.altgr {
                self.press(layout::RIGHT_ALT as u32, false);
            }
            if stroke.shift {
                self.press(layout::LEFT_SHIFT as u32, false);
            }
            for &k in &held {
                self.press(k, true);
            }
        }
    }
}

impl Drop for VirtualInput {
    fn drop(&mut self) {
        self.release_all();
        self.keyboard.destroy();
        self.pointer.destroy();
        let _ = self.conn.flush();
    }
}

impl InputInjector for VirtualInput {
    fn for_screen(_: &Screen, area: DesktopArea) -> anyhow::Result<Self> {
        Self::open(area)
    }

    fn apply(&mut self, event: &InputEvent) -> anyhow::Result<()> {
        match event {
            InputEvent::PointerAbs { x, y } => self.move_to(*x, *y),
            InputEvent::PointerRel { dx, dy } => {
                self.pointer.motion(self.time(), *dx as f64, *dy as f64);
                self.pointer.frame();
            }
            InputEvent::Button { button, down } => {
                let code = match button {
                    1 => BTN_LEFT,
                    2 => BTN_MIDDLE,
                    3 => BTN_RIGHT,
                    4 => BTN_SIDE,
                    5 => BTN_EXTRA,
                    _ => return Ok(()),
                };
                self.button(code, *down);
            }
            InputEvent::Wheel { dx, dy } => self.scroll(*dx, *dy),
            InputEvent::Key { usage, down } => {
                if let Some(code) = keymap::hid_to_evdev(*usage) {
                    self.key(code as u32, *down);
                }
            }
            InputEvent::Text(text) => self.type_text(text),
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

    fn flush(&mut self) -> anyhow::Result<()> {
        self.queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| anyhow::anyhow!(super::Failure(format!("the compositor: {e}"))))?;
        self.conn
            .flush()
            .map_err(|e| anyhow::anyhow!(super::Failure(format!("the compositor: {e}"))))
    }

    fn set_area(&mut self, area: DesktopArea, pieces: Vec<Piece>) {
        (self.area, self.pieces) = (area, pieces);
        if let Ok(places) = Places::now() {
            self.places = places;
        }
    }

    fn release_all(&mut self) {
        for code in std::mem::take(&mut self.held_keys) {
            self.press(code, false);
        }
        for code in std::mem::take(&mut self.held_buttons) {
            self.button(code, false);
        }
        let _ = self.conn.flush();
    }
}
