//! A DualShock 4 through `/dev/uhid`: the host plays the controller's USB
//! side, and the kernel's own driver (`hid-playstation`, or `hid-sony` on
//! an older kernel) makes the devices games read.
//!
//! That is what uinput cannot do. The driver gives a controller, its
//! "Motion Sensors" and its "Touchpad" one `uniq` id, the controller's
//! address, which is how SDL pairs them. It adds a `hidraw` node, through
//! which SDL's own PlayStation driver reads the touchpad and sets the
//! light. A game's rumble and light, by either road, come back here as the
//! controller's output report.
//!
//! The device is made per controller. The kernel probes it on a worker, and
//! asks for three feature reports that must be answered meanwhile (the
//! address, the firmware, the sensors' calibration), so [`UhidPad::create`]
//! waits until the driver has finished, and says so if none took it. Then
//! the caller falls back to uinput.
//!
//! The report layouts are the controller's USB protocol. The structures on
//! `/dev/uhid` are the kernel's (`linux/uhid.h`), packed, and written and
//! read here as bytes at their offsets.

use crate::{
    dualshock4::{self as ds4, DESCRIPTOR, NAME, PRODUCT, VENDOR},
    gamepad::{PadFeatures, Rumble},
    system::relay::InputFd,
};
use anyhow::{Context, bail};
use pace_protocol::gamepad::{GamepadState, PadSensors, caps};
use std::{
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const UHID_DESTROY: u32 = 1;
const UHID_OUTPUT: u32 = 6;
const UHID_GET_REPORT: u32 = 9;
const UHID_GET_REPORT_REPLY: u32 = 10;
const UHID_CREATE2: u32 = 11;
const UHID_INPUT2: u32 = 12;
const UHID_SET_REPORT: u32 = 13;
const UHID_SET_REPORT_REPLY: u32 = 14;
const UHID_FEATURE_REPORT: u8 = 0;

/// `sizeof(struct uhid_event)`.
const EVENT_SIZE: usize = 4380;

const BUS_USB: u16 = 0x03;
/// The driver adds 0x8000 to this, which makes the version a real
/// DualShock 4 shows, and the one SDL's mappings are keyed on.
const VERSION: u32 = 0x0111;

/// How long the kernel may take to load its driver and bind it.
const DRIVER_WAIT: Duration = Duration::from_secs(3);

/// Set when this kernel took a controller and no driver answered, so the
/// next one does not wait for it again.
static NO_DRIVER: AtomicBool = AtomicBool::new(false);

/// Where the host records that a PlayStation controller actually tried
/// `/dev/uhid` and fell back to `uinput`, so `Needs Fixing` stays quiet until
/// someone uses one.
static STATE_DIR: OnceLock<PathBuf> = OnceLock::new();
const FALLBACK_MARKER: &str = "ds4-uhid-fallback";

pub fn set_state_dir(dir: &Path) {
    let _ = STATE_DIR.set(dir.to_path_buf());
}

pub fn record_fallback() {
    if let Some(dir) = STATE_DIR.get() {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(dir.join(FALLBACK_MARKER), b"");
    }
}

pub fn clear_fallback() {
    if let Some(dir) = STATE_DIR.get() {
        clear_fallback_in(dir);
    }
}

pub fn clear_fallback_in(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(FALLBACK_MARKER));
}

pub fn fallback_recorded(dir: &Path) -> bool {
    dir.join(FALLBACK_MARKER).is_file()
}

/// What `pace doctor` tells someone whose DualShock 4 fell back to uinput.
const FIX: &str = "sudo pace share controllers on";

/// The same, for a kernel without the driver.
const NO_DRIVER_FIX: &str = "Install your distribution's standard kernel, or its package of \
    extra kernel modules (kernel-modules-extra on Fedora), which has hid-playstation.";

/// A stand-in machine shares its kernel with whoever is using this
/// computer, and a controller made here would be a real device on their
/// desktop, so it makes none unless a test in a machine of its own asks.
fn allowed() -> bool {
    std::env::var_os("PACE_STANDIN_ONLY").is_none()
        || std::env::var_os("PACE_STANDIN_UHID").is_some()
}

