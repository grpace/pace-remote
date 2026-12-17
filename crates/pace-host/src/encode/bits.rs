//! The parameter sets and slice headers of an H.264 or HEVC stream, and
//! the sequence and frame headers of an AV1 one, as bits. VA-API has the application write them for drivers that ask
//! (`VAConfigAttribEncPackedHeaders`): the driver codes the pictures, and
//! the headers around them must say exactly what it was told to code.
//!
//! So one description of the stream (`H264`, `Hevc`) is the source of
//! both: `vaapi.rs` fills the driver's parameter structures from it, and
//! the writers here turn the same values into the header syntax of
//! ITU-T H.264 (sections 7.3.2.1, 7.3.2.2 and 7.3.3) and H.265 (7.3.2.1 to
//! 7.3.2.3 and 7.3.6.1). The streams are as plain as a live stream can be:
//! one slice a picture, one reference picture (the frame before), no
//! reordering, and BT.709 limited-range color tags.

/// Writes bits, most significant first.
#[derive(Default)]
pub struct Bits {
    bytes: Vec<u8>,
    /// Bits used of the last byte: 0 when it is full or there is none.
    used: u8,
}

impl Bits {
    pub fn u(&mut self, bits: u32, value: u32) {
        debug_assert!(bits <= 32 && (bits == 32 || value >> bits == 0));
        for i in (0..bits).rev() {
            if self.used == 0 {
                self.bytes.push(0);
            }
            let bit = ((value >> i) & 1) as u8;
            let last = self.bytes.len() - 1;
            self.bytes[last] |= bit << (7 - self.used);
            self.used = (self.used + 1) % 8;
        }
    }

    pub fn flag(&mut self, on: bool) {
        self.u(1, on as u32);
    }

    /// Unsigned Exp-Golomb.
    pub fn ue(&mut self, value: u32) {
        let v = value as u64 + 1;
        let bits = 64 - v.leading_zeros();
        self.u(bits - 1, 0);
        // `bits` is at most 33; the top bit of `v` is its leading one.
        if bits > 32 {
            self.u(1, 1);
            self.u(32, (v & 0xffff_ffff) as u32);
        } else {
            self.u(bits, v as u32);
        }
    }

    /// Signed Exp-Golomb.
    pub fn se(&mut self, value: i32) {
        let mapped = if value > 0 {
            2 * value as u32 - 1
        } else {
            2 * value.unsigned_abs()
        };
        self.ue(mapped);
    }

    /// How many bits have been written.
    fn bit_len(&self) -> u32 {
        match self.used {
            0 => self.bytes.len() as u32 * 8,
            used => (self.bytes.len() as u32 - 1) * 8 + used as u32,
        }
    }

    /// `rbsp_trailing_bits`: a one, then zeros to the byte's end.
    pub fn trailing(&mut self) {
        self.u(1, 1);
        while self.used != 0 {
            self.u(1, 0);
        }
    }
}

/// Appends one NAL unit to `out`: a start code, the header, and the
/// payload with emulation prevention bytes (a 3 after any two zeros that
/// a 0, 1, 2 or 3 would follow, so no start code appears inside).
/// Returns the unit's length in bits, as the payload's bits were counted:
/// a slice header ends mid-byte, and the driver appends the picture there.
fn nal(out: &mut Vec<u8>, long_start: bool, header: &[u8], payload: &Bits) -> u32 {
    let before = out.len();
    if long_start {
        out.push(0);
    }
    out.extend_from_slice(&[0, 0, 1]);
    out.extend_from_slice(header);
    let mut zeros = 0;
    for &byte in &payload.bytes {
        if zeros >= 2 && byte <= 3 {
            out.push(3);
            zeros = 0;
        }
        out.push(byte);
        zeros = if byte == 0 { zeros + 1 } else { 0 };
    }
    let whole = (out.len() - before) as u32 * 8;
    match payload.used {
        0 => whole,
        used => whole - (8 - used as u32),
    }
}

/// The color tags every encoder here writes: BT.709, limited range.
fn color_description(b: &mut Bits) {
    b.flag(true); // video_signal_type_present_flag
    b.u(3, 5); // video_format: unspecified
    b.flag(false); // video_full_range_flag
    b.flag(true); // colour_description_present_flag
    b.u(8, 1); // colour_primaries: BT.709
    b.u(8, 1); // transfer_characteristics
    b.u(8, 1); // matrix_coefficients
}

/// An H.264 stream's fixed values. `width` and `height` are the picture's;
/// the coded size is those rounded up to whole macroblocks, cropped back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct H264 {
    pub width: u32,
    pub height: u32,
    /// 100 High, 77 Main, 66 Constrained Baseline.
    pub profile_idc: u8,
    pub level_idc: u8,
    pub pic_init_qp: u8,
    /// How many reference frames a decoder keeps, 1 to 8. With more than
    /// one, a frame may skip frame numbers (`slice_header`), which the
    /// SPS then says is allowed.
    pub max_ref_frames: u8,
}

pub const H264_LOG2_MAX_FRAME_NUM: u32 = 8;
pub const H264_LOG2_MAX_POC_LSB: u32 = 8;

impl H264 {
    pub fn width_in_mbs(&self) -> u32 {
        self.width.div_ceil(16)
    }

    pub fn height_in_mbs(&self) -> u32 {
        self.height.div_ceil(16)
    }

    /// Cropping at the right and bottom, in chroma samples (two pixels).
    pub fn crop(&self) -> (u32, u32) {
        (
            (self.width_in_mbs() * 16 - self.width) / 2,
            (self.height_in_mbs() * 16 - self.height) / 2,
        )
    }

