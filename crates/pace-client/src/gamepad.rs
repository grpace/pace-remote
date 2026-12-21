//! Game controllers for the apps: the app reports each controller it sees
//! (on iOS, `GCController`) with `Session::controller_arrived`,
//! `controller_state` and `controller_left`, and hears rumble, lights and
//! what the host presents of each on a `ControllerListener`. Everything
//! else is here, the same as in the desktop viewer: the slots the host
//! takes, telling the host about each controller again after a reconnect,
//! and the sending rule (on change, at most 250 states a second, repeated
//! while held; `pace_protocol::gamepad`).
//!
//! Motion and touch are read only while the host asks for them: the
//! listener's `features` says so per controller, and the app then calls
//! `controller_motion` and `controller_touch` with each reading. They
//! leave as datagrams of their own, at most 125 a second
//! (`pace_protocol::gamepad::SensorPacer`).
//!
//! The app picks the slot (0 to 3), lowest free first, and reads state in
//! the standard layout: the face buttons by position, sticks positive right
//! and down, with no dead zone (the game applies its own).

use bytes::Bytes;
use pace_network::lock::Locked;
use pace_protocol::{
    gamepad::{
        ACCEL_PER_G, FINGERS, GYRO_PER_DEG_S, GamepadAnswer, GamepadKind, GamepadState, MAX_SLOTS,
        Pacer, PadFinger, PadMotion, PadSensors, SensorPacer, caps,
    },
    input::{InputEvent, SensorsDatagram},
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{Notify, mpsc};

/// What kind of controller it is, so the host can present a matching one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ControllerKind {
    /// Any other controller.
    Generic,
    /// An Xbox controller.
    Xbox,
    /// A PlayStation controller.
    PlayStation,
    /// A Nintendo controller.
    Nintendo,
}

/// A controller's whole state. `buttons` holds the bits below, the order
/// of SDL's gamepad buttons: 0 south (A), 1 east (B), 2 west (X), 3 north
/// (Y), 4 back, 5 guide, 6 start, 7 left stick, 8 right stick, 9 left
/// shoulder, 10 right shoulder, 11 to 14 D-pad up, down, left, right, 15
/// share, 16 to 19 paddles (right 1, left 1, right 2, left 2), 20 touchpad.
/// Sticks run from -32768 to 32767, positive right and down; triggers from
/// 0 to 65535.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Record)]
pub struct ControllerState {
    /// The buttons held, a bit each.
    pub buttons: u32,
    /// The left stick, sideways.
    pub left_x: i16,
    /// The left stick, up and down.
    pub left_y: i16,
    /// The right stick, sideways.
    pub right_x: i16,
    /// The right stick, up and down.
    pub right_y: i16,
    /// The left trigger.
    pub left_trigger: u16,
    /// The right trigger.
    pub right_trigger: u16,
}

/// What a controller has, as the app can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Record)]
pub struct ControllerCaps {
    /// Rumble motors.
    pub rumble: bool,
    /// A gyroscope and an accelerometer.
    pub motion: bool,
    /// A touch surface.
    pub touchpad: bool,
    /// A light the host's games may set.
    pub light: bool,
}

impl ControllerCaps {
    fn bits(self) -> u16 {
        (if self.rumble { caps::RUMBLE } else { 0 })
            | (if self.motion { caps::MOTION } else { 0 })
            | (if self.touchpad { caps::TOUCHPAD } else { 0 })
            | (if self.light { caps::LIGHT } else { 0 })
    }
}

/// One reading of a controller's motion sensors, on the axes of a
/// controller held in front of you: +x right, +y up, +z toward you.
#[derive(Debug, Clone, Copy, PartialEq, Default, uniffi::Record)]
pub struct ControllerMotion {
    /// Turning about each axis, right-handed, in radians a second.
    pub gyro_x: f32,
    /// Turning about y.
    pub gyro_y: f32,
    /// Turning about z.
    pub gyro_z: f32,
    /// Acceleration with gravity, in meters per second squared. A
    /// controller lying level reads about +9.8 on y.
    pub accel_x: f32,
    /// Acceleration along y.
    pub accel_y: f32,
    /// Acceleration along z.
    pub accel_z: f32,
}

