//! A virtual HID keyboard, for typing where macOS turns away posted keys:
//! its login window and lock screen hold Secure Event Input, which drops
//! every key a program posts with CGEvent, and lets a keyboard's own
//! through. A virtual HID device is a keyboard to macOS.
//!
//! It takes Apple's `com.apple.developer.hid.virtual.device` entitlement,
//! as virtual game controllers do (`super::gamepad`), so it is used only by
//! a copy signed with it ([`super::gamepad::entitled`]); every other copy
//! types as before, and the viewer is told the sign-in screen can be seen
//! and not typed at (`crate::system::mac`). Not yet run: no copy has the
//! entitlement (docs/verification.md).

use std::ffi::{CString, c_char, c_long, c_void};

type GetReport = unsafe extern "C" fn(*mut c_void, u32, u32, *mut u8, *mut c_long) -> i32;
type SetReport = unsafe extern "C" fn(*mut c_void, u32, u32, *const u8, c_long) -> i32;

unsafe extern "C" {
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

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

/// Whether some program (loginwindow, a password field) holds Secure Event
/// Input now, so posted keys are dropped.
pub fn secure_input() -> bool {
    // SAFETY: no arguments; reads the window server's state.
    unsafe { IsSecureEventInputEnabled() != 0 }
}

/// Whether this copy may make one: read once, since keys ask each time.
pub fn entitled() -> bool {
    static ENTITLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENTITLED.get_or_init(super::gamepad::entitled)
}

/// The USB boot keyboard's report descriptor (HID 1.11, appendix B.1):
/// a byte of modifiers, a reserved byte, and six keys held.
const DESCRIPTOR: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x06, // Usage (Keyboard)
    0xA1, 0x01, // Collection (Application)
    0x05, 0x07, //   Usage Page (Keyboard)
    0x19, 0xE0, //   Usage Minimum (Left Control)
    0x29, 0xE7, //   Usage Maximum (Right GUI)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0x01, //   Logical Maximum (1)
    0x75, 0x01, //   Report Size (1)
    0x95, 0x08, //   Report Count (8)
    0x81, 0x02, //   Input (Data, Variable, Absolute): modifiers
    0x95, 0x01, //   Report Count (1)
    0x75, 0x08, //   Report Size (8)
    0x81, 0x03, //   Input (Constant): reserved
    0x95, 0x06, //   Report Count (6)
    0x75, 0x08, //   Report Size (8)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0xE7, //   Logical Maximum (231)
    0x19, 0x00, //   Usage Minimum (0)
    0x29, 0xE7, //   Usage Maximum (231)
    0x81, 0x00, //   Input (Data, Array): keys held
    0xC0, // End Collection
];

/// A virtual keyboard, removed when dropped.
pub struct HidKeyboard {
    device: *mut c_void,
    modifiers: u8,
    held: Vec<u8>,
}

// SAFETY: the device is used only from the thread that owns the injector;
// IOKit's user device is not tied to a thread.
unsafe impl Send for HidKeyboard {}

impl HidKeyboard {
    /// Makes one, where this copy is entitled to.
    pub fn open() -> anyhow::Result<Self> {
        anyhow::ensure!(
            super::gamepad::entitled(),
            "this copy isn't signed with Apple's entitlement for virtual HID devices"
        );
        let text = |s: &str| CString::new(s).expect("no NUL");
        let (name, maker, serial, mark) = (
            text("Pace Remote Keyboard"),
            text("Pace Remote"),
            text("pace-remote-keyboard"),
            text("pace-remote"),
        );
        let mut err = [0 as c_char; 256];
        // SAFETY: the descriptor and strings are valid for the call; `err`
        // is writable for its length; no callbacks are given.
        let device = unsafe {
            pace_hid_create(
                DESCRIPTOR.as_ptr(),
                DESCRIPTOR.len(),
                name.as_ptr(),
                maker.as_ptr(),
                serial.as_ptr(),
                mark.as_ptr(),
                0,
                0,
                1,
                None,
                None,
                std::ptr::null_mut(),
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if device.is_null() {
            // SAFETY: the shim NUL-terminates within the zeroed buffer.
            let why = unsafe { std::ffi::CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
            anyhow::bail!("{why}");
        }
        Ok(Self {
            device,
            modifiers: 0,
            held: Vec::with_capacity(6),
        })
    }

    /// A key of the keyboard page went down or up.
    pub fn key(&mut self, usage: u16, down: bool) -> anyhow::Result<()> {
        let Ok(code) = u8::try_from(usage) else {
            return Ok(()); // beyond the boot keyboard's page
        };
        if (0xE0..=0xE7).contains(&code) {
            let bit = 1 << (code - 0xE0);
            if down {
                self.modifiers |= bit;
            } else {
                self.modifiers &= !bit;
            }
        } else if down {
            if !self.held.contains(&code) && self.held.len() < 6 {
                self.held.push(code);
            }
        } else {
            self.held.retain(|&k| k != code);
        }
        let mut report = [0u8; 8];
        report[0] = self.modifiers;
        report[2..2 + self.held.len()].copy_from_slice(&self.held);
        // SAFETY: a live device and a report valid for the call.
        let status = unsafe { pace_hid_send(self.device, report.as_ptr(), report.len()) };
        anyhow::ensure!(
            status == 0,
            "macOS refused the keyboard's report ({status:#x})"
        );
        Ok(())
    }
}

impl Drop for HidKeyboard {
    fn drop(&mut self) {
        // SAFETY: made by `pace_hid_create` and destroyed only here.
        unsafe { pace_hid_destroy(self.device) };
    }
}
