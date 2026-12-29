//! Virtual game controllers on Linux, through `/dev/uinput`: each viewer
//! controller becomes a kernel input device that looks like a wired Xbox
//! 360 controller, the one games, SDL and Steam recognize without any
//! configuration. It is the same under X11 and Wayland: games read
//! controllers from evdev, not from the display server.
//!
//! A controller is presented as itself, copying the kernel's own driver
//! for it, since SDL and Steam know each by its ids and layout:
//!
//! - **Xbox and anything else**: `xpad`'s wired Xbox 360 controller
//!   (045e:028e, version 0x0114): sticks from -32768 to 32767, triggers
//!   from 0 to 255.
//! - **PlayStation**: `hid-playstation`'s DualShock 4 (054c:09cc, version
//!   0x8111): sticks and triggers from 0 to 255, sticks centered at 128,
//!   and a digital L2 and R2 beside the triggers.
//! - **Nintendo**: `hid-nintendo`'s Switch Pro Controller (057e:2009,
//!   version 0x8111): sticks from -32767 to 32767, digital ZL and ZR, and
//!   the capture button.
//!
//! Each has the D-pad as a hat and rumble (`FF_RUMBLE`). The face buttons
//! are by position on the wire and on these devices alike.
//!
//! A DualShock 4 goes through `/dev/uhid` where it can (`crate::uhid`), so
//! the kernel's own driver makes it, and everything below is for where it
//! cannot. There, one whose viewer has them also gets the two other devices
//! `hid-playstation` makes for one, with its names, axes, ranges and
//! resolutions: "... Motion Sensors" (`INPUT_PROP_ACCELEROMETER`) and
//! "... Touchpad" (a multitouch `INPUT_PROP_BUTTONPAD`, whose press is the
//! wire's touchpad button). uinput has no way to set a device's `uniq`,
//! which is what SDL pairs a controller with its sensors by, so programs
//! reading evdev see these and SDL's games do not; and it has no light
//! device, so a game's lightbar color never reaches this program.
//!
//! Rumble: a game uploads an effect (`EVIOCSFF`), which reaches this
//! program as a request it must answer (`UI_BEGIN_FF_UPLOAD`, then
//! `UI_END_FF_UPLOAD`); then it plays and stops effects by number with
//! `EV_FF` events. The uploads are kept per controller and each play or
//! stop becomes a `Rumble` for the viewer.
//!
//! The ioctls are called through `libc`; their numbers and structures are
//! the kernel's (`linux/uinput.h`, `linux/input.h`).

use crate::{gamepad::Rumble, platform::VirtualGamepads, system::relay::InputFd};
use anyhow::{Context, bail};
use pace_protocol::gamepad::{
    FINGERS, GamepadKind, GamepadState, MAX_SLOTS, PadFinger, PadMotion, PadSensors, buttons as b,
    caps,
};
use std::{
    collections::HashMap,
    ffi::CString,
    os::fd::{FromRawFd, OwnedFd},
    path::PathBuf,
};

const BUS_USB: u16 = 0x03;

const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;
const EV_MSC: u16 = 0x04;
const EV_FF: u16 = 0x15;
const EV_UINPUT: u16 = 0x0101;
const SYN_REPORT: u16 = 0;
const UI_FF_UPLOAD: u16 = 1;
const UI_FF_ERASE: u16 = 2;
const FF_RUMBLE: u16 = 0x50;
const MSC_TIMESTAMP: u16 = 0x05;

const INPUT_PROP_POINTER: u16 = 0x00;
const INPUT_PROP_BUTTONPAD: u16 = 0x02;
const INPUT_PROP_ACCELEROMETER: u16 = 0x06;

const BTN_LEFT: u16 = 0x110;
const BTN_TOOL_FINGER: u16 = 0x145;
const BTN_TOUCH: u16 = 0x14a;
const BTN_TOOL_DOUBLETAP: u16 = 0x14d;

const BTN_A: u16 = 0x130;
const BTN_B: u16 = 0x131;
const BTN_X: u16 = 0x133;
const BTN_Y: u16 = 0x134;
/// The same keys by position, as the PlayStation and Nintendo drivers use
/// them.
const BTN_SOUTH: u16 = BTN_A;
const BTN_EAST: u16 = BTN_B;
const BTN_NORTH: u16 = 0x133;
const BTN_WEST: u16 = 0x134;
const BTN_Z: u16 = 0x135;
const BTN_TL2: u16 = 0x138;
const BTN_TR2: u16 = 0x139;
const BTN_TL: u16 = 0x136;
const BTN_TR: u16 = 0x137;
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_MODE: u16 = 0x13c;
const BTN_THUMBL: u16 = 0x13d;
const BTN_THUMBR: u16 = 0x13e;

const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_Z: u16 = 0x02;
const ABS_RX: u16 = 0x03;
const ABS_RY: u16 = 0x04;
const ABS_RZ: u16 = 0x05;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;

