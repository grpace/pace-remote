//! A DualShock 4's USB side, as bytes: its report descriptor, the input
//! report a controller's state, motion and fingers make, the feature
//! reports a system asks for, and the output report a game's rumble and
//! light arrive in.
//!
//! Two hosts play the controller this way, each handing these bytes to its
//! system's own road for a HID device made in software: Linux through
//! `/dev/uhid` (`crate::uhid`), where the kernel's driver takes it, and
//! macOS through IOKit (`crate::macos::gamepad`). Nothing here touches a
//! system. Windows speaks to its driver in the driver's own structures
//! (`crate::windows::ds4`).
//!
//! The layouts are the controller's USB protocol.

use pace_protocol::gamepad::{FINGERS, GamepadState, PadFinger, PadSensors, buttons as b};

pub const VENDOR: u32 = 0x054c;
pub const PRODUCT: u32 = 0x09cc;
/// The name `/dev/uhid` gives the device (the Mac names its own in
/// `crate::macos::gamepad`).
#[cfg(target_os = "linux")]
pub const NAME: &str = "Sony Interactive Entertainment Wireless Controller";

pub const INPUT_REPORT: u8 = 0x01;
pub const INPUT_SIZE: usize = 64;
pub const OUTPUT_REPORT: u8 = 0x05;
pub const FEATURE_CALIBRATION: u8 = 0x02;
pub const FEATURE_PAIRING: u8 = 0x12;
pub const FEATURE_FIRMWARE: u8 = 0xa3;
/// Where an older driver reads the address instead.
pub const FEATURE_PAIRING_OLD: u8 = 0x81;
/// The longest feature report, its number included.
pub const FEATURE_MAX: usize = 49;

/// Output report: which of its parts are meant.
const OUTPUT_MOTORS: u8 = 0x01;
const OUTPUT_LIGHT: u8 = 0x02;

/// Offsets in the input report.
const AT_BUTTONS: usize = 5;
const AT_TRIGGERS: usize = 8;
const AT_CLOCK: usize = 10;
const AT_GYRO: usize = 13;
const AT_ACCEL: usize = 19;
const AT_STATUS: usize = 30;
const AT_TOUCH_REPORTS: usize = 33;
const AT_FINGERS: usize = 35;

/// A finger slot with nobody on it.
const NO_FINGER: u8 = 0x80;
/// Plugged in and full: the wire carries no battery, and a game should not
/// warn that one is running out.
const STATUS_WIRED_FULL: u8 = 0x1b;

/// A DualShock 4's touch surface, in its own units.
const TOUCH_WIDTH: u32 = 1920;
const TOUCH_HEIGHT: u32 = 942;

/// The calibration this controller reports. Raw gyro is then the wire's
/// 1/16 degree a second and raw acceleration its 1/8192 g, unchanged, by
/// the Linux driver's formula and by SDL's: a rate of `GYRO_SPEED` reads as
/// `GYRO_RANGE`, and one g as `ACCEL_G`.
const GYRO_SPEED: i16 = 512;
const GYRO_RANGE: i16 = GYRO_SPEED * pace_protocol::gamepad::GYRO_PER_DEG_S as i16;
const ACCEL_G: i16 = 8192;

/// How far a trigger is pulled before its digital L2 or R2 reads pressed.
const TRIGGER_DOWN: u16 = 0x2000;

