//! Video datagrams as they come (protocol sections 7.1 to 7.5 and 7.8):
//! any sequence of datagrams, real ones captured from a stand-in session
//! among them, fed to the viewer's reassembler and its receiver reports
//! with time passing between them. `reassembler` builds whole frames
//! instead; this one starts from the bytes.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_protocol::{
    report::ReportBuilder,
    video::{Assembled, MAX_FRAME, Reassembler, Timing},
};
use std::time::{Duration, Instant};

fuzz_target!(|data: &[u8]| {
    let start = Instant::now();
    let mut now = start;
    let mut r = Reassembler::new(Timing {
        rtt: Duration::from_millis(40),
        frame_interval: Duration::from_millis(16),
    });
    let mut report = ReportBuilder::new();
    // Datagrams after a 2-byte length; the length's top bit says time
    // passes (the next byte, in milliseconds) before this one arrives.
    let mut rest = data;
    while let Some((head, tail)) = rest.split_first_chunk::<2>() {
        let head = u16::from_le_bytes(*head);
        let mut tail = tail;
        if head & 0x8000 != 0
            && let Some((&ms, after)) = tail.split_first()
        {
            now += Duration::from_millis(u64::from(ms));
            tail = after;
        }
        let len = usize::from(head & 0x7fff).min(tail.len());
        let (pkt, after) = tail.split_at(len);
        rest = after;
        r.push(pkt, now);
        let us = now.duration_since(start).as_micros() as u64;
        report.on_datagram(pkt, us);
        let mut polls = 0;
        while let Some(result) = r.poll(now) {
            polls += 1;
            assert!(polls < 100_000, "polling never ends");
            if let Assembled::Frame(frame) = result {
                assert!(frame.data.len() <= MAX_FRAME);
                report.decoded(frame.meta.stream, frame.meta.frame);
            }
        }
        let _ = (report.take(us), r.next_deadline());
    }
    now += Duration::from_secs(5);
    while r.poll(now).is_some() {}
});