/// As `hid-playstation` reports a DualShock 4's motion: acceleration in
/// 1/8192 g, turning in 1/1024 of a degree a second.
const ACCEL_RES: i32 = 8192;
const ACCEL_RANGE: i32 = 4 * ACCEL_RES;
const GYRO_RES: i32 = 1024;
const GYRO_RANGE: i32 = 2048 * GYRO_RES;
/// From the wire's 1/16 degree a second to `GYRO_RES`.
const GYRO_FROM_WIRE: i32 = GYRO_RES / pace_protocol::gamepad::GYRO_PER_DEG_S;
/// A DualShock 4's touch surface, in its own units.
const TOUCH_WIDTH: i32 = 1920;
const TOUCH_HEIGHT: i32 = 942;

/// The wire's button bits and the key each one is on an Xbox controller.
const XBOX_BUTTONS: &[(u32, u16)] = &[
    (b::SOUTH, BTN_A),
    (b::EAST, BTN_B),
    (b::WEST, BTN_X),
    (b::NORTH, BTN_Y),
    (b::LEFT_SHOULDER, BTN_TL),
    (b::RIGHT_SHOULDER, BTN_TR),
    (b::BACK, BTN_SELECT),
    (b::START, BTN_START),
    (b::GUIDE, BTN_MODE),
    (b::LEFT_STICK, BTN_THUMBL),
    (b::RIGHT_STICK, BTN_THUMBR),
];

/// On a DualShock 4, as `hid-playstation` reports them.
const PLAYSTATION_BUTTONS: &[(u32, u16)] = &[
    (b::SOUTH, BTN_SOUTH),
    (b::EAST, BTN_EAST),
    (b::NORTH, BTN_NORTH),
    (b::WEST, BTN_WEST),
    (b::LEFT_SHOULDER, BTN_TL),
    (b::RIGHT_SHOULDER, BTN_TR),
    (b::BACK, BTN_SELECT),
    (b::START, BTN_START),
    (b::GUIDE, BTN_MODE),
    (b::LEFT_STICK, BTN_THUMBL),
    (b::RIGHT_STICK, BTN_THUMBR),
];

/// On a Switch Pro Controller, as `hid-nintendo` reports them: by
/// position, with Share as the capture button.
const NINTENDO_BUTTONS: &[(u32, u16)] = &[
    (b::SOUTH, BTN_SOUTH),
    (b::EAST, BTN_EAST),
    (b::NORTH, BTN_NORTH),
    (b::WEST, BTN_WEST),
    (b::SHARE, BTN_Z),
    (b::LEFT_SHOULDER, BTN_TL),
    (b::RIGHT_SHOULDER, BTN_TR),
    (b::BACK, BTN_SELECT),
    (b::START, BTN_START),
    (b::GUIDE, BTN_MODE),
    (b::LEFT_STICK, BTN_THUMBL),
    (b::RIGHT_STICK, BTN_THUMBR),
];

/// Axes as the xpad driver sets them up: (code, min, max, fuzz, flat).
const XBOX_AXES: &[(u16, i32, i32, i32, i32)] = &[
    (ABS_X, -32768, 32767, 16, 128),
    (ABS_Y, -32768, 32767, 16, 128),
    (ABS_RX, -32768, 32767, 16, 128),
    (ABS_RY, -32768, 32767, 16, 128),
    (ABS_Z, 0, 255, 0, 0),
    (ABS_RZ, 0, 255, 0, 0),
    (ABS_HAT0X, -1, 1, 0, 0),
    (ABS_HAT0Y, -1, 1, 0, 0),
];

/// As `hid-playstation` sets them up.
const PLAYSTATION_AXES: &[(u16, i32, i32, i32, i32)] = &[
    (ABS_X, 0, 255, 0, 0),
    (ABS_Y, 0, 255, 0, 0),
    (ABS_RX, 0, 255, 0, 0),
    (ABS_RY, 0, 255, 0, 0),
    (ABS_Z, 0, 255, 0, 0),
    (ABS_RZ, 0, 255, 0, 0),
    (ABS_HAT0X, -1, 1, 0, 0),
    (ABS_HAT0Y, -1, 1, 0, 0),
];

/// As `hid-nintendo` sets them up. ZL and ZR are buttons.
const NINTENDO_AXES: &[(u16, i32, i32, i32, i32)] = &[
    (ABS_X, -32767, 32767, 250, 500),
    (ABS_Y, -32767, 32767, 250, 500),
    (ABS_RX, -32767, 32767, 250, 500),
    (ABS_RY, -32767, 32767, 250, 500),
    (ABS_HAT0X, -1, 1, 0, 0),
    (ABS_HAT0Y, -1, 1, 0, 0),
];

/// How far a trigger is pulled before a digital L2, R2, ZL or ZR reads as
/// pressed.
pub(crate) const TRIGGER_DOWN: u16 = 0x2000;

/// The device a kind of controller is presented as.
struct Identity {
    vendor: u16,
    product: u16,
    version: u16,
    name: &'static str,
    buttons: &'static [(u32, u16)],
    axes: &'static [(u16, i32, i32, i32, i32)],
    /// Has a digital L2 and R2 (`BTN_TL2`, `BTN_TR2`).
    digital_triggers: bool,
    style: Style,
}

