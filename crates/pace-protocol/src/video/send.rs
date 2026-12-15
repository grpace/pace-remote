//! The sending side: cutting a frame into datagrams with parity, the
//! requests a viewer sends back, and the frames kept to answer them.

use super::*;

/// Cuts frames into datagrams and adds their parity. Keeps its working
/// space between frames, so steady state allocates little: one buffer
/// shared by many frames, and the encoder's scratch space.
pub struct Packetizer {
    fec_percent: u8,
    rs: Option<ReedSolomonEncoder>,
    /// The last data fragment padded to a whole shard.
    pad: Vec<u8>,
    buf: BytesMut,
}

/// Room reserved at once for datagrams, so most frames are cut from memory
/// an earlier frame already allocated.
const SLAB: usize = 1 << 20;

impl Packetizer {
    /// A packetizer that adds `fec_percent` parity to each frame.
    pub fn new(fec_percent: u8) -> Self {
        Self {
            fec_percent,
            rs: None,
            pad: Vec::new(),
            buf: BytesMut::new(),
        }
    }

    /// Changes the parity added to the frames after this one, in percent
    /// of their data fragments.
    pub fn set_fec_percent(&mut self, percent: u8) {
        self.fec_percent = percent;
    }

    /// Cuts `data` into datagrams of at most `max_datagram` bytes, data
    /// fragments first and parity after, into `out` (cleared first).
    /// Returns how many are data fragments.
    pub fn packetize(
        &mut self,
        meta: FrameMeta,
        data: &[u8],
        max_datagram: usize,
        out: &mut Vec<Bytes>,
    ) -> usize {
        assert!(
            max_datagram >= HEADER_LEN + 2,
            "datagram too small for a header"
        );
        // Shards must be even. A frame smaller than one datagram gets a
        // chunk of its own size, so its parity is no bigger than it is.
        let max_chunk = (max_datagram - HEADER_LEN).min(u16::MAX as usize) & !1;
        let chunk = data.len().next_multiple_of(2).clamp(2, max_chunk);
        let count = data.len().div_ceil(chunk).max(1);
        assert!(count <= u16::MAX as usize, "frame needs too many fragments");
        let parity = parity_count(count, self.fec_percent);

        let Self { rs, pad, buf, .. } = self;
        let need = data.len() + parity * chunk + (count + parity) * HEADER_LEN;
        if buf.capacity() < need {
            buf.reserve(need.max(SLAB));
        }
        out.clear();
        out.reserve(count + parity);
        let header = |buf: &mut BytesMut, index: usize| {
            buf.put_u8(KIND_VIDEO);
            let recovery = meta.recovers_from.filter(|_| !meta.keyframe);
            let flags = (if meta.keyframe { FLAG_KEYFRAME } else { 0 })
                | (if meta.reduced { FLAG_REDUCED } else { 0 })
                | (if recovery.is_some() { FLAG_RECOVERY } else { 0 })
                | format_bits(meta.format);
            buf.put_u8(flags);
            buf.put_u16_le(meta.stream);
            buf.put_u32_le(meta.frame);
            buf.put_u16_le(index as u16);
            buf.put_u16_le(count as u16);
            buf.put_u32_le(data.len() as u32);
            buf.put_u64_le(meta.capture_us);
            buf.put_u32_le(meta.host_us);
            buf.put_u16_le(chunk as u16);
            buf.put_u16_le(parity as u16);
            buf.put_u32_le(recovery.unwrap_or(0));
        };
        let piece = |index: usize| {
            &data[(index * chunk).min(data.len())..((index + 1) * chunk).min(data.len())]
        };
        for index in 0..count {
            header(buf, index);
            buf.put_slice(piece(index));
            out.push(buf.split().freeze());
        }
        if parity == 0 {
            return count;
        }
        let rs = match rs {
            Some(rs) => {
                rs.reset(count, parity, chunk)
                    .expect("parity_count only returns supported shapes");
                rs
            }
            None => rs.insert(
                ReedSolomonEncoder::new(count, parity, chunk)
                    .expect("parity_count only returns supported shapes"),
            ),
        };
        for index in 0..count {
            let piece = piece(index);
            let added = if piece.len() == chunk {
                rs.add_original_shard(piece)
            } else {
                pad.clear();
                pad.extend_from_slice(piece);
                pad.resize(chunk, 0);
                rs.add_original_shard(&*pad)
            };
            added.expect("every shard is exactly one chunk");
        }
        let encoded = rs.encode().expect("all original shards were added");
        for (j, shard) in encoded.recovery_iter().enumerate() {
            header(buf, count + j);
            buf.put_slice(shard);
            out.push(buf.split().freeze());
        }
        count
    }
}