    /// CABAC entropy coding: every profile but Baseline.
    pub fn cabac(&self) -> bool {
        self.profile_idc != 66
    }

    /// The 8x8 transform: High profile only.
    pub fn transform_8x8(&self) -> bool {
        self.profile_idc == 100
    }

    /// Table A-1: a level, the macroblocks of the largest frame it takes,
    /// macroblocks a second, and the macroblocks its decoded picture buffer
    /// holds.
    const LEVELS: [(u8, u32, u64, u32); 11] = [
        (30, 1_620, 40_500, 8_100),
        (31, 3_600, 108_000, 18_000),
        (32, 5_120, 216_000, 20_480),
        (40, 8_192, 245_760, 32_768),
        (42, 8_704, 522_240, 34_816),
        (50, 22_080, 589_824, 110_400),
        (51, 36_864, 983_040, 184_320),
        (52, 36_864, 2_073_600, 184_320),
        (60, 139_264, 4_177_920, 696_320),
        (61, 139_264, 8_355_840, 696_320),
        (62, 139_264, 16_711_680, 696_320),
    ];

    /// The level a picture size and frame rate need (table A-1), by
    /// macroblocks a second and macroblocks a frame.
    pub fn level_for(width: u32, height: u32, fps: u32) -> u8 {
        Self::level_holding(width, height, fps, 1).0
    }

    /// The level for a stream that keeps `refs` reference frames, and how
    /// many it then keeps: the smallest level that takes the picture and
    /// whose decoded picture buffer holds the frames, as the NVENC shim
    /// chooses (`h264_level`), and for its reason: a decoder that sizes
    /// its buffer by the level would let go of the frame a recovery frame
    /// refers back to. No level above 5.2 is taken for room alone; where
    /// the highest tried holds fewer frames, that many are kept.
    pub fn level_holding(width: u32, height: u32, fps: u32, refs: u8) -> (u8, u8) {
        let mbs = (width.div_ceil(16) * height.div_ceil(16)).max(1);
        let rate = mbs as u64 * fps.max(1) as u64;
        let holds = |level: &(u8, u32, u64, u32)| (level.3 / mbs).clamp(1, 16) as u8;
        let last = Self::LEVELS.len() - 1;
        let first = Self::LEVELS
            .iter()
            .position(|(_, frame, second, _)| mbs <= *frame && rate <= *second)
            .unwrap_or(last);
        // 5.2 is the eighth of the table.
        let tried = &Self::LEVELS[first..=first.max(7)];
        let refs = refs.clamp(1, holds(&tried[tried.len() - 1]));
        let level = tried.iter().find(|level| holds(level) >= refs);
        (level.map_or(Self::LEVELS[last].0, |level| level.0), refs)
    }

    /// SPS and PPS, each behind a four-byte start code. Returns the length
    /// in bits.
    pub fn parameter_sets(&self, out: &mut Vec<u8>) -> u32 {
        let mut b = Bits::default();
        b.u(8, self.profile_idc as u32);
        // Constrained Baseline is Baseline with constraint_set1; Main sets
        // it too, as every Main stream without B frames may.
        let (set0, set1) = match self.profile_idc {
            66 => (true, true),
            77 => (false, true),
            _ => (false, false),
        };
        b.flag(set0);
        b.flag(set1);
        b.u(6, 0); // constraint_set2 to 5, reserved_zero_2bits
        b.u(8, self.level_idc as u32);
        b.ue(0); // seq_parameter_set_id
        if self.profile_idc == 100 {
            b.ue(1); // chroma_format_idc: 4:2:0
            b.ue(0); // bit_depth_luma_minus8
            b.ue(0); // bit_depth_chroma_minus8
            b.flag(false); // qpprime_y_zero_transform_bypass_flag
            b.flag(false); // seq_scaling_matrix_present_flag
        }
        let refs = self.max_ref_frames.clamp(1, 8) as u32;
        b.ue(H264_LOG2_MAX_FRAME_NUM - 4);
        b.ue(0); // pic_order_cnt_type
        b.ue(H264_LOG2_MAX_POC_LSB - 4);
        b.ue(refs); // max_num_ref_frames
        b.flag(refs > 1); // gaps_in_frame_num_value_allowed_flag
        b.ue(self.width_in_mbs() - 1);
        b.ue(self.height_in_mbs() - 1);
        b.flag(true); // frame_mbs_only_flag
        b.flag(true); // direct_8x8_inference_flag
        let (right, bottom) = self.crop();
        b.flag(right != 0 || bottom != 0);
        if right != 0 || bottom != 0 {
            b.ue(0);
            b.ue(right);
            b.ue(0);
            b.ue(bottom);
        }
        b.flag(true); // vui_parameters_present_flag
        b.flag(false); // aspect_ratio_info_present_flag
        b.flag(false); // overscan_info_present_flag
        color_description(&mut b);
        b.flag(false); // chroma_loc_info_present_flag
        b.flag(false); // timing_info_present_flag
        b.flag(false); // nal_hrd_parameters_present_flag
        b.flag(false); // vcl_hrd_parameters_present_flag
        b.flag(false); // pic_struct_present_flag
        b.flag(true); // bitstream_restriction_flag
        b.flag(true); // motion_vectors_over_pic_boundaries_flag
        b.ue(0); // max_bytes_per_pic_denom
        b.ue(0); // max_bits_per_mb_denom
        b.ue(15); // log2_max_mv_length_horizontal
        b.ue(15); // log2_max_mv_length_vertical
        b.ue(0); // max_num_reorder_frames: pictures come out as they go in
        b.ue(refs); // max_dec_frame_buffering
        b.trailing();
        let mut bits = nal(out, true, &[0x67], &b);

        let mut b = Bits::default();
        b.ue(0); // pic_parameter_set_id
        b.ue(0); // seq_parameter_set_id
        b.flag(self.cabac()); // entropy_coding_mode_flag
        b.flag(false); // bottom_field_pic_order_in_frame_present_flag
        b.ue(0); // num_slice_groups_minus1
        b.ue(0); // num_ref_idx_l0_default_active_minus1
        b.ue(0); // num_ref_idx_l1_default_active_minus1
        b.flag(false); // weighted_pred_flag
        b.u(2, 0); // weighted_bipred_idc
        b.se(self.pic_init_qp as i32 - 26);
        b.se(0); // pic_init_qs_minus26
        b.se(0); // chroma_qp_index_offset
        b.flag(true); // deblocking_filter_control_present_flag
        b.flag(false); // constrained_intra_pred_flag
        b.flag(false); // redundant_pic_cnt_present_flag
        if self.transform_8x8() {
            b.flag(true); // transform_8x8_mode_flag
            b.flag(false); // pic_scaling_matrix_present_flag
            b.se(0); // second_chroma_qp_index_offset
        }
        b.trailing();
        bits += nal(out, true, &[0x68], &b);
        bits
    }