/// How the wire's sticks and triggers are written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Xbox,
    PlayStation,
    Nintendo,
}

const XBOX: Identity = Identity {
    vendor: 0x045e,
    product: 0x028e,
    version: 0x0114,
    name: "Microsoft X-Box 360 pad",
    buttons: XBOX_BUTTONS,
    axes: XBOX_AXES,
    digital_triggers: false,
    style: Style::Xbox,
};

const PLAYSTATION: Identity = Identity {
    vendor: 0x054c,
    product: 0x09cc,
    version: 0x8111,
    name: "Sony Interactive Entertainment Wireless Controller",
    buttons: PLAYSTATION_BUTTONS,
    axes: PLAYSTATION_AXES,
    digital_triggers: true,
    style: Style::PlayStation,
};

const NINTENDO: Identity = Identity {
    vendor: 0x057e,
    product: 0x2009,
    version: 0x8111,
    name: "Nintendo Switch Pro Controller",
    buttons: NINTENDO_BUTTONS,
    axes: NINTENDO_AXES,
    digital_triggers: true,
    style: Style::Nintendo,
};

impl Identity {
    fn of(kind: GamepadKind) -> &'static Self {
        match kind {
            GamepadKind::PlayStation => &PLAYSTATION,
            GamepadKind::Nintendo => &NINTENDO,
            GamepadKind::Xbox | GamepadKind::Generic => &XBOX,
        }
    }

    /// The value an axis rests at: a stick's center.
    fn rest(&self, code: u16) -> i32 {
        match (self.style, code) {
            (Style::PlayStation, ABS_X | ABS_Y | ABS_RX | ABS_RY) => 128,
            _ => 0,
        }
    }
}

/// A wire stick (-32768 to 32767) as 0 to 255, centered at 128.
pub(crate) fn stick_byte(v: i16) -> i32 {
    (v as i32 + 32768) >> 8
}

// ioctl numbers, as `_IOC(dir, 'U', nr, size)` builds them.
const fn ioc(dir: u64, nr: u64, size: usize) -> u64 {
    (dir << 30) | ((size as u64) << 16) | ((b'U' as u64) << 8) | nr
}
const W: u64 = 1;
const RW: u64 = 3;
const UI_DEV_CREATE: u64 = ioc(0, 1, 0);
const UI_DEV_DESTROY: u64 = ioc(0, 2, 0);
const UI_DEV_SETUP: u64 = ioc(W, 3, size_of::<libc::uinput_setup>());
const UI_ABS_SETUP: u64 = ioc(W, 4, size_of::<libc::uinput_abs_setup>());
const UI_SET_EVBIT: u64 = ioc(W, 100, size_of::<libc::c_int>());
const UI_SET_KEYBIT: u64 = ioc(W, 101, size_of::<libc::c_int>());
const UI_SET_ABSBIT: u64 = ioc(W, 103, size_of::<libc::c_int>());
const UI_SET_MSCBIT: u64 = ioc(W, 104, size_of::<libc::c_int>());
const UI_SET_FFBIT: u64 = ioc(W, 107, size_of::<libc::c_int>());
const UI_SET_PHYS: u64 = ioc(W, 108, size_of::<*const libc::c_char>());
const UI_SET_PROPBIT: u64 = ioc(W, 110, size_of::<libc::c_int>());
const UI_BEGIN_FF_UPLOAD: u64 = ioc(RW, 200, size_of::<libc::uinput_ff_upload>());
const UI_END_FF_UPLOAD: u64 = ioc(W, 201, size_of::<libc::uinput_ff_upload>());
const UI_BEGIN_FF_ERASE: u64 = ioc(RW, 202, size_of::<libc::uinput_ff_erase>());
const UI_END_FF_ERASE: u64 = ioc(W, 203, size_of::<libc::uinput_ff_erase>());

/// Where uinput is.
fn path() -> PathBuf {
    PathBuf::from("/dev/uinput")
}

pub(crate) fn open_uinput() -> anyhow::Result<InputFd> {
    // The system service has no right to the device itself: the keeper
    // opens it and keeps it.
    if let Some(service) = crate::system::service() {
        return crate::system::keeper::Keeper::connect(&service.places)?.uinput();
    }
    let path = path();
    let c = CString::new(path.as_os_str().as_encoded_bytes())?;
    // SAFETY: `c` is a valid C string; the descriptor returned is owned
    // by the `OwnedFd` below and by nothing else.
    let fd = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let e = std::io::Error::last_os_error();
        let path = path.display();
        match e.kind() {
            std::io::ErrorKind::NotFound => {
                bail!("{path} does not exist: the uinput module is not loaded")
            }
            std::io::ErrorKind::PermissionDenied => bail!(
                "this user may not open {path}; an administrator allows it with sudo pace share controllers on"
            ),
            _ => bail!("{path} could not be opened ({e})"),
        }
    }
    // SAFETY: `fd` was just opened and is not owned elsewhere.
    Ok(InputFd::Own(unsafe { OwnedFd::from_raw_fd(fd) }))
}

