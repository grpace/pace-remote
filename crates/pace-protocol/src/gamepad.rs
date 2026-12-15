//! Game controllers: what travels for a controller held at the viewer that
//! plays games on the host.
//!
//! Controllers sit in numbered slots, 0 to `MAX_SLOTS - 1`. The viewer's
//! events (arrived, state, left) are input events on the input stream
//! (`crate::input`), so they share its ordering: a state never overtakes
//! the arrival before it or the departure after it. State is always the
//! whole controller, never a change, so nothing can be left held by an
//! event that went missing. Rumble goes the other way as a control message
//! (`crate::control::Control::Rumble`).
//!
//! On the wire, states travel as datagrams
//! (`crate::input::GamepadDatagram`), so a lost packet holds back nothing
//! behind it; each change of the buttons also goes on the stream,
//! numbered (`InputEvent::GamepadButtons`). `PadMerge` is how
//! a host puts the two together: the newest state wins, and no button
//! change is skipped or shown twice.
//!
//! A viewer offers controllers in `Hello::gamepads` and sends none
//! unless the host's `Welcome::gamepads` accepted them, and a host sends
//! rumble only to a viewer that said it plays it.
//!
//! `Pacer` is the sending rule every viewer shares: a state goes out when
//! it changes, at most `MIN_GAP` apart (a change of the buttons at once,
//! and every one of them, however quick), again every `SETTLE_GAP` for
//! `SETTLE` after a change (so a lost datagram does not leave a stick
//! held), and every `REPEAT` while any control is away from rest, so a
//! host can let go of a controller whose viewer stopped talking
//! (`HOLD_TIMEOUT`).

use crate::time::{Duration, Instant};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// The physical location (`phys`) a Linux host gives its virtual
/// controllers, so a viewer on the same machine knows them for what they
/// are and does not send them back. Not on the wire.
pub const LINUX_VIRTUAL_PHYS: &str = "paceremote/virtual-gamepad";

/// The names of the objects a Windows host holds, in the `Global\` namespace
/// (or its session's `Local\` one), for each ViGEmBus controller it plugs
/// in: how a viewer on the same machine tells the host's controllers from
/// other programs'. Not on the wire.
pub mod windows_mark {
    /// The controller with this serial number on the bus, from just before
    /// it is plugged in until it is unplugged.
    pub fn vigem(serial: u32) -> String {
        format!("PaceRemote.VirtualController.ViGEm.{serial}")
    }

    /// An Xbox controller in this XInput slot, from as soon as the driver
    /// says which slot until it is unplugged.
    pub fn xinput(slot: u32) -> String {
        format!("PaceRemote.VirtualController.XInput.{slot}")
    }

    /// Held from just before an Xbox controller is plugged in until its
    /// slot is marked: a viewer that finds a new XInput controller while it
    /// is held waits for that mark.
    pub const XINPUT_COMING: &str = "PaceRemote.VirtualController.XInput.Coming";
}

/// The property a Mac host puts on each virtual HID device it makes, for
/// the same purpose. Not on the wire.
pub const MAC_VIRTUAL_PROPERTY: &str = "PaceRemoteVirtualController";

/// Controller slots on the wire, 0 to 3.
pub const MAX_SLOTS: u8 = 4;

/// Least time between two states of one controller whose buttons did not
/// change: 250 per second. A change of the buttons goes at once.
pub const MIN_GAP: Duration = Duration::from_millis(4);
/// How often a viewer repeats a state that is away from rest.
pub const REPEAT: Duration = Duration::from_millis(250);
/// After a state changes, a viewer sends it again every `SETTLE_GAP` for
/// `SETTLE`: about ten copies, so the last sample of a movement reaches a
/// host whatever datagrams are lost, and a stick let go is seen centered.
pub const SETTLE: Duration = Duration::from_millis(100);
/// How far apart the copies of a settle go (`SETTLE`).
pub const SETTLE_GAP: Duration = Duration::from_millis(10);
/// A host shows a button change at least this long before it shows the
/// same button change back, when it learned of the two together (a quick
/// tap whose datagrams were lost, healed by a later datagram or the
/// stream), so the tap still reaches a game that reads the controller
/// once a frame. Changes that arrive apart are shown as they arrive.
pub const MIN_SHOWN: Duration = Duration::from_millis(20);
/// Changes taken this close together count as learned together.
const TOGETHER: Duration = Duration::from_millis(1);
/// A host puts a controller back at rest after this long without a state
/// while it was away from rest: its viewer has stopped talking.
pub const HOLD_TIMEOUT: Duration = Duration::from_secs(1);

/// What kind of controller the viewer holds, so a host that can present
/// a matching one does. A hint only: the layout on the wire is the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GamepadKind {
    #[default]
    Generic,
    Xbox,
    PlayStation,
    Nintendo,
}

impl GamepadKind {
    /// Its number in a controller's arrival (input type 7).
    pub fn to_wire(self) -> u8 {
        match self {
            Self::Generic => 0,
            Self::Xbox => 1,
            Self::PlayStation => 2,
            Self::Nintendo => 3,
        }
    }