    /// The header of a picture's one slice: an IDR picture's, or a P
    /// picture's that predicts from the frame numbered `ref_frame_num`.
    /// That is the frame before it, which a decoder puts first in its list
    /// unasked, except in a recovery frame, which refers back past frames
    /// a viewer lost and says so (`ref_pic_list_modification`); the
    /// decoder takes the numbers between as frames it never had. Returns
    /// its length in bits; the driver puts the coded picture straight
    /// after.
    pub fn slice_header(
        &self,
        out: &mut Vec<u8>,
        idr: bool,
        frame_num: u32,
        idr_pic_id: u32,
        poc: u32,
        ref_frame_num: Option<u32>,
    ) -> u32 {
        let mask = (1u32 << H264_LOG2_MAX_FRAME_NUM) - 1;
        let cur_fn = frame_num & mask;
        let mut b = Bits::default();
        b.ue(0); // first_mb_in_slice
        b.ue(if idr { 7 } else { 5 }); // slice_type: I or P, for the whole picture
        b.ue(0); // pic_parameter_set_id
        b.u(H264_LOG2_MAX_FRAME_NUM, cur_fn);
        if idr {
            b.ue(idr_pic_id);
        }
        b.u(
            H264_LOG2_MAX_POC_LSB,
            poc & ((1 << H264_LOG2_MAX_POC_LSB) - 1),
        );
        if !idr {
            b.flag(false); // num_ref_idx_active_override_flag
            // How many frame numbers back the reference is: more than one
            // puts it first in the list by name.
            let diff = ref_frame_num.map(|r| cur_fn.wrapping_sub(r & mask) & mask);
            if let Some(d) = diff
                && d > 1
            {
                b.flag(true); // ref_pic_list_modification_flag_l0
                b.ue(0); // modification_of_pic_nums_idc: subtract
                b.ue(d - 1); // abs_diff_pic_num_minus1
                b.ue(3); // end of modification loop
            } else {
                b.flag(false); // ref_pic_list_modification_flag_l0
            }
        }
        // dec_ref_pic_marking: every picture is a reference.
        if idr {
            b.flag(false); // no_output_of_prior_pics_flag
            b.flag(false); // long_term_reference_flag
        } else {
            b.flag(false); // adaptive_ref_pic_marking_mode_flag
        }
        if self.cabac() && !idr {
            b.ue(0); // cabac_init_idc
        }
        b.se(0); // slice_qp_delta: the driver's rate control sets the real one
        b.ue(0); // disable_deblocking_filter_idc
        b.se(0); // slice_alpha_c0_offset_div2
        b.se(0); // slice_beta_offset_div2
        // nal_ref_idc 3 and type 5 for IDR; 2 and type 1 otherwise.
        nal(out, false, &[if idr { 0x65 } else { 0x41 }], &b)
    }
}

/// An HEVC stream's fixed values: Main profile, 8 bits, 4:2:0. The block
/// sizes and tools are what the driver says its hardware uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hevc {
    pub width: u32,
    pub height: u32,
    /// `general_level_idc`: thirty times the level.
    pub level_idc: u8,
    pub log2_min_cb: u32,
    pub log2_ctb: u32,
    pub log2_min_tb: u32,
    pub log2_max_tb: u32,
    pub max_th_depth_inter: u32,
    pub max_th_depth_intra: u32,
    pub amp: bool,
    pub sao: bool,
    pub temporal_mvp: bool,
    pub strong_intra_smoothing: bool,
    pub sign_data_hiding: bool,
    pub transform_skip: bool,
    pub cu_qp_delta: bool,
    pub pic_init_qp: u8,
    /// 4:4:4 under the Main 4:4:4 profile (format range extensions),
    /// instead of 4:2:0 under Main.
    pub chroma444: bool,
    /// How many reference pictures a decoder keeps, 1 to 8: each slice
    /// header names them (`slice_header`).
    pub max_ref_frames: u8,
}

pub const HEVC_LOG2_MAX_POC_LSB: u32 = 8;

