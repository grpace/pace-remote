//! Receiving a host's sound (protocol section 8, `pace-sound`): audio
//! datagrams, in any order and with any numbers, filed in the adaptive
//! buffer and played out through the Opus decoder.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_protocol::audio::AudioPacket;
use pace_sound::Jitter;
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

thread_local! {
    static JITTER: RefCell<Option<Jitter>> = const { RefCell::new(None) };
}

fuzz_target!(|data: &[u8]| {
    JITTER.with(|cell| {
        let mut cell = cell.borrow_mut();
        let jitter = cell.get_or_insert_with(|| Jitter::new().expect("an Opus decoder"));
        jitter.reset();
        let mut buf = vec![0f32; 960 * 2];
        // Each datagram arrives 5 ms after the last, so the buffer's start
        // (which watches 100 ms of arrivals) is reached.
        let mut arrived = Instant::now();
        // Datagrams after a 2-byte length; a zero length asks for samples.
        let mut rest = data;
        while let Some((len, tail)) = rest.split_first_chunk::<2>() {
            let len = usize::from(u16::from_le_bytes(*len)).min(tail.len());
            let (pkt, tail) = tail.split_at(len);
            rest = tail;
            if pkt.is_empty() {
                // The buffer changes the speed itself now: whatever came,
                // what it hands the device is sound.
                jitter.fill(&mut buf, 20_000, 0);
                assert!(buf.iter().all(|s| s.is_finite()));
                continue;
            }
            if let Some(packet) = AudioPacket::parse(pkt) {
                arrived += Duration::from_millis(5);
                jitter.push_at(&packet, arrived);
            }
        }
        jitter.fill(&mut buf, 0, i64::MIN);
        let _ = (jitter.summary(), jitter.counts(), jitter.delay_p50_ms());
    });
});