    /// Any number this build does not know is a generic controller.
    pub fn from_wire(v: u8) -> Self {
        match v {
            1 => Self::Xbox,
            2 => Self::PlayStation,
            3 => Self::Nintendo,
            _ => Self::Generic,
        }
    }
}

/// Capability bits of an arrived controller.
pub mod caps {
    /// It has rumble motors: the host may send `rumble` for it.
    pub const RUMBLE: u16 = 1 << 0;
    /// It has a gyroscope and an accelerometer.
    pub const MOTION: u16 = 1 << 1;
    /// It has a touch surface.
    pub const TOUCHPAD: u16 = 1 << 2;
    /// It has a light the host may set (`pad_light`).
    pub const LIGHT: u16 = 1 << 3;
}

/// Button bits, in the standard layout: the face buttons by position
/// (south is A on an Xbox pad, cross on a PlayStation one, B on a
/// Nintendo one). The order is SDL's `SDL_GamepadButton`.
pub mod buttons {
    pub const SOUTH: u32 = 1 << 0;
    pub const EAST: u32 = 1 << 1;
    pub const WEST: u32 = 1 << 2;
    pub const NORTH: u32 = 1 << 3;
    pub const BACK: u32 = 1 << 4;
    pub const GUIDE: u32 = 1 << 5;
    pub const START: u32 = 1 << 6;
    pub const LEFT_STICK: u32 = 1 << 7;
    pub const RIGHT_STICK: u32 = 1 << 8;
    pub const LEFT_SHOULDER: u32 = 1 << 9;
    pub const RIGHT_SHOULDER: u32 = 1 << 10;
    pub const DPAD_UP: u32 = 1 << 11;
    pub const DPAD_DOWN: u32 = 1 << 12;
    pub const DPAD_LEFT: u32 = 1 << 13;
    pub const DPAD_RIGHT: u32 = 1 << 14;
    /// Share, capture or microphone: the extra button in the middle.
    pub const SHARE: u32 = 1 << 15;
    pub const RIGHT_PADDLE1: u32 = 1 << 16;
    pub const LEFT_PADDLE1: u32 = 1 << 17;
    pub const RIGHT_PADDLE2: u32 = 1 << 18;
    pub const LEFT_PADDLE2: u32 = 1 << 19;
    pub const TOUCHPAD: u32 = 1 << 20;
}

/// One controller, whole. Sticks run from -32768 to 32767, positive right
/// and down; triggers from 0 (released) to 65535 (fully pulled).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GamepadState {
    pub buttons: u32,
    pub left_x: i16,
    pub left_y: i16,
    pub right_x: i16,
    pub right_y: i16,
    pub left_trigger: u16,
    pub right_trigger: u16,
}

impl GamepadState {
    /// Bytes on the wire after the slot.
    pub const WIRE_LEN: usize = 16;

    /// Nothing pressed, sticks centered, triggers released.
    pub fn at_rest(&self) -> bool {
        *self == Self::default()
    }

    /// Appends the state as the wire has it: `WIRE_LEN` bytes.
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.buttons.to_le_bytes());
        for axis in [self.left_x, self.left_y, self.right_x, self.right_y] {
            out.extend_from_slice(&axis.to_le_bytes());
        }
        out.extend_from_slice(&self.left_trigger.to_le_bytes());
        out.extend_from_slice(&self.right_trigger.to_le_bytes());
    }

    /// Reads `WIRE_LEN` bytes.
    pub fn decode(b: &[u8; Self::WIRE_LEN]) -> Self {
        let i16_at = |i: usize| i16::from_le_bytes([b[i], b[i + 1]]);
        let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        Self {
            buttons: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            left_x: i16_at(4),
            left_y: i16_at(6),
            right_x: i16_at(8),
            right_y: i16_at(10),
            left_trigger: u16_at(12),
            right_trigger: u16_at(14),
        }
    }
}

/// Gyroscope units on the wire, per degree a second: a DualShock 4's own.
pub const GYRO_PER_DEG_S: i32 = 16;
/// Accelerometer units on the wire, per g (9.80665 m/s²).
pub const ACCEL_PER_G: i32 = 8192;
/// Fingers a controller's touch surface reports at once.
pub const FINGERS: usize = 2;
/// Least time between two sensor datagrams of one controller: 125 a
/// second, about what a game's aiming needs, and under 100 kbit/s with
/// QUIC's headers. A finger touching or lifting goes at once.
pub const MOTION_GAP: Duration = Duration::from_millis(8);
/// A reading this close to the last one sent, on every axis, is the same
/// reading: a controller lying still sends `REPEAT`'s few a second rather
/// than its sensors' noise.
const STILL_GYRO: i32 = 3;
const STILL_ACCEL: i32 = 16;

