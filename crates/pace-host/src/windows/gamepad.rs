//! Virtual game controllers on Windows, through the ViGEmBus driver: each
//! viewer controller becomes a virtual wired Xbox 360 controller, which
//! XInput, and so nearly every game, reads as a real one. With the setting
//! `gamepads-as-themselves`, a PlayStation controller is a virtual
//! DualShock 4 instead, for games that know one: XInput does not list it.
//! It carries the viewer's motion and touch, and passes back the rumble and
//! lightbar color games write to it (`super::ds4`).
//!
//! Windows has no way to add a controller without a driver. ViGEmBus is
//! the one games and controller tools use; this program never bundles or
//! installs it, and runs without controllers when it is absent. Its client
//! protocol (a device interface and a few IOCTLs) is spoken in
//! `super::vigem`, which also marks each controller as this host's, so a
//! viewer on the same computer leaves it alone. ViGEmBus is no longer developed (its author
//! retired it in 2023); it still installs and works on current Windows,
//! and a driver of this product's own is the long-term answer (planned).
//!
//! Rumble comes from the driver as notifications, one blocking request at
//! a time per controller, so each controller has a small thread waiting
//! for them; it ends when the controller is unplugged. XInput rumble is a
//! level that holds until changed, so each change is sent as lasting until
//! the next one.

use super::{
    ds4::Ds4,
    vigem::{self, Kind, Mark, Plugged},
};
use crate::{
    gamepad::{PadFeatures, Rumble},
    platform::VirtualGamepads,
};
use anyhow::{Context, anyhow};
use pace_protocol::gamepad::{
    GamepadKind, GamepadState, MAX_SLOTS, PadSensors, buttons as b, caps, windows_mark,
};
use std::sync::{Arc, mpsc};
use vigem_client::{Client, DS4Report, XButtons, XGamepad};

/// The wire's button bits and XInput's.
const BUTTONS: [(u32, u16); 15] = [
    (b::SOUTH, XButtons::A),
    (b::EAST, XButtons::B),
    (b::WEST, XButtons::X),
    (b::NORTH, XButtons::Y),
    (b::LEFT_SHOULDER, XButtons::LB),
    (b::RIGHT_SHOULDER, XButtons::RB),
    (b::BACK, XButtons::BACK),
    (b::START, XButtons::START),
    (b::GUIDE, XButtons::GUIDE),
    (b::LEFT_STICK, XButtons::LTHUMB),
    (b::RIGHT_STICK, XButtons::RTHUMB),
    (b::DPAD_UP, XButtons::UP),
    (b::DPAD_DOWN, XButtons::DOWN),
    (b::DPAD_LEFT, XButtons::LEFT),
    (b::DPAD_RIGHT, XButtons::RIGHT),
];

/// XInput's sticks are positive up; the wire's are positive down.
fn flip(v: i16) -> i16 {
    v.checked_neg().unwrap_or(i16::MAX)
}

fn report(state: &GamepadState) -> XGamepad {
    let raw = BUTTONS
        .iter()
        .filter(|(bit, _)| state.buttons & bit != 0)
        .fold(0u16, |acc, (_, x)| acc | x);
    XGamepad {
        buttons: XButtons { raw },
        left_trigger: (state.left_trigger >> 8) as u8,
        right_trigger: (state.right_trigger >> 8) as u8,
        thumb_lx: state.left_x,
        thumb_ly: flip(state.left_y),
        thumb_rx: state.right_x,
        thumb_ry: flip(state.right_y),
    }
}