/// Calls an ioctl on `fd`; fails with the system's error. `arg` is what
/// the kernel reads as its `unsigned long` argument: a number, or the
/// address of a structure.
fn ioctl(fd: &InputFd, request: u64, arg: usize, what: &str) -> anyhow::Result<()> {
    // SAFETY: each caller passes a request number together with the
    // argument the kernel expects for it: a number, or the address of the
    // matching `libc` structure, which lives across the call.
    unsafe { fd.ioctl(request, arg) }.context(format!("uinput: {what}"))
}

/// Describes one axis of a device being set up.
fn axis(fd: &InputFd, code: u16, absinfo: libc::input_absinfo) -> anyhow::Result<()> {
    ioctl(fd, UI_SET_ABSBIT, code as usize, "an axis")?;
    let setup = libc::uinput_abs_setup { code, absinfo };
    ioctl(
        fd,
        UI_ABS_SETUP,
        &raw const setup as usize,
        "an axis's range",
    )
}

/// Names a device being set up as `identity`, with `name`, marks it as made
/// here for a viewer on this same machine, and creates it.
fn finish(
    fd: &InputFd,
    identity: &Identity,
    name: &str,
    ff_effects_max: u32,
) -> anyhow::Result<()> {
    // SAFETY: an all-zero `uinput_setup` is valid (integers and bytes).
    let mut setup: libc::uinput_setup = unsafe { std::mem::zeroed() };
    setup.id = libc::input_id {
        bustype: BUS_USB,
        vendor: identity.vendor,
        product: identity.product,
        version: identity.version,
    };
    // One byte is left for the terminating NUL.
    let room = setup.name.len() - 1;
    for (to, from) in setup.name[..room].iter_mut().zip(name.bytes()) {
        *to = from as libc::c_char;
    }
    setup.ff_effects_max = ff_effects_max;
    ioctl(
        fd,
        UI_DEV_SETUP,
        &raw const setup as usize,
        "describing the controller",
    )?;
    let phys = CString::new(pace_protocol::gamepad::LINUX_VIRTUAL_PHYS)?;
    ioctl(
        fd,
        UI_SET_PHYS,
        phys.as_ptr() as usize,
        "naming the controller's place",
    )?;
    ioctl(fd, UI_DEV_CREATE, 0, "creating the controller")
}

/// Writes events to a device, whole.
fn send(fd: &InputFd, events: &[libc::input_event]) -> anyhow::Result<()> {
    // SAFETY: `events` is initialized, plain integers, for its whole size.
    let bytes =
        unsafe { std::slice::from_raw_parts(events.as_ptr().cast::<u8>(), size_of_val(events)) };
    fd.write(bytes).context("uinput: writing events")?;
    Ok(())
}

fn event(type_: u16, code: u16, value: i32) -> libc::input_event {
    // SAFETY: an all-zero `input_event` is valid; the kernel stamps it.
    let blank: libc::input_event = unsafe { std::mem::zeroed() };
    libc::input_event {
        type_,
        code,
        value,
        ..blank
    }
}

/// A DualShock 4's motion, as a device of its own.
struct MotionDevice {
    fd: InputFd,
}

impl MotionDevice {
    fn create(identity: &Identity) -> anyhow::Result<Self> {
        let fd = open_uinput()?;
        ioctl(
            &fd,
            UI_SET_PROPBIT,
            INPUT_PROP_ACCELEROMETER as usize,
            "marking the motion sensors",
        )?;
        ioctl(&fd, UI_SET_EVBIT, EV_ABS as usize, "axes")?;
        let info = |range: i32, resolution: i32| libc::input_absinfo {
            value: 0,
            minimum: -range,
            maximum: range,
            fuzz: 16,
            flat: 0,
            resolution,
        };
        for code in [ABS_X, ABS_Y, ABS_Z] {
            axis(&fd, code, info(ACCEL_RANGE, ACCEL_RES))?;
        }
        for code in [ABS_RX, ABS_RY, ABS_RZ] {
            axis(&fd, code, info(GYRO_RANGE, GYRO_RES))?;
        }
        ioctl(&fd, UI_SET_EVBIT, EV_MSC as usize, "the sensors' clock")?;
        ioctl(
            &fd,
            UI_SET_MSCBIT,
            MSC_TIMESTAMP as usize,
            "the sensors' clock",
        )?;
        finish(
            &fd,
            identity,
            &format!("{} Motion Sensors", identity.name),
            0,
        )?;
        Ok(Self { fd })
    }

