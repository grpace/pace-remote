//! A viewer's keyboard and mouse at the computer's own console, through
//! kernel input devices (`/dev/uinput`): a keyboard, a pointer that names
//! a place on the screen, and a mouse for games that take relative
//! motion. The login manager gives new devices to whichever session has
//! the seat, so they type at the login screen, the lock screen and the
//! desktop alike, on Wayland and X11, with no desktop's leave.
//!
//! The service has no right to `/dev/uinput` itself: the keeper opens it
//! and keeps the devices, writing on what the service sends only while the
//! screen is one to type at ([`super::relay`]).
//!
//! Keys travel by position (USB usage to Linux key code), so the layout
//! of whatever is typing decides the character, as at the keyboard. Text
//! from an on-screen keyboard is typed with the keys the system's own
//! layout (`localectl`) has for each character, which is the layout a
//! login screen uses.
//!
//! Nothing here logs a key, a character or an event.

use super::{arrange, console, keeper::Keeper, relay::InputFd, seat};
use crate::{
    keymap,
    platform::{DesktopArea, InputInjector, Piece, Screen, pointer_to_piece},
    wayland::layout::{self, Stroke},
};
use anyhow::{Context, bail};
use pace_protocol::input::InputEvent;
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex, Weak},
};

const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_REL: u16 = 0x02;
const EV_ABS: u16 = 0x03;
const SYN_REPORT: u16 = 0;
const REL_X: u16 = 0x00;
const REL_Y: u16 = 0x01;
const REL_HWHEEL: u16 = 0x06;
const REL_WHEEL: u16 = 0x08;
const REL_WHEEL_HI_RES: u16 = 0x0b;
const REL_HWHEEL_HI_RES: u16 = 0x0c;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BTN_MIDDLE: u16 = 0x112;
const BTN_SIDE: u16 = 0x113;
const BTN_EXTRA: u16 = 0x114;
const BUS_VIRTUAL: u16 = 0x06;
/// The pointer names a place from 0 to this on each axis.
const ABS_MAX: i32 = 65535;
/// Linux key codes of Shift, Ctrl, Alt and Super, left and right.
const MODIFIERS: [u16; 8] = [42, 54, 29, 97, 56, 100, 125, 126];

// ioctl numbers, as `_IOC(dir, 'U', nr, size)` builds them.
const fn ioc(dir: u64, nr: u64, size: usize) -> u64 {
    (dir << 30) | ((size as u64) << 16) | ((b'U' as u64) << 8) | nr
}
const UI_DEV_CREATE: u64 = ioc(0, 1, 0);
const UI_DEV_DESTROY: u64 = ioc(0, 2, 0);
const UI_DEV_SETUP: u64 = ioc(1, 3, size_of::<libc::uinput_setup>());
const UI_ABS_SETUP: u64 = ioc(1, 4, size_of::<libc::uinput_abs_setup>());
const UI_SET_EVBIT: u64 = ioc(1, 100, size_of::<libc::c_int>());
const UI_SET_KEYBIT: u64 = ioc(1, 101, size_of::<libc::c_int>());
const UI_SET_RELBIT: u64 = ioc(1, 102, size_of::<libc::c_int>());
const UI_SET_ABSBIT: u64 = ioc(1, 103, size_of::<libc::c_int>());

/// One kernel input device.
struct Device {
    fd: InputFd,
    pending: bool,
}

impl Device {
    fn set(fd: &InputFd, request: u64, value: u16) -> anyhow::Result<()> {
        // SAFETY: these ioctls take an int by value.
        if let Err(e) = unsafe { fd.ioctl(request, value as usize) } {
            bail!("the kernel refused an input device's setup: {e}");
        }
        Ok(())
    }

