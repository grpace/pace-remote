//! Input events, viewer to host, on one reliable ordered stream so a key
//! release can never overtake its press. Fixed binary layout: one type byte,
//! then little-endian fields.
//!
//! Game controller events (types 7 to 10) are sent only to a host whose
//! `Welcome` accepted them; see `crate::gamepad`.
//!
//! **Input datagrams.** What is only worth having fresh does not wait
//! behind a lost packet on the stream: a viewer sends each controller's
//! whole state (`GamepadDatagram`) and relative pointer motion
//! (`MotionTotal`) as QUIC datagrams, and keeps on the stream what must
//! arrive: keys, buttons, text, absolute positions, wheel, controllers
//! arriving and leaving, and every change of a controller's buttons
//! (`InputEvent::GamepadButtons`). `InputSplitter` is that rule for a
//! viewer; `MotionTotals` and `crate::gamepad::PadMerge` are the host's
//! side. Each datagram carries a sequence number, and a host drops one
//! older than what it already has. Each also carries what came before it
//! (motion as a running total, a controller's recent button changes), so
//! a loss is healed by the next datagram that arrives, and a click on the
//! stream names the motion total it follows (`InputEvent::MotionMark`).

use crate::gamepad::{GamepadKind, GamepadState, MAX_SLOTS, PadSensors};
use crate::time::{Duration, Instant};
use bytes::{BufMut, Bytes, BytesMut};

/// Longest text event accepted, in bytes of UTF-8.
pub const MAX_TEXT: usize = 4096;

/// The longest a host takes to type one character of [`InputEvent::Text`].
/// Hosts type text at a pace, not in one burst: a burst comes out garbled
/// (on Linux the kernel drops a keyboard's events its reader has not read
/// yet, losing a Shift's release; Windows programs read Shift when they
/// get to a key). A sender that ends its session as soon as it has sent,
/// as `pace type` does, waits this long for each character, so the next
/// session's input does not overtake the text.
pub const TEXT_TIME_PER_CHAR: Duration = Duration::from_millis(40);

/// The pixel, 0 to `size - 1`, a pointer position on the wire lands on.
/// The wire runs from 0 at the picture's left or top edge to 65535 at its
/// right or bottom edge, and a viewer sends the position of the pixel's
/// corner (pixel `p` is `p / size * 65535`, rounded), so the nearest corner
/// is the pixel meant. Every host maps a position back this way.
pub fn wire_to_pixel(v: u16, size: u32) -> u32 {
    let size = size.max(1);
    let pixel = (v as u64 * size as u64 + 32767) / 65535;
    (pixel as u32).min(size - 1)
}

/// The wire position for pixel `p` of `size`, as a viewer sends it: the
/// inverse of [`wire_to_pixel`].
pub fn pixel_to_wire(p: u32, size: u32) -> u16 {
    let size = size.max(1) as u64;
    ((p as u64 * 65535 + size / 2) / size).min(65535) as u16
}

/// Keys a keyboard has that the HID keyboard page does not name. The page
/// ends at 0xE7; these take the next usages, as the USB boot keyboard's
/// table does on Linux, so a media key travels as any other key. (Mute and
/// the volume keys are on the page: 0x7F, 0x80, 0x81.)
pub mod media {
    pub const PLAY_PAUSE: u16 = 0xE8;
    pub const STOP: u16 = 0xE9;
    pub const PREVIOUS: u16 = 0xEA;
    pub const NEXT: u16 = 0xEB;
}

/// One event on the input stream (docs/protocol.md, section 6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputEvent {
    /// Pointer position as a fraction of the stream: 0 is the left or top
    /// edge, 65535 the right or bottom. Independent of either resolution.
    PointerAbs { x: u16, y: u16 },
    /// Relative motion in host pixels, for games that capture the mouse.
    PointerRel { dx: i16, dy: i16 },
    /// `button`: 1 left, 2 middle, 3 right, 4 back, 5 forward.
    Button { button: u8, down: bool },
    /// Scroll in 1/120ths of a wheel notch. Positive `dy` scrolls up.
    Wheel { dx: i16, dy: i16 },
    /// A physical key: USB HID usage ID from the keyboard page (0x07).
    /// Layout-independent; the host's own layout decides what it types.
    Key { usage: u16, down: bool },
    /// Text from an on-screen keyboard or IME, typed as-is on the host.
    Text(String),
    /// A game controller arrived in `slot`: `caps` is `gamepad::caps` bits.
    GamepadArrived {
        slot: u8,
        kind: GamepadKind,
        caps: u16,
    },
    /// The controller in `slot` left.
    GamepadLeft { slot: u8 },
    /// The whole state of the controller in `slot`.
    GamepadState { slot: u8, state: GamepadState },
    /// The buttons of the controller in `slot` changed: the `edges`th
    /// change since it arrived (wrapping), leaving `buttons` held. Sent on
    /// the stream, beside the controller's state datagrams.
    GamepadButtons { slot: u8, edges: u16, buttons: u32 },
    /// The relative motion that comes before the events after it: the
    /// running total of motion datagram `seq` (`MotionTotal`). A host
    /// applies whatever of that total it has not yet taken before the
    /// next event, so a click lands where the motion had brought the
    /// pointer even when the datagram that carried it was lost or is
    /// still on its way.
    MotionMark { seq: u32, x: i32, y: i32 },
}

