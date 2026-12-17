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
use std::collections::VecDeque;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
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
        let Some((event, used)) = decode_event(&self.buf)? else {
            return Ok(None);
        };
        self.buf.drain(..used);
        Ok(Some(event))
    }
}

/// The whole event `b` starts with and its length on the wire, `Ok(None)`
/// when `b` ends before the event does.
fn decode_event(b: &[u8]) -> Result<Option<(InputEvent, usize)>, InputError> {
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
    Ok(Some((event, used)))
}

/// First byte of a pointer motion total datagram, viewer to host.
pub const KIND_MOTION_TOTAL: u8 = 7;
/// First byte of a controller state datagram that carries its recent
/// button changes, viewer to host.
pub const KIND_GAMEPAD_HISTORY: u8 = 8;

/// First byte of a controller's motion and touch datagram, viewer to host.
pub const KIND_GAMEPAD_SENSORS: u8 = 10;

/// First byte of a stream-input repeat datagram, viewer to host: carries
/// the recent tail of the input stream with its byte offset so a lost
/// uplink packet does not cost a round trip for keys, buttons or clicks.
pub const KIND_INPUT_REPEAT: u8 = 12;

/// Most input-stream bytes carried in one [`InputRepeat`] datagram.
pub const MAX_REPEAT_BYTES: usize = 512;

/// First repeat of new input-stream events: spaced past the stream write
/// so QUIC never coalesces both into one UDP packet.
pub const INPUT_REPEAT_FIRST: Duration = Duration::from_millis(3);

/// How long an event stays in the repeated tail, and when the last
/// repeat of a run of events goes: past a short burst of loss, and well
/// before the stream's own retransmission would arrive. An event rides in
/// every repeat sent until it is this old, two at least, so what a moving
/// pointer repeats is a few of its newest positions and never a quarter
/// second of them.
pub const INPUT_REPEAT_SECOND: Duration = Duration::from_millis(12);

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

/// Recent tail of the reliable input stream repeated as a datagram, viewer
/// to host: heals a lost uplink packet for keys, buttons, clicks and wheel
/// events in milliseconds instead of waiting a round trip for QUIC stream
/// retransmission.
///
/// ```text
///  0  u8    kind     12
///  1  u8    flags    zero
///  2  u16   len      bytes of stream tail (1 to 512)
///  4  u64   offset   byte offset of `bytes[0]` in the input stream
/// 12  len   bytes    whole encoded input events starting at `offset`
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputRepeat {
    pub offset: u64,
    pub bytes: Bytes,
}

impl InputRepeat {
    /// Fixed header length before `bytes`.
    pub const HEAD_LEN: usize = 12;

    /// The datagram, ready to send.
    pub fn encode(&self) -> Bytes {
        let len = self.bytes.len().min(MAX_REPEAT_BYTES);
        let mut buf = BytesMut::with_capacity(Self::HEAD_LEN + len);
        buf.put_u8(KIND_INPUT_REPEAT);
        buf.put_u8(0);
        buf.put_u16_le(len as u16);
        buf.put_u64_le(self.offset);
        buf.extend_from_slice(&self.bytes[..len]);
        buf.freeze()
    }