/// One finger on a controller's touch surface.
#[derive(Debug, Clone, Copy, PartialEq, Default, uniffi::Record)]
pub struct ControllerFinger {
    /// The same number for as long as this finger stays down, and another
    /// the next time one touches.
    pub id: u8,
    /// 0 at the surface's left edge, 1 at its right.
    pub x: f32,
    /// 0 at the surface's top edge, 1 at its bottom.
    pub y: f32,
}

/// Hears what the host's games ask of a controller. Called on the
/// library's threads.
#[uniffi::export(with_foreign)]
pub trait ControllerListener: Send + Sync {
    /// Run the motors of the controller in `slot`: `low` the heavy one,
    /// `high` the light one, 0 to 65535, for `duration_ms`; 0 stops them.
    fn rumble(&self, slot: u8, low: u16, high: u16, duration_ms: u16);
    /// What the host presents of the controller in `slot`: read its
    /// motion sensors while `motion`, and its touch surface while
    /// `touchpad`, and stop when they turn false.
    fn features(&self, slot: u8, motion: bool, touchpad: bool);
    /// A game set the light of the controller in `slot`.
    fn light(&self, slot: u8, red: u8, green: u8, blue: u8);
}

/// The session's controllers, shared between the app's calls and each
/// connection.
#[derive(Default)]
pub struct Hub {
    state: Mutex<HubState>,
    changed: Notify,
}

#[derive(Default)]
struct HubState {
    /// Controllers the app has, by slot: kind and capability bits.
    pads: [Option<(GamepadKind, u16)>; MAX_SLOTS as usize],
    pacer: Pacer,
    /// The chord that makes a controller move the pointer.
    pointer: PadPointer,
    /// A button has been pressed on one, in this session.
    used: bool,
    /// The slot the touch gamepad holds (`touch_pad`), while it is shown.
    touch: Option<u8>,
    /// What the host answered on this connection; `None` while there is
    /// none.
    answer: Option<GamepadAnswer>,
    /// Slots the host has been told about on this connection.
    announced: [bool; MAX_SLOTS as usize],
    listener: Option<Arc<dyn ControllerListener>>,
    /// Motion and touch not yet sent, and the host's ask for them on this
    /// connection, per slot: (motion, touchpad).
    sensors: SensorPacer,
    wanted: [(bool, bool); MAX_SLOTS as usize],
    sensor_seq: [u32; MAX_SLOTS as usize],
    /// What a motion reading's time counts from.
    epoch: Option<Instant>,
}

impl HubState {
    /// Stops the sensors of `slot`, if they were on; the listener to tell.
    fn sensors_off(&mut self, slot: u8) -> Option<Arc<dyn ControllerListener>> {
        self.sensors.clear(slot);
        self.sensors_paused(slot)
    }

    /// The connection ended: the host forgot what it presents of the
    /// controller in `slot`, and its sensors stop until the next host asks.
    /// The last motion reading is kept, for the next connection to send as
    /// soon as it wants motion: a controller lying still gives no new one,
    /// and the host's would read nothing until it moved. Fingers are not
    /// kept: one still down touches again, which is news of its own.
    fn sensors_paused(&mut self, slot: u8) -> Option<Arc<dyn ControllerListener>> {
        let i = slot as usize;
        if let Some(kept) = self.sensors.latest(slot) {
            self.sensors.clear(slot);
            if kept.motion.is_some() {
                self.sensors.update(
                    slot,
                    PadSensors {
                        motion: kept.motion,
                        ..PadSensors::default()
                    },
                );
            }
        }
        let was = std::mem::take(self.wanted.get_mut(i)?);
        (was != (false, false))
            .then(|| self.listener.clone())
            .flatten()
    }
}

/// Radians a second to the wire's units, held to their range.
fn wire_gyro(v: f32) -> i16 {
    (v.to_degrees() * GYRO_PER_DEG_S as f32)
        .round()
        .clamp(i16::MIN as f32, i16::MAX as f32) as i16
}

/// Meters per second squared to the wire's units, held to their range.
fn wire_accel(v: f32) -> i16 {
    (v / 9.80665 * ACCEL_PER_G as f32)
        .round()
        .clamp(i16::MIN as f32, i16::MAX as f32) as i16
}

/// A fraction of the touch surface to the wire's 0 to 65535.
fn wire_fraction(v: f32) -> u16 {
    (v.clamp(0.0, 1.0) * u16::MAX as f32).round() as u16
}