    fn write(&self, m: &PadMotion) -> anyhow::Result<()> {
        let [ax, ay, az] = m.accel.map(i32::from);
        let [gx, gy, gz] = m.gyro.map(|v| v as i32 * GYRO_FROM_WIRE);
        send(
            &self.fd,
            &[
                event(EV_MSC, MSC_TIMESTAMP, m.time_us as i32),
                event(EV_ABS, ABS_X, ax),
                event(EV_ABS, ABS_Y, ay),
                event(EV_ABS, ABS_Z, az),
                event(EV_ABS, ABS_RX, gx),
                event(EV_ABS, ABS_RY, gy),
                event(EV_ABS, ABS_RZ, gz),
                event(EV_SYN, SYN_REPORT, 0),
            ],
        )
    }
}

impl Drop for MotionDevice {
    fn drop(&mut self) {
        let _ = ioctl(&self.fd, UI_DEV_DESTROY, 0, "removing the motion sensors");
    }
}

/// A DualShock 4's touchpad, as a device of its own: two fingers, and the
/// surface pressed as its left button.
struct TouchDevice {
    fd: InputFd,
    /// What the device shows: each finger's wire id and kernel tracking id.
    down: [Option<(u8, i32)>; FINGERS],
    /// The next kernel tracking id.
    next: i32,
    pressed: bool,
    fingers: [Option<PadFinger>; FINGERS],
    out: Vec<libc::input_event>,
}

impl TouchDevice {
    fn create(identity: &Identity) -> anyhow::Result<Self> {
        let fd = open_uinput()?;
        for prop in [INPUT_PROP_POINTER, INPUT_PROP_BUTTONPAD] {
            ioctl(&fd, UI_SET_PROPBIT, prop as usize, "marking the touchpad")?;
        }
        ioctl(&fd, UI_SET_EVBIT, EV_KEY as usize, "keys")?;
        for key in [BTN_LEFT, BTN_TOUCH, BTN_TOOL_FINGER, BTN_TOOL_DOUBLETAP] {
            ioctl(&fd, UI_SET_KEYBIT, key as usize, "a button")?;
        }
        ioctl(&fd, UI_SET_EVBIT, EV_ABS as usize, "axes")?;
        let info = |maximum: i32| libc::input_absinfo {
            value: 0,
            minimum: 0,
            maximum,
            fuzz: 0,
            flat: 0,
            resolution: 0,
        };
        for (code, max) in [
            (ABS_X, TOUCH_WIDTH - 1),
            (ABS_Y, TOUCH_HEIGHT - 1),
            (ABS_MT_SLOT, FINGERS as i32 - 1),
            (ABS_MT_POSITION_X, TOUCH_WIDTH - 1),
            (ABS_MT_POSITION_Y, TOUCH_HEIGHT - 1),
            (ABS_MT_TRACKING_ID, u16::MAX as i32),
        ] {
            axis(&fd, code, info(max))?;
        }
        finish(&fd, identity, &format!("{} Touchpad", identity.name), 0)?;
        Ok(Self {
            fd,
            down: [None; FINGERS],
            next: 0,
            pressed: false,
            fingers: [None; FINGERS],
            out: Vec::with_capacity(24),
        })
    }

    /// Shows the fingers and the press as they now are.
    fn write(&mut self) -> anyhow::Result<()> {
        let scale = |v: u16, size: i32| v as i32 * (size - 1) / u16::MAX as i32;
        self.out.clear();
        let mut first = None;
        let mut count = 0;
        for i in 0..FINGERS {
            self.out.push(event(EV_ABS, ABS_MT_SLOT, i as i32));
            match self.fingers[i] {
                Some(f) => {
                    if self.down[i].is_none_or(|(id, _)| id != f.id) {
                        let tracking = self.next;
                        self.next = (self.next + 1) & u16::MAX as i32;
                        self.down[i] = Some((f.id, tracking));
                        self.out.push(event(EV_ABS, ABS_MT_TRACKING_ID, tracking));
                    }
                    let (x, y) = (scale(f.x, TOUCH_WIDTH), scale(f.y, TOUCH_HEIGHT));
                    self.out.push(event(EV_ABS, ABS_MT_POSITION_X, x));
                    self.out.push(event(EV_ABS, ABS_MT_POSITION_Y, y));
                    first.get_or_insert((x, y));
                    count += 1;
                }
                None => {
                    if self.down[i].take().is_some() {
                        self.out.push(event(EV_ABS, ABS_MT_TRACKING_ID, -1));
                    }
                }
            }
        }
        self.out.push(event(EV_KEY, BTN_TOUCH, (count > 0) as i32));
        self.out
            .push(event(EV_KEY, BTN_TOOL_FINGER, (count == 1) as i32));
        self.out
            .push(event(EV_KEY, BTN_TOOL_DOUBLETAP, (count == 2) as i32));
        if let Some((x, y)) = first {
            self.out.push(event(EV_ABS, ABS_X, x));
            self.out.push(event(EV_ABS, ABS_Y, y));
        }
        self.out.push(event(EV_KEY, BTN_LEFT, self.pressed as i32));
        self.out.push(event(EV_SYN, SYN_REPORT, 0));
        send(&self.fd, &self.out)
    }
}