/// The controller's HID report descriptor, written for this device: the
/// layout of the USB input report, the output report, and the three
/// feature reports a driver reads.
#[rustfmt::skip]
pub const DESCRIPTOR: &[u8] = &[
    0x05, 0x01,             // Usage Page (Generic Desktop)
    0x09, 0x05,             // Usage (Game Pad)
    0xa1, 0x01,             // Collection (Application)
    0x85, INPUT_REPORT,     //   Report ID
    0x09, 0x30, 0x09, 0x31, //   Usage (X), (Y)
    0x09, 0x32, 0x09, 0x35, //   Usage (Z), (Rz): the right stick
    0x15, 0x00,             //   Logical Minimum (0)
    0x26, 0xff, 0x00,       //   Logical Maximum (255)
    0x75, 0x08, 0x95, 0x04, //   Report Size (8), Count (4)
    0x81, 0x02,             //   Input (Data, Var, Abs)
    0x09, 0x39,             //   Usage (Hat Switch)
    0x15, 0x00, 0x25, 0x07, //   Logical 0 to 7
    0x35, 0x00,             //   Physical Minimum (0)
    0x46, 0x3b, 0x01,       //   Physical Maximum (315)
    0x65, 0x14,             //   Unit (Degrees)
    0x75, 0x04, 0x95, 0x01, //   Report Size (4), Count (1)
    0x81, 0x42,             //   Input (Data, Var, Abs, Null)
    0x65, 0x00,             //   Unit (None)
    0x05, 0x09,             //   Usage Page (Button)
    0x19, 0x01, 0x29, 0x0e, //   Usage (1 to 14)
    0x15, 0x00, 0x25, 0x01, //   Logical 0 to 1
    0x75, 0x01, 0x95, 0x0e, //   Report Size (1), Count (14)
    0x81, 0x02,             //   Input (Data, Var, Abs)
    0x06, 0x00, 0xff,       //   Usage Page (Vendor)
    0x09, 0x20,             //   Usage: the report counter
    0x75, 0x06, 0x95, 0x01, //   Report Size (6), Count (1)
    0x15, 0x00, 0x25, 0x3f, //   Logical 0 to 63
    0x81, 0x02,             //   Input (Data, Var, Abs)
    0x05, 0x01,             //   Usage Page (Generic Desktop)
    0x09, 0x33, 0x09, 0x34, //   Usage (Rx), (Ry): the triggers
    0x15, 0x00,             //   Logical Minimum (0)
    0x26, 0xff, 0x00,       //   Logical Maximum (255)
    0x75, 0x08, 0x95, 0x02, //   Report Size (8), Count (2)
    0x81, 0x02,             //   Input (Data, Var, Abs)
    0x06, 0x00, 0xff,       //   Usage Page (Vendor)
    0x09, 0x21, 0x95, 0x36, //   Usage, Count (54): sensors, status, touch
    0x81, 0x02,             //   Input (Data, Var, Abs)
    0x85, OUTPUT_REPORT,    //   Report ID
    0x09, 0x22, 0x95, 0x1f, //   Usage, Count (31)
    0x91, 0x02,             //   Output (Data, Var, Abs)
    0x85, FEATURE_CALIBRATION,
    0x09, 0x24, 0x95, 0x24, //   Usage, Count (36)
    0xb1, 0x02,             //   Feature (Data, Var, Abs)
    0x85, FEATURE_PAIRING,
    0x09, 0x25, 0x95, 0x0f, //   Usage, Count (15)
    0xb1, 0x02,             //   Feature (Data, Var, Abs)
    0x85, FEATURE_FIRMWARE,
    0x09, 0x26, 0x95, 0x30, //   Usage, Count (48)
    0xb1, 0x02,             //   Feature (Data, Var, Abs)
    0xc0,                   // End Collection
];

/// A wire stick (-32768 to 32767) as 0 to 255, centered at 128.
fn stick_byte(v: i16) -> u8 {
    ((v as i32 + 32768) >> 8) as u8
}

/// The hat's value for the D-pad: 0 is up, clockwise, 8 is centered.
fn hat(buttons: u32) -> u8 {
    let held = |bit| buttons & bit != 0;
    let x = held(b::DPAD_RIGHT) as i8 - held(b::DPAD_LEFT) as i8;
    let y = held(b::DPAD_DOWN) as i8 - held(b::DPAD_UP) as i8;
    match (x, y) {
        (0, -1) => 0,
        (1, -1) => 1,
        (1, 0) => 2,
        (1, 1) => 3,
        (0, 1) => 4,
        (-1, 1) => 5,
        (-1, 0) => 6,
        (-1, -1) => 7,
        _ => 8,
    }
}