impl Hub {
    pub fn arrived(&self, slot: u8, kind: ControllerKind, has: ControllerCaps) {
        let mut s = self.state.locked();
        let Some(pad) = s.pads.get_mut(slot as usize) else {
            return;
        };
        let kind = match kind {
            ControllerKind::Generic => GamepadKind::Generic,
            ControllerKind::Xbox => GamepadKind::Xbox,
            ControllerKind::PlayStation => GamepadKind::PlayStation,
            ControllerKind::Nintendo => GamepadKind::Nintendo,
        };
        *pad = Some((kind, has.bits()));
        s.pacer.clear(slot);
        // A real controller takes the slot from the touch gamepad.
        if s.touch == Some(slot) {
            s.touch = None;
        }
        // Announced again, in case it replaced another in the same slot.
        if let Some(a) = s.announced.get_mut(slot as usize) {
            *a = false;
        }
        // The host says again what it presents of this one.
        let tell = s.sensors_off(slot);
        drop(s);
        if let Some(listener) = tell {
            listener.features(slot, false, false);
        }
        self.changed.notify_one();
    }

    /// What the host presents of the controller in `slot`.
    pub fn features(&self, slot: u8, motion: bool, touchpad: bool) {
        let mut s = self.state.locked();
        let i = slot as usize;
        if i >= MAX_SLOTS as usize || s.pads[i].is_none() {
            return;
        }
        // Only what this controller has.
        let has = s.pads[i].map_or(0, |(_, bits)| bits);
        let wanted = (
            motion && has & caps::MOTION != 0,
            touchpad && has & caps::TOUCHPAD != 0,
        );
        s.wanted[i] = wanted;
        if wanted == (false, false) {
            s.sensors.clear(slot);
        }
        let listener = s.listener.clone();
        drop(s);
        if let Some(listener) = listener {
            listener.features(slot, wanted.0, wanted.1);
        }
    }

    /// A game set the light of the controller in `slot`.
    pub fn light(&self, slot: u8, red: u8, green: u8, blue: u8) {
        let listener = self.state.locked().listener.clone();
        if let Some(listener) = listener {
            listener.light(slot, red, green, blue);
        }
    }

    /// A reading of the motion sensors of the controller in `slot`.
    pub fn motion(&self, slot: u8, reading: ControllerMotion) {
        let mut s = self.state.locked();
        if !s.wanted.get(slot as usize).is_some_and(|w| w.0) {
            return;
        }
        let now = Instant::now();
        let epoch = *s.epoch.get_or_insert(now);
        let mut sensors = s.sensors.latest(slot).unwrap_or_default();
        sensors.motion = Some(PadMotion {
            time_us: now.duration_since(epoch).as_micros() as u32,
            gyro: [reading.gyro_x, reading.gyro_y, reading.gyro_z].map(wire_gyro),
            accel: [reading.accel_x, reading.accel_y, reading.accel_z].map(wire_accel),
        });
        s.sensors.update(slot, sensors);
        drop(s);
        self.changed.notify_one();
    }

    /// The fingers now on the touch surface of the controller in `slot`.
    pub fn touch(&self, slot: u8, fingers: [Option<ControllerFinger>; FINGERS]) {
        let mut s = self.state.locked();
        if !s.wanted.get(slot as usize).is_some_and(|w| w.1) {
            return;
        }
        let mut sensors = s.sensors.latest(slot).unwrap_or_default();
        sensors.fingers = fingers.map(|finger| {
            finger.map(|f| PadFinger {
                id: f.id,
                x: wire_fraction(f.x),
                y: wire_fraction(f.y),
            })
        });
        s.sensors.update(slot, sensors);
        drop(s);
        self.changed.notify_one();
    }

    pub fn state(&self, slot: u8, state: ControllerState) {
        let mut s = self.state.locked();
        s.used |= state.buttons != 0 || state.left_trigger > 0 || state.right_trigger > 0;
        let state = s.pointer.seen(slot, state, Instant::now());
        s.pacer.update(slot, wire_state(state));
        drop(s);
        self.changed.notify_one();
    }

    pub fn left(&self, slot: u8) {
        let mut s = self.state.locked();
        if let Some(pad) = s.pads.get_mut(slot as usize) {
            *pad = None;
        }
        let tell = s.sensors_off(slot);
        drop(s);
        if let Some(listener) = tell {
            listener.features(slot, false, false);
        }
        self.changed.notify_one();
    }

