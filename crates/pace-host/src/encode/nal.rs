//! Reading an Annex B stream (H.264 or HEVC) as far as an encoder's output
//! needs checking: which NAL units a frame holds, and whether a keyframe
//! carries the parameter sets a viewer needs to start from it.
//!
//! Every encoder here must put parameter sets in front of each keyframe,
//! because a viewer may start, or start again, from any of them. Most do
//! when asked. `ParameterSets` makes it so for the ones that only send
//! them once: it remembers the sets whenever they pass and puts them back
//! in front of a keyframe that came without.

use pace_protocol::control::Codec;

/// A NAL unit's type and where its payload starts (after the start code).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nal {
    pub kind: u8,
    /// The first byte of the start code, and one past the unit's last byte.
    pub start: usize,
    pub end: usize,
}

/// Walks the NAL units of an Annex B stream in order, without allocating.
pub fn units(codec: Codec, data: &[u8]) -> impl Iterator<Item = Nal> + '_ {
    let mut at = next_start(data, 0);
    std::iter::from_fn(move || {
        let (start, header) = at?;
        if header >= data.len() {
            at = None;
            return None;
        }
        let kind = match codec {
            Codec::Hevc => (data[header] >> 1) & 0x3F,
            _ => data[header] & 0x1F,
        };
        at = next_start(data, header);
        let end = at.map_or(data.len(), |(next, _)| next);
        Some(Nal { kind, start, end })
    })
}

/// The next start code at or after `from`: where it begins (counting the
/// leading zero of a four-byte one) and where the NAL header follows it.
fn next_start(data: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            let start = if i > from && data[i - 1] == 0 {
                i - 1
            } else {
                i
            };
            return Some((start, i + 3));
        }
        i += 1;
    }
    None
}

/// What a keyframe must hold to be decodable on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Contents {
    /// VPS (HEVC only; counted as present for H.264).
    pub vps: bool,
    pub sps: bool,
    pub pps: bool,
    /// An IDR slice: a picture a decoder can start from.
    pub idr: bool,
    /// Any coded slice at all.
    pub slice: bool,
}

impl Contents {
    pub fn of(codec: Codec, data: &[u8]) -> Self {
        // AV1 has one set, the sequence header, and its frames are OBUs.
        if codec == Codec::Av1 {
            let obus = pace_protocol::av1::contents(data);
            return Contents {
                vps: true,
                sps: obus.sequence_header,
                pps: true,
                idr: obus.key_frame,
                slice: obus.frame,
            };
        }
        let mut c = Contents {
            vps: codec != Codec::Hevc,
            ..Contents::default()
        };
        for nal in units(codec, data) {
            match (codec, nal.kind) {
                (Codec::Hevc, 32) => c.vps = true,
                (Codec::Hevc, 33) => c.sps = true,
                (Codec::Hevc, 34) => c.pps = true,
                // IDR_W_RADL and IDR_N_LP. A CRA picture (21) also starts a
                // stream, but nothing here asks an encoder for one.
                (Codec::Hevc, 19 | 20) => (c.idr, c.slice) = (true, true),
                (Codec::Hevc, 0..=31) => c.slice = true,
                (Codec::Hevc, _) => {}
                (_, 7) => c.sps = true,
                (_, 8) => c.pps = true,
                (_, 5) => (c.idr, c.slice) = (true, true),
                (_, 1) => c.slice = true,
                _ => {}
            }
        }
        c
    }

    pub fn parameter_sets(&self) -> bool {
        self.vps && self.sps && self.pps
    }
}