/// Table A.8: `general_level_idc`, the luma samples of the largest picture
/// the level takes, and luma samples a second.
const HEVC_LEVELS: [(u8, u64, u64); 9] = [
    (90, 552_960, 16_588_800),
    (93, 983_040, 33_177_600),
    (120, 2_228_224, 66_846_720),
    (123, 2_228_224, 133_693_440),
    (150, 8_912_896, 267_386_880),
    (153, 8_912_896, 534_773_760),
    (156, 8_912_896, 1_069_547_520),
    (180, 35_651_584, 1_069_547_520),
    (183, 35_651_584, 2_139_095_040),
];
/// Merge candidates a slice may use.
pub const HEVC_MERGE_CANDIDATES: u32 = 5;

impl Hevc {
    /// The coded size: the picture's, rounded up to whole minimum coding
    /// blocks.
    pub fn coded(&self) -> (u32, u32) {
        let block = 1 << self.log2_min_cb;
        (
            self.width.div_ceil(block) * block,
            self.height.div_ceil(block) * block,
        )
    }

    /// Coding tree blocks in a picture.
    pub fn ctus(&self) -> u32 {
        let (w, h) = self.coded();
        let ctb = 1 << self.log2_ctb;
        w.div_ceil(ctb) * h.div_ceil(ctb)
    }

    /// The level a picture size and frame rate need (table A.8), by luma
    /// samples a picture and a second, as `general_level_idc`.
    pub fn level_for(width: u32, height: u32, fps: u32) -> u8 {
        let samples = width as u64 * height as u64;
        let rate = samples * fps.max(1) as u64;
        HEVC_LEVELS
            .iter()
            .find(|(_, picture, second)| samples <= *picture && rate <= *second)
            .map_or(186, |l| l.0)
    }

    /// The most reference pictures a stream of this size and level may
    /// keep: one fewer than the decoded picture buffer its level gives a
    /// picture that large (A.4.2, MaxDpbSize), which is 6 pictures for one
    /// near the level's largest and up to 16 for a quarter of it.
    pub fn most_refs(&self) -> u8 {
        let largest = HEVC_LEVELS
            .iter()
            .find(|level| level.0 == self.level_idc)
            .map_or(35_651_584, |level| level.1);
        let (w, h) = self.coded();
        let size = w as u64 * h as u64;
        let buffer = if size <= largest / 4 {
            16
        } else if size <= largest / 2 {
            12
        } else if size <= largest / 4 * 3 {
            8
        } else {
            6
        };
        buffer - 1
    }

    fn profile_tier_level(&self, b: &mut Bits) {
        b.u(2, 0); // general_profile_space
        b.flag(false); // general_tier_flag: Main tier
        if self.chroma444 {
            b.u(5, 4); // general_profile_idc: format range extensions
            b.u(32, 0x0800_0000); // compatible with it (4) alone
        } else {
            b.u(5, 1); // general_profile_idc: Main
            // Compatible with Main (1) and Main 10 (2).
            b.u(32, 0x6000_0000);
        }
        b.flag(true); // general_progressive_source_flag
        b.flag(false); // general_interlaced_source_flag
        b.flag(true); // general_non_packed_constraint_flag
        b.flag(true); // general_frame_only_constraint_flag
        if self.chroma444 {
            // Main 4:4:4 (table A.2): 8 bits at most, any chroma.
            b.flag(true); // general_max_12bit_constraint_flag
            b.flag(true); // general_max_10bit_constraint_flag
            b.flag(true); // general_max_8bit_constraint_flag
            b.flag(false); // general_max_422chroma_constraint_flag
            b.flag(false); // general_max_420chroma_constraint_flag
            b.flag(false); // general_max_monochrome_constraint_flag
            b.flag(false); // general_intra_constraint_flag
            b.flag(false); // general_one_picture_only_constraint_flag
            b.flag(true); // general_lower_bit_rate_constraint_flag
            b.u(32, 0); // general_reserved_zero_34bits, and the bit after
            b.u(3, 0);
        } else {
            b.u(32, 0); // general_reserved_zero_43bits, and the bit after
            b.u(12, 0);
        }
        b.u(8, self.level_idc as u32);
    }