    /// Puts the touch gamepad in the lowest free slot the host takes; the
    /// slot, or `None` when there is none.
    pub fn touch_on(&self) -> Option<u8> {
        let mut s = self.state.locked();
        if s.touch.is_some() {
            return s.touch;
        }
        let takes = s.answer.as_ref().map_or(0, GamepadAnswer::slots);
        let slot = (0..takes).find(|&i| s.pads[i as usize].is_none())?;
        s.pads[slot as usize] = Some((GamepadKind::Generic, 0));
        s.pacer.clear(slot);
        s.announced[slot as usize] = false;
        s.touch = Some(slot);
        drop(s);
        self.changed.notify_one();
        Some(slot)
    }

    /// The touch gamepad reads `state`, while it still has its slot.
    pub fn touch_state(&self, state: ControllerState) {
        let slot = self.state.locked().touch;
        if let Some(slot) = slot {
            self.state(slot, state);
        }
    }

    /// The touch gamepad was taken off.
    pub fn touch_off(&self) {
        let slot = self.state.locked().touch.take();
        if let Some(slot) = slot {
            self.left(slot);
        }
    }

    pub fn set_listener(&self, listener: Option<Arc<dyn ControllerListener>>) {
        self.state.locked().listener = listener;
    }

    /// Slots the host takes now; 0 when it takes none or there is no
    /// connection.
    pub fn slots(&self) -> u8 {
        let s = self.state.locked();
        s.answer.as_ref().map_or(0, GamepadAnswer::slots)
    }

    /// A controller of this device's, a real one or the one drawn on the
    /// screen, has been used on a host that takes it: one only left
    /// plugged in is not play.
    pub fn playing(&self) -> bool {
        let s = self.state.locked();
        s.used && s.answer.as_ref().is_some_and(|a| a.slots() > 0)
    }

    /// Why the host takes no controllers, when it said.
    pub fn off_reason(&self) -> Option<String> {
        match &self.state.locked().answer {
            Some(GamepadAnswer::Off(why)) => Some(why.clone()),
            _ => None,
        }
    }

    /// Rumble from the host, for the app.
    pub fn rumble(&self, slot: u8, low: u16, high: u16, ms: u16) {
        let listener = self.state.locked().listener.clone();
        if let Some(listener) = listener {
            listener.rumble(slot, low, high, ms);
        }
    }