/// A controller's motion sensors, read at one moment. Axes are SDL's, for
/// a controller held in front of you: +x right, +y up, +z toward you;
/// the gyroscope turns about each by the right-hand rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PadMotion {
    /// When it was read, on the viewer's clock, in microseconds, wrapping.
    pub time_us: u32,
    /// In `1 / GYRO_PER_DEG_S` degrees a second.
    pub gyro: [i16; 3],
    /// In `1 / ACCEL_PER_G` g, gravity included.
    pub accel: [i16; 3],
}

/// One finger on a controller's touch surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PadFinger {
    /// Stays the same while this finger stays down.
    pub id: u8,
    /// 0 at the surface's left edge, 65535 at its right.
    pub x: u16,
    /// 0 at the surface's top edge, 65535 at its bottom.
    pub y: u16,
}

/// A controller's motion and touch, whole, so that a lost datagram costs
/// only itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PadSensors {
    pub motion: Option<PadMotion>,
    pub fingers: [Option<PadFinger>; FINGERS],
}

impl PadSensors {
    /// Bytes on the wire: flags, a zero byte, then the readings.
    pub const WIRE_LEN: usize = 2 + 4 + 6 + 6 + 5 * FINGERS;

    /// Appends the sensors as the wire has it: `WIRE_LEN` bytes.
    pub fn encode(&self, out: &mut Vec<u8>) {
        let mut flags = self.motion.is_some() as u8;
        for (i, finger) in self.fingers.iter().enumerate() {
            flags |= (finger.is_some() as u8) << (i + 1);
        }
        out.extend_from_slice(&[flags, 0]);
        let motion = self.motion.unwrap_or_default();
        out.extend_from_slice(&motion.time_us.to_le_bytes());
        for v in motion.gyro.into_iter().chain(motion.accel) {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for finger in self.fingers {
            let f = finger.unwrap_or_default();
            out.push(f.id);
            out.extend_from_slice(&f.x.to_le_bytes());
            out.extend_from_slice(&f.y.to_le_bytes());
        }
    }

    /// Reads `WIRE_LEN` bytes.
    pub fn decode(b: &[u8; Self::WIRE_LEN]) -> Self {
        let i16_at = |i: usize| i16::from_le_bytes([b[i], b[i + 1]]);
        let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let flags = b[0];
        let motion = (flags & 1 != 0).then(|| PadMotion {
            time_us: u32::from_le_bytes([b[2], b[3], b[4], b[5]]),
            gyro: [i16_at(6), i16_at(8), i16_at(10)],
            accel: [i16_at(12), i16_at(14), i16_at(16)],
        });
        let fingers = std::array::from_fn(|i| {
            let at = 18 + 5 * i;
            (flags & (2 << i) != 0).then(|| PadFinger {
                id: b[at],
                x: u16_at(at + 1),
                y: u16_at(at + 3),
            })
        });
        Self { motion, fingers }
    }

    /// What a host keeps when its viewer has gone quiet: no finger down
    /// and no rotation. The last acceleration stays: gravity has not gone
    /// anywhere.
    pub fn let_go(&self) -> Self {
        Self {
            motion: self.motion.map(|m| PadMotion { gyro: [0; 3], ..m }),
            fingers: [None; FINGERS],
        }
    }

    /// Whether a finger touched or lifted between the two.
    fn contact_changed(&self, other: &Self) -> bool {
        self.fingers
            .iter()
            .zip(&other.fingers)
            .any(|(a, b)| a.map(|f| f.id) != b.map(|f| f.id))
    }

    /// Whether the two differ by more than a sensor's noise.
    fn moved_from(&self, other: &Self) -> bool {
        let near = |a: &[i16; 3], b: &[i16; 3], within: i32| {
            a.iter()
                .zip(b)
                .all(|(a, b)| (*a as i32 - *b as i32).abs() <= within)
        };
        let still = match (&self.motion, &other.motion) {
            (Some(a), Some(b)) => {
                near(&a.gyro, &b.gyro, STILL_GYRO) && near(&a.accel, &b.accel, STILL_ACCEL)
            }
            (None, None) => true,
            _ => false,
        };
        !still || self.fingers != other.fingers
    }

    /// Something a host needs to keep hearing about.
    fn live(&self) -> bool {
        self.motion.is_some() || self.fingers.iter().any(Option::is_some)
    }
}

/// When each controller's sensors go out. A viewer records every reading
/// with `update` and calls `due` often; `next_due` says when to come back.
///
/// - A finger touching or lifting goes at once, then again every
///   `SETTLE_GAP` for `SETTLE`, so a lost datagram leaves no finger down.
/// - Anything else that moved goes at most every `MOTION_GAP`.
/// - While a finger is down or motion is on, the latest goes every
///   `REPEAT`, so a host can tell a quiet viewer from a still controller.
#[derive(Default)]
pub struct SensorPacer {
    slots: [SensorSlot; MAX_SLOTS as usize],
}

#[derive(Default, Clone, Copy)]
struct SensorSlot {
    latest: Option<PadSensors>,
    sent: Option<(PadSensors, Instant)>,
    /// When a finger last touched or lifted, as sent.
    contact: Option<Instant>,
}

impl SensorSlot {
    /// When this slot next has something to send, if it does.
    fn due_at(&self, now: Instant) -> Option<Instant> {
        let latest = self.latest?;
        let Some((sent, at)) = self.sent else {
            return Some(now);
        };
        if latest.contact_changed(&sent) {
            return Some(now);
        }
        let mut due: Option<Instant> = None;
        let mut sooner = |t: Instant| due = Some(due.map_or(t, |d: Instant| d.min(t)));
        if latest.moved_from(&sent) {
            sooner(at + MOTION_GAP);
        }
        if self.contact.is_some_and(|c| at < c + SETTLE) {
            sooner(at + SETTLE_GAP);
        }
        if latest.live() {
            sooner(at + REPEAT);
        }
        due
    }
}

impl SensorPacer {
    /// The controller in `slot` now reads `sensors`.
    pub fn update(&mut self, slot: u8, sensors: PadSensors) {
        if let Some(s) = self.slots.get_mut(slot as usize) {
            s.latest = Some(sensors);
        }
    }

