//! What this browser's decoder is asked before `hello` says what it
//! decodes: small pictures it must give back, in the formats a computer
//! may send. What a browser says it supports is a place to start, not an
//! answer: one may take a stream and hold each picture until the next.

use pace_protocol::{
    control::{Chroma, Codec, Format},
    h264,
};

/// One keyframe, 256 by 256, as a computer's encoder makes it.
pub struct Sample {
    pub codec: Codec,
    /// Constrained Baseline, which a decoder that holds other H.264
    /// pictures back gives at once (`Hello::h264_baseline`).
    pub baseline: bool,
    pub name: String,
    pub data: &'static [u8],
}

/// The samples, best compression first.
pub fn samples() -> Vec<Sample> {
    [
        (
            Codec::Av1,
            false,
            &include_bytes!("../../pace-viewer/probe/av1.obu")[..],
        ),
        (
            Codec::Hevc,
            false,
            include_bytes!("../../pace-viewer/probe/hevc.265"),
        ),
        (
            Codec::H264,
            false,
            include_bytes!("../../pace-viewer/probe/h264.264"),
        ),
        (
            Codec::H264,
            true,
            include_bytes!("../../pace-viewer/probe/h264-baseline.264"),
        ),
    ]
    .into_iter()
    .filter_map(|(codec, baseline, data)| {
        Some(Sample {
            codec,
            baseline,
            name: crate::codec::name(Format::new(codec, Chroma::Yuv420), data)?,
            data,
        })
    })
    .collect()
}

/// A stream that lost frames, for a decoder to show it takes an H.264
/// recovery frame: it does when every one's last pictures are these.
pub struct Recovery {
    pub name: String,
    pub frames: Vec<&'static [u8]>,
    /// FNV-1a of each picture's samples, oldest first, as 16 hex digits.
    pub pictures: Vec<String>,
}

pub fn recovery() -> Vec<Recovery> {
    h264::recovery_probes()
        .into_iter()
        .filter_map(|probe| {
            Some(Recovery {
                name: crate::codec::name(Format::H264_420, probe.lossy.first()?)?,
                frames: probe.lossy,
                pictures: probe.pictures.iter().map(|p| format!("{p:016x}")).collect(),
            })
        })
        .collect()
}

/// FNV-1a, 64-bit, of a picture's samples, as [`Recovery::pictures`] has it.
pub fn picture_hash(samples: &[u8]) -> String {
    let hash = samples.iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}