    /// Carries the controllers to the host for one connection, whose
    /// `Welcome` gave `answer`; events go to `out`, the input stream's
    /// writer, and motion and touch to `datagram`. Runs until the
    /// connection ends (the future is dropped).
    pub async fn serve(
        &self,
        answer: Option<GamepadAnswer>,
        out: mpsc::UnboundedSender<InputEvent>,
        datagram: impl Fn(Bytes),
    ) {
        struct Over<'a>(&'a Hub);
        impl Drop for Over<'_> {
            fn drop(&mut self) {
                // The host let go of everything when the connection ended,
                // and will say again what it presents of each controller.
                let mut s = self.0.state.locked();
                s.answer = None;
                s.announced = [false; MAX_SLOTS as usize];
                let tell: Vec<_> = (0..MAX_SLOTS)
                    .filter_map(|slot| Some((slot, s.sensors_paused(slot)?)))
                    .collect();
                drop(s);
                for (slot, listener) in tell {
                    listener.features(slot, false, false);
                }
            }
        }
        {
            let mut s = self.state.locked();
            s.answer = answer;
            s.announced = [false; MAX_SLOTS as usize];
        }
        let _over = Over(self);
        let mut feedback = None;
        loop {
            let next = {
                let mut s = self.state.locked();
                let slots = s.answer.as_ref().map_or(0, GamepadAnswer::slots);
                let HubState {
                    pads,
                    pacer,
                    pointer,
                    announced,
                    sensors,
                    wanted,
                    sensor_seq,
                    ..
                } = &mut *s;
                for slot in 0..MAX_SLOTS {
                    let i = slot as usize;
                    match (pads[i], announced[i]) {
                        (Some((kind, caps)), false) if slot < slots => {
                            announced[i] = true;
                            pacer.resend(slot);
                            sensors.resend(slot);
                            let _ = out.send(InputEvent::GamepadArrived { slot, kind, caps });
                        }
                        (None, true) => {
                            announced[i] = false;
                            pacer.clear(slot);
                            let _ = out.send(InputEvent::GamepadState {
                                slot,
                                state: GamepadState::default(),
                            });
                            let _ = out.send(InputEvent::GamepadLeft { slot });
                        }
                        _ => {}
                    }
                }
                let now = Instant::now();
                // The chord, and the pointer while a controller moves it.
                let (toggled, pointer_due) = pointer.tick(now, |event| {
                    let _ = out.send(event);
                });
                if let Some((slot, on, state)) = toggled {
                    pacer.update(slot, wire_state(state));
                    tracing::info!(
                        "controller {slot} {} the pointer",
                        if on { "now moves" } else { "no longer moves" }
                    );
                    feedback = Some(slot);
                }
                let live = |slot: u8| announced[slot as usize];
                pacer.due(now, live, |slot, state| {
                    let _ = out.send(InputEvent::GamepadState { slot, state });
                });
                let sensing = |slot: u8| {
                    let i = slot as usize;
                    announced[i] && wanted[i] != (false, false)
                };
                sensors.due(now, sensing, |slot, reading| {
                    let seq = &mut sensor_seq[slot as usize];
                    *seq = seq.wrapping_add(1);
                    datagram(
                        SensorsDatagram {
                            slot,
                            seq: *seq,
                            sensors: reading,
                        }
                        .encode(),
                    );
                });
                [
                    pacer.next_due(now, live),
                    pointer_due,
                    sensors.next_due(now, sensing),
                ]
                .into_iter()
                .flatten()
                .min()
            };
            // A short buzz says the chord took, on a controller that can.
            if let Some(slot) = feedback.take() {
                self.rumble(slot, 0, 30_000, 80);
            }
            match next {
                Some(at) => {
                    let _ = tokio::time::timeout_at(at.into(), self.changed.notified()).await;
                }
                None => self.changed.notified().await,
            }
        }
    }
}

/// A controller's state as the wire carries it.
fn wire_state(state: ControllerState) -> GamepadState {
    GamepadState {
        buttons: state.buttons,
        left_x: state.left_x,
        left_y: state.left_y,
        right_x: state.right_x,
        right_y: state.right_y,
        left_trigger: state.left_trigger,
        right_trigger: state.right_trigger,
    }
}

/// Back and the right shoulder, held this long, make the controller move
/// the pointer, for a game's menus; held again, it goes back to the game.
const POINTER_CHORD: u32 =
    pace_protocol::gamepad::buttons::BACK | pace_protocol::gamepad::buttons::RIGHT_SHOULDER;
const POINTER_HOLD: Duration = Duration::from_secs(1);
/// How often the pointer moves while a stick is held.
const POINTER_TICK: Duration = Duration::from_millis(8);
/// A stick inside this fraction of its travel is at rest.
const DEAD_ZONE: f64 = 0.15;
/// Pixels a second with the left stick all the way over.
const POINTER_SPEED: f64 = 1400.0;
/// Wheel units a second with the right stick all the way over (120 is one
/// notch).
const WHEEL_SPEED: f64 = 1200.0;

/// The buttons that click while a controller moves the pointer, with the
/// mouse button each one is: A left, B right, X middle.
const POINTER_BUTTONS: [(u32, u8); 3] = [
    (pace_protocol::gamepad::buttons::SOUTH, 1),
    (pace_protocol::gamepad::buttons::EAST, 3),
    (pace_protocol::gamepad::buttons::WEST, 2),
];

/// Which controller, if any, moves the pointer.
#[derive(Default)]
struct PadPointer {
    /// The controller moving the pointer.
    driver: Option<u8>,
    latest: [ControllerState; MAX_SLOTS as usize],
    /// Since when each controller has held the chord.
    held_since: [Option<Instant>; MAX_SLOTS as usize],
    /// Buttons kept from the game until they are let go: the chord's, once
    /// it has done its work.
    held_back: [u32; MAX_SLOTS as usize],
    /// The mouse buttons this controller holds down.
    clicked: u32,
    last_tick: Option<Instant>,
    /// What has not yet made a whole pixel or wheel unit.
    rest: [f64; 4],
}