impl Drop for TouchDevice {
    fn drop(&mut self) {
        let _ = ioctl(&self.fd, UI_DEV_DESTROY, 0, "removing the touchpad");
    }
}

/// Whether a touchpad may be made here. A device like this is a real
/// pointer to the desktop of the machine it appears on, so a stand-in
/// machine, which shares the kernel with whoever is using this computer,
/// makes none unless a test in a machine of its own asks for it.
fn may_make_touchpad() -> bool {
    std::env::var_os("PACE_STANDIN_ONLY").is_none()
        || std::env::var_os("PACE_STANDIN_TOUCHPAD").is_some()
}

/// A device a controller can go without.
fn optional<T>(what: &str, made: anyhow::Result<T>) -> Option<T> {
    match made {
        Ok(device) => Some(device),
        Err(e) => {
            tracing::warn!("a controller's {what} could not be made: {e:#}");
            None
        }
    }
}

/// One virtual controller.
struct Pad {
    fd: InputFd,
    identity: &'static Identity,
    /// Its motion and touch devices, for a DualShock 4 whose viewer has
    /// them. A failure to make one costs only that device.
    motion: Option<MotionDevice>,
    touch: Option<TouchDevice>,
    /// Uploaded rumble effects by id: strong and weak strength, and
    /// length in milliseconds (0 is until stopped).
    effects: HashMap<i16, (u16, u16, u16)>,
    /// Events written for each state, reused.
    out: Vec<libc::input_event>,
}

impl Pad {
    fn create(kind: GamepadKind, wanted: u16) -> anyhow::Result<Self> {
        let identity = Identity::of(kind);
        let fd = open_uinput()?;
        let set = |request, value: u16, what| ioctl(&fd, request, value as usize, what);
        set(UI_SET_EVBIT, EV_KEY, "keys")?;
        for &(_, key) in identity.buttons {
            set(UI_SET_KEYBIT, key, "a button")?;
        }
        if identity.digital_triggers {
            set(UI_SET_KEYBIT, BTN_TL2, "a button")?;
            set(UI_SET_KEYBIT, BTN_TR2, "a button")?;
        }
        set(UI_SET_EVBIT, EV_ABS, "axes")?;
        for &(code, min, max, fuzz, flat) in identity.axes {
            axis(
                &fd,
                code,
                libc::input_absinfo {
                    value: identity.rest(code),
                    minimum: min,
                    maximum: max,
                    fuzz,
                    flat,
                    resolution: 0,
                },
            )?;
        }
        set(UI_SET_EVBIT, EV_FF, "rumble")?;
        set(UI_SET_FFBIT, FF_RUMBLE, "rumble")?;
        finish(&fd, identity, identity.name, 16)?;
        let playstation = identity.style == Style::PlayStation;
        let motion = (playstation && wanted & caps::MOTION != 0)
            .then(|| optional("motion sensors", MotionDevice::create(identity)))
            .flatten();
        let touch = (playstation && wanted & caps::TOUCHPAD != 0 && may_make_touchpad())
            .then(|| optional("touchpad", TouchDevice::create(identity)))
            .flatten();
        Ok(Self {
            fd,
            identity,
            motion,
            touch,
            effects: HashMap::new(),
            out: Vec::with_capacity(identity.buttons.len() + identity.axes.len() + 3),
        })
    }

    /// Sets the motion and fingers.
    fn sense(&mut self, sensors: &PadSensors) -> anyhow::Result<()> {
        if let (Some(device), Some(m)) = (&self.motion, &sensors.motion) {
            device.write(m)?;
        }
        if let Some(touch) = &mut self.touch
            && touch.fingers != sensors.fingers
        {
            touch.fingers = sensors.fingers;
            touch.write()?;
        }
        Ok(())
    }