/// The parameter sets of a stream, kept so a keyframe that came without
/// them can be given them. (A Mac's encoder puts them there itself.)
#[derive(Default)]
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub struct ParameterSets {
    sets: Vec<u8>,
    joined: Vec<u8>,
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
impl ParameterSets {
    /// Remembers parameter sets handed over apart from the frames (a
    /// sequence header an encoder gives once), as Annex B.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn remember(&mut self, codec: Codec, annex_b: &[u8]) {
        let mut sets = Vec::new();
        collect(codec, annex_b, &mut sets);
        if !sets.is_empty() {
            self.sets = sets;
        }
    }

    /// Returns `frame` as it should be sent: itself, or with the remembered
    /// parameter sets in front when it is a keyframe that lacks them. Sets
    /// that `frame` carries are remembered. Allocates only when the sets
    /// change or the frame outgrows the buffer kept for the joined copy.
    pub fn ensure<'a>(&'a mut self, codec: Codec, frame: &'a [u8], keyframe: bool) -> &'a [u8] {
        if !keyframe {
            return frame;
        }
        let contents = Contents::of(codec, frame);
        if contents.parameter_sets() {
            // Kept only when they changed: a keyframe is rare, and its
            // sets are a few dozen bytes.
            let mut sets = std::mem::take(&mut self.joined);
            sets.clear();
            collect(codec, frame, &mut sets);
            if sets != self.sets {
                self.sets.clone_from(&sets);
            }
            self.joined = sets;
            return frame;
        }
        if self.sets.is_empty() {
            return frame;
        }
        self.joined.clear();
        // An AV1 temporal unit starts with its delimiter, which stays first.
        let lead = match codec {
            Codec::Av1 => pace_protocol::av1::obus(frame)
                .next()
                .filter(|o| o.kind == pace_protocol::av1::OBU_TEMPORAL_DELIMITER)
                .map_or(0, |o| o.end),
            _ => 0,
        };
        self.joined.extend_from_slice(&frame[..lead]);
        self.joined.extend_from_slice(&self.sets);
        self.joined.extend_from_slice(&frame[lead..]);
        &self.joined
    }
}

/// Appends every parameter set NAL unit of `data` to `out`, each behind a
/// four-byte start code.
fn collect(codec: Codec, data: &[u8], out: &mut Vec<u8>) {
    if codec == Codec::Av1 {
        for obu in pace_protocol::av1::obus(data) {
            if obu.kind == pace_protocol::av1::OBU_SEQUENCE_HEADER {
                out.extend_from_slice(&data[obu.start..obu.end]);
            }
        }
        return;
    }
    for nal in units(codec, data) {
        let wanted = match codec {
            Codec::Hevc => matches!(nal.kind, 32..=34),
            _ => matches!(nal.kind, 7 | 8),
        };
        if wanted {
            let body = &data[nal.start..nal.end];
            let skip = if body.starts_with(&[0, 0, 0, 1]) {
                4
            } else {
                3
            };
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(&body[skip..]);
        }
    }
}

/// Rewrites the sequence parameter sets of an H.264 keyframe so they allow
/// gaps in `frame_num` (`gaps_in_frame_num_value_allowed_flag`, ITU-T
/// H.264 7.4.2.1.1), into `out`. A recovery frame refers back past frames
/// a viewer lost, and its `frame_num` then skips theirs; allowed, a
/// decoder fills the gap with frames it marks non-existing (8.2.5.2), as
/// the encoder's own sliding window did, rather than taking it for an
/// unintended loss. No encoder here has a setting for it.
///
/// True when `out` holds the frame rewritten; false, with `out` cleared,
/// when the frame has no SPS, already allows gaps, or has one this cannot
/// read: the frame then goes as it is.
pub fn allow_frame_num_gaps(frame: &[u8], out: &mut Vec<u8>) -> bool {
    out.clear();
    let mut copied = 0;
    let mut rbsp = Vec::new();
    for nal in units(Codec::H264, frame) {
        if nal.kind != 7 {
            continue;
        }
        let header = nal.start
            + if frame[nal.start..].starts_with(&[0, 0, 0, 1]) {
                4
            } else {
                3
            };
        // Zero bytes may trail the unit before the next start code; they
        // are no part of its payload, and stay as they are.
        let body = &frame[header + 1..nal.end];
        let body = &body[..body.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1)];
        unescape(body, &mut rbsp);
        let Some(bit) = gaps_flag_bit(&rbsp) else {
            out.clear();
            return false;
        };
        let (byte, mask) = (bit / 8, 0x80u8 >> (bit % 8));
        if rbsp[byte] & mask != 0 {
            continue;
        }
        rbsp[byte] |= mask;
        // An SPS ends in its stop bit, so no zero bytes trail the RBSP.
        out.extend_from_slice(&frame[copied..=header]);
        escape(&rbsp, out);
        copied = header + 1 + body.len();
    }
    if copied == 0 {
        out.clear();
        return false;
    }
    out.extend_from_slice(&frame[copied..]);
    true
}