    /// VPS, SPS and PPS, each behind a four-byte start code. Returns the
    /// length in bits.
    pub fn parameter_sets(&self, out: &mut Vec<u8>) -> u32 {
        let mut b = Bits::default();
        b.u(4, 0); // vps_video_parameter_set_id
        b.flag(true); // vps_base_layer_internal_flag
        b.flag(true); // vps_base_layer_available_flag
        b.u(6, 0); // vps_max_layers_minus1
        b.u(3, 0); // vps_max_sub_layers_minus1
        b.flag(true); // vps_temporal_id_nesting_flag
        b.u(16, 0xffff);
        self.profile_tier_level(&mut b);
        let max_dpb_minus1 = self.max_ref_frames.clamp(1, 8) as u32;
        b.flag(true); // vps_sub_layer_ordering_info_present_flag
        b.ue(max_dpb_minus1); // vps_max_dec_pic_buffering_minus1: this picture and kept refs
        b.ue(0); // vps_max_num_reorder_pics
        b.ue(0); // vps_max_latency_increase_plus1
        b.u(6, 0); // vps_max_layer_id
        b.ue(0); // vps_num_layer_sets_minus1
        b.flag(false); // vps_timing_info_present_flag
        b.flag(false); // vps_extension_flag
        b.trailing();
        let mut bits = nal(out, true, &[0x40, 0x01], &b);

        let (coded_w, coded_h) = self.coded();
        let mut b = Bits::default();
        b.u(4, 0); // sps_video_parameter_set_id
        b.u(3, 0); // sps_max_sub_layers_minus1
        b.flag(true); // sps_temporal_id_nesting_flag
        self.profile_tier_level(&mut b);
        b.ue(0); // sps_seq_parameter_set_id
        if self.chroma444 {
            b.ue(3); // chroma_format_idc: 4:4:4
            b.flag(false); // separate_colour_plane_flag
        } else {
            b.ue(1); // chroma_format_idc: 4:2:0
        }
        b.ue(coded_w);
        b.ue(coded_h);
        // The window is counted in chroma samples: two pixels each in
        // 4:2:0, one in 4:4:4.
        let unit = if self.chroma444 { 1 } else { 2 };
        let (right, bottom) = (
            (coded_w - self.width) / unit,
            (coded_h - self.height) / unit,
        );
        b.flag(right != 0 || bottom != 0); // conformance_window_flag
        if right != 0 || bottom != 0 {
            b.ue(0);
            b.ue(right);
            b.ue(0);
            b.ue(bottom);
        }
        b.ue(0); // bit_depth_luma_minus8
        b.ue(0); // bit_depth_chroma_minus8
        b.ue(HEVC_LOG2_MAX_POC_LSB - 4);
        b.flag(true); // sps_sub_layer_ordering_info_present_flag
        b.ue(max_dpb_minus1); // sps_max_dec_pic_buffering_minus1
        b.ue(0); // sps_max_num_reorder_pics
        b.ue(0); // sps_max_latency_increase_plus1
        b.ue(self.log2_min_cb - 3);
        b.ue(self.log2_ctb - self.log2_min_cb);
        b.ue(self.log2_min_tb - 2);
        b.ue(self.log2_max_tb - self.log2_min_tb);
        b.ue(self.max_th_depth_inter);
        b.ue(self.max_th_depth_intra);
        b.flag(false); // scaling_list_enabled_flag
        b.flag(self.amp);
        b.flag(self.sao);
        b.flag(false); // pcm_enabled_flag
        b.ue(0); // num_short_term_ref_pic_sets: each slice carries its own
        b.flag(false); // long_term_ref_pics_present_flag
        b.flag(self.temporal_mvp);
        b.flag(self.strong_intra_smoothing);
        b.flag(true); // vui_parameters_present_flag
        b.flag(false); // aspect_ratio_info_present_flag
        b.flag(false); // overscan_info_present_flag
        color_description(&mut b);
        b.flag(false); // chroma_loc_info_present_flag
        b.flag(false); // neutral_chroma_indication_flag
        b.flag(false); // field_seq_flag
        b.flag(false); // frame_field_info_present_flag
        b.flag(false); // default_display_window_flag
        b.flag(false); // vui_timing_info_present_flag
        b.flag(true); // bitstream_restriction_flag
        b.flag(false); // tiles_fixed_structure_flag
        b.flag(true); // motion_vectors_over_pic_boundaries_flag
        b.flag(true); // restricted_ref_pic_lists_flag
        b.ue(0); // min_spatial_segmentation_idc
        b.ue(0); // max_bytes_per_pic_denom
        b.ue(0); // max_bits_per_min_cu_denom
        b.ue(15); // log2_max_mv_length_horizontal
        b.ue(15); // log2_max_mv_length_vertical
        b.flag(false); // sps_extension_present_flag
        b.trailing();
        bits += nal(out, true, &[0x42, 0x01], &b);

        let mut b = Bits::default();
        b.ue(0); // pps_pic_parameter_set_id
        b.ue(0); // pps_seq_parameter_set_id
        b.flag(false); // dependent_slice_segments_enabled_flag
        b.flag(false); // output_flag_present_flag
        b.u(3, 0); // num_extra_slice_header_bits
        b.flag(self.sign_data_hiding);
        b.flag(false); // cabac_init_present_flag
        b.ue(0); // num_ref_idx_l0_default_active_minus1
        b.ue(0); // num_ref_idx_l1_default_active_minus1
        b.se(self.pic_init_qp as i32 - 26);
        b.flag(false); // constrained_intra_pred_flag
        b.flag(self.transform_skip);
        b.flag(self.cu_qp_delta);
        if self.cu_qp_delta {
            b.ue(0); // diff_cu_qp_delta_depth: a quantizer for each tree block
        }
        b.se(0); // pps_cb_qp_offset
        b.se(0); // pps_cr_qp_offset
        b.flag(false); // pps_slice_chroma_qp_offsets_present_flag
        b.flag(false); // weighted_pred_flag
        b.flag(false); // weighted_bipred_flag
        b.flag(false); // transquant_bypass_enabled_flag
        b.flag(false); // tiles_enabled_flag
        b.flag(false); // entropy_coding_sync_enabled_flag
        b.flag(true); // pps_loop_filter_across_slices_enabled_flag
        b.flag(false); // deblocking_filter_control_present_flag
        b.flag(false); // pps_scaling_list_data_present_flag
        b.flag(false); // lists_modification_present_flag
        b.ue(0); // log2_parallel_merge_level_minus2
        b.flag(false); // slice_segment_header_extension_present_flag
        b.flag(false); // pps_extension_present_flag
        b.trailing();
        bits += nal(out, true, &[0x44, 0x01], &b);
        bits
    }