    /// The last reading recorded for `slot`.
    pub fn latest(&self, slot: u8) -> Option<PadSensors> {
        self.slots.get(slot as usize).and_then(|s| s.latest)
    }

    /// Forgets what was sent, so the next `due` sends the slot's reading
    /// again: after the controller arrives on a new connection.
    pub fn resend(&mut self, slot: u8) {
        if let Some(s) = self.slots.get_mut(slot as usize) {
            s.sent = None;
            s.contact = None;
        }
    }

    /// Clears a slot whose controller left or stopped sending sensors.
    pub fn clear(&mut self, slot: u8) {
        if let Some(s) = self.slots.get_mut(slot as usize) {
            *s = SensorSlot::default();
        }
    }

    /// Calls `send` with each reading to send now. `live` says which slots
    /// the host wants sensors from.
    pub fn due(
        &mut self,
        now: Instant,
        live: impl Fn(u8) -> bool,
        mut send: impl FnMut(u8, PadSensors),
    ) {
        for (i, s) in self.slots.iter_mut().enumerate() {
            let slot = i as u8;
            if !live(slot) || s.due_at(now).is_none_or(|t| t > now) {
                continue;
            }
            let Some(latest) = s.latest else { continue };
            if s.sent.is_none_or(|(sent, _)| latest.contact_changed(&sent)) {
                s.contact = Some(now);
            }
            s.sent = Some((latest, now));
            send(slot, latest);
        }
    }

    /// When `due` next has something to send, if anything is waiting.
    pub fn next_due(&self, now: Instant, live: impl Fn(u8) -> bool) -> Option<Instant> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(i, _)| live(*i as u8))
            .filter_map(|(_, s)| s.due_at(now))
            .min()
    }
}

/// The viewer's offer in `Hello`: it can send controller events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GamepadOffer {
    /// It plays rumble the host sends.
    pub rumble: bool,
}

/// The host's answer in `Welcome` to a viewer that offered controllers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GamepadAnswer {
    /// Controller events are welcome in slots below `slots`; rumble
    /// follows if `rumble`.
    On { slots: u8, rumble: bool },
    /// The host has no controllers to offer, and says why, for the user.
    Off(String),
}

impl GamepadAnswer {
    /// How many slots a viewer may use: 0 when off.
    pub fn slots(&self) -> u8 {
        match self {
            Self::On { slots, .. } => (*slots).min(MAX_SLOTS),
            Self::Off(_) => 0,
        }
    }
}

/// When each controller's state goes out. A viewer records every state it
/// reads with `update` and calls `due` often (every pass of its loop, or
/// at `next_due`); `due` returns the states to send now.
#[derive(Default)]
pub struct Pacer {
    slots: [Slot; MAX_SLOTS as usize],
}

/// Button changes a slot keeps for sending when they come faster than it
/// sends: a press and release between two looks.
const KEPT: usize = 4;

#[derive(Default, Clone, Copy)]
struct Slot {
    latest: GamepadState,
    /// States whose buttons were replaced before they were sent, oldest
    /// first: each goes out, so a tap shorter than a send is not lost.
    kept: [GamepadState; KEPT],
    kept_len: u8,
    /// What was sent last and when; `None` until the first state is sent.
    sent: Option<(GamepadState, Instant)>,
    /// When a state different from the one before was last sent.
    changed: Option<Instant>,
}

impl Pacer {
    /// The controller in `slot` now reads `state`.
    pub fn update(&mut self, slot: u8, state: GamepadState) {
        if let Some(s) = self.slots.get_mut(slot as usize) {
            // The buttons change again before the last change went out:
            // keep that one to send in order.
            let unsent = s
                .sent
                .is_some_and(|(sent, _)| sent.buttons != s.latest.buttons);
            if state.buttons != s.latest.buttons && unsent && (s.kept_len as usize) < KEPT {
                s.kept[s.kept_len as usize] = s.latest;
                s.kept_len += 1;
            }
            s.latest = state;
        }
    }