/// A NAL unit's payload without its emulation prevention bytes.
fn unescape(body: &[u8], rbsp: &mut Vec<u8>) {
    rbsp.clear();
    let mut zeros = 0;
    for &b in body {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        rbsp.push(b);
    }
}

/// `rbsp` with emulation prevention bytes put back.
fn escape(rbsp: &[u8], out: &mut Vec<u8>) {
    let mut zeros = 0;
    for &b in rbsp {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
}

/// What an HEVC stream says a decoder needs for it: `general_level_idc`,
/// and whether that is the level's high tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct Level {
    idc: u8,
    high: bool,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Level {
    /// The lowest level a picture of this size, at `fps` and `kbps`, fits
    /// in (H.265 tables A.8 and A.9).
    pub fn of(width: u32, height: u32, fps: u32, kbps: u32) -> Self {
        // (level_idc, samples a picture, samples a second, kb/s)
        const LEVELS: [(u8, u64, u64, u32); 9] = [
            (93, 983_040, 33_177_600, 10_000),
            (120, 2_228_224, 66_846_720, 12_000),
            (123, 2_228_224, 133_693_440, 20_000),
            (150, 8_912_896, 267_386_880, 25_000),
            (153, 8_912_896, 534_773_760, 40_000),
            (156, 8_912_896, 1_069_547_520, 60_000),
            (180, 35_651_584, 1_069_547_520, 60_000),
            (183, 35_651_584, 2_139_095_040, 120_000),
            (186, 35_651_584, 4_278_190_080, 240_000),
        ];
        let picture = width as u64 * height as u64;
        LEVELS
            .iter()
            .find(|&&(_, most, rate, bits)| {
                picture <= most && picture * fps as u64 <= rate && kbps <= bits
            })
            .map_or(
                Self {
                    idc: 186,
                    high: true,
                },
                |&(idc, ..)| Self { idc, high: false },
            )
    }

    /// Writes it into the parameter sets of `data`, in place.
    pub fn write(self, data: &mut [u8]) {
        let mut at = 0;
        while let Some((_, header)) = next_start(data, at) {
            at = header;
            let kind = data.get(header).copied().unwrap_or(0);
            // How many bytes into the unit's payload the byte with the
            // profile is, and from there the one with the level.
            let (first, level) = match kind >> 1 & 0x3f {
                32 => (2 + 4, 11),
                33 => (2 + 1, 11),
                _ => continue,
            };
            // Counted without the bytes put in to keep start codes out.
            let (mut n, mut zeros) = (0, 0);
            for byte in &mut data[header..] {
                if zeros >= 2 && *byte == 3 {
                    zeros = 0;
                    continue;
                }
                if n == first {
                    *byte = *byte & !0x20 | (self.high as u8) << 5;
                } else if n == first + level {
                    *byte = self.idc;
                    break;
                }
                zeros = if *byte == 0 { zeros + 1 } else { 0 };
                n += 1;
            }
        }
    }
}

/// Where `gaps_in_frame_num_value_allowed_flag` sits in an SPS's RBSP, in
/// bits from its start (7.3.2.1.1), or `None` when it cannot be read.
fn gaps_flag_bit(rbsp: &[u8]) -> Option<usize> {
    Sps::read(rbsp).map(|sps| sps.gaps_bit)
}

/// What a slice header's reading needs of its SPS.
#[derive(Debug, Clone, Copy)]
struct Sps {
    /// Where `gaps_in_frame_num_value_allowed_flag` is, in bits.
    gaps_bit: usize,
    log2_max_frame_num: u32,
    poc_type: u32,
    log2_max_poc_lsb: u32,
    delta_pic_order_always_zero: bool,
    frame_mbs_only: bool,
    /// The VUI's `max_num_reorder_frames`, where it has bitstream
    /// restrictions.
    max_num_reorder_frames: Option<u32>,
}

impl Sps {
    /// Reads an SPS's RBSP (7.3.2.1.1); `None` when it cannot be read.
    fn read(rbsp: &[u8]) -> Option<Self> {
        let mut r = BitReader { data: rbsp, at: 0 };
        let profile = r.u(8)?;
        r.u(16)?; // constraint flags, reserved bits, level_idc
        r.ue()?; // seq_parameter_set_id
        if matches!(
            profile,
            100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
        ) {
            let chroma_format = r.ue()?;
            if chroma_format == 3 {
                r.u(1)?; // separate_colour_plane_flag
            }
            r.ue()?; // bit_depth_luma_minus8
            r.ue()?; // bit_depth_chroma_minus8
            r.u(1)?; // qpprime_y_zero_transform_bypass_flag
            if r.u(1)? == 1 {
                // seq_scaling_matrix_present_flag: each list present is
                // skipped by its delta_scale values (7.3.2.1.1.1).
                let lists = if chroma_format == 3 { 12 } else { 8 };
                for i in 0..lists {
                    if r.u(1)? == 1 {
                        let size = if i < 6 { 16 } else { 64 };
                        let (mut last, mut next) = (8i64, 8i64);
                        for _ in 0..size {
                            if next != 0 {
                                next = (last + r.se()? + 256) % 256;
                            }
                            last = if next == 0 { last } else { next };
                        }
                    }
                }
            }
        }
        let log2_max_frame_num = r.ue()? + 4;
        let poc_type = r.ue()?;
        let (mut log2_max_poc_lsb, mut delta_pic_order_always_zero) = (0, false);
        match poc_type {
            0 => log2_max_poc_lsb = r.ue()? + 4,
            1 => {
                delta_pic_order_always_zero = r.u(1)? == 1;
                r.se()?; // offset_for_non_ref_pic
                r.se()?; // offset_for_top_to_bottom_field
                for _ in 0..r.ue()? {
                    r.se()?; // offset_for_ref_frame
                }
            }
            2 => {}
            _ => return None,
        }
        r.ue()?; // max_num_ref_frames
        let gaps_bit = r.at;
        r.u(1)?;
        r.ue()?; // pic_width_in_mbs_minus1
        r.ue()?; // pic_height_in_map_units_minus1
        let frame_mbs_only = r.u(1)? == 1;
        // What follows matters only for `max_num_reorder_frames`; an SPS
        // read this far serves the slice headers either way.
        let max_num_reorder_frames = Self::vui_reorder(&mut r, frame_mbs_only);
        (log2_max_frame_num <= 16 && log2_max_poc_lsb <= 16).then_some(Self {
            gaps_bit,
            log2_max_frame_num,
            poc_type,
            log2_max_poc_lsb,
            delta_pic_order_always_zero,
            frame_mbs_only,
            max_num_reorder_frames,
        })
    }

    /// The rest of the SPS, up to the VUI's `max_num_reorder_frames`
    /// (E.1.1), when it has bitstream restrictions.
    fn vui_reorder(r: &mut BitReader<'_>, frame_mbs_only: bool) -> Option<u32> {
        if !frame_mbs_only {
            r.u(1)?; // mb_adaptive_frame_field_flag
        }
        r.u(1)?; // direct_8x8_inference_flag
        if r.u(1)? == 1 {
            for _ in 0..4 {
                r.ue()?; // frame_crop_*_offset
            }
        }
        if r.u(1)? == 0 {
            return None; // no VUI
        }
        if r.u(1)? == 1 && r.u(8)? == 255 {
            r.u(32)?; // sar_width, sar_height
        }
        if r.u(1)? == 1 {
            r.u(1)?; // overscan_appropriate_flag
        }
        if r.u(1)? == 1 {
            r.u(4)?; // video_format, video_full_range_flag
            if r.u(1)? == 1 {
                r.u(24)?; // colour_primaries, transfer, matrix
            }
        }
        if r.u(1)? == 1 {
            r.ue()?; // chroma_sample_loc_type_top_field
            r.ue()?; // chroma_sample_loc_type_bottom_field
        }
        if r.u(1)? == 1 {
            r.u(32)?; // num_units_in_tick
            r.u(32)?; // time_scale
            r.u(1)?; // fixed_frame_rate_flag
        }
        let mut hrd = false;
        for _ in 0..2 {
            // nal_hrd_parameters_present_flag, then the VCL's (E.1.2).
            if r.u(1)? == 1 {
                hrd = true;
                let count = r.ue()? + 1;
                r.u(8)?; // bit_rate_scale, cpb_size_scale
                for _ in 0..count.min(32) {
                    r.ue()?; // bit_rate_value_minus1
                    r.ue()?; // cpb_size_value_minus1
                    r.u(1)?; // cbr_flag
                }
                r.u(20)?; // four delay and offset lengths
            }
        }
        if hrd {
            r.u(1)?; // low_delay_hrd_flag
        }
        r.u(1)?; // pic_struct_present_flag
        if r.u(1)? == 0 {
            return None; // no bitstream restrictions
        }
        r.u(1)?; // motion_vectors_over_pic_boundaries_flag
        for _ in 0..4 {
            r.ue()?; // max bytes, bits, and motion vector lengths
        }
        r.ue()
    }
}

/// Whether an H.264 keyframe's SPS says no picture is ever reordered
/// (bitstream restrictions with `max_num_reorder_frames` 0). Without it
/// FFmpeg's decoder guesses from the picture order, and the jump a
/// recovery frame makes over the frames it skips reads as reordering: it
/// then holds every later picture back a frame. An encoder that recovers
/// H.264 and whose SPS does not say so (one that cannot be checked here)
/// answers with a keyframe instead.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn says_no_reordering(frame: &[u8]) -> bool {
    let mut rbsp = Vec::new();
    units(Codec::H264, frame).any(|nal| {
        if nal.kind != 7 {
            return false;
        }
        let header = nal.start
            + if frame[nal.start..].starts_with(&[0, 0, 0, 1]) {
                4
            } else {
                3
            };
        unescape(&frame[header + 1..nal.end], &mut rbsp);
        Sps::read(&rbsp).and_then(|sps| sps.max_num_reorder_frames) == Some(0)
    })
}