fn open_uhid() -> anyhow::Result<InputFd> {
    // The system service has no right to the device itself: the keeper
    // opens it and keeps it.
    if let Some(service) = crate::system::service() {
        return crate::system::keeper::Keeper::connect(&service.places)?.uhid();
    }
    // SAFETY: open() of a constant path; the descriptor returned is owned
    // by the `OwnedFd` below and by nothing else.
    let fd = unsafe {
        libc::open(
            c"/dev/uhid".as_ptr(),
            libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let e = std::io::Error::last_os_error();
        match e.kind() {
            std::io::ErrorKind::NotFound => {
                bail!("/dev/uhid does not exist: the uhid module is not loaded")
            }
            std::io::ErrorKind::PermissionDenied => bail!("this user cannot open /dev/uhid"),
            _ => bail!("/dev/uhid could not be opened ({e})"),
        }
    }
    // SAFETY: `fd` was just opened and is not owned elsewhere.
    Ok(InputFd::Own(unsafe { OwnedFd::from_raw_fd(fd) }))
}

/// Whether this kernel has a driver for the controller, loaded or ready to
/// load.
fn kernel_has_driver() -> bool {
    if ["playstation", "sony"].iter().any(|d| {
        std::path::Path::new("/sys/bus/hid/drivers")
            .join(d)
            .exists()
    }) {
        return true;
    }
    let Ok(release) = std::fs::read_to_string("/proc/sys/kernel/osrelease") else {
        return false;
    };
    let folder = std::path::Path::new("/lib/modules").join(release.trim());
    let lists = |file: &str, what: &str| {
        std::fs::read_to_string(folder.join(file)).is_ok_and(|text| text.contains(what))
    };
    lists("modules.alias", "v0000054Cp000009CC")
        || lists("modules.builtin", "hid-playstation")
        || lists("modules.builtin", "hid-sony")
}

/// How a DualShock 4 is made on this computer, for `pace doctor`.
pub struct Status {
    /// Through `/dev/uhid` and the kernel's driver; otherwise uinput.
    pub through_driver: bool,
    pub detail: String,
    pub fix: Option<&'static str>,
}

pub fn status() -> Status {
    const FALLBACK: &str = "a DualShock 4 falls back to uinput, where SDL's games get no motion, \
        touchpad or light";
    let fallback = |why: String, fix| Status {
        through_driver: false,
        detail: format!("{why}: {FALLBACK}"),
        fix,
    };
    if !allowed() {
        return fallback("not used on a stand-in machine".into(), None);
    }
    if let Err(e) = open_uhid() {
        return fallback(format!("{e:#}"), Some(FIX));
    }
    if !kernel_has_driver() {
        return fallback(
            "this kernel has no hid-playstation or hid-sony driver".into(),
            Some(NO_DRIVER_FIX),
        );
    }
    Status {
        through_driver: true,
        detail: "/dev/uhid and the kernel's driver: games get a DualShock 4's motion, touchpad, \
                 light and rumble"
            .into(),
        fix: None,
    }
}

/// A new address for a controller. The driver refuses a second controller
/// with an address it already has.
fn new_address() -> anyhow::Result<[u8; 6]> {
    let mut address = [0u8; 6];
    // SAFETY: `address` is writable for its whole length.
    let n = unsafe { libc::getrandom(address.as_mut_ptr().cast(), address.len(), 0) };
    if n != address.len() as isize {
        return Err(std::io::Error::last_os_error()).context("choosing a controller's address");
    }
    Ok(ds4::address_from(address))
}

fn put_u16(to: &mut [u8], at: usize, v: u16) {
    to[at..at + 2].copy_from_slice(&v.to_ne_bytes());
}

fn put_u32(to: &mut [u8], at: usize, v: u32) {
    to[at..at + 4].copy_from_slice(&v.to_ne_bytes());
}

fn get_u16(from: &[u8], at: usize) -> u16 {
    u16::from_ne_bytes([from[at], from[at + 1]])
}

fn get_u32(from: &[u8], at: usize) -> u32 {
    u32::from_ne_bytes([from[at], from[at + 1], from[at + 2], from[at + 3]])
}

/// Writes one event, whole.
fn send(fd: &InputFd, event: &[u8]) -> anyhow::Result<()> {
    fd.write(event).context("uhid: writing an event")?;
    Ok(())
}

/// Hands the kernel one input report.
fn input(fd: &InputFd, report: &[u8; ds4::INPUT_SIZE]) -> anyhow::Result<()> {
    let mut event = [0u8; 6 + ds4::INPUT_SIZE];
    put_u32(&mut event, 0, UHID_INPUT2);
    put_u16(&mut event, 4, ds4::INPUT_SIZE as u16);
    event[6..].copy_from_slice(report);
    send(fd, &event)
}

/// One DualShock 4 the kernel's driver has taken.
pub struct UhidPad {
    fd: InputFd,
    address: [u8; 6],
    /// The input report as the controller now stands.
    report: ds4::Report,
    /// What was last passed on, so a report repeating it passes nothing.
    motors: (u8, u8),
    light: Option<[u8; 3]>,
    /// An event read, reused.
    event: Box<[u8; EVENT_SIZE]>,
    features: PadFeatures,
    /// The driver has sent the first color it sets, the last thing it does.
    ready: bool,
}

impl UhidPad {
    /// Plugs in a controller and waits for the kernel's driver to take it.
    pub fn create(wanted: u16) -> anyhow::Result<Self> {
        if !allowed() {
            bail!("not used on a stand-in machine");
        }
        if NO_DRIVER.load(Ordering::Relaxed) || !kernel_has_driver() {
            bail!("this kernel has no driver for the controller");
        }
        let fd = open_uhid()?;
        let address = new_address()?;
        let mut create = vec![0u8; EVENT_SIZE];
        put_u32(&mut create, 0, UHID_CREATE2);
        create[4..4 + NAME.len()].copy_from_slice(NAME.as_bytes());
        let phys = pace_protocol::gamepad::LINUX_VIRTUAL_PHYS.as_bytes();
        create[132..132 + phys.len()].copy_from_slice(phys);
        let uniq = ds4::address_text(&address);
        create[196..196 + uniq.len()].copy_from_slice(uniq.as_bytes());
        put_u16(&mut create, 260, DESCRIPTOR.len() as u16);
        put_u16(&mut create, 262, BUS_USB);
        put_u32(&mut create, 264, VENDOR);
        put_u32(&mut create, 268, PRODUCT);
        put_u32(&mut create, 272, VERSION);
        create[280..280 + DESCRIPTOR.len()].copy_from_slice(DESCRIPTOR);
        send(&fd, &create).context("uhid: creating the controller")?;

        let mut pad = Self {
            fd,
            address,
            report: ds4::Report::new(),
            motors: (0, 0),
            light: None,
            event: Box::new([0; EVENT_SIZE]),
            features: PadFeatures {
                motion: wanted & caps::MOTION != 0,
                touchpad: wanted & caps::TOUCHPAD != 0,
            },
            ready: false,
        };
        let deadline = Instant::now() + DRIVER_WAIT;
        let mut ignored = Vec::new();
        while !pad.ready {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                NO_DRIVER.store(true, Ordering::Relaxed);
                bail!("no kernel driver took the controller");
            }
            let mut wait = libc::pollfd {
                fd: pad.fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one pollfd, on the stack, for the length given.
            unsafe { libc::poll(&mut wait, 1, left.as_millis().min(50) as i32) };
            pad.pump(0, &mut ignored, &mut Vec::new());
        }
        Ok(pad)
    }

    pub fn features(&self) -> PadFeatures {
        self.features
    }

    /// Sets the sticks, triggers and buttons.
    pub fn write(&mut self, s: &GamepadState) -> anyhow::Result<()> {
        let fd = &self.fd;
        self.report
            .write(s, |report| input(fd, report))
            .context("writing a state")
    }

    /// Sets the motion and fingers.
    pub fn sense(&mut self, sensors: &PadSensors) -> anyhow::Result<()> {
        let fd = &self.fd;
        self.report
            .sense(sensors, |report| input(fd, report))
            .context("writing motion and touch")
    }

    /// Answers what the kernel asks, and collects rumble and light.
    pub fn pump(
        &mut self,
        slot: u8,
        rumble: &mut Vec<(u8, Rumble)>,
        lights: &mut Vec<(u8, [u8; 3])>,
    ) {
        loop {
            let n = self.fd.read(&mut self.event[..]).unwrap_or(0);
            if n < 4 {
                return; // nothing more now (EAGAIN), or the device is gone
            }
            match get_u32(&self.event[..], 0) {
                UHID_OUTPUT => self.output(slot, rumble, lights),
                UHID_GET_REPORT => self.get_report(),
                UHID_SET_REPORT => {
                    let mut reply = [0u8; 10];
                    put_u32(&mut reply, 0, UHID_SET_REPORT_REPLY);
                    reply[4..8].copy_from_slice(&self.event[4..8]);
                    let _ = send(&self.fd, &reply);
                }
                _ => {}
            }
        }
    }

    /// The output report: the motors and the light, each when it is meant.
    fn output(
        &mut self,
        slot: u8,
        rumble: &mut Vec<(u8, Rumble)>,
        lights: &mut Vec<(u8, [u8; 3])>,
    ) {
        let size = get_u16(&self.event[..], 4100) as usize;
        let Some(asked) = ds4::output(&self.event[4..4 + size.min(4096)]) else {
            return;
        };
        if let Some(motors) = asked.motors
            && motors != self.motors
        {
            self.motors = motors;
            rumble.push((slot, Rumble::held(motors)));
        }
        if let Some(color) = asked.light {
            // The first color is the driver's own for a new controller,
            // not a game's: the viewer's controller keeps what it shows.
            if self.ready && self.light != Some(color) {
                lights.push((slot, color));
            }
            self.light = Some(color);
            self.ready = true;
        }
    }

    /// Answers a request for a feature report.
    fn get_report(&mut self) {
        let id = get_u32(&self.event[..], 4);
        let number = self.event[8];
        let kind = self.event[9];
        let mut reply = [0u8; 12 + ds4::FEATURE_MAX];
        put_u32(&mut reply, 0, UHID_GET_REPORT_REPLY);
        put_u32(&mut reply, 4, id);
        let size = if kind == UHID_FEATURE_REPORT {
            ds4::feature(number, &self.address, &mut reply[12..])
        } else {
            0
        };
        if size == 0 {
            put_u16(&mut reply, 8, libc::EIO as u16);
        }
        put_u16(&mut reply, 10, size as u16);
        let _ = send(&self.fd, &reply[..12 + size]);
    }
}

impl Drop for UhidPad {
    fn drop(&mut self) {
        // Closing the descriptor destroys the device too; this says so.
        let _ = send(&self.fd, &UHID_DESTROY.to_ne_bytes());
    }
}
