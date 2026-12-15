//! A virtual DualShock 4 on ViGEmBus (plugged in through `super::vigem`):
//! its extended report (motion and touch) and the driver's notifications
//! (rumble and the lightbar), which `vigem-client` does not reach.
//!
//! A driver too old for the extended report (before 1.17) refuses it; the
//! controller then takes the short one, with no motion or touch.

use super::vigem::{Event, Kind, Plugged, call};
use crate::gamepad::Rumble;
use anyhow::Context;
use pace_protocol::gamepad::{FINGERS, PadFinger, PadSensors};
use std::sync::{Arc, mpsc};
use vigem_client::{Client, DS4Report};
use windows::Win32::Foundation::ERROR_NO_MORE_ITEMS;

const IOCTL_DS4_SUBMIT_REPORT: u32 = 0x2A_A80C;
const IOCTL_DS4_REQUEST_NOTIFICATION: u32 = 0x2A_A810;

const VENDOR: u16 = 0x054C;
const PRODUCT: u16 = 0x05C4;

/// A DualShock 4's touch surface, in its own units.
const TOUCH_WIDTH: u32 = 1920;
const TOUCH_HEIGHT: u32 = 942;

/// The extended input report: what the controller sends over USB, after
/// the report id.
const REPORT_EX: usize = 63;

#[repr(C)]
struct Submit {
    size: u32,
    serial: u32,
    report: DS4Report,
}

#[repr(C, packed)]
struct SubmitEx {
    size: u32,
    serial: u32,
    report: [u8; REPORT_EX],
}

/// `DS4_REQUEST_NOTIFICATION`, filled in by the driver when a game writes
/// an output report.
#[repr(C)]
#[derive(Default)]
struct Notification {
    size: u32,
    serial: u32,
    // As the output report has them: the light, fast motor first.
    small_motor: u8,
    large_motor: u8,
    red: u8,
    green: u8,
    blue: u8,
}

/// How long a new controller is given to be polled by Windows.
const READY_WITHIN: std::time::Duration = std::time::Duration::from_secs(2);

/// The driver's answer while no one has asked for a report yet.
fn not_polled_yet(e: &windows::core::Error) -> bool {
    e.code() == ERROR_NO_MORE_ITEMS.to_hresult()
}

/// A finger as the report has it: 7 bits of id with the top bit set while
/// up, then 12 bits each of x and y.
fn touch_bytes(finger: Option<PadFinger>) -> [u8; 4] {
    let Some(f) = finger else {
        return [0x80, 0, 0, 0];
    };
    let x = f.x as u32 * (TOUCH_WIDTH - 1) / u16::MAX as u32;
    let y = f.y as u32 * (TOUCH_HEIGHT - 1) / u16::MAX as u32;
    [
        f.id & 0x7F,
        x as u8,
        ((x >> 8) & 0x0F) as u8 | ((y & 0x0F) << 4) as u8,
        (y >> 4) as u8,
    ]
}

/// The extended report for a state and its sensors. `base` is the short
/// report of the same state; `packet` counts changes of the fingers.
fn report_ex(base: &DS4Report, sensors: &PadSensors, packet: u8) -> [u8; REPORT_EX] {
    let mut r = [0u8; REPORT_EX];
    r[0] = base.thumb_lx;
    r[1] = base.thumb_ly;
    r[2] = base.thumb_rx;
    r[3] = base.thumb_ry;
    r[4..6].copy_from_slice(&base.buttons.to_le_bytes());
    r[6] = base.special;
    r[7] = base.trigger_l;
    r[8] = base.trigger_r;
    if let Some(m) = &sensors.motion {
        // The report's clock counts in units of 16/3 microseconds.
        let ticks = (m.time_us as u64 * 3 / 16) as u16;
        r[9..11].copy_from_slice(&ticks.to_le_bytes());
        for (i, v) in m.gyro.into_iter().chain(m.accel).enumerate() {
            r[12 + 2 * i..14 + 2 * i].copy_from_slice(&v.to_le_bytes());
        }
    }
    // Battery: on a cable and full, so nothing warns about it.
    r[11] = 0xFF;
    r[29] = 0x1B;
    // One touch packet, the current one.
    r[32] = 1;
    r[33] = packet;
    for i in 0..FINGERS {
        r[34 + 4 * i..38 + 4 * i].copy_from_slice(&touch_bytes(sensors.fingers[i]));
    }
    // The two earlier packets say no finger is down.
    for at in [43, 47, 52, 56] {
        r[at] = 0x80;
    }
    r
}

/// One virtual DualShock 4, plugged in until dropped.
pub struct Ds4 {
    plugged: Plugged,
    /// The driver takes the extended report.
    extended: bool,
    base: DS4Report,
    sensors: PadSensors,
    packet: u8,
    notices: Option<std::thread::JoinHandle<()>>,
}