/// What a slice header's reading needs of its PPS (7.3.2.2).
#[derive(Debug, Clone, Copy)]
struct Pps {
    bottom_field_pic_order_in_frame_present: bool,
    weighted_pred: bool,
    redundant_pic_cnt_present: bool,
}

impl Pps {
    fn read(rbsp: &[u8]) -> Option<Self> {
        let mut r = BitReader { data: rbsp, at: 0 };
        r.ue()?; // pic_parameter_set_id
        r.ue()?; // seq_parameter_set_id
        r.u(1)?; // entropy_coding_mode_flag
        let bottom_field_pic_order_in_frame_present = r.u(1)? == 1;
        if r.ue()? != 0 {
            return None; // slice groups
        }
        r.ue()?; // num_ref_idx_l0_default_active_minus1
        r.ue()?; // num_ref_idx_l1_default_active_minus1
        let weighted_pred = r.u(1)? == 1;
        r.u(2)?; // weighted_bipred_idc
        r.se()?; // pic_init_qp_minus26
        r.se()?; // pic_init_qs_minus26
        r.se()?; // chroma_qp_index_offset
        r.u(1)?; // deblocking_filter_control_present_flag
        r.u(1)?; // constrained_intra_pred_flag
        let redundant_pic_cnt_present = r.u(1)? == 1;
        Some(Self {
            bottom_field_pic_order_in_frame_present,
            weighted_pred,
            redundant_pic_cnt_present,
        })
    }
}

