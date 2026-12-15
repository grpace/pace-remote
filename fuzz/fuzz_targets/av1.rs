//! AV1 as a viewer reads a host's frames (protocol section 7): the OBUs
//! of a temporal unit, whether it starts a picture, and the sequence
//! header a platform decoder is configured from.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_protocol::av1;

fuzz_target!(|data: &[u8]| {
    let mut last_end = 0;
    for obu in av1::obus(data) {
        assert!(obu.start >= last_end && obu.start < obu.payload.max(obu.start + 1));
        assert!(obu.payload <= obu.end && obu.end <= data.len());
        last_end = obu.end;
    }
    let _ = av1::contents(data);
    if let Some((obu, header)) = av1::sequence_header(data) {
        let record = header.av1c(obu);
        assert_eq!(record.len(), 4 + obu.len());
    }
    let _ = av1::SequenceHeader::parse(data);
});