const T_POINTER_ABS: u8 = 1;
const T_POINTER_REL: u8 = 2;
const T_BUTTON: u8 = 3;
const T_WHEEL: u8 = 4;
const T_KEY: u8 = 5;
const T_TEXT: u8 = 6;
const T_GAMEPAD_ARRIVED: u8 = 7;
const T_GAMEPAD_LEFT: u8 = 8;
const T_GAMEPAD_STATE: u8 = 9;
const T_GAMEPAD_BUTTONS: u8 = 10;
const T_MOTION_MARK: u8 = 11;

/// Why the input stream could not be read: it ends the session.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum InputError {
    #[error("unknown input event type {0}")]
    UnknownType(u8),
    #[error("text event of {0} bytes exceeds the limit")]
    TextTooLong(usize),
    #[error("text event is not valid UTF-8")]
    BadText,
}

impl InputEvent {
    /// Appends the event as the input stream carries it.
    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::PointerAbs { x, y } => {
                out.push(T_POINTER_ABS);
                out.extend_from_slice(&x.to_le_bytes());
                out.extend_from_slice(&y.to_le_bytes());
            }
            Self::PointerRel { dx, dy } => {
                out.push(T_POINTER_REL);
                out.extend_from_slice(&dx.to_le_bytes());
                out.extend_from_slice(&dy.to_le_bytes());
            }
            Self::Button { button, down } => {
                out.extend_from_slice(&[T_BUTTON, *button, *down as u8]);
            }
            Self::Wheel { dx, dy } => {
                out.push(T_WHEEL);
                out.extend_from_slice(&dx.to_le_bytes());
                out.extend_from_slice(&dy.to_le_bytes());
            }
            Self::Key { usage, down } => {
                out.push(T_KEY);
                out.extend_from_slice(&usage.to_le_bytes());
                out.push(*down as u8);
            }
            Self::Text(text) => {
                let bytes = &text.as_bytes()[..text.len().min(MAX_TEXT)];
                out.push(T_TEXT);
                out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
                out.extend_from_slice(bytes);
            }
            Self::GamepadArrived { slot, kind, caps } => {
                out.extend_from_slice(&[T_GAMEPAD_ARRIVED, *slot, kind.to_wire()]);
                out.extend_from_slice(&caps.to_le_bytes());
            }
            Self::GamepadLeft { slot } => out.extend_from_slice(&[T_GAMEPAD_LEFT, *slot]),
            Self::GamepadState { slot, state } => {
                out.extend_from_slice(&[T_GAMEPAD_STATE, *slot]);
                state.encode(out);
            }
            Self::GamepadButtons {
                slot,
                edges,
                buttons,
            } => {
                out.extend_from_slice(&[T_GAMEPAD_BUTTONS, *slot]);
                out.extend_from_slice(&edges.to_le_bytes());
                out.extend_from_slice(&buttons.to_le_bytes());
            }
            Self::MotionMark { seq, x, y } => {
                out.push(T_MOTION_MARK);
                out.extend_from_slice(&seq.to_le_bytes());
                out.extend_from_slice(&x.to_le_bytes());
                out.extend_from_slice(&y.to_le_bytes());
            }
        }
    }
}

/// Incremental decoder: feed it whatever the stream delivered, take out
/// whole events. Bytes of a partial event wait for the next `push`.
#[derive(Default)]
pub struct InputDecoder {
    buf: Vec<u8>,
}