/// What a frame's slice header says of its references (7.3.3): what an
/// encoder that marks long-term references and does not say which needs
/// to hear of them (OpenH264).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slice {
    pub idr: bool,
    pub frame_num: u32,
    /// For an IDR, its `idr_pic_id`.
    pub idr_pic_id: Option<u32>,
    /// The frame is marked a long-term reference, with this
    /// `LongTermFrameIdx`.
    pub marked_long_term: Option<u32>,
    /// An earlier frame, by its `frame_num`, is marked a long-term
    /// reference with this `LongTermFrameIdx`.
    pub converted_long_term: Option<(u32, u32)>,
    /// The frame refers to the long-term reference of this
    /// `LongTermPicNum` (its `LongTermFrameIdx`, for frames).
    pub refers_long_term: Option<u32>,
}

/// Reads the slice headers of an H.264 stream, frame by frame, following
/// its parameter sets as they pass. Frames only: a stream with fields,
/// slice groups, B slices or weighted prediction is not read.
#[derive(Default)]
pub struct SliceReader {
    sps: Option<Sps>,
    pps: Option<Pps>,
    rbsp: Vec<u8>,
}

impl SliceReader {
    /// The first slice of `frame` (Annex B), after any parameter sets in
    /// front of it; `None` when there is none, or it cannot be read.
    pub fn read(&mut self, frame: &[u8]) -> Option<Slice> {
        for nal in units(Codec::H264, frame) {
            let header = nal.start
                + if frame[nal.start..].starts_with(&[0, 0, 0, 1]) {
                    4
                } else {
                    3
                };
            let ref_idc = frame[header] >> 5 & 3;
            // A slice's header is in its first bytes; the rest is the
            // picture, and not copied.
            let end = if matches!(nal.kind, 1 | 5) {
                nal.end.min(header + 1 + 256)
            } else {
                nal.end
            };
            unescape(&frame[header + 1..end], &mut self.rbsp);
            match nal.kind {
                7 => self.sps = Sps::read(&self.rbsp),
                8 => self.pps = Pps::read(&self.rbsp),
                1 | 5 => return self.slice(nal.kind == 5, ref_idc != 0),
                _ => {}
            }
        }
        None
    }