/// DualShock 4 buttons, as its HID report has them.
const DS4_BUTTONS: [(u32, u16); 10] = [
    (b::WEST, 1 << 4),
    (b::SOUTH, 1 << 5),
    (b::EAST, 1 << 6),
    (b::NORTH, 1 << 7),
    (b::LEFT_SHOULDER, 1 << 8),
    (b::RIGHT_SHOULDER, 1 << 9),
    (b::BACK, 1 << 12),
    (b::START, 1 << 13),
    (b::LEFT_STICK, 1 << 14),
    (b::RIGHT_STICK, 1 << 15),
];
const DS4_L2: u16 = 1 << 10;
const DS4_R2: u16 = 1 << 11;
const DS4_SPECIAL_PS: u8 = 1 << 0;
const DS4_SPECIAL_TOUCHPAD: u8 = 1 << 1;
/// How far a trigger is pulled before its digital L2 or R2 reads pressed.
const DS4_TRIGGER_DOWN: u16 = 0x2000;

/// The D-pad as the report's hat: 0 is up, clockwise, 8 for none.
fn ds4_hat(buttons: u32) -> u16 {
    let along = |minus: u32, plus: u32| (buttons & plus != 0) as i8 - (buttons & minus != 0) as i8;
    match (
        along(b::DPAD_LEFT, b::DPAD_RIGHT),
        along(b::DPAD_UP, b::DPAD_DOWN),
    ) {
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

fn ds4_report(state: &GamepadState) -> DS4Report {
    let byte = |v: i16| ((v as i32 + 32768) >> 8) as u8;
    let mut buttons = ds4_hat(state.buttons);
    for (bit, ds4) in DS4_BUTTONS {
        if state.buttons & bit != 0 {
            buttons |= ds4;
        }
    }
    if state.left_trigger >= DS4_TRIGGER_DOWN {
        buttons |= DS4_L2;
    }
    if state.right_trigger >= DS4_TRIGGER_DOWN {
        buttons |= DS4_R2;
    }
    let mut special = 0;
    if state.buttons & b::GUIDE != 0 {
        special |= DS4_SPECIAL_PS;
    }
    if state.buttons & b::TOUCHPAD != 0 {
        special |= DS4_SPECIAL_TOUCHPAD;
    }
    DS4Report {
        thumb_lx: byte(state.left_x),
        thumb_ly: byte(state.left_y),
        thumb_rx: byte(state.right_x),
        thumb_ry: byte(state.right_y),
        buttons,
        special,
        trigger_l: (state.left_trigger >> 8) as u8,
        trigger_r: (state.right_trigger >> 8) as u8,
    }
}

fn explain(e: vigem_client::Error) -> anyhow::Error {
    match e {
        vigem_client::Error::BusNotFound => anyhow!("the ViGEmBus driver is not installed"),
        vigem_client::Error::BusVersionMismatch => {
            anyhow!("the installed ViGEmBus driver is a version this host does not speak")
        }
        vigem_client::Error::BusAccessFailed(code) => {
            anyhow!("the ViGEmBus driver refused access (Windows error {code})")
        }
        other => anyhow!("ViGEmBus: {other}"),
    }
}

const IOCTL_XUSB_SUBMIT_REPORT: u32 = 0x2A_A808;
const IOCTL_XUSB_REQUEST_NOTIFICATION: u32 = 0x2A_E804;
const IOCTL_XUSB_GET_USER_INDEX: u32 = 0x2A_E81C;
const XBOX_VENDOR: u16 = 0x045E;
const XBOX_PRODUCT: u16 = 0x028E;

/// `XUSB_SUBMIT_REPORT`.
#[repr(C)]
struct XSubmit {
    size: u32,
    serial: u32,
    report: XGamepad,
}

/// `XUSB_REQUEST_NOTIFICATION`, filled in by the driver when a game sets
/// the motors or the ring of lights.
#[repr(C)]
#[derive(Default)]
struct XNotice {
    size: u32,
    serial: u32,
    large_motor: u8,
    small_motor: u8,
    led: u8,
}

/// `XUSB_GET_USER_INDEX`: the XInput slot Windows gave the controller.
#[repr(C)]
struct XUserIndex {
    size: u32,
    serial: u32,
    index: u32,
}

/// How long Windows is given to put a new controller in an XInput slot.
const SLOT_WITHIN: std::time::Duration = std::time::Duration::from_secs(2);

/// One virtual Xbox 360 controller, plugged in until dropped.
struct Xbox {
    plugged: Plugged,
    /// Its XInput slot's mark (SDL names an XInput controller by its slot
    /// alone), held until it is unplugged.
    _slot: Option<Mark>,
    /// Waits for the controller's rumble; ends when it is unplugged.
    notices: Option<std::thread::JoinHandle<()>>,
}

impl Xbox {
    fn plug(
        client: Arc<Client>,
        slot: u8,
        rumble: mpsc::Sender<(u8, Rumble)>,
    ) -> anyhow::Result<Self> {
        let coming = Mark::new(windows_mark::XINPUT_COMING);
        let plugged = Plugged::plug(client.clone(), Kind::Xbox360, XBOX_VENDOR, XBOX_PRODUCT)?;
        let slot_mark = xinput_slot(&plugged).and_then(|i| Mark::new(&windows_mark::xinput(i)));
        drop(coming);
        let notices = match xbox_listen(client, plugged.serial, slot, rumble) {
            Ok(thread) => Some(thread),
            Err(e) => {
                tracing::warn!("controller {slot} will not rumble: {e:#}");
                None
            }
        };
        Ok(Self {
            plugged,
            _slot: slot_mark,
            notices,
        })
    }

    fn set(&mut self, state: &GamepadState) -> anyhow::Result<()> {
        let mut request = XSubmit {
            size: size_of::<XSubmit>() as u32,
            serial: self.plugged.serial,
            report: report(state),
        };
        self.plugged
            .call(IOCTL_XUSB_SUBMIT_REPORT, &mut request)
            .context("sending a controller's state")
    }
}

impl Drop for Xbox {
    fn drop(&mut self) {
        // Unplugging ends the request the listener is waiting on.
        self.plugged.unplug();
        if let Some(t) = self.notices.take() {
            let _ = t.join();
        }
    }
}

/// The XInput slot Windows put a controller in, once it has.
fn xinput_slot(plugged: &Plugged) -> Option<u32> {
    let until = std::time::Instant::now() + SLOT_WITHIN;
    loop {
        let mut ask = XUserIndex {
            size: size_of::<XUserIndex>() as u32,
            serial: plugged.serial,
            index: 0,
        };
        match plugged.ask(IOCTL_XUSB_GET_USER_INDEX, &mut ask) {
            Ok(()) => return Some(ask.index),
            Err(e) if std::time::Instant::now() >= until => {
                tracing::warn!(
                    "controller {} has no XInput slot yet ({e}): a viewer on this computer may \
                     take it for a real one",
                    plugged.serial
                );
                return None;
            }
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    }
}

/// Waits for what games set on an Xbox controller, until it is unplugged:
/// each change of the motors is a `Rumble` that holds until the next.
fn xbox_listen(
    client: Arc<Client>,
    serial: u32,
    slot: u8,
    rumble: mpsc::Sender<(u8, Rumble)>,
) -> anyhow::Result<std::thread::JoinHandle<()>> {
    let event = vigem::Event::new()?;
    std::thread::Builder::new()
        .name("xbox-notices".into())
        .spawn(move || {
            loop {
                let mut n = XNotice {
                    size: size_of::<XNotice>() as u32,
                    serial,
                    ..Default::default()
                };
                if let Err(e) = vigem::call(
                    &client,
                    &event,
                    IOCTL_XUSB_REQUEST_NOTIFICATION,
                    &mut n,
                    true,
                ) {
                    // Unplugging ends the request: that is the usual way here.
                    tracing::debug!("controller {slot}: no more rumble ({e})");
                    return;
                }
                let (low, high) = (n.large_motor as u16 * 257, n.small_motor as u16 * 257);
                let ms = if low == 0 && high == 0 { 0 } else { u16::MAX };
                let _ = rumble.send((slot, Rumble { low, high, ms }));
            }
        })
        .context("starting a controller's listener")
}

/// The virtual device a controller is. Each unplugs itself and stops its
/// listener when dropped.
enum Target {
    Xbox(Box<Xbox>),
    DualShock(Box<Ds4>),
}

struct Pad {
    target: Target,
    /// What it carries of the viewer's motion and touch.
    features: PadFeatures,
}

pub struct ViGEmPads {
    client: Arc<Client>,
    pads: [Option<Pad>; MAX_SLOTS as usize],
    rumble_tx: mpsc::Sender<(u8, Rumble)>,
    rumble_rx: mpsc::Receiver<(u8, Rumble)>,
    light_tx: mpsc::Sender<(u8, [u8; 3])>,
    light_rx: mpsc::Receiver<(u8, [u8; 3])>,
}

impl VirtualGamepads for ViGEmPads {
    fn open() -> anyhow::Result<Self> {
        let client = Client::connect().map_err(explain)?;
        let (rumble_tx, rumble_rx) = mpsc::channel();
        let (light_tx, light_rx) = mpsc::channel();
        Ok(Self {
            client: Arc::new(client),
            pads: Default::default(),
            rumble_tx,
            rumble_rx,
            light_tx,
            light_rx,
        })
    }

    fn describe(&self) -> String {
        "ViGEmBus (virtual Xbox 360 and DualShock 4 controllers)".to_owned()
    }

    fn rumble(&self) -> bool {
        true
    }

    fn add(&mut self, slot: u8, kind: GamepadKind, wanted: u16) -> anyhow::Result<()> {
        let place = self
            .pads
            .get_mut(slot as usize)
            .context("no such controller slot")?;
        *place = None;
        // The driver has no Nintendo controller: it stays an Xbox one.
        if kind == GamepadKind::PlayStation {
            let target = Ds4::plug(
                self.client.clone(),
                slot,
                self.rumble_tx.clone(),
                self.light_tx.clone(),
            )?;
            let features = PadFeatures {
                motion: target.extended() && wanted & caps::MOTION != 0,
                touchpad: target.extended() && wanted & caps::TOUCHPAD != 0,
            };
            *place = Some(Pad {
                target: Target::DualShock(Box::new(target)),
                features,
            });
            return Ok(());
        }
        let target = Xbox::plug(self.client.clone(), slot, self.rumble_tx.clone())?;
        *place = Some(Pad {
            target: Target::Xbox(Box::new(target)),
            features: PadFeatures::default(),
        });
        Ok(())
    }

    fn features(&self, slot: u8) -> PadFeatures {
        match self.pads.get(slot as usize) {
            Some(Some(pad)) => pad.features,
            _ => PadFeatures::default(),
        }
    }

    fn set_sensors(&mut self, slot: u8, sensors: &PadSensors) -> anyhow::Result<()> {
        match self.pads.get_mut(slot as usize) {
            Some(Some(Pad {
                target: Target::DualShock(target),
                ..
            })) => target.set_sensors(sensors),
            _ => Ok(()),
        }
    }

    fn set(&mut self, slot: u8, state: &GamepadState) -> anyhow::Result<()> {
        match self.pads.get_mut(slot as usize) {
            Some(Some(pad)) => match &mut pad.target {
                Target::Xbox(target) => target.set(state),
                Target::DualShock(target) => target.set(ds4_report(state)),
            },
            _ => Ok(()),
        }
    }

    fn remove(&mut self, slot: u8) {
        if let Some(pad) = self.pads.get_mut(slot as usize) {
            *pad = None;
        }
    }

    fn poll_rumble(&mut self, out: &mut Vec<(u8, Rumble)>) {
        out.extend(self.rumble_rx.try_iter());
    }

    fn poll_lights(&mut self, out: &mut Vec<(u8, [u8; 3])>) {
        out.extend(self.light_rx.try_iter());
    }
}