    fn write(&mut self, state: &GamepadState) -> anyhow::Result<()> {
        let ev = event;
        let identity = self.identity;
        // The touchpad's press is on its own device.
        if let Some(touch) = &mut self.touch {
            let pressed = state.buttons & b::TOUCHPAD != 0;
            if touch.pressed != pressed {
                touch.pressed = pressed;
                touch.write()?;
            }
        }
        self.out.clear();
        for &(bit, key) in identity.buttons {
            self.out
                .push(ev(EV_KEY, key, (state.buttons & bit != 0) as i32));
        }
        if identity.digital_triggers {
            self.out.extend([
                ev(EV_KEY, BTN_TL2, (state.left_trigger >= TRIGGER_DOWN) as i32),
                ev(
                    EV_KEY,
                    BTN_TR2,
                    (state.right_trigger >= TRIGGER_DOWN) as i32,
                ),
            ]);
        }
        let hat = |minus: u32, plus: u32| {
            (state.buttons & plus != 0) as i32 - (state.buttons & minus != 0) as i32
        };
        // The wire's sticks are positive right and down, as every one of
        // these drivers reports them.
        match identity.style {
            Style::Xbox => self.out.extend([
                ev(EV_ABS, ABS_X, state.left_x as i32),
                ev(EV_ABS, ABS_Y, state.left_y as i32),
                ev(EV_ABS, ABS_RX, state.right_x as i32),
                ev(EV_ABS, ABS_RY, state.right_y as i32),
                ev(EV_ABS, ABS_Z, (state.left_trigger >> 8) as i32),
                ev(EV_ABS, ABS_RZ, (state.right_trigger >> 8) as i32),
            ]),
            Style::PlayStation => self.out.extend([
                ev(EV_ABS, ABS_X, stick_byte(state.left_x)),
                ev(EV_ABS, ABS_Y, stick_byte(state.left_y)),
                ev(EV_ABS, ABS_RX, stick_byte(state.right_x)),
                ev(EV_ABS, ABS_RY, stick_byte(state.right_y)),
                ev(EV_ABS, ABS_Z, (state.left_trigger >> 8) as i32),
                ev(EV_ABS, ABS_RZ, (state.right_trigger >> 8) as i32),
            ]),
            Style::Nintendo => {
                let full = |v: i16| (v as i32).max(-32767);
                self.out.extend([
                    ev(EV_ABS, ABS_X, full(state.left_x)),
                    ev(EV_ABS, ABS_Y, full(state.left_y)),
                    ev(EV_ABS, ABS_RX, full(state.right_x)),
                    ev(EV_ABS, ABS_RY, full(state.right_y)),
                ]);
            }
        }
        self.out.extend([
            ev(EV_ABS, ABS_HAT0X, hat(b::DPAD_LEFT, b::DPAD_RIGHT)),
            ev(EV_ABS, ABS_HAT0Y, hat(b::DPAD_UP, b::DPAD_DOWN)),
            ev(EV_SYN, SYN_REPORT, 0),
        ]);
        // The kernel passes on only what changed.
        send(&self.fd, &self.out).context("writing a state")
    }

    /// Answers the kernel's requests (effect uploads and erases) and turns
    /// plays and stops into rumble.
    fn read(&mut self, slot: u8, out: &mut Vec<(u8, Rumble)>) {
        // SAFETY: an all-zero `input_event` is valid.
        let mut ev: libc::input_event = unsafe { std::mem::zeroed() };
        loop {
            let size = size_of::<libc::input_event>();
            // SAFETY: `ev` is a writable `input_event` of `size` bytes, and
            // any bytes are a valid one.
            let bytes = unsafe { std::slice::from_raw_parts_mut((&raw mut ev).cast::<u8>(), size) };
            if self.fd.read(bytes).ok() != Some(size) {
                return; // nothing more now (EAGAIN), or the device is gone
            }
            match (ev.type_, ev.code) {
                (EV_UINPUT, UI_FF_UPLOAD) => self.upload(ev.value as u32),
                (EV_UINPUT, UI_FF_ERASE) => self.erase(ev.value as u32),
                (EV_FF, id) => {
                    let Some(&(strong, weak, length)) = self.effects.get(&(id as i16)) else {
                        continue;
                    };
                    let rumble = if ev.value > 0 {
                        // A length of 0 runs until stopped; a count over
                        // one repeats it.
                        let ms = match length {
                            0 => u16::MAX,
                            l => (l as u32 * ev.value as u32).min(u16::MAX as u32) as u16,
                        };
                        Rumble {
                            low: strong,
                            high: weak,
                            ms,
                        }
                    } else {
                        Rumble {
                            low: 0,
                            high: 0,
                            ms: 0,
                        }
                    };
                    out.push((slot, rumble));
                }
                _ => {}
            }
        }
    }

    fn upload(&mut self, request_id: u32) {
        // SAFETY: an all-zero `uinput_ff_upload` is valid (integers and an
        // array of integers standing in for the effect union).
        let mut up: libc::uinput_ff_upload = unsafe { std::mem::zeroed() };
        up.request_id = request_id;
        if ioctl(
            &self.fd,
            UI_BEGIN_FF_UPLOAD,
            &raw mut up as usize,
            "reading an effect",
        )
        .is_err()
        {
            return;
        }
        if up.effect.type_ == FF_RUMBLE {
            // SAFETY: for an FF_RUMBLE effect the union starts with
            // `ff_rumble_effect`, two u16s, and the array that stands in
            // for the union is aligned at least as strictly.
            let r = unsafe { &*up.effect.u.as_ptr().cast::<libc::ff_rumble_effect>() };
            self.effects.insert(
                up.effect.id,
                (
                    r.strong_magnitude,
                    r.weak_magnitude,
                    up.effect.replay.length,
                ),
            );
            up.retval = 0;
        } else {
            up.retval = -libc::EINVAL;
        }
        let _ = ioctl(
            &self.fd,
            UI_END_FF_UPLOAD,
            &raw const up as usize,
            "accepting an effect",
        );
    }