impl InputDecoder {
    /// Takes bytes as they arrive; events are read with `next_event`.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Returns the next whole event, `Ok(None)` when more bytes are needed.
    /// An error means the stream is corrupt and must be closed.
    pub fn next_event(&mut self) -> Result<Option<InputEvent>, InputError> {
        let b = &self.buf;
        let Some(&kind) = b.first() else {
            return Ok(None);
        };
        let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let i16_at = |i: usize| i16::from_le_bytes([b[i], b[i + 1]]);
        let fixed = match kind {
            T_POINTER_ABS | T_POINTER_REL | T_WHEEL => 5,
            T_BUTTON => 3,
            T_KEY => 4,
            T_TEXT => 3,
            T_GAMEPAD_ARRIVED => 5,
            T_GAMEPAD_LEFT => 2,
            T_GAMEPAD_STATE => 2 + GamepadState::WIRE_LEN,
            T_GAMEPAD_BUTTONS => 8,
            T_MOTION_MARK => 13,
            other => return Err(InputError::UnknownType(other)),
        };
        if b.len() < fixed {
            return Ok(None);
        }
        let (event, used) = match kind {
            T_POINTER_ABS => (
                InputEvent::PointerAbs {
                    x: u16_at(1),
                    y: u16_at(3),
                },
                fixed,
            ),
            T_POINTER_REL => (
                InputEvent::PointerRel {
                    dx: i16_at(1),
                    dy: i16_at(3),
                },
                fixed,
            ),
            T_WHEEL => (
                InputEvent::Wheel {
                    dx: i16_at(1),
                    dy: i16_at(3),
                },
                fixed,
            ),
            T_BUTTON => (
                InputEvent::Button {
                    button: b[1],
                    down: b[2] != 0,
                },
                fixed,
            ),
            T_KEY => (
                InputEvent::Key {
                    usage: u16_at(1),
                    down: b[3] != 0,
                },
                fixed,
            ),
            T_GAMEPAD_ARRIVED => (
                InputEvent::GamepadArrived {
                    slot: b[1],
                    kind: GamepadKind::from_wire(b[2]),
                    caps: u16_at(3),
                },
                fixed,
            ),
            T_GAMEPAD_LEFT => (InputEvent::GamepadLeft { slot: b[1] }, fixed),
            T_GAMEPAD_BUTTONS => (
                InputEvent::GamepadButtons {
                    slot: b[1],
                    edges: u16_at(2),
                    buttons: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
                },
                fixed,
            ),
            T_MOTION_MARK => {
                let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
                (
                    InputEvent::MotionMark {
                        seq: u32_at(1),
                        x: u32_at(5) as i32,
                        y: u32_at(9) as i32,
                    },
                    fixed,
                )
            }
            T_GAMEPAD_STATE => {
                let bytes = b[2..fixed].try_into().expect("the length was checked");
                (
                    InputEvent::GamepadState {
                        slot: b[1],
                        state: GamepadState::decode(bytes),
                    },
                    fixed,
                )
            }
            _ => {
                let len = u16_at(1) as usize;
                if len > MAX_TEXT {
                    return Err(InputError::TextTooLong(len));
                }
                if b.len() < fixed + len {
                    return Ok(None);
                }
                let text = std::str::from_utf8(&b[fixed..fixed + len])
                    .map_err(|_| InputError::BadText)?
                    .to_owned();
                (InputEvent::Text(text), fixed + len)
            }
        };
        self.buf.drain(..used);
        Ok(Some(event))
    }
}

/// First byte of a pointer motion total datagram, viewer to host.
pub const KIND_MOTION_TOTAL: u8 = 7;
/// First byte of a controller state datagram that carries its recent
/// button changes, viewer to host.
pub const KIND_GAMEPAD_HISTORY: u8 = 8;

/// First byte of a controller's motion and touch datagram, viewer to host.
pub const KIND_GAMEPAD_SENSORS: u8 = 10;

/// How many button changes before its own a kind 8 controller datagram
/// carries.
pub const EARLIER: usize = 3;

/// After relative motion stops, a viewer sends its last total again this
/// long after, and once more twice as long after: the last datagram of a
/// movement has nothing behind it to heal its loss.
pub const MOTION_REPEAT: Duration = Duration::from_millis(15);
const MOTION_REPEATS: u8 = 2;

