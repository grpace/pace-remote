//! Reading an AV1 temporal unit, as far as the protocol needs it.
//!
//! A video frame in AV1 is one temporal unit of OBUs (open bitstream units)
//! in the low-overhead format: each OBU has a size field. This module
//! finds them, says whether a frame can be started from (a sequence header
//! and a shown key frame), and reads the sequence header for the two
//! things a platform decoder asks for separately: the picture's size and
//! the `av1C` configuration record that VideoToolbox and MediaCodec take.
//!
//! Everything here reads untrusted bytes and returns `None` for what it
//! cannot parse; nothing panics on a malformed stream.

/// OBU types (AV1 specification, section 6.2.2).
pub const OBU_SEQUENCE_HEADER: u8 = 1;
/// The start of a temporal unit: one frame's worth of OBUs.
pub const OBU_TEMPORAL_DELIMITER: u8 = 2;
/// A frame header without its tiles.
pub const OBU_FRAME_HEADER: u8 = 3;
/// A frame header and its tiles together.
pub const OBU_FRAME: u8 = 6;

/// One OBU: its type and where it lies in the buffer it was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Obu {
    pub kind: u8,
    /// The OBU's first byte, header included.
    pub start: usize,
    /// Where its payload starts.
    pub payload: usize,
    /// One past its last byte.
    pub end: usize,
}

/// A LEB128 number at the start of `data`: its value and length in bytes.
fn leb128(data: &[u8]) -> Option<(usize, usize)> {
    let mut value = 0u64;
    for i in 0..8 {
        let byte = *data.get(i)?;
        value |= u64::from(byte & 0x7f) << (i * 7);
        if byte & 0x80 == 0 {
            return Some((usize::try_from(value).ok()?, i + 1));
        }
    }
    None
}

/// Walks the OBUs of a temporal unit in order, stopping at the first one
/// that does not parse. An OBU without a size field runs to the end.
pub fn obus(data: &[u8]) -> impl Iterator<Item = Obu> + '_ {
    let mut at = 0;
    std::iter::from_fn(move || {
        let start = at;
        let header = *data.get(start)?;
        // The forbidden bit.
        if header & 0x80 != 0 {
            at = data.len();
            return None;
        }
        let kind = (header >> 3) & 0x0f;
        let extension = header & 0x04 != 0;
        let has_size = header & 0x02 != 0;
        let mut payload = start + 1 + usize::from(extension);
        let end = if has_size {
            let (size, used) = leb128(data.get(payload..)?)?;
            payload += used;
            payload.checked_add(size)?
        } else {
            data.len()
        };
        if payload > data.len() || end > data.len() {
            at = data.len();
            return None;
        }
        at = end;
        Some(Obu {
            kind,
            start,
            payload,
            end,
        })
    })
}

/// What a temporal unit holds, for deciding whether a viewer can start
/// from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Contents {
    pub sequence_header: bool,
    /// A frame that is shown and that a decoder can start from.
    pub key_frame: bool,
    /// Any frame at all.
    pub frame: bool,
}

/// Reads what `data` holds.
pub fn contents(data: &[u8]) -> Contents {
    let mut found = Contents::default();
    let mut reduced = false;
    for obu in obus(data) {
        match obu.kind {
            OBU_SEQUENCE_HEADER => {
                found.sequence_header = true;
                if let Some(seq) = SequenceHeader::parse(&data[obu.payload..obu.end]) {
                    reduced = seq.reduced_still_picture;
                }
            }
            OBU_FRAME | OBU_FRAME_HEADER if !found.frame => {
                found.frame = true;
                found.key_frame = shown_key_frame(&data[obu.payload..obu.end], reduced);
            }
            _ => {}
        }
    }
    found
}

/// Whether a frame header says "a key frame, shown". The first bits of an
/// uncompressed header: `show_existing_frame`, `frame_type` (0 is a key
/// frame), `show_frame`.
fn shown_key_frame(header: &[u8], reduced_still_picture: bool) -> bool {
    if reduced_still_picture {
        return true;
    }
    let Some(&first) = header.first() else {
        return false;
    };
    first & 0x80 == 0 && (first >> 5) & 3 == 0 && first & 0x10 != 0
}

/// A bit reader, most significant bit first.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.at / 8)?;
        let bit = (byte >> (7 - self.at % 8)) & 1;
        self.at += 1;
        Some(u32::from(bit))
    }

    fn bits(&mut self, n: u32) -> Option<u32> {
        let mut value = 0;
        for _ in 0..n {
            value = (value << 1) | self.bit()?;
        }
        Some(value)
    }

    fn flag(&mut self) -> Option<bool> {
        Some(self.bit()? == 1)
    }

    /// `uvlc()` in the specification.
    fn uvlc(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros >= 32 {
                return Some(u32::MAX);
            }
        }
        let rest = self.bits(zeros)?;
        Some(rest + ((1u64 << zeros) - 1) as u32)
    }
}