    /// Reads one; anything else, or a malformed one, is `None`.
    pub fn parse(pkt: &[u8]) -> Option<Self> {
        if pkt.len() < Self::HEAD_LEN || pkt[0] != KIND_INPUT_REPEAT {
            return None;
        }
        let len = u16::from_le_bytes([pkt[2], pkt[3]]) as usize;
        if len == 0 || len > MAX_REPEAT_BYTES || pkt.len() != Self::HEAD_LEN + len {
            return None;
        }
        let offset = u64::from_le_bytes(pkt[4..12].try_into().unwrap());
        offset.checked_add(len as u64)?;
        Some(Self {
            offset,
            bytes: Bytes::copy_from_slice(&pkt[Self::HEAD_LEN..]),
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
    /// Bytes written to the input stream so far.
    stream_pos: u64,
    /// The stream's newest bytes, which the repeats carry: they start at
    /// `tail_offset` and end at `stream_pos`.
    tail: Vec<u8>,
    tail_offset: u64,
    /// Each `push` whose bytes are in `tail`, oldest first: how many, and
    /// when. The tail is only ever cut between two of them, so a repeat
    /// starts and ends on whole events.
    tail_events: VecDeque<(usize, Instant)>,
    /// When the next `InputRepeat` goes, whether it is the first after new
    /// bytes (1) or the last of a run (2), and when the newest bytes were
    /// written.
    stream_due: Option<Instant>,
    stream_phase: u8,
    stream_last: Option<Instant>,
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
        self.push_at(event, Instant::now(), stream, send);
    }

    /// Like [`Self::push`], with an explicit clock reading for tests.
    pub fn push_at(
        &mut self,
        event: &InputEvent,
        now: Instant,
        stream: &mut Vec<u8>,
        send: &mut impl FnMut(Bytes),
    ) {
        if let InputEvent::PointerRel { dx, dy } = event {
            self.pending.0 += *dx as i32;
            self.pending.1 += *dy as i32;
            return;
        }
        self.flush(send);
        let before = stream.len();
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
        if stream.len() > before {
            self.note_stream(&stream[before..], now);
        }
    }

    fn note_stream(&mut self, bytes: &[u8], now: Instant) {
        self.stream_pos += bytes.len() as u64;
        if bytes.len() > MAX_REPEAT_BYTES {
            // A large paste stays on the reliable stream alone, and
            // nothing before it can be repeated without it.
            self.tail.clear();
            self.tail_events.clear();
            self.tail_offset = self.stream_pos;
            self.stream_due = None;
            self.stream_phase = 0;
            return;
        }
        // Room for the new bytes: the oldest make way.
        self.trim_tail(|held, _| held + bytes.len() > MAX_REPEAT_BYTES);
        self.tail.extend_from_slice(bytes);
        self.tail_events.push_back((bytes.len(), now));
        self.stream_last = Some(now);
        // An armed first repeat is never pushed back, so a run of events
        // is repeated as it goes rather than once it stops.
        if self.stream_phase != 1 {
            self.stream_phase = 1;
            self.stream_due = Some(now + INPUT_REPEAT_FIRST);
        }
    }

    /// Drops whole pushes from the front of the tail while `gone` says
    /// so, given the bytes still held and when the oldest was written.
    fn trim_tail(&mut self, mut gone: impl FnMut(usize, Instant) -> bool) {
        let mut cut = 0;
        while let Some(&(len, at)) = self.tail_events.front() {
            if !gone(self.tail.len() - cut, at) {
                break;
            }
            self.tail_events.pop_front();
            cut += len;
        }
        self.tail.drain(..cut);
        self.tail_offset += cut as u64;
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

    /// When the next repeat datagram (motion total or stream tail) is due.
    pub fn next_repeat(&self) -> Option<Instant> {
        let motion = match &self.last {
            Some((_, at, n)) if *n < MOTION_REPEATS => Some(*at + MOTION_REPEAT * (*n as u32 + 1)),
            _ => None,
        };
        match (motion, self.stream_due) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Sends any repeat datagram that is due: the last motion total and/or
    /// the recent input-stream tail.
    pub fn repeat(&mut self, now: Instant, send: &mut impl FnMut(Bytes)) {
        let motion_due = match &self.last {
            Some((_, at, n)) if *n < MOTION_REPEATS => now >= *at + MOTION_REPEAT * (*n as u32 + 1),
            _ => false,
        };
        if motion_due && let Some((d, _, n)) = &mut self.last {
            *n += 1;
            send(d.clone());
        }
        if self.stream_due.is_some_and(|due| now >= due) {
            if !self.tail.is_empty() {
                send(
                    InputRepeat {
                        offset: self.tail_offset,
                        bytes: Bytes::copy_from_slice(&self.tail),
                    }
                    .encode(),
                );
            }
            // What has ridden in this one and is old enough rides in no
            // other. The first repeat of an event comes within
            // `INPUT_REPEAT_FIRST` of it, so none leaves after only one.
            self.trim_tail(|_, at| now.saturating_duration_since(at) >= INPUT_REPEAT_SECOND);
            if self.stream_phase == 1 {
                self.stream_phase = 2;
                let base = self.stream_last.unwrap_or(now);
                self.stream_due = Some((base + INPUT_REPEAT_SECOND).max(now + INPUT_REPEAT_FIRST));
            } else {
                self.stream_phase = 0;
                self.stream_due = None;
            }
        }
    }
}

/// The host's side of input repeats: the bytes of the reliable input
/// stream and the [`InputRepeat`] datagrams that carry its tail again
/// feed one reader, by byte offset. Every event comes out once and in the
/// stream's order; whichever path brings its bytes first wins, and the
/// other copy is passed over. One per connection.
///
/// Both come from the same viewer, which may send anything: a repeat that
/// starts past what has been handed out waits for the stream (nothing is
/// ever taken out of order), one that says otherwise than the stream's own
/// bytes or does not parse is dropped whole, and nothing here grows with
/// what is sent: at most one unfinished event is held.
#[derive(Default)]
pub struct InputMerge {
    /// How much of the stream has arrived on the stream itself.
    stream_pos: u64,
    /// How much of it has been handed out as events, by either path.
    delivered: u64,
    /// The stream's bytes from `delivered` on: the start of one event,
    /// never a whole one. Empty while the repeats are ahead of the stream.
    buf: Vec<u8>,
    /// The stream did not parse: the session is over, and nothing more is
    /// taken.
    failed: Option<InputError>,
}

impl InputMerge {
    /// Takes bytes of the reliable input stream, in order, and appends
    /// the events they complete to `out`. An error means the stream is
    /// corrupt and the session must close; it is given again for anything
    /// pushed after it.
    pub fn push_stream(
        &mut self,
        bytes: &[u8],
        out: &mut Vec<InputEvent>,
    ) -> Result<(), InputError> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        // What a repeat has delivered already is passed over.
        let ahead = self.delivered.saturating_sub(self.stream_pos);
        let skip = ahead.min(bytes.len() as u64) as usize;
        self.stream_pos = self.stream_pos.saturating_add(bytes.len() as u64);
        self.buf.extend_from_slice(&bytes[skip..]);
        let mut used = 0;
        let read = loop {
            match decode_event(&self.buf[used..]) {
                Ok(Some((event, len))) => {
                    used += len;
                    out.push(event);
                }
                Ok(None) => break Ok(()),
                Err(e) => break Err(e),
            }
        };
        self.delivered = self.delivered.saturating_add(used as u64);
        if let Err(e) = read {
            self.failed = Some(e);
            self.buf = Vec::new();
            return read;
        }
        self.buf.drain(..used);
        read
    }

    /// Takes an [`InputRepeat`] datagram, in whatever order it came, and
    /// appends to `out` the events it brings ahead of the stream. A
    /// repeat of what was handed out already, one that starts past it
    /// (a gap: the stream will fill it), and one that is wrong in any way
    /// are dropped whole.
    pub fn push_repeat(&mut self, repeat: &InputRepeat, out: &mut Vec<InputEvent>) {
        if self.failed.is_some() {
            return;
        }
        // The repeat's bytes from the next one to hand out, if it holds it.
        let Some(fresh) = self
            .delivered
            .checked_sub(repeat.offset)
            .and_then(|from| usize::try_from(from).ok())
            .and_then(|from| repeat.bytes.get(from..))
        else {
            return;
        };
        // The stream has brought the start of the next event: a repeat
        // that begins otherwise is not of this stream.
        let held = self.buf.len().min(fresh.len());
        if self.buf[..held] != fresh[..held] {
            return;
        }
        let first = out.len();
        let mut used = 0;
        loop {
            match decode_event(&fresh[used..]) {
                Ok(Some((event, len))) => {
                    used += len;
                    out.push(event);
                }
                Ok(None) => break,
                Err(_) => {
                    out.truncate(first);
                    return;
                }
            }
        }
        // Nothing whole, or no more than the stream holds already (which
        // is less than one event, so a whole one that starts as it does
        // is longer): nothing new.
        let next = self.delivered.checked_add(used as u64);
        let Some(next) = next.filter(|_| used > self.buf.len()) else {
            out.truncate(first);
            return;
        };
        self.buf.clear();
        self.delivered = next;
    }

    /// How many bytes of the input stream have been handed out as events.
    pub fn delivered(&self) -> u64 {
        self.delivered
    }

    /// Bytes of an unfinished event held for the stream to complete: less
    /// than the longest event, whatever was sent.
    pub fn held(&self) -> usize {
        self.buf.len()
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
        let d: Vec<_> = out.iter().filter_map(|b| MotionTotal::parse(b)).collect();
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

    #[test]
    fn input_repeat_round_trips_and_rejects_malformed() {
        let mut wire = Vec::new();
        InputEvent::Button {
            button: 1,
            down: true,
        }
        .encode(&mut wire);
        let rep = InputRepeat {
            offset: 42,
            bytes: Bytes::from(wire),
        };
        let pkt = rep.encode();
        assert_eq!(InputRepeat::parse(&pkt), Some(rep));
        // Wrong length, zero length, and wrong kind are ignored.
        assert_eq!(InputRepeat::parse(&pkt[..pkt.len() - 1]), None);
        assert_eq!(
            InputRepeat::parse(&[KIND_INPUT_REPEAT, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            None
        );
        let mut wrong_kind = pkt.to_vec();
        wrong_kind[0] = KIND_MOTION_TOTAL;
        assert_eq!(InputRepeat::parse(&wrong_kind), None);
    }

    /// InputRepeat heals a lost stream packet in order without duplicating
    /// events when the stream catches up, including mid-event stream splits
    /// and corrupt/gapped datagrams.
    #[test]
    fn input_merge_heals_loss_and_deduplicates() {
        let t0 = Instant::now();
        let mut splitter = InputSplitter::default();
        let mut stream = Vec::new();
        let mut repeats = Vec::new();

        let evs = [
            InputEvent::PointerAbs { x: 1000, y: 2000 },
            InputEvent::Button {
                button: 1,
                down: true,
            },
            InputEvent::Button {
                button: 1,
                down: false,
            },
            InputEvent::Key {
                usage: 0x04,
                down: true,
            },
        ];
        // First two events at t0, next two 5 ms later.
        splitter.push_at(&evs[0], t0, &mut stream, &mut |_| {});
        let cut1 = stream.len();
        splitter.push_at(&evs[1], t0, &mut stream, &mut |_| {});
        let cut2 = stream.len();
        splitter.repeat(t0 + INPUT_REPEAT_FIRST, &mut |b| repeats.push(b));
        splitter.push_at(
            &evs[2],
            t0 + Duration::from_millis(5),
            &mut stream,
            &mut |_| {},
        );
        splitter.push_at(
            &evs[3],
            t0 + Duration::from_millis(5),
            &mut stream,
            &mut |_| {},
        );
        splitter.repeat(t0 + Duration::from_millis(8), &mut |b| repeats.push(b));
        assert_eq!(repeats.len(), 2);
        let r1 = InputRepeat::parse(&repeats[0]).unwrap();
        let r2 = InputRepeat::parse(&repeats[1]).unwrap();

        // Host gets only the first 2 bytes of event 0 on the stream (partial),
        // then r2 (which covers all 4 events!), then a corrupt datagram, then
        // a gapped datagram, then r1 (duplicate), then the rest of the stream.
        let mut merge = InputMerge::default();
        let mut got = Vec::new();
        merge.push_stream(&stream[..2], &mut got).unwrap();
        assert!(got.is_empty());

        // Corrupt datagram is ignored without poisoning merge.
        merge.push_repeat(
            &InputRepeat {
                offset: 0,
                bytes: Bytes::from_static(&[0xEE, 0x00, 0x00]),
            },
            &mut got,
        );
        assert!(got.is_empty());

        // Gapped datagram ahead of delivered is ignored (never reorders).
        merge.push_repeat(
            &InputRepeat {
                offset: cut2 as u64,
                bytes: Bytes::copy_from_slice(&stream[cut2..]),
            },
            &mut got,
        );
        assert!(got.is_empty());

        // r2 delivers all four events at once, cleanly superseding the 2
        // partial bytes already buffered from the stream.
        merge.push_repeat(&r2, &mut got);
        assert_eq!(got, evs);

        // Late r1 is a complete duplicate: yields nothing.
        merge.push_repeat(&r1, &mut got);
        assert_eq!(got.len(), evs.len());

        // Stream finally catches up in arbitrary chunks, plus a 5th event.
        let fifth = InputEvent::Key {
            usage: 0x04,
            down: false,
        };
        let cut3 = stream.len();
        splitter.push_at(
            &fifth,
            t0 + Duration::from_millis(20),
            &mut stream,
            &mut |_| {},
        );
        merge.push_stream(&stream[2..cut1], &mut got).unwrap();
        merge
            .push_stream(&stream[cut1..cut3 + 1], &mut got)
            .unwrap();
        merge.push_stream(&stream[cut3 + 1..], &mut got).unwrap();
        assert_eq!(got.len(), 5);
        assert_eq!(got[4], fifth);
    }

    /// Large Text pastes exceed MAX_REPEAT_BYTES and stay stream-only without
    /// breaking offsets for later events.
    #[test]
    fn large_text_resets_tail_and_preserves_offsets() {
        let t0 = Instant::now();
        let mut splitter = InputSplitter::default();
        let mut stream = Vec::new();
        let mut repeats = Vec::new();

        let big = InputEvent::Text("a".repeat(MAX_REPEAT_BYTES + 10));
        let key = InputEvent::Key {
            usage: 0x28,
            down: true,
        };
        splitter.push_at(&big, t0, &mut stream, &mut |_| {});
        assert!(splitter.next_repeat().is_none());
        let after_big = stream.len() as u64;

        splitter.push_at(
            &key,
            t0 + Duration::from_millis(1),
            &mut stream,
            &mut |_| {},
        );
        splitter.repeat(
            t0 + Duration::from_millis(1) + INPUT_REPEAT_FIRST,
            &mut |b| repeats.push(b),
        );
        assert_eq!(repeats.len(), 1);
        let r = InputRepeat::parse(&repeats[0]).unwrap();
        assert_eq!(r.offset, after_big);

        let mut merge = InputMerge::default();
        let mut got = Vec::new();
        merge
            .push_stream(&stream[..after_big as usize], &mut got)
            .unwrap();
        merge.push_repeat(&r, &mut got);
        merge
            .push_stream(&stream[after_big as usize..], &mut got)
            .unwrap();
        assert_eq!(got, vec![big, key]);
    }

    /// What a viewer may send beside the stream that is not its tail: a
    /// repeat that says otherwise than the stream's own bytes, one whose
    /// offset wraps, one from far ahead, and anything after the stream
    /// went wrong. None is taken, none panics, and the stream reads on.
    #[test]
    fn a_repeat_that_is_not_the_streams_tail_is_dropped() {
        const BUTTON: [u8; 3] = [T_BUTTON, 1, 1];
        // A reader passes over the flags (section 6.2: "Zero. Ignored").
        let mut flagged = InputRepeat {
            offset: 0,
            bytes: Bytes::from_static(&BUTTON),
        }
        .encode()
        .to_vec();
        flagged[1] = 0x80;
        assert_eq!(InputRepeat::parse(&flagged).map(|r| r.offset), Some(0));
        // An offset whose end does not fit is no datagram at all.
        let wrapping = InputRepeat {
            offset: u64::MAX,
            bytes: Bytes::from_static(&BUTTON),
        };
        assert_eq!(InputRepeat::parse(&wrapping.encode()), None);

        // The stream has brought 4 of the 6 bytes of a text event.
        let text = InputEvent::Text("hi!".into());
        let mut stream = Vec::new();
        text.encode(&mut stream);
        let mut merge = InputMerge::default();
        let mut got = Vec::new();
        merge.push_stream(&stream[..4], &mut got).unwrap();
        for forged in [
            // Another event where the stream's own has begun.
            InputRepeat {
                offset: 0,
                bytes: Bytes::from_static(&BUTTON),
            },
            // The same start, and then bytes that are no event.
            InputRepeat {
                offset: 0,
                bytes: Bytes::from([&stream[..], &[0xEE][..]].concat()),
            },
            // Built by hand, past what `parse` lets through.
            wrapping,
            InputRepeat {
                offset: u64::MAX - 2,
                bytes: Bytes::from_static(&BUTTON),
            },
            // A gap: it would be out of order.
            InputRepeat {
                offset: 6,
                bytes: Bytes::from_static(&BUTTON),
            },
        ] {
            merge.push_repeat(&forged, &mut got);
            assert!(got.is_empty(), "{forged:?} was taken");
            assert_eq!((merge.delivered(), merge.held()), (0, 4));
        }
        merge.push_stream(&stream[4..], &mut got).unwrap();
        assert_eq!(got, [text]);

        // A stream that does not parse ends it all: the error is given
        // again, nothing is kept of what follows, no repeat is taken.
        let bad = merge.push_stream(&[0xEE, 1, 2], &mut got);
        assert_eq!(bad, Err(InputError::UnknownType(0xEE)));
        assert_eq!(merge.push_stream(&[0; 4096], &mut got), bad);
        merge.push_repeat(
            &InputRepeat {
                offset: 6,
                bytes: Bytes::from_static(&BUTTON),
            },
            &mut got,
        );
        assert_eq!((got.len(), merge.held()), (1, 0));
    }

    /// The same numbers every run.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, below: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % below
        }
    }

    /// Whatever the network does to the stream's pieces and to the
    /// repeats (cut anywhere, lost, late, early, twice), the host hands
    /// out every event the viewer made, once, in the viewer's order.
    #[test]
    fn the_merge_hands_out_every_event_once_and_in_order() {
        for seed in 1..=400u64 {
            let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            // The viewer: a run of events through the real splitter, on a
            // clock of the test's own. Each repeat is kept with how much
            // of the stream had been written when it left.
            let mut splitter = InputSplitter::default();
            let mut stream = Vec::new();
            let mut repeats: Vec<(usize, Bytes)> = Vec::new();
            let mut now = Instant::now();
            for n in 0..1 + dice.roll(80) {
                now += Duration::from_micros(dice.roll(9_000));
                while let Some(at) = splitter.next_repeat().filter(|at| *at <= now) {
                    let written = stream.len();
                    splitter.repeat(at, &mut |d| {
                        if d[0] == KIND_INPUT_REPEAT {
                            repeats.push((written, d));
                        }
                    });
                }
                let event = match dice.roll(9) {
                    0 | 1 => InputEvent::PointerAbs {
                        x: n as u16,
                        y: seed as u16,
                    },
                    2 => InputEvent::PointerRel { dx: 3, dy: -1 },
                    3 => InputEvent::Button {
                        button: 1,
                        down: n % 2 == 0,
                    },
                    4 => InputEvent::Key {
                        usage: 4 + n as u16,
                        down: true,
                    },
                    5 => InputEvent::Wheel { dx: 0, dy: -120 },
                    6 => InputEvent::GamepadState {
                        slot: 0,
                        state: GamepadState {
                            buttons: n as u32,
                            ..Default::default()
                        },
                    },
                    // Now and then a paste too large to repeat.
                    7 => InputEvent::Text("é".repeat(1 + dice.roll(300) as usize)),
                    _ => InputEvent::MotionMark {
                        seq: n as u32,
                        x: 1,
                        y: 2,
                    },
                };
                splitter.push_at(&event, now, &mut stream, &mut |_| {});
            }
            let mut reader = InputDecoder::default();
            reader.push(&stream);
            let mut made = Vec::new();
            while let Some(event) = reader.next_event().unwrap() {
                made.push(event);
            }

            // The network: the stream in order, in pieces of any size;
            // each repeat lost, or arriving near where it left, far from
            // it, or twice.
            let mut arrivals: Vec<(usize, Option<Bytes>, &[u8])> = Vec::new();
            let mut at = 0;
            while at < stream.len() {
                let len = (1 + dice.roll(40) as usize).min(stream.len() - at);
                arrivals.push((2 * at + 1, None, &stream[at..at + len]));
                at += len;
            }
            for (written, repeat) in &repeats {
                for _ in 0..dice.roll(3) {
                    let when = match dice.roll(3) {
                        0 => dice.roll(2 * stream.len() as u64 + 2) as usize,
                        _ => (2 * written + dice.roll(120) as usize).saturating_sub(100),
                    };
                    arrivals.push((when, Some(repeat.clone()), &[]));
                }
            }
            arrivals.sort_by_key(|a| a.0);

            let mut merge = InputMerge::default();
            let mut got = Vec::new();
            for (_, repeat, piece) in &arrivals {
                match repeat {
                    Some(d) => merge.push_repeat(&InputRepeat::parse(d).unwrap(), &mut got),
                    None => merge.push_stream(piece, &mut got).unwrap(),
                }
                assert!(merge.held() < 3 + MAX_TEXT);
            }
            assert_eq!(got, made, "seed {seed}");
            assert_eq!(merge.delivered(), stream.len() as u64);
        }
    }

    /// What repeating costs a moving pointer, which writes a position a
    /// millisecond: a few times its stream's own bytes, not the 25 times
    /// that repeating a quarter second of positions each time did.
    #[test]
    fn a_moving_pointer_repeats_only_its_newest_positions() {
        let mut splitter = InputSplitter::default();
        let start = Instant::now();
        let (mut stream, mut repeated) = (Vec::new(), 0);
        for ms in 0..1000u64 {
            let now = start + Duration::from_millis(ms);
            while let Some(at) = splitter.next_repeat().filter(|at| *at <= now) {
                splitter.repeat(at, &mut |d| repeated += d.len());
            }
            let at = InputEvent::PointerAbs { x: ms as u16, y: 0 };
            splitter.push_at(&at, now, &mut stream, &mut |_| {});
        }
        assert_eq!(stream.len(), 5000);
        assert!(repeated < 6 * stream.len(), "{repeated} bytes of repeats");
    }
}