/// A viewer's request for fragments it is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResendRequest {
    pub stream: u16,
    pub frame: u32,
    /// Fragment indices; empty asks for every data fragment of the frame.
    pub indices: Vec<u16>,
}

impl ResendRequest {
    /// Most indices in one request. Asking for more than this many asks
    /// for the whole frame instead, which is no bigger on the wire.
    pub const MAX_INDICES: usize = 256;
    const HEADER: usize = 10;

    /// The datagram, ready to send.
    pub fn encode(&self) -> Bytes {
        let n = self.indices.len().min(Self::MAX_INDICES);
        let mut buf = BytesMut::with_capacity(Self::HEADER + 2 * n);
        buf.put_u8(KIND_RESEND);
        buf.put_u8(0);
        buf.put_u16_le(self.stream);
        buf.put_u32_le(self.frame);
        buf.put_u16_le(n as u16);
        for &i in &self.indices[..n] {
            buf.put_u16_le(i);
        }
        buf.freeze()
    }

    /// Reads a request; anything malformed is `None`.
    pub fn parse(pkt: &[u8]) -> Option<Self> {
        if pkt.len() < Self::HEADER || pkt[0] != KIND_RESEND {
            return None;
        }
        let n = u16::from_le_bytes([pkt[8], pkt[9]]) as usize;
        if n > Self::MAX_INDICES || pkt.len() != Self::HEADER + 2 * n {
            return None;
        }
        Some(Self {
            stream: u16::from_le_bytes([pkt[2], pkt[3]]),
            frame: u32::from_le_bytes(pkt[4..8].try_into().unwrap()),
            indices: pkt[Self::HEADER..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&b| u16::from_le_bytes(b))
                .collect(),
        })
    }
}

/// A viewer gave up on a frame: it has nothing from `from` on, and asks
/// for a frame that refers only to frames before it (a recovery frame), or
/// a keyframe. Repeated until one comes ([`Reassembler`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryRequest {
    pub stream: u16,
    pub from: u32,
    /// The viewer is still asking for the frames again: answered only with
    /// a recovery frame, never a keyframe. Sent once, early, when several
    /// frames were lost whole.
    pub resending: bool,
}

const FLAG_RESENDING: u8 = 1;

impl RecoveryRequest {
    /// The datagram's length: a host takes no other.
    pub const LEN: usize = 8;

    /// The datagram, ready to send.
    pub fn encode(&self) -> Bytes {
        let mut buf = BytesMut::with_capacity(Self::LEN);
        buf.put_u8(KIND_RECOVER);
        buf.put_u8(if self.resending { FLAG_RESENDING } else { 0 });
        buf.put_u16_le(self.stream);
        buf.put_u32_le(self.from);
        buf.freeze()
    }

    /// Reads a request; anything malformed is `None`.
    pub fn parse(pkt: &[u8]) -> Option<Self> {
        if pkt.len() != Self::LEN || pkt[0] != KIND_RECOVER {
            return None;
        }
        Some(Self {
            stream: u16::from_le_bytes([pkt[2], pkt[3]]),
            from: u32::from_le_bytes(pkt[4..8].try_into().unwrap()),
            resending: pkt[1] & FLAG_RESENDING != 0,
        })
    }

