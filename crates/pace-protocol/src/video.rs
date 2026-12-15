//! Video packets. One encoded frame is cut into fragments that each fit a
//! QUIC datagram, followed by Reed-Solomon parity fragments; the viewer
//! reassembles them, rebuilds what parity can cover, and asks the host to
//! resend the rest. The header is fixed-size and self-describing so the
//! same packets could ride bare UDP later.
//!
//! Video datagram, host to viewer:
//!
//! ```text
//!  0  u8   kind            1 = video
//!  1  u8   flags           bit 0: keyframe; bit 1: the picture is
//!                          smaller than its full size, for the network;
//!                          bits 2-3: codec (0 H.264, 1 HEVC, 2 AV1);
//!                          bit 4: 4:4:4 (else 4:2:0); bit 5: a recovery
//!                          frame (`recovers_from`)
//!  2  u16  stream          which of the host's encodes of the screen: 0 the
//!                          main one, 1 a second, smaller one made for
//!                          slower devices (`STREAM_LOW`)
//!  4  u32  frame           frame number, wraps
//!  8  u16  index           fragment index: below `count` a piece of the
//!                          frame, from `count` on a parity fragment
//! 10  u16  count           data fragments in this frame (k)
//! 12  u32  frame_len       bytes in the whole frame
//! 16  u64  capture_us      host clock when capture began, Unix micros
//! 24  u32  host_us         micros the host spent before sending the frame
//! 28  u16  chunk           payload bytes in every data fragment but the
//!                          last, and in every parity fragment
//! 30  u16  parity          parity fragments after the data (m); any `count`
//!                          of the `count + parity` fragments rebuild the frame
//! 32  u32  recovers_from   with flag bit 5 (a recovery frame): the first of
//!                          the frames before this one that neither it nor
//!                          any later frame refers to; else zero
//! ```
//!
//! Parity is Reed-Solomon over GF(2^16) (`reed-solomon-simd`, the Leopard
//! construction). The data fragments are its original shards, the last one
//! padded with zeros to `chunk` bytes, so `chunk` is even whenever `parity`
//! is not zero.
//!
//! **Streams.** A host may encode the screen twice, the second time
//! smaller for devices on slower links or with fewer decoders, and move a
//! viewer from one encode to the other as its link changes. Each encode is
//! a stream with frame numbers of its own. A viewer follows one stream at
//! a time: a datagram of another stream, captured later than every frame
//! it has seen of the one it follows, means the host moved it, and the
//! frames of the stream it left are no longer its own. The host moves a
//! viewer at a keyframe, which starts the new stream's chain.
//!
//! **Recovery.** A frame that cannot be had in time costs the frames after
//! it, which refer to it. A viewer that gives up on one says from which
//! frame on it has nothing, in a recovery request it repeats until it is
//! answered. The host answers with a *recovery frame*: one that refers
//! only to frames before that one, flagged so with the first frame it
//! lets a viewer skip (`recovers_from`), or with a keyframe when its
//! encoder cannot. Neither the recovery frame nor any frame after it
//! refers to a skipped frame, so the viewer decodes on from it with the
//! pictures it has, and the picture stays as sharp as the stream was.
//!
//! A viewer that lost several frames whole (an outage) asks once at its
//! first resend round as well, flagged *resending*: the host answers that
//! only with a recovery frame, and only if it can, while the resends go
//! on. One recovery frame costs less than sending again every frame of
//! an outage over a link that is catching up.
//!
//! Resend request, viewer to host:
//!
//! ```text
//!  0  u8   kind            2 = resend request
//!  1  u8   flags           zero
//!  2  u16  stream
//!  4  u32  frame
//!  8  u16  n               fragment indices that follow; 0 asks for every
//!                          data fragment of the frame
//! 10  u16  index × n
//! ```
//!
//! Recovery request, viewer to host:
//!
//! ```text
//!  0  u8   kind            11 = recovery request
//!  1  u8   flags           bit 0: resending: the viewer still asks for
//!                          the frames again, so the host answers only
//!                          with a recovery frame, never a keyframe
//!  2  u16  stream
//!  4  u32  from            the first frame the viewer has nothing of: it
//!                          decoded every frame it needs before this one
//! ```

