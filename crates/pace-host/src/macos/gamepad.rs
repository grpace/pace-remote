//! Virtual game controllers on a Mac: one virtual HID device per
//! controller (`IOHIDUserDeviceCreateWithProperties`, macOS 10.15 and
//! later), which games that read controllers through IOKit or SDL take for
//! a controller plugged in. No driver extension is involved.
//!
//! macOS creates such a device only for a program signed with the
//! `com.apple.developer.hid.virtual.device` entitlement, a restricted one
//! that Apple grants to a Developer Program member through a provisioning
//! profile. The kernel checks it for every program, root's included
//! (`IOHIDResourceDeviceUserClient::initWithTask` in Apple's IOHIDFamily
//! source), so the system service gets no further than a person's own
//! host does. A build from source and today's ad-hoc signed app have none,
//! so `open` says so; the session goes on without controllers and the
//! viewer is told why (docs/macos.md, Game Controllers). A driver
//! extension (HIDDriverKit) is no way around it: it needs DriverKit's own
//! entitlements from Apple and this one as well.
//!
//! With the entitlement, every controller is a DualShock 4: the device a
//! real one is over USB (`crate::dualshock4`, the bytes the Linux host
//! hands its kernel), because that is the one controller macOS, SDL and
//! Steam all know without a driver of their own, and the one that carries
//! everything. A game's rumble comes back from it for every controller.
//! Presented as itself (the setting `gamepads-as-themselves`), a
//! PlayStation controller also carries its motion and touchpad, and the
//! color games give its light comes back. macOS marks the device's
//! transport "Virtual" whatever it is told, which a real controller's is
//! not; whether Apple's Game Controller framework lists it anyway has not
//! been run (docs/verification.md).
//!
//! Should macOS refuse the DualShock 4 and still make devices, a
//! controller falls back to the generic HID gamepad this host made before:
//! 21 buttons in `pace_protocol::gamepad::buttons` order, the sticks as X,
//! Y, Rx and Ry, and the triggers as Z and Rz. Nothing is passed back from
//! that one: macOS has no road for rumble to a controller it does not
//! know.

use crate::{
    dualshock4 as ds4,
    gamepad::{PadFeatures, Rumble},
    platform::VirtualGamepads,
};
use pace_protocol::gamepad::{GamepadKind, GamepadState, MAX_SLOTS, PadSensors, caps};
use std::{
    ffi::{CString, c_char, c_long, c_void},
    sync::Mutex,
};

type GetReport = unsafe extern "C" fn(*mut c_void, u32, u32, *mut u8, *mut c_long) -> i32;
type SetReport = unsafe extern "C" fn(*mut c_void, u32, u32, *const u8, c_long) -> i32;