    /// The header of a picture's one slice segment: an IDR picture's, or a
    /// P picture's that predicts from the picture numbered `dpb_pocs[0]`
    /// and has the decoder keep the others (newest first), which a later
    /// recovery frame may refer back to; a decoder lets go of every picture
    /// the header leaves out. Returns its length in bits, which ends on a
    /// byte, as HEVC's does.
    pub fn slice_header(&self, out: &mut Vec<u8>, idr: bool, poc: u32, dpb_pocs: &[u32]) -> u32 {
        let mut b = Bits::default();
        b.flag(true); // first_slice_segment_in_pic_flag
        if idr {
            b.flag(false); // no_output_of_prior_pics_flag
        }
        b.ue(0); // slice_pic_parameter_set_id
        b.ue(if idr { 2 } else { 1 }); // slice_type: I or P
        if !idr {
            b.u(
                HEVC_LOG2_MAX_POC_LSB,
                poc & ((1 << HEVC_LOG2_MAX_POC_LSB) - 1),
            );
            b.flag(false); // short_term_ref_pic_set_sps_flag
            // short_term_ref_pic_set(0): all kept negative refs in descending
            // POC order; only dpb_pocs[0] is predicted from by this picture.
            b.ue(dpb_pocs.len() as u32); // num_negative_pics
            b.ue(0); // num_positive_pics
            let mut prev = poc;
            for (i, &ref_poc) in dpb_pocs.iter().enumerate() {
                b.ue(prev.wrapping_sub(ref_poc).saturating_sub(1)); // delta_poc_s0_minus1
                b.flag(i == 0); // used_by_curr_pic_s0_flag
                prev = ref_poc;
            }
            if self.temporal_mvp {
                b.flag(true); // slice_temporal_mvp_enabled_flag
            }
        }
        if self.sao {
            b.flag(true); // slice_sao_luma_flag
            b.flag(true); // slice_sao_chroma_flag
        }
        if !idr {
            b.flag(false); // num_ref_idx_active_override_flag
            b.ue(5 - HEVC_MERGE_CANDIDATES); // five_minus_max_num_merge_cand
        }
        b.se(0); // slice_qp_delta: the driver's rate control sets the real one
        // Deblocking is on, so this flag is present.
        b.flag(true); // slice_loop_filter_across_slices_enabled_flag
        b.trailing(); // byte_alignment
        // IDR_W_RADL (19) or TRAIL_R (1), layer 0, temporal ID 0.
        nal(out, false, &[if idr { 0x26 } else { 0x02 }, 0x01], &b)
    }
}

/// AV1's levels (Annex A): `seq_level_idx`, the most luma samples in a
/// picture, and the most a second.
const AV1_LEVELS: [(u8, u64, u64); 14] = [
    (0, 147_456, 4_423_680),
    (1, 278_784, 8_363_520),
    (4, 665_856, 19_975_680),
    (5, 1_065_024, 31_950_720),
    (8, 2_359_296, 70_778_880),
    (9, 2_359_296, 141_557_760),
    (12, 8_912_896, 267_386_880),
    (13, 8_912_896, 534_773_760),
    (14, 8_912_896, 1_069_547_520),
    (15, 8_912_896, 1_069_547_520),
    (16, 35_651_584, 1_069_547_520),
    (17, 35_651_584, 2_139_095_040),
    (18, 35_651_584, 4_278_190_080),
    (19, 35_651_584, 4_278_190_080),
];

/// The widest picture one AV1 tile may be, and the most it may hold. The
/// stream here is one tile, so these bound the picture.
pub const AV1_MAX_TILE_WIDTH: u32 = 4096;
pub const AV1_MAX_TILE_AREA: u32 = 4096 * 2304;

/// What the frame header's writer tells the driver: where it may rewrite
/// the values its rate control chooses, in the header as written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Av1Offsets {
    pub qindex_bit: u32,
    pub loop_filter_bit: u32,
    pub cdef_bit: u32,
    pub cdef_bits: u32,
    /// The byte the OBU's size field starts at.
    pub obu_size_byte: u32,
    /// The frame header OBU in bits, trailing bit included.
    pub header_bits: u32,
}

/// An AV1 stream's fixed values, as plain as a live stream can be: one
/// tile, one reference (the frame before), no reordering, no tool the
/// driver would have to be asked about, and BT.709 limited-range tags.
/// Written from the AV1 specification, sections 5.5 and 5.9.
#[derive(Debug, Clone, Copy)]
pub struct Av1 {
    pub width: u32,
    pub height: u32,
    pub level_idx: u8,
    /// `TX_MODE_SELECT` where the driver has it, else `TX_MODE_LARGEST`.
    pub tx_select: bool,
    /// The bytes of the frame header's `obu_size` field.
    pub obu_size_bytes: u8,
}

/// What the frame header starts with; the driver's rate control replaces
/// them.
pub const AV1_BASE_QINDEX: u8 = 128;
pub const AV1_FILTER_LEVEL: u8 = 16;

const AV1_ORDER_HINT_BITS: u32 = 8;

impl Av1 {
    pub fn level_for(width: u32, height: u32, fps: u32) -> u8 {
        let pixels = width as u64 * height as u64;
        AV1_LEVELS
            .iter()
            .find(|(_, picture, second)| pixels <= *picture && pixels * fps as u64 <= *second)
            .map_or(19, |(index, ..)| *index)
    }

    /// Superblocks (64 by 64) across and down.
    pub fn superblocks(&self) -> (u32, u32) {
        (self.width.div_ceil(64), self.height.div_ceil(64))
    }