    /// Forgets what was sent, so the next `due` sends every slot's state
    /// again: after the controller arrives, or the session starts afresh.
    pub fn resend(&mut self, slot: u8) {
        if let Some(s) = self.slots.get_mut(slot as usize) {
            s.sent = None;
            s.kept_len = 0;
        }
    }

    /// Clears a slot whose controller left.
    pub fn clear(&mut self, slot: u8) {
        if let Some(s) = self.slots.get_mut(slot as usize) {
            *s = Slot::default();
        }
    }

    /// Calls `send` with each state to send now. `live` says which slots
    /// hold a controller the host knows about.
    pub fn due(
        &mut self,
        now: Instant,
        live: impl Fn(u8) -> bool,
        mut send: impl FnMut(u8, GamepadState),
    ) {
        for (i, s) in self.slots.iter_mut().enumerate() {
            let slot = i as u8;
            if !live(slot) {
                continue;
            }
            let settling = s
                .changed
                .is_some_and(|c| now.saturating_duration_since(c) < SETTLE);
            let go = match s.sent {
                None => true,
                Some((sent, at)) => {
                    let gap = now.saturating_duration_since(at);
                    s.kept_len > 0
                        || sent.buttons != s.latest.buttons
                        || (sent != s.latest && gap >= MIN_GAP)
                        || (settling && gap >= SETTLE_GAP)
                        || (!s.latest.at_rest() && gap >= REPEAT)
                }
            };
            if go {
                for kept in &s.kept[..s.kept_len as usize] {
                    send(slot, *kept);
                }
                s.kept_len = 0;
                if s.sent.is_none_or(|(sent, _)| sent != s.latest) {
                    s.changed = Some(now);
                }
                s.sent = Some((s.latest, now));
                send(slot, s.latest);
            }
        }
    }

    /// When `due` next has something to send, if anything is waiting:
    /// `now` or earlier only when a `due` at `now` would send. (A time
    /// already past that `due` sends nothing at has the caller's loop
    /// spin: it did, on a whole processor, from the last copy of a settle
    /// until the controller next changed.)
    pub fn next_due(&self, now: Instant, live: impl Fn(u8) -> bool) -> Option<Instant> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(i, _)| live(*i as u8))
            .filter_map(|(_, s)| {
                let Some((sent, at)) = s.sent else {
                    return Some(now);
                };
                if s.kept_len > 0 || sent.buttons != s.latest.buttons {
                    return Some(now);
                }
                let settling = s
                    .changed
                    .is_some_and(|c| now.saturating_duration_since(c) < SETTLE);
                [
                    (sent != s.latest).then_some(at + MIN_GAP),
                    settling.then_some(at + SETTLE_GAP),
                    (!s.latest.at_rest()).then_some(at + REPEAT),
                ]
                .into_iter()
                .flatten()
                .min()
            })
            .min()
    }
}

/// A host's view of one controller slot, put together from the input
/// stream and state datagrams (`crate::input::GamepadDatagram`).
///
/// - **Sticks and triggers** come from the newest datagram: one older than
///   a datagram already taken is dropped, and a lost one is replaced by
///   the next (the viewer repeats every change for `SETTLE`).
/// - **Buttons** change one numbered change at a time (`edges`). A change
///   is taken from whichever path brings it first, the datagram or the
///   stream, and the copy that comes second is ignored, so a press is
///   never shown twice. A datagram that skips changes (both datagrams of
///   a quick tap were lost) brings them itself when it carries the ones
///   before its own (kind 8, up to `EARLIER`); otherwise it moves the
///   sticks but not the buttons, and the stream brings the missing
///   changes in order. Changes shown as they arrive keep the viewer's
///   timing; changes learned together are each shown at least
///   `MIN_SHOWN` before they are undone.
/// - A whole state from the stream (input event type 9, from a viewer
///   that does not use datagrams) replaces everything.
pub struct PadMerge {
    shown: GamepadState,
    /// The newest button change taken (shown or waiting).
    edges: u16,
    /// The newest datagram taken. Kept when a controller arrives again in
    /// the slot, so a late datagram of the one before is still dropped.
    seq: Option<u32>,
    /// Button changes taken and not yet shown: (edges, buttons, when
    /// taken).
    waiting: VecDeque<(u16, u32, Instant)>,
    /// Buttons changed in the change shown last, and when.
    recent: u32,
    recent_at: Option<Instant>,
}

/// More button changes than this waiting are shown at once: something is
/// badly behind, and order matters more than spacing.
const MAX_WAITING: usize = 32;

impl Default for PadMerge {
    fn default() -> Self {
        Self {
            shown: GamepadState::default(),
            edges: 0,
            seq: None,
            waiting: VecDeque::with_capacity(MAX_WAITING),
            recent: 0,
            recent_at: None,
        }
    }
}

impl PadMerge {
    /// What the controller shows now.
    pub fn state(&self) -> GamepadState {
        self.shown
    }