    /// Makes a device named `name` from a handle the keeper opened, with
    /// the keys, relative axes and absolute axes given.
    fn create(
        fd: InputFd,
        name: &str,
        product: u16,
        keys: impl IntoIterator<Item = u16>,
        rel: &[u16],
        abs: &[u16],
    ) -> anyhow::Result<Self> {
        Self::set(&fd, UI_SET_EVBIT, EV_KEY)?;
        for key in keys {
            Self::set(&fd, UI_SET_KEYBIT, key)?;
        }
        if !rel.is_empty() {
            Self::set(&fd, UI_SET_EVBIT, EV_REL)?;
            for &axis in rel {
                Self::set(&fd, UI_SET_RELBIT, axis)?;
            }
        }
        if !abs.is_empty() {
            Self::set(&fd, UI_SET_EVBIT, EV_ABS)?;
        }
        for &axis in abs {
            Self::set(&fd, UI_SET_ABSBIT, axis)?;
            // SAFETY: an all-zero uinput_abs_setup is valid.
            let mut setup: libc::uinput_abs_setup = unsafe { std::mem::zeroed() };
            setup.code = axis;
            setup.absinfo.maximum = ABS_MAX;
            // SAFETY: the ioctl's argument is this structure, valid for
            // the call.
            if let Err(e) = unsafe { fd.ioctl(UI_ABS_SETUP, &raw const setup as usize) } {
                bail!("the kernel refused an input device's axis: {e}");
            }
        }
        // SAFETY: an all-zero uinput_setup is valid.
        let mut setup: libc::uinput_setup = unsafe { std::mem::zeroed() };
        setup.id.bustype = BUS_VIRTUAL;
        // No vendor's numbers: a made-up pair, so no driver or desktop
        // takes these for hardware it has rules about.
        setup.id.vendor = 0x5052;
        setup.id.product = product;
        setup.id.version = 1;
        for (to, from) in setup.name.iter_mut().zip(name.bytes()).take(79) {
            *to = from as _;
        }
        // SAFETY: the ioctls' arguments are this structure and nothing,
        // valid for the calls.
        let made = unsafe {
            fd.ioctl(UI_DEV_SETUP, &raw const setup as usize)
                .and_then(|()| fd.ioctl(UI_DEV_CREATE, 0))
        };
        if let Err(e) = made {
            bail!("the kernel refused an input device: {e}");
        }
        Ok(Self { fd, pending: false })
    }

    fn emit(&mut self, kind: u16, code: u16, value: i32) -> anyhow::Result<()> {
        // SAFETY: an all-zero input_event is valid; the kernel stamps the
        // time.
        let mut event: libc::input_event = unsafe { std::mem::zeroed() };
        event.type_ = kind;
        event.code = code;
        event.value = value;
        // SAFETY: one input_event, plain integers, for its whole size.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                (&raw const event).cast::<u8>(),
                size_of::<libc::input_event>(),
            )
        };
        match self.fd.write(bytes) {
            Ok(n) if n == bytes.len() => {}
            Ok(_) => bail!("the kernel would not take a whole input event"),
            Err(e) => bail!("the kernel would not take an input event: {e}"),
        }
        self.pending = kind != EV_SYN;
        Ok(())
    }

    /// Ends the events since the last report, so the kernel passes them
    /// on together.
    fn report(&mut self) -> anyhow::Result<()> {
        if self.pending {
            self.emit(EV_SYN, SYN_REPORT, 0)?;
        }
        Ok(())
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: an ioctl that takes no argument, on a device this
        // process made.
        let _ = unsafe { self.fd.ioctl(UI_DEV_DESTROY, 0) };
    }
}

/// Wakes a display that went dark for want of input (a login screen
/// blanks after a few idle minutes): a mouse of the service's own moves
/// one step and back, as a hand on the real one would.
pub fn nudge(keeper: &mut Keeper) -> anyhow::Result<()> {
    let owner = super::service().map(|service| service.marker.owner_uid);
    let ours = || match owner {
        Some(owner) => seat::ours(owner).map_err(|why| anyhow::anyhow!(why)),
        None => Ok(()),
    };
    ours()?;
    move_mouse(keeper.uinput()?, ours)
}