    fn slice(&self, idr: bool, reference: bool) -> Option<Slice> {
        let (sps, pps) = (self.sps?, self.pps?);
        let mut r = BitReader {
            data: &self.rbsp,
            at: 0,
        };
        r.ue()?; // first_mb_in_slice
        let kind = r.ue()? % 5;
        r.ue()?; // pic_parameter_set_id
        let frame_num = r.u(sps.log2_max_frame_num)?;
        if !sps.frame_mbs_only && r.u(1)? == 1 {
            return None; // a field
        }
        let idr_pic_id = if idr { Some(r.ue()?) } else { None };
        if sps.poc_type == 0 {
            r.u(sps.log2_max_poc_lsb)?;
            if pps.bottom_field_pic_order_in_frame_present {
                r.se()?;
            }
        } else if sps.poc_type == 1 && !sps.delta_pic_order_always_zero {
            r.se()?;
            if pps.bottom_field_pic_order_in_frame_present {
                r.se()?;
            }
        }
        if pps.redundant_pic_cnt_present {
            r.ue()?;
        }
        let mut refers_long_term = None;
        match kind {
            // P and SP.
            0 | 3 => {
                if r.u(1)? == 1 {
                    r.ue()?; // num_ref_idx_l0_active_minus1
                }
                if r.u(1)? == 1 {
                    loop {
                        match r.ue()? {
                            0 | 1 => {
                                r.ue()?;
                            }
                            2 => {
                                let num = r.ue()?;
                                refers_long_term.get_or_insert(num);
                            }
                            3 => break,
                            _ => return None,
                        }
                    }
                }
                if pps.weighted_pred {
                    return None;
                }
            }
            // I and SI.
            2 | 4 => {}
            _ => return None, // B
        }
        let (mut marked_long_term, mut converted_long_term) = (None, None);
        let max_frame_num = 1u32 << sps.log2_max_frame_num;
        if reference {
            if idr {
                r.u(1)?; // no_output_of_prior_pics_flag
                if r.u(1)? == 1 {
                    marked_long_term = Some(0);
                }
            } else if r.u(1)? == 1 {
                loop {
                    match r.ue()? {
                        0 => break,
                        1 | 2 | 4 => {
                            r.ue()?;
                        }
                        3 => {
                            // A short-term frame made long-term: the
                            // frame `difference_of_pic_nums_minus1 + 1`
                            // before this one.
                            let back = r.ue()? + 1;
                            let index = r.ue()?;
                            let frame =
                                (frame_num + max_frame_num - back % max_frame_num) % max_frame_num;
                            converted_long_term = Some((frame, index));
                        }
                        5 => {}
                        6 => marked_long_term = Some(r.ue()?),
                        _ => return None,
                    }
                }
            }
        }
        Some(Slice {
            idr,
            frame_num,
            idr_pic_id,
            marked_long_term,
            converted_long_term,
            refers_long_term,
        })
    }
}

