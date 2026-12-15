//! The phone and tablet apps' bitstream converter (`pace_client::nal`):
//! a host's H.264 and HEVC Annex B frames turned into length-prefixed
//! ones with their parameter sets apart, and AV1 frames into what a
//! platform decoder takes, one frame after another.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_client::nal::Converter;
use pace_protocol::control::Codec;

fuzz_target!(|data: &[u8]| {
    let Some((&first, rest)) = data.split_first() else {
        return;
    };
    let codec = match first % 3 {
        0 => Codec::H264,
        1 => Codec::Hevc,
        _ => Codec::Av1,
    };
    let mut converter = Converter::new(codec);
    let mut out = Vec::new();
    // Frames one after another, split where four 0xFF bytes stand.
    for frame in split(rest) {
        let sets = converter.convert(frame, &mut out);
        if codec != Codec::Av1 {
            // Every length prefix written covers bytes that follow it.
            let mut at = 0;
            while at < out.len() {
                let len = u32::from_be_bytes(out[at..at + 4].try_into().unwrap()) as usize;
                at += 4 + len;
            }
            assert_eq!(at, out.len(), "a length prefix runs past the frame");
            for set in sets.iter().flatten() {
                assert!(!set.is_empty());
            }
            let _ = converter.scan(frame);
            let _ = converter.with_sets(frame);
        }
        let _ = converter.size();
    }
});

fn split(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = Some(data);
    std::iter::from_fn(move || {
        let data = rest?;
        match data.windows(4).position(|w| w == [0xff; 4]) {
            Some(at) => {
                rest = Some(&data[at + 4..]);
                Some(&data[..at])
            }
            None => {
                rest = None;
                Some(data)
            }
        }
    })
}
