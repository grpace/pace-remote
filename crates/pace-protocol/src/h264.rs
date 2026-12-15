//! What a viewer asks its own H.264 decoder before it says what it
//! decodes (`Hello::h264_recovery`): shared by every viewer, whatever
//! decodes for it.

/// The streams a viewer decodes to learn whether its decoder takes an
/// H.264 recovery frame (protocol.md, 7.5): 22 frames each, 256 by 256,
/// from the host's own encoders (`make_h264_recovery_probe` in
/// pace-host), of which frame 19 is a recovery frame that skips frames 5
/// to 18. A viewer that lost those is sent frame 19 next, and the stream's
/// `frame_num` jumps from 4 to 19. In the first (NVENC, High) frame 19
/// refers back to frame 4, a short-term reference 15 frames back, as far
/// as NVENC reaches; in the second (OpenH264, Constrained Baseline) to a
/// long-term reference, as VideoToolbox's, OpenH264's and AMF's recovery
/// frames do.
static RECOVERY_PROBES: [(&[u8], [u64; RECOVERY_PROBE_COMPARED]); 2] = [
    (
        include_bytes!("../assets/h264-recovery-probe.h264"),
        [
            0xe4e4_ddbb_654e_617d,
            0x7f09_5c4a_fc9d_644f,
            0x6436_b382_a60b_2bc4,
        ],
    ),
    (
        include_bytes!("../assets/h264-recovery-probe-ltr.h264"),
        [
            0x1169_36f3_b664_0e4f,
            0x3ba2_3461_88c9_794d,
            0xcb20_23de_2a9c_fe56,
        ],
    ),
];
/// The frames a viewer that lost them never gets.
const RECOVERY_PROBE_LOST: std::ops::Range<usize> = 5..19;
/// How many pictures at the end of the stream are compared: the recovery
/// frame's and the two after it.
const RECOVERY_PROBE_COMPARED: usize = 3;

/// One recovery probe, as Annex B frames.
pub struct RecoveryProbe {
    /// The stream as a viewer that lost nothing gets it, and as one that
    /// lost frames 5 to 18 gets it, each frame with all its NAL units.
    pub whole: Vec<&'static [u8]>,
    /// The same stream as a viewer that lost frames 5 to 18 gets it.
    pub lossy: Vec<&'static [u8]>,
    /// What the last pictures of either must be, oldest first: each
    /// picture's samples (every luma sample row by row, then every Cb,
    /// then every Cr) run through FNV-1a, 64-bit. H.264 decoding is exact,
    /// so every decoder that decodes the stream right gives these.
    pub pictures: [u64; RECOVERY_PROBE_COMPARED],
}

/// The recovery probes. A decoder takes an H.264 recovery frame
/// (`Hello::h264_recovery`) when each one's lossy stream ends in its
/// pictures.
pub fn recovery_probes() -> Vec<RecoveryProbe> {
    RECOVERY_PROBES
        .iter()
        .map(|&(stream, pictures)| {
            let whole = frames(stream);
            let lossy = whole
                .iter()
                .enumerate()
                .filter(|(i, _)| !RECOVERY_PROBE_LOST.contains(i))
                .map(|(_, f)| *f)
                .collect();
            RecoveryProbe {
                whole,
                lossy,
                pictures,
            }
        })
        .collect()
}

/// An H.264 stream's frames, each with all its NAL units: a frame ends
/// before the first unit after a slice that is not a slice of the same
/// picture (one whose `first_mb_in_slice` is not 0).
pub fn frames(stream: &'static [u8]) -> Vec<&'static [u8]> {
    // Where each unit starts (counting a four-byte start code's leading
    // zero) and where its header is.
    let mut units = Vec::new();
    let mut i = 0;
    while i + 4 <= stream.len() {
        if stream[i..i + 3] == [0, 0, 1] {
            let lead = if i > 0 && stream[i - 1] == 0 {
                i - 1
            } else {
                i
            };
            units.push((lead, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut frames = Vec::new();
    let (mut from, mut sliced) = (0, false);
    for &(at, header) in &units {
        let slice = matches!(stream[header] & 0x1f, 1 | 5);
        // A slice's first bit after its header begins first_mb_in_slice:
        // a 1 is 0, the start of a picture.
        let first = slice && stream.get(header + 1).is_some_and(|&b| b & 0x80 != 0);
        if sliced && (!slice || first) {
            frames.push(&stream[from..at]);
            from = at;
            sliced = false;
        }
        sliced |= slice;
    }
    if sliced {
        frames.push(&stream[from..]);
    }
    frames
}