/// What a sequence header says that a decoder is configured with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceHeader {
    pub profile: u8,
    pub level: u8,
    pub tier: u8,
    pub reduced_still_picture: bool,
    pub width: u32,
    pub height: u32,
    pub high_bitdepth: bool,
    pub twelve_bit: bool,
    pub monochrome: bool,
    pub subsampling_x: bool,
    pub subsampling_y: bool,
    pub chroma_sample_position: u8,
}

impl SequenceHeader {
    /// Reads a sequence header OBU's payload (section 5.5).
    pub fn parse(payload: &[u8]) -> Option<Self> {
        let mut b = Bits {
            data: payload,
            at: 0,
        };
        let profile = b.bits(3)? as u8;
        let _still_picture = b.flag()?;
        let reduced = b.flag()?;
        let (level, tier);
        if reduced {
            level = b.bits(5)? as u8;
            tier = 0;
        } else {
            let mut decoder_model = false;
            let mut buffer_delay_bits = 0;
            if b.flag()? {
                // timing_info()
                b.bits(32)?;
                b.bits(32)?;
                if b.flag()? {
                    b.uvlc()?;
                }
                decoder_model = b.flag()?;
                if decoder_model {
                    buffer_delay_bits = b.bits(5)? + 1;
                    b.bits(32)?;
                    b.bits(5)?;
                    b.bits(5)?;
                }
            }
            let display_delay = b.flag()?;
            let points = b.bits(5)? + 1;
            let (mut first_level, mut first_tier) = (0, 0);
            for i in 0..points {
                b.bits(12)?;
                let point_level = b.bits(5)? as u8;
                let point_tier = if point_level > 7 { b.bit()? as u8 } else { 0 };
                if i == 0 {
                    (first_level, first_tier) = (point_level, point_tier);
                }
                if decoder_model && b.flag()? {
                    b.bits(buffer_delay_bits)?;
                    b.bits(buffer_delay_bits)?;
                    b.bit()?;
                }
                if display_delay && b.flag()? {
                    b.bits(4)?;
                }
            }
            (level, tier) = (first_level, first_tier);
        }
        let width_bits = b.bits(4)? + 1;
        let height_bits = b.bits(4)? + 1;
        let width = b.bits(width_bits)?.checked_add(1)?;
        let height = b.bits(height_bits)?.checked_add(1)?;
        if !reduced && b.flag()? {
            // frame_id_numbers_present_flag
            b.bits(4)?;
            b.bits(3)?;
        }
        b.bits(3)?; // 128x128 superblocks, filter intra, intra edge filter
        if !reduced {
            b.bits(4)?; // interintra, masked compound, warped motion, dual filter
            let order_hint = b.flag()?;
            if order_hint {
                b.bits(2)?; // jnt_comp, ref_frame_mvs
            }
            // seq_choose_screen_content_tools, else its value.
            let screen_content = if b.flag()? { 2 } else { b.bit()? };
            if screen_content > 0 && !b.flag()? {
                // seq_choose_integer_mv was 0: its value.
                b.bit()?;
            }
            if order_hint {
                b.bits(3)?;
            }
        }
        b.bits(3)?; // superres, cdef, restoration

        // color_config()
        let high_bitdepth = b.flag()?;
        let twelve_bit = profile == 2 && high_bitdepth && b.flag()?;
        let monochrome = profile != 1 && b.flag()?;
        let (mut primaries, mut transfer, mut matrix) = (2, 2, 2);
        if b.flag()? {
            primaries = b.bits(8)?;
            transfer = b.bits(8)?;
            matrix = b.bits(8)?;
        }
        let (mut subsampling_x, mut subsampling_y, mut chroma_sample_position) = (true, true, 0);
        if monochrome {
            b.bit()?; // color_range
        } else if primaries == 1 && transfer == 13 && matrix == 0 {
            // sRGB, identity matrix: 4:4:4 by definition.
            (subsampling_x, subsampling_y) = (false, false);
        } else {
            b.bit()?; // color_range
            match profile {
                0 => {}
                1 => (subsampling_x, subsampling_y) = (false, false),
                _ if twelve_bit => {
                    subsampling_x = b.flag()?;
                    subsampling_y = subsampling_x && b.flag()?;
                }
                _ => (subsampling_x, subsampling_y) = (true, false),
            }
            if subsampling_x && subsampling_y {
                chroma_sample_position = b.bits(2)? as u8;
            }
        }
        Some(Self {
            profile,
            level,
            tier,
            reduced_still_picture: reduced,
            width,
            height,
            high_bitdepth,
            twelve_bit,
            monochrome,
            subsampling_x,
            subsampling_y,
            chroma_sample_position,
        })
    }

    /// The `av1C` record (AV1 Codec ISO Media File Format Binding, section
    /// 2.3.3) with `obu`, a whole sequence header OBU, as its configuration.
    pub fn av1c(&self, obu: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + obu.len());
        out.push(0x81); // marker, version 1
        out.push(self.profile << 5 | (self.level & 0x1f));
        out.push(
            self.tier << 7
                | u8::from(self.high_bitdepth) << 6
                | u8::from(self.twelve_bit) << 5
                | u8::from(self.monochrome) << 4
                | u8::from(self.subsampling_x) << 3
                | u8::from(self.subsampling_y) << 2
                | (self.chroma_sample_position & 3),
        );
        out.push(0); // no initial presentation delay
        out.extend_from_slice(obu);
        out
    }
}