impl Ds4 {
    /// Plugs one in, at rest, and starts listening for what games write.
    pub fn plug(
        client: Arc<Client>,
        slot: u8,
        rumble: mpsc::Sender<(u8, Rumble)>,
        lights: mpsc::Sender<(u8, [u8; 3])>,
    ) -> anyhow::Result<Self> {
        let plugged = Plugged::plug(client.clone(), Kind::DualShock4, VENDOR, PRODUCT)?;
        let serial = plugged.serial;
        let mut pad = Self {
            plugged,
            extended: true,
            base: DS4Report::default(),
            sensors: PadSensors::default(),
            packet: 0,
            notices: None,
        };
        // Until Windows' HID driver has asked for the controller's first
        // report there is nowhere to put one, and the driver says so.
        let until = std::time::Instant::now() + READY_WITHIN;
        let first = loop {
            match pad.submit() {
                Err(e) if not_polled_yet(&e) && std::time::Instant::now() < until => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                done => break done,
            }
        };
        if let Err(e) = first
            && !not_polled_yet(&e)
        {
            pad.extended = false;
            tracing::info!(
                "this ViGEmBus does not take a DualShock 4's extended report ({e}): no motion or \
                 touch"
            );
            if let Err(e) = pad.submit()
                && !not_polled_yet(&e)
            {
                return Err(e).context("sending a controller's first state");
            }
        }
        pad.notices = Some(listen(client, serial, slot, rumble, lights)?);
        Ok(pad)
    }

    /// Whether motion and touch reach games through this driver.
    pub fn extended(&self) -> bool {
        self.extended
    }

    pub fn set(&mut self, base: DS4Report) -> anyhow::Result<()> {
        self.base = base;
        self.send().context("sending a controller's state")
    }

    pub fn set_sensors(&mut self, sensors: &PadSensors) -> anyhow::Result<()> {
        if self.sensors.fingers != sensors.fingers {
            self.packet = self.packet.wrapping_add(1);
        }
        self.sensors = *sensors;
        self.send().context("sending a controller's motion")
    }

    /// Submits the report. One Windows has not asked for yet is replaced
    /// by the next, so it is no failure.
    fn send(&mut self) -> windows::core::Result<()> {
        match self.submit() {
            Err(e) if not_polled_yet(&e) => Ok(()),
            done => done,
        }
    }

    fn submit(&mut self) -> windows::core::Result<()> {
        if self.extended {
            let mut request = SubmitEx {
                size: size_of::<SubmitEx>() as u32,
                serial: self.plugged.serial,
                report: report_ex(&self.base, &self.sensors, self.packet),
            };
            self.plugged.call(IOCTL_DS4_SUBMIT_REPORT, &mut request)
        } else {
            let mut request = Submit {
                size: size_of::<Submit>() as u32,
                serial: self.plugged.serial,
                report: self.base,
            };
            self.plugged.call(IOCTL_DS4_SUBMIT_REPORT, &mut request)
        }
    }
}

impl Drop for Ds4 {
    fn drop(&mut self) {
        // Unplugging ends the request the listener is waiting on.
        self.plugged.unplug();
        if let Some(thread) = self.notices.take() {
            let _ = thread.join();
        }
    }
}

/// Waits for what games write to the controller, until it is unplugged:
/// each change of the motors is a `Rumble` that holds until the next, as
/// on an Xbox controller, and each change of the lightbar a color.
fn listen(
    client: Arc<Client>,
    serial: u32,
    slot: u8,
    rumble: mpsc::Sender<(u8, Rumble)>,
    lights: mpsc::Sender<(u8, [u8; 3])>,
) -> anyhow::Result<std::thread::JoinHandle<()>> {
    let event = Event::new()?;
    std::thread::Builder::new()
        .name("ds4-notices".into())
        .spawn(move || {
            let mut motors = (0, 0);
            let mut color = None;
            loop {
                let mut n = Notification {
                    size: size_of::<Notification>() as u32,
                    serial,
                    ..Default::default()
                };
                if let Err(e) = call(
                    &client,
                    &event,
                    IOCTL_DS4_REQUEST_NOTIFICATION,
                    &mut n,
                    true,
                ) {
                    // Unplugging ends the request: that is the usual way here.
                    tracing::debug!("controller {slot}: no more rumble or light ({e})");
                    return;
                }
                if (n.large_motor, n.small_motor) != motors {
                    motors = (n.large_motor, n.small_motor);
                    let (low, high) = (n.large_motor as u16 * 257, n.small_motor as u16 * 257);
                    let ms = if low == 0 && high == 0 { 0 } else { u16::MAX };
                    let _ = rumble.send((slot, Rumble { low, high, ms }));
                }
                // The driver's first answer is its blank starting report:
                // no game has asked for black, so the viewer's light stays
                // as it was until one sets a color.
                let now = [n.red, n.green, n.blue];
                if color != Some(now) && (color.is_some() || now != [0, 0, 0]) {
                    color = Some(now);
                    let _ = lights.send((slot, now));
                }
            }
        })
        .context("starting a controller's listener")
}