/// A stick's travel from -1 to 1, past the dead zone, curved so that small
/// movements are fine and full travel is fast.
fn stick(value: i16) -> f64 {
    let v = (value as f64 / 32768.0).clamp(-1.0, 1.0);
    if v.abs() < DEAD_ZONE {
        return 0.0;
    }
    let past = (v.abs() - DEAD_ZONE) / (1.0 - DEAD_ZONE);
    v.signum() * past * past
}

impl PadPointer {
    /// A controller's new state. Returns what the game is to see of it.
    fn seen(&mut self, slot: u8, state: ControllerState, now: Instant) -> ControllerState {
        let i = slot as usize;
        if i >= MAX_SLOTS as usize {
            return state;
        }
        self.latest[i] = state;
        self.held_back[i] &= state.buttons;
        if state.buttons & POINTER_CHORD == POINTER_CHORD {
            self.held_since[i].get_or_insert(now);
        } else {
            self.held_since[i] = None;
        }
        self.for_game(i)
    }

    fn for_game(&self, i: usize) -> ControllerState {
        if self.driver == Some(i as u8) {
            return ControllerState::default();
        }
        let state = self.latest[i];
        ControllerState {
            buttons: state.buttons & !self.held_back[i],
            ..state
        }
    }

    /// Lets go of whatever this controller holds down as the mouse.
    fn release(&mut self, send: &mut impl FnMut(InputEvent)) {
        for (bit, button) in POINTER_BUTTONS {
            if self.clicked & bit != 0 {
                send(InputEvent::Button {
                    button,
                    down: false,
                });
            }
        }
        self.clicked = 0;
    }

    /// Runs the chord and the pointer. Returns a controller that changed
    /// hands, with what the game now sees of it, and when to come back.
    fn tick(
        &mut self,
        now: Instant,
        mut send: impl FnMut(InputEvent),
    ) -> (Option<(u8, bool, ControllerState)>, Option<Instant>) {
        let mut toggled = None;
        for i in 0..MAX_SLOTS as usize {
            let Some(since) = self.held_since[i] else {
                continue;
            };
            if now.duration_since(since) < POINTER_HOLD {
                continue;
            }
            self.held_since[i] = None;
            self.held_back[i] |= POINTER_CHORD;
            let slot = i as u8;
            let on = self.driver != Some(slot);
            self.release(&mut send);
            self.driver = on.then_some(slot);
            self.rest = [0.0; 4];
            self.last_tick = None;
            toggled = Some((slot, on, self.for_game(i)));
            break;
        }
        if let Some(slot) = self.driver {
            let state = self.latest[slot as usize];
            let pressed = state.buttons & !self.held_back[slot as usize];
            for (bit, button) in POINTER_BUTTONS {
                let down = pressed & bit != 0;
                if down != (self.clicked & bit != 0) {
                    self.clicked ^= bit;
                    send(InputEvent::Button { button, down });
                }
            }
            let dt = self
                .last_tick
                .map_or(0.0, |t| now.duration_since(t).as_secs_f64().min(0.05));
            self.last_tick = Some(now);
            let moved = [
                stick(state.left_x) * POINTER_SPEED * dt,
                stick(state.left_y) * POINTER_SPEED * dt,
                stick(state.right_x) * WHEEL_SPEED * dt,
                // A stick pushed up scrolls up, which is a positive wheel.
                -stick(state.right_y) * WHEEL_SPEED * dt,
            ];
            let mut whole = [0i16; 4];
            for (n, delta) in moved.iter().enumerate() {
                self.rest[n] += delta;
                let w = self.rest[n].trunc();
                self.rest[n] -= w;
                whole[n] = w as i16;
            }
            if whole[0] != 0 || whole[1] != 0 {
                send(InputEvent::PointerRel {
                    dx: whole[0],
                    dy: whole[1],
                });
            }
            if whole[2] != 0 || whole[3] != 0 {
                send(InputEvent::Wheel {
                    dx: whole[2],
                    dy: whole[3],
                });
            }
        }
        let holding = self.held_since.iter().flatten().min().copied();
        let due = match (self.driver, holding) {
            (Some(_), _) => Some(now + POINTER_TICK),
            (None, Some(since)) => Some(since + POINTER_HOLD),
            (None, None) => None,
        };
        (toggled, due)
    }
}