    /// A controller arrived in the slot: at rest, no button change yet.
    pub fn arrived(&mut self) {
        self.shown = GamepadState::default();
        self.edges = 0;
        self.waiting.clear();
        self.recent = 0;
        self.recent_at = None;
    }

    /// Puts the controller at rest, keeping count of button changes: the
    /// viewer went quiet (`HOLD_TIMEOUT`).
    pub fn rest(&mut self) {
        self.shown = GamepadState::default();
        self.waiting.clear();
    }

    /// A whole state from the stream (input event type 9).
    pub fn whole(&mut self, state: GamepadState) {
        self.shown = state;
        self.waiting.clear();
    }

    /// A button change from the stream (`InputEvent::GamepadButtons`).
    pub fn buttons(&mut self, edges: u16, buttons: u32, now: Instant) {
        let ahead = edges.wrapping_sub(self.edges) as i16;
        // The stream brings every change in order, so it can only be the
        // next one or one already taken; anything further ahead is taken
        // anyway, to follow the viewer rather than wait for nothing.
        if ahead >= 1 {
            self.take(edges, buttons, now);
        }
        self.drain(now);
    }

    /// A state datagram, with the buttons after the changes before its own
    /// (newest first; empty for kind 5). Returns false when it was older
    /// than one already taken, and dropped.
    pub fn datagram(
        &mut self,
        seq: u32,
        edges: u16,
        state: GamepadState,
        earlier: &[u32],
        now: Instant,
    ) -> bool {
        if self
            .seq
            .is_some_and(|newest| !crate::input::seq_newer(seq, newest))
        {
            return false;
        }
        self.seq = Some(seq);
        let buttons = self.shown.buttons;
        self.shown = GamepadState { buttons, ..state };
        // The changes it carries that have not been taken, oldest first;
        // when it skips more than it carries, the stream brings them.
        let ahead = edges.wrapping_sub(self.edges) as i16;
        if ahead >= 1 && ahead as usize <= earlier.len() + 1 {
            for back in (1..ahead as u16).rev() {
                self.take(edges.wrapping_sub(back), earlier[back as usize - 1], now);
            }
            self.take(edges, state.buttons, now);
        }
        self.drain(now);
        true
    }

    fn take(&mut self, edges: u16, buttons: u32, now: Instant) {
        self.edges = edges;
        self.waiting.push_back((edges, buttons, now));
    }

    /// Shows the waiting button changes whose time has come. Call it again
    /// at `next_due`.
    pub fn drain(&mut self, now: Instant) {
        while let Some(&(_, buttons, taken)) = self.waiting.front() {
            let flip = self.shown.buttons ^ buttons;
            let fresh = self
                .recent_at
                .is_some_and(|at| now.saturating_duration_since(at) < MIN_SHOWN);
            // Undoing a change shown a moment ago waits only when the two
            // were learned together: one that arrived later keeps the
            // spacing the viewer gave them.
            let together = self.recent_at.is_some_and(|at| taken <= at + TOGETHER);
            if fresh && together && flip & self.recent != 0 && self.waiting.len() <= MAX_WAITING {
                break;
            }
            self.recent = if fresh { self.recent | flip } else { flip };
            self.recent_at = Some(now);
            self.shown.buttons = buttons;
            self.waiting.pop_front();
        }
    }

    /// When a waiting button change is next due, if one waits.
    pub fn next_due(&self) -> Option<Instant> {
        if self.waiting.is_empty() {
            return None;
        }
        self.recent_at.map(|at| at + MIN_SHOWN)
    }
}

#[cfg(test)]
mod tests {
    //! Loss recovery for controllers: what a host shows when datagrams are
    //! lost, reordered or duplicated, and when the stream lags behind them.
    use super::*;

    const A: u32 = buttons::SOUTH;
    const B: u32 = buttons::EAST;

    fn stick(x: i16, buttons: u32) -> GamepadState {
        GamepadState {
            buttons,
            left_x: x,
            ..GamepadState::default()
        }
    }

    #[test]
    fn the_newest_datagram_wins_and_older_ones_are_dropped() {
        let t = Instant::now();
        let mut m = PadMerge::default();
        assert!(m.datagram(5, 0, stick(100, 0), &[], t));
        assert!(!m.datagram(4, 0, stick(50, 0), &[], t), "older: dropped");
        assert!(!m.datagram(5, 0, stick(50, 0), &[], t), "repeated: dropped");
        assert_eq!(m.state().left_x, 100);
        // Wrapping: 1 comes after u32::MAX.
        let mut m = PadMerge::default();
        assert!(m.datagram(u32::MAX, 0, stick(1, 0), &[], t));
        assert!(m.datagram(1, 0, stick(2, 0), &[], t));
        assert_eq!(m.state().left_x, 2);
    }