    /// Appends a sequence header OBU to `out`; returns its length in bits.
    pub fn sequence_header(&self, out: &mut Vec<u8>) -> u32 {
        let mut b = Bits::default();
        b.u(3, 0); // seq_profile: Main
        b.flag(false); // still_picture
        b.flag(false); // reduced_still_picture_header
        b.flag(false); // timing_info_present_flag
        b.flag(false); // initial_display_delay_present_flag
        b.u(5, 0); // operating_points_cnt_minus_1
        b.u(12, 0); // operating_point_idc[0]
        b.u(5, self.level_idx as u32);
        if self.level_idx > 7 {
            b.flag(false); // seq_tier[0]
        }
        b.u(4, 15); // frame_width_bits_minus_1
        b.u(4, 15); // frame_height_bits_minus_1
        b.u(16, self.width - 1);
        b.u(16, self.height - 1);
        b.flag(false); // frame_id_numbers_present_flag
        b.flag(false); // use_128x128_superblock
        b.flag(false); // enable_filter_intra
        b.flag(false); // enable_intra_edge_filter
        b.flag(false); // enable_interintra_compound
        b.flag(false); // enable_masked_compound
        b.flag(false); // enable_warped_motion
        b.flag(false); // enable_dual_filter
        b.flag(true); // enable_order_hint
        b.flag(false); // enable_jnt_comp
        b.flag(false); // enable_ref_frame_mvs
        b.flag(false); // seq_choose_screen_content_tools
        b.flag(false); // seq_force_screen_content_tools: off
        b.u(3, AV1_ORDER_HINT_BITS - 1);
        b.flag(false); // enable_superres
        b.flag(true); // enable_cdef
        b.flag(false); // enable_restoration
        // color_config()
        b.flag(false); // high_bitdepth
        b.flag(false); // mono_chrome
        b.flag(true); // color_description_present_flag
        b.u(8, 1); // color_primaries: BT.709
        b.u(8, 1); // transfer_characteristics
        b.u(8, 1); // matrix_coefficients
        b.flag(false); // color_range: limited
        b.u(2, 0); // chroma_sample_position: unknown
        b.flag(false); // separate_uv_delta_q
        b.flag(false); // film_grain_params_present
        b.trailing();
        let before = out.len();
        out.push(1 << 3 | 1 << 1); // OBU_SEQUENCE_HEADER, with a size
        let mut size = b.bytes.len();
        loop {
            let byte = (size & 0x7f) as u8;
            size >>= 7;
            out.push(if size > 0 { byte | 0x80 } else { byte });
            if size == 0 {
                break;
            }
        }
        out.extend_from_slice(&b.bytes);
        (out.len() - before) as u32 * 8
    }