/// The first sequence header in `data`: the whole OBU, and what it says.
pub fn sequence_header(data: &[u8]) -> Option<(&[u8], SequenceHeader)> {
    let obu = obus(data).find(|o| o.kind == OBU_SEQUENCE_HEADER)?;
    let seq = SequenceHeader::parse(&data[obu.payload..obu.end])?;
    Some((&data[obu.start..obu.end], seq))
}

/// Every sequence header in `data` that can be read, in order. A decoder
/// applies each in turn, so the first alone does not say what the
/// pictures after the last are.
pub fn sequence_headers(data: &[u8]) -> impl Iterator<Item = SequenceHeader> + '_ {
    obus(data)
        .filter(|o| o.kind == OBU_SEQUENCE_HEADER)
        .filter_map(|o| SequenceHeader::parse(&data[o.payload..o.end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real keyframe, from SVT-AV1 (`crates/pace-viewer/probe`).
    const KEYFRAME: &[u8] = include_bytes!("../../pace-viewer/probe/av1.obu");

    /// SVT-AV1's sequence header OBU for a 512x512 stream.
    const HEADER_512: &[u8] = &[
        0x0a, 0x0b, 0x00, 0x00, 0x00, 0x0c, 0x47, 0xff, 0xfe, 0x35, 0x7c, 0xc0, 0x20,
    ];

    /// A unit's pictures follow its last sequence header, so every one
    /// in it is read, not only the first.
    #[test]
    fn every_sequence_header_in_a_unit_is_read() {
        let (sh, first) = sequence_header(KEYFRAME).unwrap();
        let (_, larger) = sequence_header(HEADER_512).unwrap();
        assert_eq!((larger.width, larger.height), (512, 512));
        let td = obus(KEYFRAME).next().unwrap();
        // The keyframe's unit with the larger header after its own.
        let mut two = KEYFRAME[..td.end].to_vec();
        two.extend_from_slice(sh);
        two.extend_from_slice(HEADER_512);
        two.extend_from_slice(&KEYFRAME[td.end + sh.len()..]);
        assert_eq!(sequence_header(&two).unwrap().1, first);
        let all: Vec<_> = sequence_headers(&two).collect();
        assert_eq!(all, [first, larger]);
        assert_eq!(sequence_headers(KEYFRAME).collect::<Vec<_>>(), [first]);
        assert_eq!(sequence_headers(&[]).count(), 0);
    }

    /// The `av1C` record a platform decoder is configured from, read from
    /// a real encoder's output: what the phones depend on and cannot be
    /// seen failing anywhere but on a device with AV1 hardware.
    #[test]
    fn a_real_keyframe_reads_as_one() {
        let kinds: Vec<u8> = obus(KEYFRAME).map(|o| o.kind).collect();
        assert_eq!(kinds[..2], [OBU_TEMPORAL_DELIMITER, OBU_SEQUENCE_HEADER]);
        let c = contents(KEYFRAME);
        assert!(c.sequence_header && c.key_frame && c.frame);

        let (obu, seq) = sequence_header(KEYFRAME).expect("a sequence header");
        assert_eq!((seq.width, seq.height), (256, 256));
        assert_eq!(seq.profile, 0);
        assert!(seq.subsampling_x && seq.subsampling_y);
        assert!(!seq.high_bitdepth && !seq.monochrome);

        let record = seq.av1c(obu);
        assert_eq!(record[0], 0x81);
        assert_eq!(record[1], seq.level);
        // 8-bit 4:2:0 with the chroma position it says.
        assert_eq!(record[2] & 0x7c, 0x0c);
        assert_eq!(&record[4..], obu);
    }

    /// Malformed input ends the walk instead of panicking or reading past
    /// the end.
    #[test]
    fn truncated_and_garbage_input_is_harmless() {
        for len in 0..KEYFRAME.len().min(64) {
            let _ = contents(&KEYFRAME[..len]);
            let _ = sequence_header(&KEYFRAME[..len]);
        }
        assert_eq!(contents(&[0xff; 32]), Contents::default());
        // A size field that claims more than there is.
        assert_eq!(obus(&[0x0a, 0x7f, 1, 2]).count(), 0);
    }

    /// `show_existing_frame` set, or an inter frame: not a place to start.
    #[test]
    fn only_a_shown_key_frame_counts() {
        assert!(shown_key_frame(&[0b0001_0000], false));
        assert!(!shown_key_frame(&[0b1001_0000], false)); // show_existing_frame
        assert!(!shown_key_frame(&[0b0011_0000], false)); // inter frame
        assert!(!shown_key_frame(&[0b0000_0000], false)); // key frame, not shown
    }
}