/// One finger in the report's packing: a contact byte, then twelve bits of
/// x and twelve of y.
fn put_finger(to: &mut [u8], finger: Option<PadFinger>) {
    let Some(f) = finger else {
        to[0] = NO_FINGER;
        return;
    };
    let x = f.x as u32 * (TOUCH_WIDTH - 1) / u16::MAX as u32;
    let y = f.y as u32 * (TOUCH_HEIGHT - 1) / u16::MAX as u32;
    to[0] = f.id & 0x7f;
    to[1] = x as u8;
    to[2] = ((x >> 8) & 0x0f) as u8 | ((y & 0x0f) << 4) as u8;
    to[3] = (y >> 4) as u8;
}

/// The calibration feature report, by the USB layout.
fn calibration() -> [u8; 37] {
    let mut r = [0u8; 37];
    r[0] = FEATURE_CALIBRATION;
    let mut put = |at: usize, v: i16| r[at..at + 2].copy_from_slice(&v.to_le_bytes());
    // The three biases, from byte 1, stay zero. Each axis's plus and minus:
    for at in [7, 11, 15] {
        put(at, GYRO_RANGE);
        put(at + 2, -GYRO_RANGE);
    }
    put(19, GYRO_SPEED);
    put(21, GYRO_SPEED);
    for at in [23, 27, 31] {
        put(at, ACCEL_G);
        put(at + 2, -ACCEL_G);
    }
    r
}

/// Six random bytes for a controller's address, in the order the pairing
/// report carries them (last byte first), marked as locally assigned.
/// `random` is the system's source of them.
pub fn address_from(mut random: [u8; 6]) -> [u8; 6] {
    random[5] = (random[5] & 0xfe) | 0x02;
    random
}

/// An address as it is written, first byte first.
pub fn address_text(address: &[u8; 6]) -> String {
    format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        address[5], address[4], address[3], address[2], address[1], address[0]
    )
}

/// Answers a request for feature report `number` into `out`, which holds
/// at least `FEATURE_MAX` bytes: how many were written, the report's
/// number first, or 0 for a report this controller has not.
pub fn feature(number: u8, address: &[u8; 6], out: &mut [u8]) -> usize {
    let size = match number {
        FEATURE_CALIBRATION => 37,
        FEATURE_PAIRING => 16,
        FEATURE_PAIRING_OLD => 7,
        FEATURE_FIRMWARE => 49,
        _ => return 0,
    };
    let out = &mut out[..size];
    out.fill(0);
    match number {
        FEATURE_CALIBRATION => out.copy_from_slice(&calibration()),
        FEATURE_PAIRING | FEATURE_PAIRING_OLD => {
            out[0] = number;
            out[1..7].copy_from_slice(address);
        }
        _ => out[0] = number,
    }
    size
}

/// What an output report asks of the controller: each part only when the
/// report means it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Output {
    /// The strong motor, then the weak one, 0 to 255.
    pub motors: Option<(u8, u8)>,
    pub light: Option<[u8; 3]>,
}

/// Reads an output report, its number first. `None` for anything else.
pub fn output(data: &[u8]) -> Option<Output> {
    if data.len() < 9 || data[0] != OUTPUT_REPORT {
        return None;
    }
    let flags = data[1];
    Some(Output {
        motors: (flags & OUTPUT_MOTORS != 0).then_some((data[5], data[4])),
        light: (flags & OUTPUT_LIGHT != 0).then_some([data[6], data[7], data[8]]),
    })
}

/// The input report of one controller, as it now stands.
pub struct Report {
    bytes: [u8; INPUT_SIZE],
    /// Which finger the report shows in each slot.
    shown: [Option<u8>; FINGERS],
    counter: u8,
}

impl Default for Report {
    fn default() -> Self {
        Self::new()
    }
}

impl Report {
    /// A controller at rest, on a cable, nobody touching it.
    pub fn new() -> Self {
        let mut bytes = [0u8; INPUT_SIZE];
        bytes[0] = INPUT_REPORT;
        bytes[1..5].fill(0x80);
        bytes[AT_BUTTONS] = 8;
        bytes[AT_STATUS] = STATUS_WIRED_FULL;
        bytes[AT_TOUCH_REPORTS] = 1;
        bytes[AT_FINGERS] = NO_FINGER;
        bytes[AT_FINGERS + 4] = NO_FINGER;
        Self {
            bytes,
            shown: [None; FINGERS],
            counter: 0,
        }
    }