/// Reads bits, most significant first.
struct BitReader<'a> {
    data: &'a [u8],
    at: usize,
}

impl BitReader<'_> {
    fn u(&mut self, bits: u32) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..bits {
            let byte = *self.data.get(self.at / 8)?;
            v = v << 1 | u32::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Some(v)
    }

    /// Unsigned Exp-Golomb.
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.u(1)? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + self.u(zeros)?)
    }

    /// Signed Exp-Golomb.
    fn se(&mut self) -> Option<i64> {
        let k = i64::from(self.ue()?);
        Some(if k % 2 == 1 { (k + 1) / 2 } else { -(k / 2) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every H.264 keyframe a host that recovers sends goes through this:
    /// the SPS comes out the same but for the one flag, and the rest of
    /// the frame as it was.
    #[test]
    fn an_sps_is_rewritten_to_allow_frame_num_gaps_and_nothing_else() {
        let frame = include_bytes!("../../../pace-viewer/probe/h264.264");
        let mut out = Vec::new();
        assert!(allow_frame_num_gaps(frame, &mut out));
        let sps = |data: &[u8]| {
            let nal = units(Codec::H264, data).find(|n| n.kind == 7).unwrap();
            let body = &data[nal.start + 5..nal.end];
            let mut rbsp = Vec::new();
            unescape(body, &mut rbsp);
            rbsp
        };
        let (before, after) = (sps(frame), sps(&out));
        let bit = gaps_flag_bit(&before).unwrap();
        assert_eq!(before.len(), after.len());
        for (i, (a, b)) in before.iter().zip(&after).enumerate() {
            let flag = if i == bit / 8 { 0x80u8 >> (bit % 8) } else { 0 };
            assert_eq!(a | flag, *b, "byte {i}");
        }
        assert_eq!(before[bit / 8] & (0x80 >> (bit % 8)), 0);
        // What follows the SPS is untouched.
        let rest = |data: &[u8]| {
            let pps = units(Codec::H264, data).find(|n| n.kind == 8).unwrap();
            data[pps.start..].to_vec()
        };
        assert_eq!(rest(frame), rest(&out));
        // Once allowed, there is nothing to do.
        assert!(!allow_frame_num_gaps(&out.clone(), &mut out));
        // NVENC's and OpenH264's SPS say no picture is reordered, as the
        // VUI is read past every field before it.
        assert!(says_no_reordering(frame));
        assert!(says_no_reordering(include_bytes!(
            "../../../pace-viewer/probe/h264-baseline.264"
        )));
        assert!(says_no_reordering(include_bytes!(
            "../../../pace-protocol/assets/h264-recovery-probe.h264"
        )));
        // Emulation prevention survives the round trip.
        let escaped = [0x67, 0, 0, 3, 1, 0, 0, 3, 0, 5];
        let (mut rbsp, mut again) = (Vec::new(), Vec::new());
        unescape(&escaped, &mut rbsp);
        assert_eq!(rbsp, [0x67, 0, 0, 1, 0, 0, 0, 5]);
        escape(&rbsp, &mut again);
        assert_eq!(again, escaped);
    }

    #[test]
    fn a_level_is_written_into_the_parameter_sets_and_nothing_else() {
        // What an M1 Pro's encoder made of 1776x1152, told 120 frames a
        // second at 28 Mb/s and then eight times as much.
        let sps = |tier: u8, level: u8| {
            let mut s = vec![
                0, 0, 0, 1, 0x42, 1, 3, tier, 0x60, 0, 0, 3, 0, 0xb0, 0, 0, 3, 0,
            ];
            s.extend([0, 3, 0, level, 0, 0, 0xa0, 3, 0x78, 0x80, 0x12, 5, 0x88]);
            s
        };
        let vps = |tier: u8, level: u8| {
            let mut v = vec![
                0, 0, 0, 1, 0x40, 1, 0x0c, 1, 0xff, 0xff, tier, 0x60, 0, 0, 3, 0,
            ];
            v.extend([0xb0, 0, 0, 3, 0, 0, 3, 0, level, 0x15, 0xc0, 0x90]);
            v
        };
        let mut told = [vps(0x21, 0xba), sps(0x21, 0xba)].concat();
        Level::of(1776, 1152, 120, 28_000).write(&mut told);
        assert_eq!(told, [vps(1, 0x99), sps(1, 0x99)].concat());
    }

    #[test]
    fn a_keyframe_without_its_parameter_sets_gets_them_back() {
        let sps = [0, 0, 0, 1, 0x67, 1, 2];
        let pps = [0, 0, 1, 0x68, 3];
        let idr = [0, 0, 0, 1, 0x65, 9, 9, 9];
        let p = [0, 0, 0, 1, 0x41, 7];
        let first: Vec<u8> = [&sps[..], &pps, &idr].concat();

        let mut sets = ParameterSets::default();
        assert_eq!(sets.ensure(Codec::H264, &first, true), &first[..]);
        assert_eq!(sets.ensure(Codec::H264, &p, false), &p[..]);
        // A bare IDR comes out with SPS and PPS in front, each behind a
        // four-byte start code.
        let fixed = sets.ensure(Codec::H264, &idr, true).to_vec();
        let kinds: Vec<u8> = units(Codec::H264, &fixed).map(|n| n.kind).collect();
        assert_eq!(kinds, [7, 8, 5]);
        assert_eq!(&fixed[..7], &sps);
        assert_eq!(&fixed[7..12], &[0, 0, 0, 1, 0x68]);
        assert!(Contents::of(Codec::H264, &fixed).parameter_sets());

        // HEVC: VPS, SPS, PPS and an IDR slice.
        let hevc = [
            0, 0, 0, 1, 0x40, 1, 0, 0, 0, 1, 0x42, 1, 0, 0, 0, 1, 0x44, 1, 0, 0, 0, 1, 0x26, 1,
        ];
        let c = Contents::of(Codec::Hevc, &hevc);
        assert!(c.parameter_sets() && c.idr);
    }
}
