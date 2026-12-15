//! Audio packets: what the host's speakers play, as Opus frames in QUIC
//! datagrams. One datagram carries one frame, and also the frame before
//! it, so a single lost datagram costs nothing: there are no resends for
//! audio, which would arrive too late to play. What two losses in a row
//! leave missing, the viewer fills from Opus's own forward error
//! correction where the encoder produced it, and otherwise with Opus's
//! loss concealment.
//!
//! Audio datagram, host to viewer:
//!
//! ```text
//!  0  u8   kind            3 = audio
//!  1  u8   flags           zero
//!  2  u16  frame_samples   samples per channel in every frame (240 is
//!                          5 ms at 48 kHz, the host's default)
//!  4  u32  seq             the frame's number, one more for each frame;
//!                          wraps
//!  8  u64  capture_us      host clock when the first sample this frame
//!                          decodes to was captured (the encoder's
//!                          lookahead before its input began), Unix
//!                          micros: the clock video frames are stamped
//!                          with, so the viewer can line the two up
//! 16  u16  len             bytes in the frame's Opus packet
//! 18  u16  prev_len        bytes in the previous frame's Opus packet
//!                          (frame `seq - 1`); 0 when it is not carried
//! 20  len bytes            the frame
//! ..  prev_len bytes       the previous frame
//! ```
//!
//! The stream is always Opus, 48 kHz, stereo. The previous frame's capture
//! time is `capture_us` less one frame.
//!
//! **The other way, a viewer's microphone.** The same datagram, viewer to
//! host, once the host answered `Control::Microphone` with `on`. Its
//! `capture_us` is the viewer's clock, and its frames are mono Opus of
//! `MIC_FRAME_SAMPLES`, which a stereo decoder plays to both channels.

use bytes::{BufMut, Bytes, BytesMut};

/// The first byte of a sound datagram.
pub const KIND_AUDIO: u8 = 3;
/// Bytes before a sound datagram's Opus packets.
pub const HEADER_LEN: usize = 20;

/// The stream's sample rate, in samples per second per channel.
pub const SAMPLE_RATE: u32 = 48_000;
/// Interleaved channels: left, right.
pub const CHANNELS: usize = 2;

/// Opus bitrate unless the host is told otherwise, in kilobits per second.
/// Frames as short as the host's 5 ms cost Opus more bits for the same
/// sound than its usual 20: at 128 kb/s it folded everything above 17 kHz
/// to mono and coded the top bands at about their own level of noise, and
/// at 192 both channels reach 20 kHz with that noise 11 dB down
/// (docs/performance.md, "Sound").
pub const DEFAULT_BITRATE_KBPS: u32 = 192;

/// Samples per channel in a microphone frame: 10 ms at 48 kHz.
pub const MIC_FRAME_SAMPLES: usize = 480;
/// The Opus bitrate of a microphone, in kilobits per second: speech.
pub const MIC_BITRATE_KBPS: u32 = 48;

/// One audio datagram, borrowing the bytes it was parsed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioPacket<'a> {
    pub frame_samples: u16,
    pub seq: u32,
    pub capture_us: u64,
    /// The frame's Opus packet.
    pub frame: &'a [u8],
    /// The previous frame's Opus packet, when carried.
    pub prev: Option<&'a [u8]>,
}

impl<'a> AudioPacket<'a> {
    /// Writes the datagram into `buf` and returns it.
    pub fn encode(&self, buf: &mut BytesMut) -> Bytes {
        let prev = self.prev.unwrap_or_default();
        buf.reserve(HEADER_LEN + self.frame.len() + prev.len());
        buf.put_u8(KIND_AUDIO);
        buf.put_u8(0);
        buf.put_u16_le(self.frame_samples);
        buf.put_u32_le(self.seq);
        buf.put_u64_le(self.capture_us);
        buf.put_u16_le(self.frame.len() as u16);
        buf.put_u16_le(prev.len() as u16);
        buf.put_slice(self.frame);
        buf.put_slice(prev);
        buf.split().freeze()
    }

    /// Reads an audio datagram. `None` for anything else, or one whose
    /// lengths do not add up.
    pub fn parse(pkt: &'a [u8]) -> Option<Self> {
        if pkt.len() < HEADER_LEN || pkt[0] != KIND_AUDIO {
            return None;
        }
        let u16_at = |at: usize| u16::from_le_bytes([pkt[at], pkt[at + 1]]);
        let frame_samples = u16_at(2);
        let seq = u32::from_le_bytes(pkt[4..8].try_into().ok()?);
        let capture_us = u64::from_le_bytes(pkt[8..16].try_into().ok()?);
        let len = u16_at(16) as usize;
        let prev_len = u16_at(18) as usize;
        if frame_samples == 0 || len == 0 || pkt.len() != HEADER_LEN + len + prev_len {
            return None;
        }
        let frame = &pkt[HEADER_LEN..HEADER_LEN + len];
        let prev = (prev_len > 0).then(|| &pkt[HEADER_LEN + len..]);
        Some(Self {
            frame_samples,
            seq,
            capture_us,
            frame,
            prev,
        })
    }
}

/// The host's answer about sound, in its `Welcome` to a viewer that asked.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioState {
    /// Audio datagrams follow, as described above.
    On,
    /// The host has no sound to send, and says why, in words for the user.
    Off(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_audio_packet_round_trips() {
        let mut buf = BytesMut::new();
        let sent = AudioPacket {
            frame_samples: 480,
            seq: u32::MAX,
            capture_us: 1_763_456_789_012_345,
            frame: &[1, 2, 3, 4, 5],
            prev: Some(&[9, 8, 7]),
        };
        let wire = sent.encode(&mut buf);
        assert_eq!(wire.len(), HEADER_LEN + 8);
        assert_eq!(AudioPacket::parse(&wire), Some(sent));

        let alone = AudioPacket { prev: None, ..sent };
        let wire = alone.encode(&mut buf);
        assert_eq!(AudioPacket::parse(&wire), Some(alone));

        // Lengths that do not match the datagram, and other kinds, are
        // not audio.
        assert_eq!(AudioPacket::parse(&wire[..wire.len() - 1]), None);
        let mut video = wire.to_vec();
        video[0] = crate::video::KIND_VIDEO;
        assert_eq!(AudioPacket::parse(&video), None);
    }
}