    /// Whether a frame answers this request: a keyframe of the stream, or
    /// a recovery frame of it, from `from` on, that skips at least
    /// everything from `from` on.
    pub fn answered_by(&self, meta: &FrameMeta) -> bool {
        meta.stream == self.stream
            && !is_before(meta.frame, self.from)
            && (meta.keyframe
                || meta
                    .recovers_from
                    .is_some_and(|skip| !is_before(self.from, skip)))
    }

    /// [`Self::answered_by`], for a decoder that takes an H.264 recovery
    /// frame or not (`Hello::h264_recovery`): a keyframe answers either
    /// way.
    pub fn answered_for(&self, h264_recovery: bool, meta: &FrameMeta) -> bool {
        self.answered_by(meta)
            && (meta.keyframe || h264_recovery || meta.format.codec != Codec::H264)
    }
}

/// [`RecoveryRequest::answered_for`], as the reassembler calls it.
pub(super) fn answers(h264_recovery: bool, skips: &RecoveryRequest, meta: &FrameMeta) -> bool {
    skips.answered_for(h264_recovery, meta)
}

/// The host's memory of recently sent frames, for answering resend
/// requests. Bounded by frames and by bytes; the datagrams are shared with
/// what was sent, not copied.
pub struct SendHistory {
    pub(super) frames: VecDeque<Sent>,
    pub(super) bytes: usize,
    max_frames: usize,
    max_bytes: usize,
    pub(super) spare: Vec<Vec<Bytes>>,
}

pub(super) struct Sent {
    pub(super) stream: u16,
    pub(super) frame: u32,
    pub(super) count: usize,
    pub(super) bytes: usize,
    pub(super) packets: Vec<Bytes>,
}

impl SendHistory {
    /// A history that keeps at most `max_frames` frames and `max_bytes`.
    pub fn new(max_frames: usize, max_bytes: usize) -> Self {
        Self {
            frames: VecDeque::with_capacity(max_frames),
            bytes: 0,
            max_frames: max_frames.max(1),
            max_bytes,
            spare: Vec::new(),
        }
    }

    /// An empty list to packetize the next frame into, reused from a frame
    /// that was forgotten.
    pub fn take_buffer(&mut self) -> Vec<Bytes> {
        self.spare.pop().unwrap_or_default()
    }

    /// Remembers a frame's datagrams, as cut by [`Packetizer::packetize`],
    /// forgetting the oldest frames past either bound. The newest frame is
    /// always kept.
    pub fn record(&mut self, stream: u16, frame: u32, count: usize, packets: Vec<Bytes>) {
        let bytes = packets.iter().map(Bytes::len).sum();
        self.bytes += bytes;
        self.frames.push_back(Sent {
            stream,
            frame,
            count,
            bytes,
            packets,
        });
        while self.frames.len() > 1
            && (self.frames.len() > self.max_frames || self.bytes > self.max_bytes)
        {
            let mut old = self.frames.pop_front().expect("more than one");
            self.bytes -= old.bytes;
            old.packets.clear();
            self.spare.push(old.packets);
        }
    }

    /// The datagrams a request asks for that are still remembered.
    pub fn lookup<'a>(&'a self, req: &'a ResendRequest) -> impl Iterator<Item = &'a Bytes> + 'a {
        let sent = self
            .frames
            .iter()
            .rev()
            .find(|s| s.frame == req.frame && s.stream == req.stream);
        let (all, some) = match sent {
            Some(s) if req.indices.is_empty() => (Some(&s.packets[..s.count]), None),
            Some(s) => (None, Some((s, &req.indices))),
            None => (None, None),
        };
        all.into_iter().flatten().chain(
            some.into_iter()
                .flat_map(|(s, idx)| idx.iter().filter_map(|&i| s.packets.get(i as usize))),
        )
    }
}