use crate::{
    control::{Chroma, Codec, Format},
    time::{Duration, Instant},
};
use bytes::{BufMut, Bytes, BytesMut};
use reed_solomon_simd::{ReedSolomonDecoder, ReedSolomonEncoder};
use std::collections::VecDeque;

mod receive;
mod send;

pub use receive::*;
pub use send::*;

/// Bytes before a video datagram's payload.
pub const HEADER_LEN: usize = 36;
/// The stream every viewer of a host starts on: its main encode.
pub const STREAM_MAIN: u16 = 0;
/// A host's second, smaller encode of the same screen, for the devices
/// that cannot keep up with the main one.
pub const STREAM_LOW: u16 = 1;
/// The first byte of a video datagram.
pub const KIND_VIDEO: u8 = 1;
/// The first byte of a resend request.
pub const KIND_RESEND: u8 = 2;
/// The first byte of a recovery request.
pub const KIND_RECOVER: u8 = 11;
const FLAG_KEYFRAME: u8 = 1;
const FLAG_REDUCED: u8 = 2;
const CODEC_SHIFT: u8 = 2;
const CODEC_MASK: u8 = 3;
const FLAG_444: u8 = 16;
const FLAG_RECOVERY: u8 = 32;

/// The bits of `flags` that say a frame's format.
fn format_bits(format: Format) -> u8 {
    let codec = match format.codec {
        Codec::H264 => 0,
        Codec::Hevc => 1,
        Codec::Av1 => 2,
    };
    (codec << CODEC_SHIFT)
        | match format.chroma {
            Chroma::Yuv420 => 0,
            Chroma::Yuv444 => FLAG_444,
        }
}

/// A frame's format from `flags`, `None` for a codec number nothing sends.
fn format_of(flags: u8) -> Option<Format> {
    let codec = match (flags >> CODEC_SHIFT) & CODEC_MASK {
        0 => Codec::H264,
        1 => Codec::Hevc,
        2 => Codec::Av1,
        _ => return None,
    };
    let chroma = if flags & FLAG_444 != 0 {
        Chroma::Yuv444
    } else {
        Chroma::Yuv420
    };
    Some(Format::new(codec, chroma))
}

/// Largest encoded frame the viewer will assemble.
pub const MAX_FRAME: usize = 16 << 20;

/// The longest side of a picture a viewer decodes, in pixels: the largest
/// texture Direct3D 11 hardware must support, and past any display.
pub const MAX_PICTURE_SIDE: u32 = 16_384;
/// The most pixels in a picture a viewer decodes: two 8K screens side by
/// side. A host's stream names its own size, so this is what stops a
/// computer from making a viewer's GPU allocate whatever it says.
pub const MAX_PICTURE_PIXELS: u64 = 1 << 26;

/// Whether a viewer takes a picture of this size.
pub fn picture_allowed(width: u32, height: u32) -> bool {
    (1..=MAX_PICTURE_SIDE).contains(&width)
        && (1..=MAX_PICTURE_SIDE).contains(&height)
        && width as u64 * height as u64 <= MAX_PICTURE_PIXELS
}

/// Parity added to each frame unless the host is told otherwise, as a
/// percentage of its data fragments. Covers isolated losses up to a few
/// percent with no round trip; heavier loss falls through to resends.
pub const DEFAULT_FEC_PERCENT: u8 = 15;