    /// The report to hand the system now: as it stands, counted.
    fn next(&mut self) -> &[u8; INPUT_SIZE] {
        self.counter = (self.counter + 1) & 0x3f;
        let held = self.bytes[AT_BUTTONS + 2] & 0x03;
        self.bytes[AT_BUTTONS + 2] = held | (self.counter << 2);
        &self.bytes
    }

    /// Sets the sticks, triggers and buttons, and hands the report to
    /// `send`.
    pub fn write(
        &mut self,
        s: &GamepadState,
        send: impl FnOnce(&[u8; INPUT_SIZE]) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let held = |bit: u32, value: u8| if s.buttons & bit != 0 { value } else { 0 };
        let r = &mut self.bytes;
        r[1] = stick_byte(s.left_x);
        r[2] = stick_byte(s.left_y);
        r[3] = stick_byte(s.right_x);
        r[4] = stick_byte(s.right_y);
        r[AT_BUTTONS] = hat(s.buttons)
            | held(b::WEST, 0x10)
            | held(b::SOUTH, 0x20)
            | held(b::EAST, 0x40)
            | held(b::NORTH, 0x80);
        r[AT_BUTTONS + 1] = held(b::LEFT_SHOULDER, 0x01)
            | held(b::RIGHT_SHOULDER, 0x02)
            | if s.left_trigger >= TRIGGER_DOWN {
                0x04
            } else {
                0
            }
            | if s.right_trigger >= TRIGGER_DOWN {
                0x08
            } else {
                0
            }
            | held(b::BACK, 0x10)
            | held(b::START, 0x20)
            | held(b::LEFT_STICK, 0x40)
            | held(b::RIGHT_STICK, 0x80);
        r[AT_BUTTONS + 2] =
            (r[AT_BUTTONS + 2] & !0x03) | held(b::GUIDE, 0x01) | held(b::TOUCHPAD, 0x02);
        r[AT_TRIGGERS] = (s.left_trigger >> 8) as u8;
        r[AT_TRIGGERS + 1] = (s.right_trigger >> 8) as u8;
        send(self.next())
    }

    /// Sets the motion and fingers, and hands the report to `send`: twice
    /// when a finger gives its slot to another, which is shown lifting
    /// first, because a driver tells fingers apart only by a slot going
    /// empty.
    pub fn sense(
        &mut self,
        sensors: &PadSensors,
        mut send: impl FnMut(&[u8; INPUT_SIZE]) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        if let Some(m) = &sensors.motion {
            // The report's clock counts in units of 16/3 microseconds.
            let clock = (m.time_us as u64 * 3 / 16) as u16;
            self.bytes[AT_CLOCK..AT_CLOCK + 2].copy_from_slice(&clock.to_le_bytes());
            for (i, v) in m.gyro.iter().enumerate() {
                let at = AT_GYRO + i * 2;
                self.bytes[at..at + 2].copy_from_slice(&v.to_le_bytes());
            }
            for (i, v) in m.accel.iter().enumerate() {
                let at = AT_ACCEL + i * 2;
                self.bytes[at..at + 2].copy_from_slice(&v.to_le_bytes());
            }
        }
        let mut lifted = false;
        for i in 0..FINGERS {
            if matches!((self.shown[i], sensors.fingers[i]), (Some(id), Some(f)) if id != f.id) {
                self.bytes[AT_FINGERS + i * 4] = NO_FINGER;
                lifted = true;
            }
        }
        if lifted {
            send(self.next())?;
        }
        for i in 0..FINGERS {
            put_finger(&mut self.bytes[AT_FINGERS + i * 4..], sensors.fingers[i]);
            self.shown[i] = sensors.fingers[i].map(|f| f.id);
        }
        send(self.next())
    }
}
