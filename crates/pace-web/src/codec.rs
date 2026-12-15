//! What a browser's decoder must be told of a stream before its first
//! frame: WebCodecs names a codec by a string that spells out its profile
//! and level (ISO/IEC 14496-15, annex E; the AV1 ISOBMFF binding, section
//! 5), and the stream says both in its own headers.

use pace_protocol::{
    av1,
    control::{Codec, Format},
};

/// The name of the codec a keyframe starts, as `VideoDecoder.configure`
/// takes it. `None` when the frame holds no headers, and so starts
/// nothing.
pub fn name(format: Format, keyframe: &[u8]) -> Option<String> {
    match format.codec {
        Codec::H264 => {
            let sps = units(keyframe).find(|unit| unit.first().is_some_and(|b| b & 0x1f == 7))?;
            let &[_, profile, limits, level, ..] = sps else {
                return None;
            };
            Some(format!("avc1.{profile:02x}{limits:02x}{level:02x}"))
        }
        Codec::Hevc => {
            let sps =
                units(keyframe).find(|unit| unit.first().is_some_and(|b| b >> 1 & 0x3f == 33))?;
            hevc(&unescaped(sps, 15))
        }
        Codec::Av1 => {
            let (_, header) = av1::sequence_header(keyframe)?;
            Some(av1_name(&header))
        }
    }
}

/// The parameter sets a keyframe carries, as one value: two keyframes
/// with the same start the same stream, and a decoder set up by one goes
/// on with the other. `None` when the frame carries none.
pub fn sets(format: Format, keyframe: &[u8]) -> Option<Vec<u8>> {
    let kinds: &[u8] = match format.codec {
        Codec::H264 => &[7, 8],
        Codec::Hevc => &[32, 33, 34],
        Codec::Av1 => return av1::sequence_header(keyframe).map(|(obu, _)| obu.to_vec()),
    };
    let mut out = Vec::new();
    for unit in units(keyframe) {
        let Some(&first) = unit.first() else { continue };
        let kind = match format.codec {
            Codec::H264 => first & 0x1f,
            _ => first >> 1 & 0x3f,
        };
        if kinds.contains(&kind) {
            out.extend_from_slice(&[0, 0, 1]);
            out.extend_from_slice(unit);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// From a sequence parameter set: two bytes of unit header, one of the
/// set's own, then the profile, tier and level (H.265, section 7.3.3).
fn hevc(sps: &[u8]) -> Option<String> {
    let &[_, _, _, profile, c0, c1, c2, c3, ref constraints @ ..] = sps else {
        return None;
    };
    let (constraints, level) = (constraints.get(..6)?, constraints.get(6)?);
    let space = ["", "A", "B", "C"][usize::from(profile >> 6)];
    let tier = if profile & 0x20 == 0 { 'L' } else { 'H' };
    let compatible = u32::from_be_bytes([c0, c1, c2, c3]).reverse_bits();
    let mut name = format!(
        "hev1.{space}{}.{compatible:X}.{tier}{level}",
        profile & 0x1f
    );
    let used = constraints
        .iter()
        .rposition(|b| *b != 0)
        .map_or(0, |i| i + 1);
    for byte in &constraints[..used] {
        name.push_str(&format!(".{byte:X}"));
    }
    Some(name)
}

fn av1_name(header: &av1::SequenceHeader) -> String {
    format!(
        "av01.{}.{:02}{}.{:02}",
        header.profile,
        header.level,
        if header.tier == 0 { 'M' } else { 'H' },
        if header.high_bitdepth { 10 } else { 8 }
    )
}

/// The NAL units of an Annex B stream, without their start codes.
fn units(stream: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut starts = stream
        .windows(3)
        .enumerate()
        .filter(|(_, w)| *w == [0, 0, 1])
        .map(|(at, _)| at + 3)
        .peekable();
    std::iter::from_fn(move || {
        let start = starts.next()?;
        let end = starts.peek().map_or(stream.len(), |next| next - 3);
        Some(&stream[start..end])
    })
}

/// The first `most` bytes of a unit without the bytes that keep start
/// codes out of it.
fn unescaped(unit: &[u8], most: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(most);
    let mut zeros = 0;
    for &byte in unit {
        if out.len() == most {
            break;
        }
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use pace_protocol::control::Chroma;

    /// The names of streams the apps' probes are made of, as ffprobe and
    /// Chrome spell them.
    #[test]
    fn a_keyframe_names_its_codec() {
        let name = |codec, bytes: &[u8]| {
            name(
                Format {
                    codec,
                    chroma: Chroma::Yuv420,
                },
                bytes,
            )
            .unwrap()
        };
        let h264 = name(
            Codec::H264,
            include_bytes!("../../pace-viewer/probe/h264.264"),
        );
        assert!(h264.starts_with("avc1.64"), "{h264}");
        let baseline = name(
            Codec::H264,
            include_bytes!("../../pace-viewer/probe/h264-baseline.264"),
        );
        assert!(baseline.starts_with("avc1.42"), "{baseline}");
        let hevc = name(
            Codec::Hevc,
            include_bytes!("../../pace-viewer/probe/hevc.265"),
        );
        assert!(hevc.starts_with("hev1.1.6.L"), "{hevc}");
        let av1 = name(
            Codec::Av1,
            include_bytes!("../../pace-viewer/probe/av1.obu"),
        );
        assert!(av1.starts_with("av01.0."), "{av1}");
    }
}