    /// Appends a frame header OBU to `out`, for a keyframe or a frame that
    /// predicts from the one before. Every frame replaces all eight
    /// reference slots, so the one reference is always the last frame.
    pub fn frame_header(&self, out: &mut Vec<u8>, key: bool, order_hint: u8) -> Av1Offsets {
        let mut b = Bits::default();
        b.flag(false); // show_existing_frame
        b.u(2, if key { 0 } else { 1 }); // frame_type
        b.flag(true); // show_frame
        if !key {
            b.flag(false); // error_resilient_mode
        }
        b.flag(false); // disable_cdf_update
        b.flag(false); // frame_size_override_flag
        b.u(AV1_ORDER_HINT_BITS, order_hint as u32);
        if !key {
            b.u(3, 7); // primary_ref_frame: none
            b.u(8, 0xff); // refresh_frame_flags
            b.flag(false); // frame_refs_short_signaling
            for _ in 0..7 {
                b.u(3, 0); // ref_frame_idx[i]
            }
        }
        b.flag(false); // render_and_frame_size_different
        if !key {
            b.flag(false); // allow_high_precision_mv
            b.flag(true); // is_filter_switchable
            b.flag(false); // is_motion_mode_switchable
        }
        b.flag(true); // disable_frame_end_update_cdf
        // tile_info(): uniform spacing, one tile.
        let (sb_cols, sb_rows) = self.superblocks();
        b.flag(true); // uniform_tile_spacing_flag
        if sb_cols > 1 {
            b.flag(false); // increment_tile_cols_log2
        }
        if sb_rows > 1 {
            b.flag(false); // increment_tile_rows_log2
        }
        // quantization_params()
        let qindex_at = b.bit_len();
        b.u(8, AV1_BASE_QINDEX as u32);
        b.flag(false); // DeltaQYDc
        b.flag(false); // DeltaQUDc
        b.flag(false); // DeltaQUAc
        b.flag(false); // using_qmatrix
        b.flag(false); // segmentation_enabled
        b.flag(false); // delta_q_present
        // loop_filter_params()
        let filter_at = b.bit_len();
        b.u(6, AV1_FILTER_LEVEL as u32);
        b.u(6, AV1_FILTER_LEVEL as u32);
        b.u(6, AV1_FILTER_LEVEL as u32);
        b.u(6, AV1_FILTER_LEVEL as u32);
        b.u(3, 0); // loop_filter_sharpness
        b.flag(false); // loop_filter_delta_enabled
        // cdef_params()
        let cdef_at = b.bit_len();
        b.u(2, 0); // cdef_damping_minus_3
        b.u(2, 0); // cdef_bits
        b.u(6, 0); // cdef_y_strength[0]
        b.u(6, 0); // cdef_uv_strength[0]
        let cdef_bits = b.bit_len() - cdef_at;
        b.flag(self.tx_select); // tx_mode_select
        if !key {
            b.flag(false); // reference_select
        }
        b.flag(false); // reduced_tx_set
        if !key {
            for _ in 0..7 {
                b.flag(false); // is_global
            }
        }
        b.trailing();

        let start = out.len();
        out.push(3 << 3 | 1 << 1); // OBU_FRAME_HEADER, with a size
        // A fixed-length size field, which a driver can rewrite in place.
        let width = self.obu_size_bytes.max(1) as usize;
        let mut size = b.bytes.len();
        for i in 0..width {
            let byte = (size & 0x7f) as u8;
            size >>= 7;
            out.push(if i + 1 < width { byte | 0x80 } else { byte });
        }
        let lead = (out.len() - start) as u32;
        out.extend_from_slice(&b.bytes);
        Av1Offsets {
            qindex_bit: lead * 8 + qindex_at,
            loop_filter_bit: lead * 8 + filter_at,
            cdef_bit: lead * 8 + cdef_at,
            cdef_bits,
            obu_size_byte: 1,
            header_bits: (out.len() - start) as u32 * 8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exp_golomb_and_emulation_prevention() {
        let mut b = Bits::default();
        for v in [0, 1, 2, 3, 6, 7, 255] {
            b.ue(v);
        }
        b.se(-2);
        b.se(3);
        b.trailing();
        // 1 010 011 00100 00111 0001000 00000000100000000 00101 00110 1
        assert_eq!(
            b.bytes,
            [
                0b1010_0110,
                0b0100_0011,
                0b1000_1000,
                0b0000_0000,
                0b1000_0000,
                0b0001_0100,
                0b1101_0000
            ]
        );

        // Two zeros and then a byte of 3 or less get a 3 between them.
        let mut payload = Bits::default();
        for byte in [0u32, 0, 1, 0, 0, 0, 0, 3, 7] {
            payload.u(8, byte);
        }
        let mut out = Vec::new();
        let bits = nal(&mut out, false, &[0x65], &payload);
        assert_eq!(out, [0, 0, 1, 0x65, 0, 0, 3, 1, 0, 0, 3, 0, 0, 3, 3, 7]);
        assert_eq!(bits, out.len() as u32 * 8);
    }

    #[test]
    fn h264_and_hevc_recovery_slice_headers_encode_skipped_references() {
        // H.264: normal P-frame vs recovery P-frame skipping 3 dropped frames.
        let h264 = H264 {
            width: 1920,
            height: 1080,
            profile_idc: 100,
            level_idc: 42,
            pic_init_qp: 26,
            max_ref_frames: 8,
        };
        let mut normal = Vec::new();
        let n_bits = h264.slice_header(&mut normal, false, 6, 0, 12, Some(5));
        let mut recover = Vec::new();
        let r_bits = h264.slice_header(&mut recover, false, 6, 0, 12, Some(2));
        // Recovery header carries explicit ref_pic_list_modification_l0 (idc=0,
        // abs_diff_pic_num_minus1=3, idc=3), making it longer than normal.
        assert!(r_bits > n_bits, "normal={n_bits}, recover={r_bits}");

        // HEVC: single-ref slice header matches multi-ref when DPB has 1 entry,
        // and multi-ref recovery encodes delta_poc=3 followed by kept refs.
        let hevc = Hevc {
            width: 1920,
            height: 1080,
            level_idc: 120,
            log2_min_cb: 3,
            log2_ctb: 5,
            log2_min_tb: 2,
            log2_max_tb: 5,
            max_th_depth_inter: 2,
            max_th_depth_intra: 2,
            amp: true,
            sao: false,
            temporal_mvp: false,
            strong_intra_smoothing: false,
            sign_data_hiding: false,
            transform_skip: false,
            cu_qp_delta: true,
            pic_init_qp: 26,
            chroma444: false,
            max_ref_frames: 8,
        };
        let mut one = Vec::new();
        let one_bits = hevc.slice_header(&mut one, false, 6, &[5]);
        let mut multi = Vec::new();
        let multi_bits = hevc.slice_header(&mut multi, false, 6, &[3, 2, 1]);
        assert!(multi_bits > one_bits, "one={one_bits}, multi={multi_bits}");
        assert_eq!(multi_bits % 8, 0, "HEVC slice headers are byte-aligned");
    }

    /// A stream that keeps frames to recover with says a level whose
    /// decoded picture buffer holds them (H.264 raises it, as NVENC's
    /// does), or keeps as many as its level holds: a decoder may size its
    /// buffer by the level, and would then let go of the frame a recovery
    /// frame refers back to.
    #[test]
    fn kept_reference_frames_fit_the_level() {
        assert_eq!(H264::level_for(1920, 1080, 60), 42);
        assert_eq!(H264::level_holding(1920, 1080, 60, 8), (50, 8));
        assert_eq!(H264::level_holding(2560, 1440, 60, 8), (51, 8));
        // 5.2 holds five frames of 3840 by 2160, and nothing above it is
        // taken for room alone.
        assert_eq!(H264::level_holding(3840, 2160, 60, 8), (52, 5));
        let hevc = |width, height, fps| Hevc {
            width,
            height,
            level_idc: Hevc::level_for(width, height, fps),
            log2_min_cb: 3,
            log2_ctb: 5,
            log2_min_tb: 2,
            log2_max_tb: 5,
            max_th_depth_inter: 2,
            max_th_depth_intra: 2,
            amp: true,
            sao: false,
            temporal_mvp: false,
            strong_intra_smoothing: false,
            sign_data_hiding: false,
            transform_skip: false,
            cu_qp_delta: true,
            pic_init_qp: 26,
            chroma444: false,
            max_ref_frames: 1,
        };
        // Level 4.1 gives 1920 by 1080 a buffer of six pictures; 5 gives
        // 2560 by 1440 twelve.
        assert_eq!(hevc(1920, 1080, 60).most_refs(), 5);
        assert_eq!(hevc(2560, 1440, 60).most_refs(), 11);
        assert_eq!(hevc(3840, 2160, 60).most_refs(), 5);
    }
}
