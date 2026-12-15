//! Where the computer's pointer is, told to a viewer that is not the one
//! moving it: another device moved it, or someone at the computer did, or
//! a program put it somewhere. A viewer draws its own pointer where its
//! own mouse or finger is, with no network delay; these datagrams are for
//! everyone else, so a device that is only watching sees the pointer too.
//!
//! Pointer datagram, host to viewer:
//!
//! ```text
//!  0  u8   kind            9 = pointer position
//!  1  u8   flags           bit 0: the pointer is in the picture and shown
//!  2  u16  seq             counts up by one per datagram, wraps; a viewer
//!                          drops one that is not newer than the last it took
//!  4  u16  x               0 at the picture's left edge to 65535 at its right
//!  6  u16  y               0 at its top edge to 65535 at its bottom
//! ```
//!
//! Positions travel as fractions of the picture, as a viewer's own pointer
//! events do (`crate::input`), so they hold at any scale. A datagram with
//! bit 0 clear says the pointer is not to be drawn: it left the monitor
//! the picture shows, or a program hid it.

use bytes::{BufMut, Bytes, BytesMut};

/// The first byte of a pointer datagram.
pub const KIND_POINTER: u8 = 9;
const LEN: usize = 8;
const FLAG_SHOWN: u8 = 1;

/// Where the host's pointer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerAt {
    pub seq: u16,
    /// In the picture and to be drawn.
    pub shown: bool,
    pub x: u16,
    pub y: u16,
}

impl PointerAt {
    /// The datagram, ready to send.
    pub fn encode(&self) -> Bytes {
        let mut buf = BytesMut::with_capacity(LEN);
        buf.put_u8(KIND_POINTER);
        buf.put_u8(if self.shown { FLAG_SHOWN } else { 0 });
        buf.put_u16_le(self.seq);
        buf.put_u16_le(self.x);
        buf.put_u16_le(self.y);
        buf.freeze()
    }

    /// Reads a pointer datagram; anything else is `None`.
    pub fn parse(pkt: &[u8]) -> Option<Self> {
        if pkt.len() != LEN || pkt[0] != KIND_POINTER {
            return None;
        }
        let u16_at = |i: usize| u16::from_le_bytes([pkt[i], pkt[i + 1]]);
        Some(Self {
            shown: pkt[1] & FLAG_SHOWN != 0,
            seq: u16_at(2),
            x: u16_at(4),
            y: u16_at(6),
        })
    }

    /// Whether this datagram is newer than the one numbered `last`,
    /// allowing the counter to wrap.
    pub fn newer_than(&self, last: u16) -> bool {
        let ahead = self.seq.wrapping_sub(last);
        ahead != 0 && ahead < u16::MAX / 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_survives_the_wire_and_nothing_else_parses() {
        let at = PointerAt {
            seq: 65535,
            shown: true,
            x: 32768,
            y: 1,
        };
        assert_eq!(PointerAt::parse(&at.encode()), Some(at));
        let mut long = at.encode().to_vec();
        long.push(0);
        assert_eq!(PointerAt::parse(&long), None);
        assert_eq!(PointerAt::parse(&[1, 0, 0, 0, 0, 0, 0, 0]), None);
    }

    #[test]
    fn a_late_datagram_is_not_newer_across_the_wrap() {
        let at = |seq| PointerAt {
            seq,
            shown: true,
            x: 0,
            y: 0,
        };
        assert!(at(1).newer_than(0));
        assert!(at(0).newer_than(65535));
        assert!(!at(65535).newer_than(0));
        assert!(!at(7).newer_than(7));
    }
}