/// The same for a host that is not the system service, where this account
/// may make input devices of its own (`pace share controllers on`).
pub fn nudge_own() -> anyhow::Result<()> {
    anyhow::ensure!(
        !pace_network::standin::only(),
        "a stand-in moves no mouse of the computer it runs on"
    );
    move_mouse(crate::uinput::open_uinput()?, || Ok(()))
}

/// Makes a mouse from `fd` for as long as it takes to move it a step and
/// back; `ours` is asked before each step.
fn move_mouse(fd: InputFd, ours: impl Fn() -> anyhow::Result<()>) -> anyhow::Result<()> {
    let mut mouse = Device::create(fd, "Pace Remote Mouse", 3, [BTN_LEFT], &[REL_X, REL_Y], &[])?;
    // The session that has the seat opens a new device a moment after it
    // appears.
    std::thread::sleep(std::time::Duration::from_millis(500));
    for step in [1, -1] {
        // Not a step on a screen that became another account's meanwhile.
        ours()?;
        mouse.emit(EV_REL, REL_X, step)?;
        mouse.report()?;
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    Ok(())
}

/// The three devices a viewer's keyboard and pointer are.
struct Devices {
    keyboard: Device,
    pointer: Device,
    mouse: Device,
}

impl Devices {
    fn make(keeper: &mut Keeper) -> anyhow::Result<Self> {
        let buttons = [BTN_LEFT, BTN_RIGHT, BTN_MIDDLE, BTN_SIDE, BTN_EXTRA];
        let keyboard = Device::create(
            keeper.uinput()?,
            "Pace Remote Keyboard",
            1,
            1..=248,
            &[],
            &[],
        )?;
        let pointer = Device::create(
            keeper.uinput()?,
            "Pace Remote Pointer",
            2,
            buttons,
            &[REL_WHEEL, REL_HWHEEL, REL_WHEEL_HI_RES, REL_HWHEEL_HI_RES],
            &[ABS_X, ABS_Y],
        )?;
        let mouse = Device::create(
            keeper.uinput()?,
            "Pace Remote Mouse",
            3,
            buttons,
            &[REL_X, REL_Y],
            &[],
        )?;
        // The session that has the seat opens a new device a moment after
        // it appears; what is written before that is lost, and the first
        // thing a person types here is a password.
        std::thread::sleep(std::time::Duration::from_millis(400));
        Ok(Self {
            keyboard,
            pointer,
            mouse,
        })
    }

    fn report(&mut self) -> anyhow::Result<()> {
        self.keyboard.report()?;
        self.pointer.report()?;
        self.mouse.report()
    }

    fn alive(&self) -> bool {
        [&self.keyboard, &self.pointer, &self.mouse]
            .iter()
            .all(|device| device.fd.alive())
    }
}

type Shared = Arc<Mutex<Option<Devices>>>;

/// Every session's devices, so that whoever first sees the screen change
/// hands can take them away.
static LIVE: Mutex<Vec<Weak<Mutex<Option<Devices>>>>> = Mutex::new(Vec::new());

/// Takes every keyboard and pointer of the service's away, at once: the
/// kernel lets go of whatever they held as they go. Called the moment
/// the computer's screen is seen to be another account's, by whichever
/// thread sees it first (the capture looks every few milliseconds, also
/// while the viewer holds a key and sends nothing).
pub fn let_go() {
    let live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    for devices in live.iter().filter_map(Weak::upgrade) {
        devices.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

pub struct ConsoleInput {
    /// The account the service was installed for ([`super::policy`]).
    owner: u32,
    keeper: Keeper,
    /// `None` while the screen is not one to type at.
    devices: Shared,
    /// Where the picture is among the computer's screens, the monitors in
    /// it (one, or every one), and how they are all arranged, whose box is
    /// what the pointer's axes span.
    area: DesktopArea,
    pieces: Vec<Piece>,
    laid: Vec<arrange::Laid>,
    /// The count of the arrangement's changes `laid` was read at.
    arranged: u32,
    /// Keeps the arrangement read while the pointer may be used: the
    /// console's capture does too, but a screen made for the viewer is
    /// shown through the owner's helper, with that capture closed, and the
    /// pointer must still find it.
    _arranging: arrange::Watching,
    held_keys: BTreeSet<u16>,
    held_buttons: BTreeSet<u16>,
    wheel: (i32, i32),
    /// The keys the system's layout has for each character, read the
    /// first time text is typed.
    strokes: Option<HashMap<u32, Stroke>>,
}

fn button(code: u8) -> Option<u16> {
    Some(match code {
        1 => BTN_LEFT,
        2 => BTN_MIDDLE,
        3 => BTN_RIGHT,
        4 => BTN_SIDE,
        5 => BTN_EXTRA,
        _ => return None,
    })
}

impl ConsoleInput {
    pub fn open(area: DesktopArea) -> anyhow::Result<Self> {
        let service = super::service().context("this process is not the system service")?;
        let owner = service.marker.owner_uid;
        let mut keeper = Keeper::connect(&service.places)?;
        seat::ours(owner).map_err(|why| anyhow::anyhow!(why))?;
        let devices: Shared = Arc::new(Mutex::new(Some(Devices::make(&mut keeper)?)));
        {
            let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
            live.retain(|known| known.strong_count() > 0);
            live.push(Arc::downgrade(&devices));
        }
        let mut input = Self {
            owner,
            keeper,
            devices,
            area,
            pieces: vec![Piece::whole(area)],
            laid: Vec::new(),
            arranged: arrange::changes(),
            _arranging: arrange::Watching::start(),
            held_keys: BTreeSet::new(),
            held_buttons: BTreeSet::new(),
            wheel: (0, 0),
            strokes: None,
        };
        input.measure();
        Ok(input)
    }

    /// Whether the computer's screen is one to type at, at this instant:
    /// asked of the kernel and the login manager each time, with nothing
    /// remembered ([`seat::held`]). The moment it is not, every device
    /// goes, and with it whatever the viewer was holding down; they are
    /// made again when it is.
    fn ready(&mut self) -> bool {
        if seat::ours(self.owner).is_err() {
            self.devices
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            self.held_keys.clear();
            self.held_buttons.clear();
            return false;
        }
        {
            let mut held = self.devices.lock().unwrap_or_else(|e| e.into_inner());
            // The keeper takes devices away the moment the screen is
            // another account's; ones it took are made again.
            if held.as_ref().is_some_and(|devices| !devices.alive()) {
                held.take();
            }
            if held.is_some() {
                return true;
            }
        }
        // Taken away at a handoff, and the screen is ours again.
        self.held_keys.clear();
        self.held_buttons.clear();
        match Devices::make(&mut self.keeper) {
            // Making them takes a moment, in which the screen may have
            // changed hands again.
            Ok(made) if seat::ours(self.owner).is_ok() => {
                *self.devices.lock().unwrap_or_else(|e| e.into_inner()) = Some(made);
                true
            }
            Ok(_) => false,
            Err(e) => {
                tracing::debug!("cannot make the console's keyboard again: {e:#}");
                false
            }
        }
    }

    /// How the computer's screens are arranged now.
    fn measure(&mut self) {
        let changes = arrange::changes();
        if let Ok((screens, _)) = self.keeper.screens(false) {
            self.laid = arrange::lay_out(&screens);
            // Only a whole reading counts: otherwise the next event asks
            // again.
            if arrange::covers(&screens) {
                self.arranged = changes;
            }
        }
    }

    fn key(&mut self, keyboard: &mut Device, code: u16, down: bool) -> anyhow::Result<()> {
        if down {
            self.held_keys.insert(code);
        } else {
            self.held_keys.remove(&code);
        }
        keyboard.emit(EV_KEY, code, down as i32)
    }

    /// Types `text`, a character at a time, at a pace the reader of the
    /// keyboard keeps up with ([`TYPING_STEP`]). `Ok(false)` when the
    /// screen changed hands on the way: the rest is not typed.
    fn type_text(&mut self, text: &str) -> anyhow::Result<bool> {
        if self.strokes.is_none() {
            // The system's layout, or a US keyboard where none is set.
            let names = seat::system_layout()
                .unwrap_or_else(|| ["us".to_owned(), String::new(), String::new(), String::new()]);
            self.strokes = Some(layout::strokes_for_names(&names).unwrap_or_default());
        }
        for c in text.chars() {
            let stroke = keymap::char_to_keysym(c).and_then(|keysym| {
                let strokes = self.strokes.as_ref()?;
                strokes
                    .get(&keysym)
                    .or_else(|| layout::keysym_for_char(c).and_then(|k| strokes.get(&k)))
                    .copied()
            });
            // A character the layout has no key for is left out: there is
            // no other way to type it at a console.
            let Some(stroke) = stroke else {
                continue;
            };
            // Each character on the screen as it is now: a long text is
            // not typed on into a session that took the screen meanwhile.
            if seat::ours(self.owner).is_err() {
                return Ok(false);
            }
            // Modifiers the viewer holds would change the character: they
            // are let go for it and pressed again.
            let held: Vec<u16> = self
                .held_keys
                .iter()
                .copied()
                .filter(|k| MODIFIERS.contains(k))
                .collect();
            let changes = keystrokes(&held, stroke);
            // The devices are held a character at a time, so the capture
            // can take them away between two.
            let shared = self.devices.clone();
            let mut devices = shared.lock().unwrap_or_else(|e| e.into_inner());
            let Some(devices) = devices.as_mut() else {
                return Ok(false);
            };
            for (code, down) in changes {
                // One key in each report, as a keyboard sends them.
                devices.keyboard.emit(EV_KEY, code, down as i32)?;
                devices.keyboard.report()?;
                std::thread::sleep(TYPING_STEP);
            }
        }
        Ok(true)
    }
}

/// How long typed text waits after each key it presses or lets go. The
/// kernel keeps 64 of a keyboard's events for each reader (the
/// compositor), two to a key change, and drops them all when a reader
/// falls further behind: a text typed in one burst lost characters and
/// the release of a Shift, so letters after a capital came out capital,
/// and the program typed into kept Shift down after (a Ctrl+A that
/// followed opened Firefox's add-ons). At this pace a reader has to stall
/// for 64 ms to lose anything; a capital takes 8 ms, other characters 4.
const TYPING_STEP: std::time::Duration = std::time::Duration::from_millis(2);

/// The key changes, in order, that type `stroke` with the modifiers in
/// `held` down: those let go first and pressed again after, Shift and
/// AltGr around the key.
fn keystrokes(held: &[u16], stroke: Stroke) -> Vec<(u16, bool)> {
    let mut changes: Vec<(u16, bool)> = held.iter().map(|&k| (k, false)).collect();
    let around: Vec<u16> = [
        stroke.shift.then_some(layout::LEFT_SHIFT as u16),
        stroke.altgr.then_some(layout::RIGHT_ALT as u16),
    ]
    .into_iter()
    .flatten()
    .collect();
    changes.extend(around.iter().map(|&k| (k, true)));
    changes.push((stroke.code as u16, true));
    changes.push((stroke.code as u16, false));
    changes.extend(around.iter().rev().map(|&k| (k, false)));
    changes.extend(held.iter().map(|&k| (k, true)));
    changes
}

impl InputInjector for ConsoleInput {
    fn for_screen(_: &Screen, area: DesktopArea) -> anyhow::Result<Self> {
        Self::open(area)
    }

    fn apply(&mut self, event: &InputEvent) -> anyhow::Result<()> {
        // Nothing is typed on a screen the viewer is not shown: another
        // account's session. The capture ends the session over it; an
        // event that arrives in between goes nowhere, and what the
        // viewer was holding down is let go.
        if !self.ready() {
            return Ok(());
        }
        if self.arranged != arrange::changes() {
            self.measure();
        }
        if let InputEvent::Text(text) = event {
            if !self.type_text(text)? {
                self.devices
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                self.held_keys.clear();
                self.held_buttons.clear();
            }
            return Ok(());
        }
        let shared = self.devices.clone();
        let mut held = shared.lock().unwrap_or_else(|e| e.into_inner());
        // Taken by the capture between the two lines above.
        let Some(devices) = held.as_mut() else {
            return Ok(());
        };
        let Devices {
            keyboard,
            pointer,
            mouse,
        } = devices;
        match event {
            InputEvent::PointerAbs { x, y } => {
                // The monitor aimed at, and the pixel of it: in the picture
                // of every monitor, the nearest monitor's nearest pixel for
                // a place in a gap between them.
                let (piece, (dx, dy)) = pointer_to_piece(*x, *y, self.area, &self.pieces);
                let on = piece.map_or(self.area, |p| p.area);
                let (px, py) = ((dx - on.left).max(0) as u32, (dy - on.top).max(0) as u32);
                // The device's axes span the box around every screen,
                // the one the desktop made for the viewer too: that one
                // is found by name, being in the owner's helper's places.
                let (x, y) = if arrange::made_shown() == Some(on) {
                    match arrange::on_made(&self.laid, on, px, py) {
                        Some(at) => at,
                        // Not read into the arrangement yet (it is, within
                        // a moment): nowhere else is the right place.
                        None => return Ok(()),
                    }
                } else {
                    console::pointer_placed(px as i32, py as i32);
                    arrange::on_axes(&self.laid, on, px, py).unwrap_or((
                        px as f64 / (on.width.max(2) - 1) as f64,
                        py as f64 / (on.height.max(2) - 1) as f64,
                    ))
                };
                pointer.emit(EV_ABS, ABS_X, (x * ABS_MAX as f64).round() as i32)?;
                pointer.emit(EV_ABS, ABS_Y, (y * ABS_MAX as f64).round() as i32)
            }
            InputEvent::PointerRel { dx, dy } => {
                mouse.emit(EV_REL, REL_X, *dx as i32)?;
                mouse.emit(EV_REL, REL_Y, *dy as i32)
            }
            InputEvent::Button { button: b, down } => {
                let Some(code) = button(*b) else {
                    return Ok(());
                };
                if *down {
                    self.held_buttons.insert(code);
                } else {
                    self.held_buttons.remove(&code);
                }
                // A click follows the motion before it: both devices
                // report first.
                pointer.report()?;
                mouse.report()?;
                pointer.emit(EV_KEY, code, *down as i32)?;
                pointer.report()
            }
            InputEvent::Wheel { dx, dy } => {
                self.wheel.0 += *dx as i32;
                self.wheel.1 += *dy as i32;
                if *dy != 0 {
                    pointer.emit(EV_REL, REL_WHEEL_HI_RES, *dy as i32)?;
                }
                if *dx != 0 {
                    pointer.emit(EV_REL, REL_HWHEEL_HI_RES, *dx as i32)?;
                }
                // Whole notches too, for programs that read only those.
                let notches = (self.wheel.0 / 120, self.wheel.1 / 120);
                self.wheel.0 -= notches.0 * 120;
                self.wheel.1 -= notches.1 * 120;
                if notches.1 != 0 {
                    pointer.emit(EV_REL, REL_WHEEL, notches.1)?;
                }
                if notches.0 != 0 {
                    pointer.emit(EV_REL, REL_HWHEEL, notches.0)?;
                }
                pointer.report()
            }
            InputEvent::Key { usage, down } => match keymap::hid_to_evdev(*usage) {
                Some(code) => {
                    self.key(keyboard, code as u16, *down)?;
                    keyboard.report()
                }
                None => Ok(()),
            },
            // Typed before the devices are taken, above.
            InputEvent::Text(_) => Ok(()),
            // Game controllers have their own thread (`crate::gamepad`),
            // and the session turns motion marks into motion before they
            // get here.
            InputEvent::GamepadArrived { .. }
            | InputEvent::GamepadLeft { .. }
            | InputEvent::GamepadState { .. }
            | InputEvent::GamepadButtons { .. }
            | InputEvent::MotionMark { .. } => Ok(()),
        }
    }

    fn flush(&mut self) -> anyhow::Result<()> {
        match self
            .devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            Some(devices) => devices.report(),
            None => Ok(()),
        }
    }

    fn set_area(&mut self, area: DesktopArea, pieces: Vec<Piece>) {
        self.area = area;
        self.pieces = pieces;
        self.measure();
    }

    fn release_all(&mut self) {
        let (keys, buttons) = (
            std::mem::take(&mut self.held_keys),
            std::mem::take(&mut self.held_buttons),
        );
        let mut held = self.devices.lock().unwrap_or_else(|e| e.into_inner());
        // On a screen that is not ours there is nothing to write a
        // release to: the devices go, and the kernel lets go of what
        // they held as they do.
        if seat::ours(self.owner).is_err() {
            held.take();
            return;
        }
        if let Some(devices) = held.as_mut() {
            for code in keys {
                let _ = devices.keyboard.emit(EV_KEY, code, 0);
            }
            for code in buttons {
                let _ = devices.pointer.emit(EV_KEY, code, 0);
            }
            let _ = devices.report();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys that type a report's text (names, an address) on a US
    /// keyboard: every key that goes down comes up, Shift is down for a
    /// capital or a symbol and for nothing else, a doubled letter is
    /// pressed twice, and a modifier the viewer holds is let go for each
    /// character and down again after it.
    #[test]
    fn typed_text_is_the_right_keys_in_order_and_nothing_stays_down() {
        let strokes =
            layout::strokes_for_names(&["us".into(), String::new(), String::new(), String::new()])
                .expect("libxkbcommon and its US layout");
        const SHIFT: u16 = layout::LEFT_SHIFT as u16;
        const CTRL: u16 = 29;
        for (text, held) in [
            ("Example Supply LLC", &[][..]),
            ("A small coffee and bookkeeping office", &[]),
            ("1200 N Example Ave, Springfield", &[]),
            ("!@)) Unit 4B", &[]),
            ("Ab", &[CTRL]),
        ] {
            let mut down: BTreeSet<u16> = held.iter().copied().collect();
            let mut typed = String::new();
            for c in text.chars() {
                let keysym = keymap::char_to_keysym(c).unwrap();
                let stroke = strokes[&keysym];
                for (code, press) in keystrokes(held, stroke) {
                    if press {
                        assert!(down.insert(code), "{code} pressed twice in {text:?}");
                        if code == stroke.code as u16 {
                            // What the key types is decided now: Shift as
                            // the character needs, no other modifier.
                            assert_eq!(down.contains(&SHIFT), stroke.shift, "{c:?} in {text:?}");
                            assert!(!down.contains(&CTRL), "{c:?} typed with Ctrl down");
                            typed.push(c);
                        }
                    } else {
                        assert!(down.remove(&code), "{code} let go while up in {text:?}");
                    }
                }
                assert_eq!(
                    down,
                    held.iter().copied().collect(),
                    "after {c:?} in {text:?}"
                );
            }
            assert_eq!(typed, text);
        }
        // The US keys themselves: a capital is Shift and its letter, a
        // shifted digit Shift and the digit's key.
        let key = |c| strokes[&keymap::char_to_keysym(c).unwrap()];
        assert_eq!((key('B').code, key('B').shift), (48, true));
        assert_eq!((key('b').code, key('b').shift), (48, false));
        assert_eq!((key('l').code, key('l').shift), (38, false));
        assert_eq!((key('1').code, key('1').shift), (2, false));
        assert_eq!((key('!').code, key('!').shift), (2, true));
        // Keys of the main block, not the keypad's.
        assert_eq!(
            (key('0').code, key(')').code, key(')').shift),
            (11, 11, true)
        );
        assert_eq!((key('*').code, key('+').code), (9, 13));
    }
}