unsafe extern "C" {
    fn pace_hid_entitled() -> i32;
    fn pace_hid_create(
        descriptor: *const u8,
        len: usize,
        name: *const c_char,
        maker: *const c_char,
        serial: *const c_char,
        mark: *const c_char,
        vendor: u32,
        product: u32,
        version: u32,
        get: Option<GetReport>,
        set: Option<SetReport>,
        user: *mut c_void,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut c_void;
    fn pace_hid_send(device: *mut c_void, report: *const u8, len: usize) -> i32;
    fn pace_hid_destroy(device: *mut c_void) -> i32;
}

/// Whether this program is signed with Apple's entitlement for virtual HID
/// devices.
pub fn entitled() -> bool {
    // SAFETY: reads this process's own signature; no arguments.
    unsafe { pace_hid_entitled() != 0 }
}

/// What the host says when it is not.
const NOT_ENTITLED: &str = "this copy of Pace Remote is not signed with Apple's entitlement for \
    virtual controllers (com.apple.developer.hid.virtual.device), which macOS asks of every \
    program that adds one";

/// IOKit's report types and results, as the callbacks see them.
const REPORT_OUTPUT: u32 = 1;
const REPORT_FEATURE: u32 = 2;
const IO_RETURN_UNSUPPORTED: i32 = 0xE000_02C7_u32 as i32;

/// Buttons in the generic report: every bit of
/// `pace_protocol::gamepad::buttons`.
const BUTTONS: u8 = 21;

/// The generic gamepad's report descriptor (HID 1.11): `BUTTONS` buttons
/// and three bits of padding, four signed 16-bit stick axes (X, Y, Rx,
/// Ry; positive right and down, as the wire has them) and two unsigned
/// 16-bit triggers (Z, Rz).
const GENERIC: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x05, // Usage (Game Pad)
    0xA1, 0x01, // Collection (Application)
    0x05, 0x09, //   Usage Page (Button)
    0x19, 0x01, //   Usage Minimum (1)
    0x29, BUTTONS, //   Usage Maximum (21)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0x01, //   Logical Maximum (1)
    0x75, 0x01, //   Report Size (1)
    0x95, BUTTONS, //   Report Count (21)
    0x81, 0x02, //   Input (Data, Variable, Absolute)
    0x75, 0x03, //   Report Size (3)
    0x95, 0x01, //   Report Count (1)
    0x81, 0x03, //   Input (Constant): padding to 3 bytes
    0x05, 0x01, //   Usage Page (Generic Desktop)
    0x09, 0x30, //   Usage (X)
    0x09, 0x31, //   Usage (Y)
    0x09, 0x33, //   Usage (Rx)
    0x09, 0x34, //   Usage (Ry)
    0x16, 0x00, 0x80, //   Logical Minimum (-32768)
    0x26, 0xFF, 0x7F, //   Logical Maximum (32767)
    0x75, 0x10, //   Report Size (16)
    0x95, 0x04, //   Report Count (4)
    0x81, 0x02, //   Input (Data, Variable, Absolute)
    0x09, 0x32, //   Usage (Z)
    0x09, 0x35, //   Usage (Rz)
    0x15, 0x00, //   Logical Minimum (0)
    0x27, 0xFF, 0xFF, 0x00, 0x00, //   Logical Maximum (65535)
    0x75, 0x10, //   Report Size (16)
    0x95, 0x02, //   Report Count (2)
    0x81, 0x02, //   Input (Data, Variable, Absolute)
    0xC0, // End Collection
];

/// Bytes in one generic input report: 3 of buttons, 8 of sticks, 4 of
/// triggers.
const GENERIC_LEN: usize = 15;

/// One generic report from a controller's state, laid out as `GENERIC`
/// says.
fn generic_report(state: &GamepadState) -> [u8; GENERIC_LEN] {
    let mut out = [0u8; GENERIC_LEN];
    let buttons = state.buttons & ((1 << BUTTONS) - 1);
    out[..3].copy_from_slice(&buttons.to_le_bytes()[..3]);
    for (i, axis) in [state.left_x, state.left_y, state.right_x, state.right_y]
        .into_iter()
        .enumerate()
    {
        out[3 + 2 * i..5 + 2 * i].copy_from_slice(&axis.to_le_bytes());
    }
    out[11..13].copy_from_slice(&state.left_trigger.to_le_bytes());
    out[13..15].copy_from_slice(&state.right_trigger.to_le_bytes());
    out
}

/// What a virtual device is told it is.
struct Identity<'a> {
    descriptor: &'a [u8],
    name: &'a str,
    maker: &'a str,
    serial: &'a str,
    vendor: u32,
    product: u32,
    version: u32,
}

/// A plugged-in virtual device.
struct Device(*mut c_void);