    fn erase(&mut self, request_id: u32) {
        let mut erase = libc::uinput_ff_erase {
            request_id,
            retval: 0,
            effect_id: 0,
        };
        if ioctl(
            &self.fd,
            UI_BEGIN_FF_ERASE,
            &raw mut erase as usize,
            "reading an erase",
        )
        .is_err()
        {
            return;
        }
        self.effects.remove(&(erase.effect_id as i16));
        erase.retval = 0;
        let _ = ioctl(
            &self.fd,
            UI_END_FF_ERASE,
            &raw const erase as usize,
            "erasing an effect",
        );
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        // Closing the descriptor destroys the device too; this says so.
        let _ = ioctl(&self.fd, UI_DEV_DESTROY, 0, "removing the controller");
    }
}

/// A controller, by the road it was made.
enum Made {
    Uinput(Pad),
    Uhid(crate::uhid::UhidPad),
}

impl Made {
    /// A DualShock 4 through the kernel's driver where that works, and
    /// otherwise through uinput, as everything else is.
    fn create(kind: GamepadKind, wanted: u16) -> anyhow::Result<Self> {
        if kind == GamepadKind::PlayStation {
            match crate::uhid::UhidPad::create(wanted) {
                Ok(pad) => {
                    crate::uhid::clear_fallback();
                    tracing::info!("a DualShock 4 was made through /dev/uhid");
                    return Ok(Self::Uhid(pad));
                }
                Err(e) => {
                    crate::uhid::record_fallback();
                    tracing::info!("a DualShock 4 falls back to uinput: {e:#}");
                }
            }
        }
        Ok(Self::Uinput(Pad::create(kind, wanted)?))
    }
}

/// Up to four virtual controllers.
pub struct UinputPads {
    pads: [Option<Made>; MAX_SLOTS as usize],
    /// Colors games set since the last look, heard with the rumble.
    lights: Vec<(u8, [u8; 3])>,
}

impl UinputPads {
    /// A system service's controllers go where its keyboard goes: only to
    /// the login screen or its owner's session. On a screen that became
    /// another account's they are taken away, and with them whatever was
    /// held.
    fn still_ours(&mut self) -> bool {
        if let Some(service) = crate::system::service()
            && crate::system::seat::ours(service.marker.owner_uid).is_err()
        {
            self.pads = Default::default();
            return false;
        }
        true
    }
}

impl VirtualGamepads for UinputPads {
    fn open() -> anyhow::Result<Self> {
        // Whether uinput can be opened at all, said now rather than when a
        // controller arrives.
        drop(open_uinput()?);
        Ok(Self {
            pads: Default::default(),
            lights: Vec::new(),
        })
    }

    fn describe(&self) -> String {
        format!(
            "{} (virtual controllers: Xbox 360, DualShock 4, Switch Pro); a DualShock 4 through {}",
            path().display(),
            if crate::uhid::status().through_driver {
                "/dev/uhid and the kernel's driver"
            } else {
                "uinput"
            }
        )
    }

    fn rumble(&self) -> bool {
        true
    }

    fn add(&mut self, slot: u8, kind: GamepadKind, wanted: u16) -> anyhow::Result<()> {
        let pad = self
            .pads
            .get_mut(slot as usize)
            .context("no such controller slot")?;
        *pad = None;
        *pad = Some(Made::create(kind, wanted)?);
        Ok(())
    }

    fn features(&self, slot: u8) -> crate::gamepad::PadFeatures {
        match self.pads.get(slot as usize) {
            Some(Some(Made::Uinput(pad))) => crate::gamepad::PadFeatures {
                motion: pad.motion.is_some(),
                touchpad: pad.touch.is_some(),
            },
            Some(Some(Made::Uhid(pad))) => pad.features(),
            _ => Default::default(),
        }
    }

    fn set(&mut self, slot: u8, state: &GamepadState) -> anyhow::Result<()> {
        if !self.still_ours() {
            return Ok(());
        }
        match self.pads.get_mut(slot as usize) {
            Some(Some(Made::Uinput(pad))) => pad.write(state),
            Some(Some(Made::Uhid(pad))) => pad.write(state),
            _ => Ok(()),
        }
    }

    fn set_sensors(&mut self, slot: u8, sensors: &PadSensors) -> anyhow::Result<()> {
        if !self.still_ours() {
            return Ok(());
        }
        match self.pads.get_mut(slot as usize) {
            Some(Some(Made::Uinput(pad))) => pad.sense(sensors),
            Some(Some(Made::Uhid(pad))) => pad.sense(sensors),
            _ => Ok(()),
        }
    }

    fn remove(&mut self, slot: u8) {
        if let Some(pad) = self.pads.get_mut(slot as usize) {
            *pad = None;
        }
    }

    fn poll_rumble(&mut self, out: &mut Vec<(u8, Rumble)>) {
        for (slot, pad) in self.pads.iter_mut().enumerate() {
            match pad {
                Some(Made::Uinput(pad)) => pad.read(slot as u8, out),
                Some(Made::Uhid(pad)) => pad.pump(slot as u8, out, &mut self.lights),
                None => {}
            }
        }
    }

    fn poll_lights(&mut self, out: &mut Vec<(u8, [u8; 3])>) {
        out.append(&mut self.lights);
    }
}