/// What a frame's datagrams say about it besides its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameMeta {
    /// Which of the host's encodes this frame is of ([`STREAM_MAIN`],
    /// [`STREAM_LOW`]). Frame numbers count within a stream.
    pub stream: u16,
    pub frame: u32,
    pub keyframe: bool,
    /// The host made this picture smaller than its full size because the
    /// network is slow: a viewer shows it scaled up to where the full-size
    /// picture would be, rather than following its size.
    pub reduced: bool,
    /// The codec and chroma this frame is coded in. It may change from one
    /// keyframe to the next within a session: a viewer takes the format
    /// from here and never decodes a frame of a new format that is not a
    /// keyframe.
    pub format: Format,
    pub capture_us: u64,
    pub host_us: u32,
    /// A recovery frame: the first of the frames before it that neither it
    /// nor any later frame refers to. A viewer that has nothing from that
    /// frame on, and every frame it needs before it, decodes on from here.
    /// `None` for every other frame, keyframes included.
    pub recovers_from: Option<u32>,
}

/// Parity fragments for a frame of `count` data fragments: `percent` of
/// them rounded up, and never fewer than one unless `percent` is zero, so a
/// frame of a single fragment travels twice.
pub fn parity_count(count: usize, percent: u8) -> usize {
    if percent == 0 || count == 0 {
        return 0;
    }
    let parity = (count * percent as usize)
        .div_ceil(100)
        .max(1)
        .min(u16::MAX as usize - count.min(u16::MAX as usize));
    if parity > 0 && ReedSolomonEncoder::supports(count, parity) {
        parity
    } else {
        0
    }
}

struct Header {
    meta: FrameMeta,
    index: usize,
    count: usize,
    parity: usize,
    frame_len: usize,
    chunk: usize,
}

/// Reads and checks a video datagram's header. Every fragment but the last
/// data fragment is exactly `chunk` bytes, the data fragments together are
/// exactly the frame, and there is no more parity than data (the host never
/// adds more than 100 percent) in a shape the decoder supports. A frame is
/// a keyframe or a recovery frame, never both, and a recovery frame skips
/// only frames before it.
fn parse(pkt: &[u8]) -> Option<(Header, &[u8])> {
    if pkt.len() < HEADER_LEN || pkt[0] != KIND_VIDEO {
        return None;
    }
    let u16_at = |i: usize| u16::from_le_bytes([pkt[i], pkt[i + 1]]) as usize;
    let u32_at = |i: usize| u32::from_le_bytes(pkt[i..i + 4].try_into().unwrap());
    let frame = u32_at(4);
    let recovers_from = (pkt[1] & FLAG_RECOVERY != 0).then(|| u32_at(32));
    if recovers_from.is_some_and(|skip| pkt[1] & FLAG_KEYFRAME != 0 || is_before(frame, skip)) {
        return None;
    }
    let h = Header {
        meta: FrameMeta {
            keyframe: pkt[1] & FLAG_KEYFRAME != 0,
            reduced: pkt[1] & FLAG_REDUCED != 0,
            format: format_of(pkt[1])?,
            stream: u16_at(2) as u16,
            frame,
            capture_us: u64::from_le_bytes(pkt[16..24].try_into().unwrap()),
            host_us: u32_at(24),
            recovers_from,
        },
        index: u16_at(8),
        count: u16_at(10),
        frame_len: u32_at(12) as usize,
        chunk: u16_at(28),
        parity: u16_at(30),
    };
    let payload = &pkt[HEADER_LEN..];
    if h.count == 0
        || h.chunk == 0
        || h.frame_len > MAX_FRAME
        || h.frame_len.div_ceil(h.chunk).max(1) != h.count
        || h.parity > h.count
        || h.index >= h.count + h.parity
        || (h.parity > 0
            && (!h.chunk.is_multiple_of(2) || !ReedSolomonDecoder::supports(h.count, h.parity)))
    {
        return None;
    }
    let expected = if h.index + 1 == h.count {
        h.frame_len.checked_sub(h.index * h.chunk)
    } else {
        Some(h.chunk)
    };
    (expected == Some(payload.len())).then_some((h, payload))
}

/// Whether frame `a` comes before `b`, allowing the counter to wrap.
pub fn is_before(a: u32, b: u32) -> bool {
    a != b && b.wrapping_sub(a) < u32::MAX / 2
}

#[cfg(test)]
mod tests;