/// Whether sequence number `a` is newer than `b`, allowing for wrapping.
pub fn seq_newer(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

/// A controller's whole state as a datagram, viewer to host.
///
/// ```text
///  0  u8   kind     8
///  1  u8   slot
///  2  u16  edges    button changes since the controller arrived, wrapping:
///                   the `edges` of the last `GamepadButtons` sent for it
///  4  u32  seq      one more for each state datagram of this slot, wrapping;
///                   not reset when a controller arrives again in the slot
///  8  16   state    as in input event type 9
/// 24  3×u32 earlier the buttons after change `edges - 1`,
///                   `edges - 2` and `edges - 3` (0 before the first)
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GamepadDatagram {
    pub slot: u8,
    pub edges: u16,
    pub seq: u32,
    pub state: GamepadState,
    /// The buttons after the changes before `edges`, newest first, so a
    /// datagram heals the loss of the ones before it.
    pub earlier: [u32; EARLIER],
}

impl GamepadDatagram {
    /// The datagram up to `earlier`.
    const HEAD_LEN: usize = 8 + GamepadState::WIRE_LEN;
    /// The datagram's length: a host takes no other.
    pub const LEN: usize = Self::HEAD_LEN + 4 * EARLIER;

    /// The datagram, ready to send.
    pub fn encode(&self) -> Bytes {
        let mut buf = Vec::with_capacity(Self::LEN);
        buf.extend_from_slice(&[KIND_GAMEPAD_HISTORY, self.slot]);
        buf.extend_from_slice(&self.edges.to_le_bytes());
        buf.extend_from_slice(&self.seq.to_le_bytes());
        self.state.encode(&mut buf);
        for b in self.earlier {
            buf.extend_from_slice(&b.to_le_bytes());
        }
        Bytes::from(buf)
    }

    /// Reads one; anything else, or a malformed one, is `None`.
    pub fn parse(pkt: &[u8]) -> Option<Self> {
        if pkt.len() != Self::LEN || pkt[0] != KIND_GAMEPAD_HISTORY {
            return None;
        }
        let u32_at = |i: usize| u32::from_le_bytes(pkt[i..i + 4].try_into().unwrap());
        Some(Self {
            slot: pkt[1],
            edges: u16::from_le_bytes([pkt[2], pkt[3]]),
            seq: u32_at(4),
            state: GamepadState::decode(pkt[8..Self::HEAD_LEN].try_into().unwrap()),
            earlier: std::array::from_fn(|i| u32_at(Self::HEAD_LEN + 4 * i)),
        })
    }
}

/// A controller's motion and touch as a datagram, viewer to host. Sent only
/// for a slot the host asked it of (`Control::PadFeatures`). Never on the
/// stream: the next one replaces it, and a finger's change is repeated
/// (`crate::gamepad::SensorPacer`).
///
/// ```text
///  0  u8   kind     10
///  1  u8   slot
///  2  u8   flags    bit 0 motion, bit 1 finger 0 down, bit 2 finger 1 down
///  3  u8   zero
///  4  u32  seq      one more for each sensor datagram of this slot, wrapping
///  8  u32  time_us  when the motion was read, on the viewer's clock
/// 12  3×i16 gyro    x, y, z, in 1/16 degree a second
/// 18  3×i16 accel   x, y, z, in 1/8192 g
/// 24  u8, u16, u16  finger 0: id, x, y (0 to 65535 across the surface)
/// 29  u8, u16, u16  finger 1
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SensorsDatagram {
    pub slot: u8,
    pub seq: u32,
    pub sensors: PadSensors,
}

impl SensorsDatagram {
    /// The datagram's length: a host takes no other.
    pub const LEN: usize = 34;

    /// The datagram, ready to send.
    pub fn encode(&self) -> Bytes {
        let mut body = Vec::with_capacity(PadSensors::WIRE_LEN);
        self.sensors.encode(&mut body);
        let mut buf = Vec::with_capacity(Self::LEN);
        buf.extend_from_slice(&[KIND_GAMEPAD_SENSORS, self.slot, body[0], body[1]]);
        buf.extend_from_slice(&self.seq.to_le_bytes());
        buf.extend_from_slice(&body[2..]);
        Bytes::from(buf)
    }

    /// Reads one; anything else, or a malformed one, is `None`.
    pub fn parse(pkt: &[u8]) -> Option<Self> {
        if pkt.len() != Self::LEN || pkt[0] != KIND_GAMEPAD_SENSORS {
            return None;
        }
        let mut body = [0u8; PadSensors::WIRE_LEN];
        body[..2].copy_from_slice(&pkt[2..4]);
        body[2..].copy_from_slice(&pkt[8..]);
        Some(Self {
            slot: pkt[1],
            seq: u32::from_le_bytes(pkt[4..8].try_into().unwrap()),
            sensors: PadSensors::decode(&body),
        })
    }
}

/// Relative pointer motion as a running total, viewer to host: all the
/// motion the viewer has sent this connection, wrapping. The host applies
/// the difference from the newest total it has taken, so any datagram
/// that arrives heals every loss before it.
///
/// ```text
///  0  u8   kind     7
///  1  u8   flags    zero
///  2  u16  reserved zero
///  4  u32  seq      one more for each motion datagram, wrapping; a repeat
///                   of the last total keeps its number
///  8  i32  x        total motion right since the connection began, in
///                   host pixels, wrapping
/// 12  i32  y        total motion down, wrapping
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotionTotal {
    pub seq: u32,
    pub x: i32,
    pub y: i32,
}

impl MotionTotal {
    /// The datagram's length: a host takes no other.
    pub const LEN: usize = 16;

    /// The datagram, ready to send.
    pub fn encode(&self) -> Bytes {
        let mut buf = BytesMut::with_capacity(Self::LEN);
        buf.put_u8(KIND_MOTION_TOTAL);
        buf.put_u8(0);
        buf.put_u16_le(0);
        buf.put_u32_le(self.seq);
        buf.put_i32_le(self.x);
        buf.put_i32_le(self.y);
        buf.freeze()
    }

    /// Reads one; anything else, or a malformed one, is `None`.
    pub fn parse(pkt: &[u8]) -> Option<Self> {
        if pkt.len() != Self::LEN || pkt[0] != KIND_MOTION_TOTAL {
            return None;
        }
        let u32_at = |i: usize| u32::from_le_bytes(pkt[i..i + 4].try_into().unwrap());
        Some(Self {
            seq: u32_at(4),
            x: u32_at(8) as i32,
            y: u32_at(12) as i32,
        })
    }
}

/// The viewer's side of input datagrams: which events go on the stream
/// and which as datagrams. One per connection.
///
/// - Relative motion is summed and leaves as one datagram before the next
///   event that is not motion, or at `flush`. The datagram carries the
///   running total (`MotionTotal`), repeated twice after motion stops
///   (`repeat`), and a button, key or wheel event on the stream follows a
///   `MotionMark` naming the total it comes after.
/// - A controller's state leaves as a datagram every time; when its
///   buttons changed, the change goes on the stream too, numbered, so a
///   press that both datagrams of a quick tap lost still reaches the host.
///   The datagram also carries the buttons after the three changes before
///   its own.
/// - Everything else goes on the stream as before.
#[derive(Default)]
pub struct InputSplitter {
    pads: [PadOut; MAX_SLOTS as usize],
    motion_seq: u32,
    /// The running total, and the datagram number the last `MotionMark`
    /// named.
    total: (i32, i32),
    marked: u32,
    /// The last total sent, when, and how many times it has been repeated.
    last: Option<(Bytes, Instant, u8)>,
    pending: (i32, i32),
}

#[derive(Default, Clone, Copy)]
struct PadOut {
    seq: u32,
    edges: u16,
    buttons: u32,
    earlier: [u32; EARLIER],
}

impl InputSplitter {
    /// Routes `event`: bytes for the input stream are appended to
    /// `stream`, datagrams handed to `send`.
    pub fn push(&mut self, event: &InputEvent, stream: &mut Vec<u8>, send: &mut impl FnMut(Bytes)) {
        if let InputEvent::PointerRel { dx, dy } = event {
            self.pending.0 += *dx as i32;
            self.pending.1 += *dy as i32;
            return;
        }
        self.flush(send);
        match *event {
            InputEvent::GamepadArrived { slot, .. } => {
                if let Some(p) = self.pads.get_mut(slot as usize) {
                    p.edges = 0;
                    p.buttons = 0;
                    p.earlier = [0; EARLIER];
                }
                event.encode(stream);
            }
            InputEvent::GamepadState { slot, state } if slot < MAX_SLOTS => {
                let p = &mut self.pads[slot as usize];
                if state.buttons != p.buttons {
                    p.edges = p.edges.wrapping_add(1);
                    p.earlier.rotate_right(1);
                    p.earlier[0] = p.buttons;
                    p.buttons = state.buttons;
                    InputEvent::GamepadButtons {
                        slot,
                        edges: p.edges,
                        buttons: state.buttons,
                    }
                    .encode(stream);
                }
                p.seq = p.seq.wrapping_add(1);
                send(
                    GamepadDatagram {
                        slot,
                        edges: p.edges,
                        seq: p.seq,
                        state,
                        earlier: p.earlier,
                    }
                    .encode(),
                );
            }
            InputEvent::Button { .. } | InputEvent::Key { .. } | InputEvent::Wheel { .. } => {
                // The motion before it, so it lands where that took the
                // pointer whatever became of the datagram.
                if self.marked != self.motion_seq {
                    self.marked = self.motion_seq;
                    InputEvent::MotionMark {
                        seq: self.motion_seq,
                        x: self.total.0,
                        y: self.total.1,
                    }
                    .encode(stream);
                }
                event.encode(stream);
            }
            _ => event.encode(stream),
        }
    }

    /// Sends the motion summed so far.
    pub fn flush(&mut self, send: &mut impl FnMut(Bytes)) {
        if self.pending == (0, 0) {
            return;
        }
        self.total = (
            self.total.0.wrapping_add(self.pending.0),
            self.total.1.wrapping_add(self.pending.1),
        );
        self.pending = (0, 0);
        self.motion_seq = self.motion_seq.wrapping_add(1);
        let d = MotionTotal {
            seq: self.motion_seq,
            x: self.total.0,
            y: self.total.1,
        }
        .encode();
        self.last = Some((d.clone(), Instant::now(), 0));
        send(d);
    }

    /// When the last motion total is next due to be sent again, if it is.
    pub fn next_repeat(&self) -> Option<Instant> {
        match &self.last {
            Some((_, at, n)) if *n < MOTION_REPEATS => Some(*at + MOTION_REPEAT * (*n as u32 + 1)),
            _ => None,
        }
    }

    /// Sends the last motion total again if it is due: the host drops it
    /// when it already has it, and takes it when the first was lost.
    pub fn repeat(&mut self, now: Instant, send: &mut impl FnMut(Bytes)) {
        if self.next_repeat().is_some_and(|due| now >= due)
            && let Some((d, _, n)) = &mut self.last
        {
            *n += 1;
            send(d.clone());
        }
    }
}

/// The host's side of motion totals: the datagrams (`MotionTotal`) and
/// the marks on the stream (`InputEvent::MotionMark`) feed one running
/// total, and each yields what of it has not been applied yet. One per
/// connection, starting where the viewer's total does, at zero.
///
/// A datagram or mark older than the newest taken yields nothing: what it
/// carried has been applied already, as part of a later total. So a
/// reordered datagram is dropped, a late one heals nothing that is not
/// already healed, and any one that arrives applies every loss before it.
#[derive(Default, Debug)]
pub struct MotionTotals {
    seq: u32,
    total: (i32, i32),
}

/// The most motion one [`MotionTotals::take`] yields on each axis, in
/// pixels: more than any real movement between two datagrams (it is
/// many screens across), and far less than the 2^31 a total chosen to
/// jump could otherwise claim, which a host would play out as some 65,000
/// pointer movements. At this cap one take is at most three.
pub const MAX_MOTION_TAKE: i32 = 65_536;

impl MotionTotals {
    /// The motion not yet applied up to the total `(x, y)` of datagram
    /// `seq`, if any, at most [`MAX_MOTION_TAKE`] on each axis.
    pub fn take(&mut self, seq: u32, x: i32, y: i32) -> Option<(i32, i32)> {
        if !seq_newer(seq, self.seq) {
            return None;
        }
        let cap = |v: i32| v.clamp(-MAX_MOTION_TAKE, MAX_MOTION_TAKE);
        let d = (
            cap(x.wrapping_sub(self.total.0)),
            cap(y.wrapping_sub(self.total.1)),
        );
        self.seq = seq;
        self.total = (x, y);
        (d != (0, 0)).then_some(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_events() -> Vec<InputEvent> {
        vec![
            InputEvent::PointerAbs { x: 0, y: 65535 },
            InputEvent::PointerRel { dx: -3, dy: 400 },
            InputEvent::Button {
                button: 1,
                down: true,
            },
            InputEvent::Wheel { dx: 0, dy: -120 },
            InputEvent::Key {
                usage: 0x04,
                down: true,
            },
            InputEvent::Text("héllo ✓".into()),
            InputEvent::Key {
                usage: 0xE1,
                down: false,
            },
            InputEvent::GamepadArrived {
                slot: 3,
                kind: GamepadKind::PlayStation,
                caps: 1,
            },
            InputEvent::GamepadState {
                slot: 3,
                state: GamepadState {
                    buttons: 0x0010_0801,
                    left_x: i16::MIN,
                    left_y: i16::MAX,
                    right_x: -1,
                    right_y: 1,
                    left_trigger: 0,
                    right_trigger: u16::MAX,
                },
            },
            InputEvent::GamepadButtons {
                slot: 3,
                edges: 65535,
                buttons: 0x0000_0021,
            },
            InputEvent::GamepadLeft { slot: 3 },
            InputEvent::MotionMark {
                seq: 7,
                x: -70_000,
                y: i32::MAX,
            },
        ]
    }

    #[test]
    fn round_trips_every_event_kind() {
        let events = all_events();
        let mut wire = Vec::new();
        for e in &events {
            e.encode(&mut wire);
        }
        let mut dec = InputDecoder::default();
        dec.push(&wire);
        let mut got = Vec::new();
        while let Some(e) = dec.next_event().unwrap() {
            got.push(e);
        }
        assert_eq!(got, events);
    }

    #[test]
    fn decodes_across_arbitrary_chunk_boundaries() {
        let events = all_events();
        let mut wire = Vec::new();
        for e in &events {
            e.encode(&mut wire);
        }
        let mut dec = InputDecoder::default();
        let mut got = Vec::new();
        for byte in wire {
            dec.push(&[byte]);
            while let Some(e) = dec.next_event().unwrap() {
                got.push(e);
            }
        }
        assert_eq!(got, events);
    }

    /// Motion as running totals (section 6.2): whatever is lost,
    /// reordered or late, the host ends where the viewer's hand did, and
    /// never applies motion twice.
    #[test]
    fn motion_totals_heal_every_loss() {
        let mut out = Vec::new();
        let mut stream = Vec::new();
        let mut splitter = InputSplitter::default();
        let mut sent = (0i64, 0i64);
        // Steps with a click after the tenth: mixed signs, and one larger
        // than an i16 holds.
        for i in 0..20i16 {
            let (dx, dy) = (i * 3 - 17, 5 - i);
            sent.0 += dx as i64;
            sent.1 += dy as i64;
            splitter.push(&InputEvent::PointerRel { dx, dy }, &mut stream, &mut |b| {
                out.push(b)
            });
            if i == 9 {
                splitter.push(
                    &InputEvent::Button {
                        button: 1,
                        down: true,
                    },
                    &mut stream,
                    &mut |b| out.push(b),
                );
            } else {
                splitter.flush(&mut |b| out.push(b));
            }
        }
        splitter.push(
            &InputEvent::PointerRel { dx: 30_000, dy: 0 },
            &mut stream,
            &mut |b| out.push(b),
        );
        splitter.push(
            &InputEvent::PointerRel { dx: 30_000, dy: 0 },
            &mut stream,
            &mut |b| out.push(b),
        );
        sent.0 += 60_000;
        splitter.flush(&mut |b| out.push(b));
        // The last total is repeated twice after motion stops.
        let start = Instant::now();
        let later = start + MOTION_REPEAT * 10;
        splitter.repeat(later, &mut |b| out.push(b));
        splitter.repeat(later, &mut |b| out.push(b));
        splitter.repeat(later, &mut |b| out.push(b));
        let d: Vec<_> = out.iter().map(|b| MotionTotal::parse(b).unwrap()).collect();
        assert_eq!(d.len(), 23, "21 totals and two repeats of the last");
        assert_eq!((d[20], d[20]), (d[21], d[22]));

        // The mark went on the stream before the click.
        let mut dec = InputDecoder::default();
        dec.push(&stream);
        let mark = dec.next_event().unwrap().unwrap();
        assert_eq!(
            mark,
            InputEvent::MotionMark {
                seq: d[9].seq,
                x: d[9].x,
                y: d[9].y
            }
        );
        assert!(matches!(
            dec.next_event().unwrap(),
            Some(InputEvent::Button { .. })
        ));

        let apply = |rx: &mut MotionTotals, t: &MotionTotal, at: &mut (i64, i64)| {
            if let Some((x, y)) = rx.take(t.seq, t.x, t.y) {
                at.0 += x as i64;
                at.1 += y as i64;
            }
        };
        // Lost: two in a row (1, 2), the four before the click (5 to 8),
        // and the click's own datagram (9), which the mark heals before
        // the click; 3 arrives after 4; 12 arrives very late; and the last
        // total is lost and healed by its repeat.
        let mut rx = MotionTotals::default();
        let mut at = (0i64, 0i64);
        apply(&mut rx, &d[0], &mut at);
        apply(&mut rx, &d[4], &mut at);
        apply(&mut rx, &d[3], &mut at);
        let InputEvent::MotionMark { seq, x, y } = mark else {
            unreachable!()
        };
        let before_click = rx.take(seq, x, y);
        assert!(before_click.is_some());
        at.0 += before_click.unwrap().0 as i64;
        at.1 += before_click.unwrap().1 as i64;
        let click_at = at;
        for t in &d[10..12] {
            apply(&mut rx, t, &mut at);
        }
        for t in &d[13..20] {
            apply(&mut rx, t, &mut at);
        }
        apply(&mut rx, &d[12], &mut at);
        apply(&mut rx, &d[21], &mut at);
        apply(&mut rx, &d[22], &mut at);
        apply(&mut rx, &d[20], &mut at);
        // The click landed where the first ten steps took the pointer.
        let first_ten = (0..10i64).fold((0, 0), |(x, y), i| (x + i * 3 - 17, y + 5 - i));
        assert_eq!(click_at, first_ten);
        assert_eq!(at, sent);
    }

    #[test]
    fn motion_totals_wrap() {
        let mut rx = MotionTotals {
            seq: 0,
            total: (i32::MAX - 1, 0),
        };
        // Ten more to the right wraps the total; the step is still ten.
        assert_eq!(rx.take(2, i32::MAX.wrapping_add(9), 0), Some((10, 0)));
        // And the sequence number wraps too.
        let mut rx = MotionTotals {
            seq: u32::MAX,
            total: (0, 0),
        };
        assert_eq!(rx.take(0, 4, -4), Some((4, -4)));
        assert_eq!(rx.take(u32::MAX, 9, 9), None, "older: dropped");
    }

    /// A total chosen to jump (one datagram claiming 2^31 pixels, or a
    /// wrap) yields at most `MAX_MOTION_TAKE` on each axis, and the next
    /// datagram is measured from the total it named.
    #[test]
    fn one_take_yields_at_most_the_cap() {
        let mut rx = MotionTotals::default();
        let cap = MAX_MOTION_TAKE;
        assert_eq!(rx.take(1, i32::MAX, i32::MIN), Some((cap, -cap)));
        assert_eq!(rx.take(2, i32::MIN, i32::MAX), Some((1, -1)));
        assert_eq!(rx.take(3, i32::MIN + 3, i32::MAX - 2), Some((3, -2)));
        assert_eq!(rx.take(4, 0, 0), Some((cap, -cap)));
    }

    #[test]
    fn controller_buttons_go_on_the_stream_and_every_state_as_a_datagram() {
        let mut out = Vec::new();
        let mut stream = Vec::new();
        let mut splitter = InputSplitter::default();
        let held = GamepadState {
            buttons: 1,
            left_x: 300,
            ..GamepadState::default()
        };
        for event in [
            InputEvent::GamepadArrived {
                slot: 1,
                kind: GamepadKind::Xbox,
                caps: 0,
            },
            InputEvent::GamepadState {
                slot: 1,
                state: held,
            },
            InputEvent::GamepadState {
                slot: 1,
                state: held,
            },
            InputEvent::GamepadState {
                slot: 1,
                state: GamepadState::default(),
            },
        ] {
            splitter.push(&event, &mut stream, &mut |b| out.push(b));
        }
        let mut dec = InputDecoder::default();
        dec.push(&stream);
        let mut on_stream = Vec::new();
        while let Some(e) = dec.next_event().unwrap() {
            on_stream.push(e);
        }
        assert_eq!(
            on_stream[1..],
            [
                InputEvent::GamepadButtons {
                    slot: 1,
                    edges: 1,
                    buttons: 1
                },
                InputEvent::GamepadButtons {
                    slot: 1,
                    edges: 2,
                    buttons: 0
                },
            ]
        );
        let d: Vec<_> = out
            .iter()
            .map(|b| GamepadDatagram::parse(b).unwrap())
            .collect();
        assert_eq!(
            d.iter().map(|d| (d.seq, d.edges)).collect::<Vec<_>>(),
            [(1, 1), (2, 1), (3, 2)]
        );
    }

    #[test]
    fn rejects_unknown_types_and_oversized_text() {
        let mut dec = InputDecoder::default();
        dec.push(&[0xEE]);
        assert_eq!(dec.next_event(), Err(InputError::UnknownType(0xEE)));

        let mut dec = InputDecoder::default();
        dec.push(&[T_TEXT, 0xFF, 0xFF]);
        assert_eq!(dec.next_event(), Err(InputError::TextTooLong(0xFFFF)));
    }
}