    #[test]
    fn a_press_comes_by_whichever_path_is_first_and_only_once() {
        let t = Instant::now();
        // The datagram first: shown at once, and the stream's copy changes
        // nothing.
        let mut m = PadMerge::default();
        m.datagram(1, 1, stick(0, A), &[], t);
        assert_eq!(m.state().buttons, A);
        m.buttons(1, A, t);
        assert_eq!(m.state().buttons, A);
        // The datagram lost, the stream first.
        let mut m = PadMerge::default();
        m.buttons(1, A, t);
        assert_eq!(m.state().buttons, A);
        m.datagram(2, 1, stick(9, A), &[], t);
        assert_eq!(m.state(), stick(9, A));
    }

    #[test]
    fn a_lost_press_is_healed_by_the_next_repeat() {
        let t = Instant::now();
        let mut m = PadMerge::default();
        // seq 1 (the press) lost; the repeat 10 ms later has it.
        m.datagram(2, 1, stick(0, A), &[], t + Duration::from_millis(10));
        assert_eq!(m.state().buttons, A);
    }

    #[test]
    fn a_tap_whose_datagrams_were_both_lost_still_reaches_the_game() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut m = PadMerge::default();
        // Press (edges 1) and release (edges 2) lost as datagrams; a later
        // datagram moves the stick and must not touch the buttons.
        m.datagram(3, 2, stick(500, 0), &[], ms(0));
        assert_eq!(m.state(), stick(500, 0));
        // The stream brings both changes at once, a round trip late.
        m.buttons(1, A, ms(50));
        m.buttons(2, 0, ms(50));
        assert_eq!(m.state().buttons, A, "the press is shown first");
        m.drain(ms(60));
        assert_eq!(m.state().buttons, A, "and held for MIN_SHOWN");
        assert_eq!(m.next_due(), Some(ms(50) + MIN_SHOWN));
        m.drain(ms(70));
        assert_eq!(m.state().buttons, 0, "then released");
        assert_eq!(m.next_due(), None);
        // The repeats that follow change nothing.
        m.datagram(4, 2, stick(500, 0), &[], ms(80));
        assert_eq!(m.state(), stick(500, 0));
    }

    #[test]
    fn taps_that_arrive_apart_keep_their_timing() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut m = PadMerge::default();
        // A 2 ms tap, nothing lost: released as soon as the release comes.
        m.datagram(1, 1, stick(0, A), &[], ms(0));
        assert_eq!(m.state().buttons, A);
        m.datagram(2, 2, stick(0, 0), &[], ms(2));
        assert_eq!(m.state().buttons, 0);
        // A second tap 30 ms after the first, at once too.
        m.datagram(3, 3, stick(0, A), &[], ms(30));
        assert_eq!(m.state().buttons, A);
        m.datagram(4, 4, stick(0, 0), &[], ms(32));
        assert_eq!(m.state().buttons, 0);
        assert_eq!(m.next_due(), None);
    }

    #[test]
    fn a_tap_whose_datagrams_were_both_lost_is_healed_by_the_next() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut m = PadMerge::default();
        // Press (edges 1) and release (edges 2) lost; the next datagram
        // carries the press among the changes before its own.
        m.datagram(3, 2, stick(500, 0), &[A, 0, 0], ms(10));
        assert_eq!(m.state(), stick(500, A), "the press, at once");
        m.drain(ms(20));
        assert_eq!(m.state().buttons, A, "held for MIN_SHOWN");
        m.drain(ms(30));
        assert_eq!(m.state().buttons, 0, "then released");
        // The stream's copies, a round trip late, change nothing.
        m.buttons(1, A, ms(60));
        m.buttons(2, 0, ms(60));
        m.drain(ms(100));
        assert_eq!(m.state().buttons, 0);
        // A gap longer than a datagram carries waits for the stream.
        let mut m = PadMerge::default();
        m.datagram(9, 5, stick(1, B), &[0, B, 0], ms(0));
        assert_eq!(m.state(), stick(1, 0));
    }

    #[test]
    fn the_pacer_sends_a_tap_shorter_than_its_gap() {
        let t = Instant::now();
        let mut p = Pacer::default();
        let mut sent = Vec::new();
        p.update(0, stick(0, 0));
        p.due(t, |slot| slot == 0, |_, s| sent.push(s));
        // Pressed and released between two looks, within MIN_GAP.
        p.update(0, stick(0, A));
        p.update(0, stick(0, 0));
        p.due(
            t + Duration::from_millis(1),
            |slot| slot == 0,
            |_, s| sent.push(s),
        );
        assert_eq!(
            sent.iter().map(|s| s.buttons).collect::<Vec<_>>(),
            [0, A, 0]
        );
    }

    #[test]
    fn a_late_stream_never_presses_a_button_twice() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut m = PadMerge::default();
        // Press and release both arrive as datagrams.
        m.datagram(1, 1, stick(0, A), &[], ms(0));
        m.datagram(2, 2, stick(0, 0), &[], ms(40));
        assert_eq!(m.state().buttons, 0);
        // Their copies on the stream arrive late, together.
        m.buttons(1, A, ms(90));
        m.buttons(2, 0, ms(90));
        m.drain(ms(200));
        assert_eq!(m.state().buttons, 0);
    }

    #[test]
    fn chords_are_not_spaced_out() {
        let t = Instant::now();
        let mut m = PadMerge::default();
        m.datagram(1, 1, stick(0, A), &[], t);
        m.datagram(2, 2, stick(0, A | B), &[], t + Duration::from_millis(2));
        assert_eq!(m.state().buttons, A | B);
    }

    #[test]
    fn a_controller_arriving_again_keeps_dropping_the_old_ones_datagrams() {
        let t = Instant::now();
        let mut m = PadMerge::default();
        m.datagram(10, 3, stick(7, A), &[], t);
        m.arrived();
        assert!(!m.datagram(9, 3, stick(7, A), &[], t));
        assert_eq!(m.state(), GamepadState::default());
        assert!(m.datagram(11, 0, stick(1, 0), &[], t));
    }

    fn touch(x: u16) -> PadSensors {
        PadSensors {
            motion: None,
            fingers: [Some(PadFinger { id: 1, x, y: 9 }), None],
        }
    }

    #[test]
    fn sensors_survive_the_wire_whole() {
        let sensors = PadSensors {
            motion: Some(PadMotion {
                time_us: 0xDEAD_BEEF,
                gyro: [-1, 2, -32768],
                accel: [8192, 0, 32767],
            }),
            fingers: [
                Some(PadFinger {
                    id: 7,
                    x: 65535,
                    y: 1,
                }),
                None,
            ],
        };
        let mut out = Vec::new();
        sensors.encode(&mut out);
        assert_eq!(out.len(), PadSensors::WIRE_LEN);
        let bytes: &[u8; PadSensors::WIRE_LEN] = out.as_slice().try_into().unwrap();
        assert_eq!(PadSensors::decode(bytes), sensors);
    }

    #[test]
    fn a_finger_lifting_goes_at_once_and_is_repeated() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut p = SensorPacer::default();
        let mut sent = Vec::new();
        p.update(0, touch(100));
        p.due(ms(0), |s| s == 0, |_, r| sent.push((0, r)));
        assert_eq!(sent.len(), 1);
        // Lifted 1 ms later, well inside MOTION_GAP.
        p.update(0, PadSensors::default());
        p.due(ms(1), |s| s == 0, |_, r| sent.push((1, r)));
        assert_eq!(sent.len(), 2, "a lift does not wait for the gap");
        assert_eq!(sent[1].1, PadSensors::default());
        // Then about ten copies over SETTLE, and nothing after.
        for n in 2..400 {
            p.due(ms(n), |s| s == 0, |_, r| sent.push((n, r)));
        }
        let copies = sent.len() - 2;
        assert!((8..=12).contains(&copies), "{copies}");
        assert!(
            sent.iter()
                .all(|(n, _)| *n <= 1 + SETTLE.as_millis() as u64)
        );
    }

    #[test]
    fn motion_is_held_to_its_rate_and_a_still_controller_goes_quiet() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let reading = |gyro: i16| PadSensors {
            motion: Some(PadMotion {
                time_us: 0,
                gyro: [gyro, 0, 0],
                accel: [0, 8192, 0],
            }),
            fingers: [None; FINGERS],
        };
        let mut p = SensorPacer::default();
        let mut sent = 0;
        // A controller turning: a new reading every millisecond for 800 ms.
        for n in 0..800 {
            p.update(0, reading(n as i16 * 10));
            p.due(ms(n), |s| s == 0, |_, _| sent += 1);
        }
        assert!((90..=101).contains(&sent), "held to 125 a second: {sent}");
        // Lying still with a little noise: only the repeats, 4 a second.
        sent = 0;
        for n in 800..1800 {
            p.update(0, reading(7990 + (n % 3) as i16));
            p.due(ms(n), |s| s == 0, |_, _| sent += 1);
        }
        assert!((4..=6).contains(&sent), "{sent}");
    }

    #[test]
    fn the_pacer_repeats_a_change_while_it_settles_then_stops_at_rest() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut p = Pacer::default();
        let mut sent = Vec::new();
        p.update(0, stick(1000, 0));
        for n in 0..300 {
            p.due(ms(n), |slot| slot == 0, |_, s| sent.push((n, s)));
            // Nothing is ever due that a look just now did not send: a
            // loop that sleeps until `next_due` would spin.
            let next = p.next_due(ms(n), |slot| slot == 0);
            assert!(next.is_none_or(|at| at > ms(n)), "at {n} ms");
            if n == 50 {
                p.update(0, GamepadState::default());
            }
        }
        let after_rest: Vec<_> = sent.iter().filter(|(n, _)| *n > 50).collect();
        assert!(after_rest.iter().all(|(_, s)| s.at_rest()));
        // About ten copies of the stick let go, then nothing.
        assert!((9..=12).contains(&after_rest.len()), "{}", after_rest.len());
        assert!(
            after_rest
                .iter()
                .all(|(n, _)| *n <= 55 + SETTLE.as_millis() as u64)
        );
        // At rest and settled, the loop sleeps until the next change.
        assert_eq!(p.next_due(ms(300), |slot| slot == 0), None);
    }
}