impl Device {
    /// Plugs one in. `heard` is where what programs ask of it goes, and
    /// must stay alive until [`Device::unplug`] says it may go.
    fn plug(identity: &Identity, heard: Option<*const Heard>) -> anyhow::Result<Self> {
        let text = |s: &str| CString::new(s).unwrap_or_default();
        let (name, maker, serial) = (
            text(identity.name),
            text(identity.maker),
            text(identity.serial),
        );
        // What tells a viewer on this Mac that the device is this host's.
        let mark = text(pace_protocol::gamepad::MAC_VIRTUAL_PROPERTY);
        let mut err = [0 as c_char; 256];
        // SAFETY: the descriptor and strings are valid for the call; `err`
        // is writable for its length; `heard`, when given, outlives the
        // device (see `unplug`), and the callbacks only read it.
        let device = unsafe {
            pace_hid_create(
                identity.descriptor.as_ptr(),
                identity.descriptor.len(),
                name.as_ptr(),
                maker.as_ptr(),
                serial.as_ptr(),
                mark.as_ptr(),
                identity.vendor,
                identity.product,
                identity.version,
                heard.map(|_| get_report as GetReport),
                heard.map(|_| set_report as SetReport),
                heard.map_or(std::ptr::null_mut(), |h| h as *mut c_void),
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if device.is_null() {
            // SAFETY: the shim NUL-terminates within the zeroed buffer.
            let why = unsafe { std::ffi::CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
            anyhow::bail!("{why}");
        }
        Ok(Self(device))
    }

    fn send(&self, report: &[u8]) -> anyhow::Result<()> {
        // SAFETY: a live device and a report valid for the call.
        let status = unsafe { pace_hid_send(self.0, report.as_ptr(), report.len()) };
        if status != 0 {
            anyhow::bail!("macOS did not take the controller's state (IOReturn {status:#x})");
        }
        Ok(())
    }

    /// Unplugs it. `true` once nothing will call back again.
    fn unplug(self) -> bool {
        // SAFETY: a device from `pace_hid_create`, given up once.
        unsafe { pace_hid_destroy(self.0) == 0 }
    }
}

/// What programs asked of a DualShock 4 since the last look, and what it
/// answers them with. Shared with the device's queue.
struct Heard {
    address: [u8; 6],
    asked: Mutex<Vec<ds4::Output>>,
}

/// A program reads a report: the feature reports a DualShock 4 has.
unsafe extern "C" fn get_report(
    user: *mut c_void,
    kind: u32,
    id: u32,
    report: *mut u8,
    len: *mut c_long,
) -> i32 {
    if kind != REPORT_FEATURE || id > u8::MAX as u32 || report.is_null() || len.is_null() {
        return IO_RETURN_UNSUPPORTED;
    }
    // SAFETY: `user` is the `Heard` its controller keeps alive until the
    // device's queue has stopped; `len` is the shim's own variable.
    let (heard, room) = unsafe { (&*(user as *const Heard), (*len).max(0) as usize) };
    let mut answer = [0u8; ds4::FEATURE_MAX];
    let size = ds4::feature(id as u8, &heard.address, &mut answer).min(room);
    if size == 0 {
        return IO_RETURN_UNSUPPORTED;
    }
    // SAFETY: `report` has room for `room` bytes, and `size` is no more.
    unsafe {
        std::ptr::copy_nonoverlapping(answer.as_ptr(), report, size);
        *len = size as c_long;
    }
    0
}

/// A program writes a report: a game's rumble and light.
unsafe extern "C" fn set_report(
    user: *mut c_void,
    kind: u32,
    id: u32,
    report: *const u8,
    len: c_long,
) -> i32 {
    if kind != REPORT_OUTPUT || report.is_null() || len <= 0 {
        // A feature report written to it changes nothing here.
        return 0;
    }
    // SAFETY: as in `get_report`; `report` holds `len` bytes for the call.
    let (heard, data) = unsafe {
        (
            &*(user as *const Heard),
            std::slice::from_raw_parts(report, len as usize),
        )
    };
    // A report arrives with its number first, as the program sent it. One
    // without is given it back.
    let mut numbered = [0u8; 64];
    let asked = ds4::output(data).or_else(|| {
        if id != ds4::OUTPUT_REPORT as u32 || data.len() >= numbered.len() {
            return None;
        }
        numbered[0] = ds4::OUTPUT_REPORT;
        numbered[1..=data.len()].copy_from_slice(data);
        ds4::output(&numbered[..=data.len()])
    });
    if let Some(asked) = asked
        && let Ok(mut all) = heard.asked.lock()
    {
        all.push(asked);
    }
    0
}

/// A DualShock 4, plugged in.
struct DualShock {
    device: Option<Device>,
    /// Shared with the device's queue; freed when the device is gone.
    heard: *mut Heard,
    report: ds4::Report,
    /// The viewer's controller is a PlayStation one presented as itself:
    /// its motion, touchpad and light are carried, each if it has it.
    features: PadFeatures,
    lit: bool,
    /// What was last passed on, so a report repeating it passes nothing.
    motors: (u8, u8),
    light: Option<[u8; 3]>,
}

impl DualShock {
    fn plug(itself: bool, wanted: u16) -> anyhow::Result<Self> {
        let mut random = [0u8; 6];
        // SAFETY: `random` is writable for its whole length.
        unsafe { libc::arc4random_buf(random.as_mut_ptr().cast(), random.len()) };
        let address = ds4::address_from(random);
        let heard = Box::into_raw(Box::new(Heard {
            address,
            asked: Mutex::new(Vec::new()),
        }));
        let identity = Identity {
            descriptor: ds4::DESCRIPTOR,
            name: "Wireless Controller",
            maker: "Sony Interactive Entertainment",
            serial: &ds4::address_text(&address),
            vendor: ds4::VENDOR,
            product: ds4::PRODUCT,
            version: 0x0100,
        };
        let device = match Device::plug(&identity, Some(heard)) {
            Ok(device) => device,
            Err(e) => {
                // SAFETY: no device was made, so nothing else holds it.
                drop(unsafe { Box::from_raw(heard) });
                return Err(e);
            }
        };
        let mut pad = Self {
            device: Some(device),
            heard,
            report: ds4::Report::new(),
            features: PadFeatures {
                motion: itself && wanted & caps::MOTION != 0,
                touchpad: itself && wanted & caps::TOUCHPAD != 0,
            },
            lit: itself,
            motors: (0, 0),
            light: None,
        };
        pad.write(&GamepadState::default())?;
        Ok(pad)
    }

    fn write(&mut self, state: &GamepadState) -> anyhow::Result<()> {
        let Some(device) = &self.device else {
            return Ok(());
        };
        self.report.write(state, |report| device.send(report))
    }

    fn sense(&mut self, sensors: &PadSensors) -> anyhow::Result<()> {
        let Some(device) = &self.device else {
            return Ok(());
        };
        self.report.sense(sensors, |report| device.send(report))
    }

    /// What games asked since the last look.
    fn asked(&mut self, slot: u8, rumble: &mut Vec<(u8, Rumble)>, lights: &mut Vec<(u8, [u8; 3])>) {
        // SAFETY: `heard` lives until this controller is dropped.
        let asked = match unsafe { &*self.heard }.asked.lock() {
            Ok(mut all) => std::mem::take(&mut *all),
            Err(_) => return,
        };
        for asked in asked {
            if let Some(motors) = asked.motors
                && motors != self.motors
            {
                self.motors = motors;
                rumble.push((slot, Rumble::held(motors)));
            }
            // Black before any color is a program's blank first report,
            // not a game's choice: the viewer's light stays as it was.
            if let Some(color) = asked.light
                && self.lit
                && self.light != Some(color)
                && (self.light.is_some() || color != [0, 0, 0])
            {
                self.light = Some(color);
                lights.push((slot, color));
            }
        }
    }
}

impl Drop for DualShock {
    fn drop(&mut self) {
        let stopped = self.device.take().is_none_or(Device::unplug);
        if stopped {
            // SAFETY: made by `Box::into_raw` in `plug`, and the device's
            // queue, the only other reader, has stopped.
            drop(unsafe { Box::from_raw(self.heard) });
        }
        // Otherwise it is left, for a queue that may still read it.
    }
}

/// The generic gamepad, plugged in.
struct Generic(Option<Device>);

impl Generic {
    fn plug(slot: u8) -> anyhow::Result<Self> {
        let device = Device::plug(
            &Identity {
                descriptor: GENERIC,
                name: "Pace Remote Controller",
                maker: "Pace Remote",
                serial: &format!("pace-remote-{slot}"),
                vendor: 0,
                product: 0,
                version: 0,
            },
            None,
        )?;
        device.send(&generic_report(&GamepadState::default()))?;
        Ok(Self(Some(device)))
    }
}

impl Drop for Generic {
    fn drop(&mut self) {
        if let Some(device) = self.0.take() {
            device.unplug();
        }
    }
}

enum Pad {
    DualShock(DualShock),
    Generic(Generic),
}

pub struct MacPads {
    pads: [Option<Pad>; MAX_SLOTS as usize],
    /// Colors games set since the last look, heard with the rumble.
    lights: Vec<(u8, [u8; 3])>,
}

// SAFETY: the devices are used only from the controller thread that owns
// this value; IOKit's calls on them are thread-safe, and what a device's
// queue shares with it is behind a lock.
unsafe impl Send for MacPads {}

impl VirtualGamepads for MacPads {
    fn open() -> anyhow::Result<Self> {
        // The entitlement is the only thing that decides, and reading this
        // program's own signature finds out without plugging anything in.
        if !entitled() {
            anyhow::bail!("{NOT_ENTITLED}");
        }
        Ok(Self {
            pads: Default::default(),
            lights: Vec::new(),
        })
    }

    fn describe(&self) -> String {
        "signed with Apple's entitlement: each controller is a virtual DualShock 4 (IOKit), with \
         rumble; presented as itself, a PlayStation controller also carries motion, touchpad \
         and light"
            .to_owned()
    }

    fn rumble(&self) -> bool {
        true
    }

    fn add(&mut self, slot: u8, kind: GamepadKind, wanted: u16) -> anyhow::Result<()> {
        let Some(place) = self.pads.get_mut(slot as usize) else {
            anyhow::bail!("no controller slot {slot}");
        };
        *place = None;
        // `kind` is PlayStation only for one presented as itself.
        let pad = match DualShock::plug(kind == GamepadKind::PlayStation, wanted) {
            Ok(pad) => Pad::DualShock(pad),
            Err(e) => {
                tracing::info!("a controller falls back to a generic gamepad: {e:#}");
                Pad::Generic(Generic::plug(slot)?)
            }
        };
        *place = Some(pad);
        Ok(())
    }

    fn features(&self, slot: u8) -> PadFeatures {
        match self.pads.get(slot as usize) {
            Some(Some(Pad::DualShock(pad))) => pad.features,
            _ => PadFeatures::default(),
        }
    }

    fn set_sensors(&mut self, slot: u8, sensors: &PadSensors) -> anyhow::Result<()> {
        match self.pads.get_mut(slot as usize) {
            Some(Some(Pad::DualShock(pad))) => pad.sense(sensors),
            _ => Ok(()),
        }
    }

    fn set(&mut self, slot: u8, state: &GamepadState) -> anyhow::Result<()> {
        match self.pads.get_mut(slot as usize) {
            Some(Some(Pad::DualShock(pad))) => pad.write(state),
            Some(Some(Pad::Generic(Generic(Some(device))))) => device.send(&generic_report(state)),
            _ => Ok(()),
        }
    }

    fn remove(&mut self, slot: u8) {
        if let Some(place) = self.pads.get_mut(slot as usize) {
            *place = None;
        }
    }

    fn poll_rumble(&mut self, out: &mut Vec<(u8, Rumble)>) {
        for (slot, pad) in self.pads.iter_mut().enumerate() {
            if let Some(Pad::DualShock(pad)) = pad {
                pad.asked(slot as u8, out, &mut self.lights);
            }
        }
    }

    fn poll_lights(&mut self, out: &mut Vec<(u8, [u8; 3])>) {
        out.append(&mut self.lights);
    }
}
