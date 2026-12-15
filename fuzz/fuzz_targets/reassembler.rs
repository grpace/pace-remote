//! Video reassembly (protocol sections 7.1 to 7.5), as a viewer receives
//! a host's datagrams: real frames cut by the host's packetizer, then lost,
//! reordered, repeated and corrupted, beside arbitrary datagrams, with time
//! passing and the decoder refusing frames. Structure-aware: the fuzzer
//! chooses what happens to whole frames, so it gets past the header checks
//! that random bytes stop at. A frame handed over must be the frame that
//! was sent, and polling must always come to an end.
#![no_main]

use arbitrary::Arbitrary;
use bytes::Bytes;
use libfuzzer_sys::fuzz_target;
use pace_protocol::{
    control::{Chroma, Codec, Format},
    report::ReportBuilder,
    video::{Assembled, FrameMeta, MAX_FRAME, Packetizer, Reassembler, Timing},
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

#[derive(Arbitrary, Debug)]
enum Step {
    /// A frame the host encoded, cut into datagrams.
    Frame {
        low_stream: bool,
        /// Frames skipped before it: lost whole.
        skip: u8,
        keyframe: bool,
        reduced: bool,
        recovers_back: Option<u8>,
        codec: u8,
        len: u16,
        fill: u8,
        fec_percent: u8,
        datagram: u16,
        /// Which fragments are lost, a bit each.
        lost: u64,
        /// Order the rest arrive in: rotated, and reversed.
        rotate: u8,
        reverse: bool,
        /// A fragment sent twice.
        twice: Option<u8>,
        /// A byte of one fragment changed: (fragment, offset, xor).
        corrupt: Option<(u8, u16, u8)>,
        /// Held back, to arrive after the next frame.
        late: bool,
    },
    /// Any datagram at all.
    Raw(Vec<u8>),
    /// Time passes, in milliseconds.
    Wait(u16),
    /// The decoder's queue was full for the last frame handed over.
    NotTaken,
    Timing {
        rtt_ms: u16,
        interval_ms: u8,
    },
    H264Recovery(bool),
}

fuzz_target!(|steps: Vec<Step>| {
    let start = Instant::now();
    let mut now = start;
    let mut r = Reassembler::new(Timing {
        rtt: Duration::from_millis(40),
        frame_interval: Duration::from_millis(16),
    });
    let mut report = ReportBuilder::new();
    let mut packetizer = Packetizer::new(15);
    let mut next_frame = [0u32; 2];
    // What was sent, by stream and frame, while nothing arbitrary came.
    let mut sent: HashMap<(u16, u32), (FrameMeta, Vec<u8>)> = HashMap::new();
    let mut pure = true;
    let mut held: Vec<Bytes> = Vec::new();
    let mut last_handed: Option<FrameMeta> = None;
    let mut out = Vec::new();

    let deliver = |r: &mut Reassembler, report: &mut ReportBuilder, pkt: &[u8], now: Instant| {
        r.push(pkt, now);
        report.on_datagram(pkt, now.duration_since(start).as_micros() as u64);
    };

    for step in steps.into_iter().take(256) {
        match step {
            Step::Frame {
                low_stream,
                skip,
                keyframe,
                reduced,
                recovers_back,
                codec,
                len,
                fill,
                fec_percent,
                datagram,
                lost,
                rotate,
                reverse,
                twice,
                corrupt,
                late,
            } => {
                let stream = u16::from(low_stream);
                let numbers = &mut next_frame[stream as usize];
                *numbers = numbers.wrapping_add(u32::from(skip % 8));
                let frame = *numbers;
                *numbers = numbers.wrapping_add(1);
                let format = match codec % 4 {
                    0 => Format::H264_420,
                    1 => Format::new(Codec::Hevc, Chroma::Yuv420),
                    2 => Format::new(Codec::Av1, Chroma::Yuv420),
                    _ => Format::new(Codec::Hevc, Chroma::Yuv444),
                };
                let meta = FrameMeta {
                    stream,
                    frame,
                    keyframe,
                    reduced,
                    format,
                    capture_us: 1 + now.duration_since(start).as_micros() as u64,
                    host_us: 2500,
                    recovers_from: recovers_back
                        .filter(|_| !keyframe)
                        .map(|b| frame.wrapping_sub(u32::from(b % 16))),
                };
                let data: Vec<u8> = (0..len as usize)
                    .map(|i| fill.wrapping_add(i as u8))
                    .collect();
                let datagram = (usize::from(datagram) % 1400).max(64);
                packetizer.set_fec_percent(fec_percent % 60);
                packetizer.packetize(meta, &data, datagram, &mut out);
                sent.insert((stream, frame), (meta, data));
                let mut arriving: Vec<Bytes> = out
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i >= 64 || lost & (1 << i) == 0)
                    .map(|(_, p)| p.clone())
                    .collect();
                if !arriving.is_empty() {
                    let k = usize::from(rotate) % arriving.len();
                    arriving.rotate_left(k);
                }
                if reverse {
                    arriving.reverse();
                }
                if let Some(t) = twice
                    && let Some(p) = arriving.get(usize::from(t) % arriving.len().max(1))
                {
                    arriving.push(p.clone());
                }
                if let Some((which, at, xor)) = corrupt
                    && !arriving.is_empty()
                    && xor != 0
                {
                    let which = usize::from(which) % arriving.len();
                    let mut changed = arriving[which].to_vec();
                    let at = usize::from(at) % changed.len();
                    changed[at] ^= xor;
                    arriving[which] = Bytes::from(changed);
                    pure = false;
                }
                let earlier = std::mem::take(&mut held);
                if late {
                    held = arriving;
                } else {
                    for p in arriving.iter().chain(&earlier) {
                        deliver(&mut r, &mut report, p, now);
                    }
                }
                if late {
                    for p in &earlier {
                        deliver(&mut r, &mut report, p, now);
                    }
                }
            }
            Step::Raw(pkt) => {
                pure = false;
                deliver(&mut r, &mut report, &pkt, now);
            }
            Step::Wait(ms) => now += Duration::from_millis(u64::from(ms)),
            Step::NotTaken => {
                if let Some(meta) = last_handed.take() {
                    r.not_taken(&meta, now);
                }
            }
            Step::Timing {
                rtt_ms,
                interval_ms,
            } => r.set_timing(Timing {
                rtt: Duration::from_millis(u64::from(rtt_ms)),
                frame_interval: Duration::from_millis(u64::from(interval_ms)),
            }),
            Step::H264Recovery(takes) => r.set_h264_recovery(takes),
        }

        let mut polls = 0;
        while let Some(result) = r.poll(now) {
            polls += 1;
            assert!(polls < 100_000, "polling never ends");
            if let Assembled::Frame(frame) = result {
                assert!(frame.data.len() <= MAX_FRAME);
                if pure && let Some((meta, data)) = sent.get(&(frame.meta.stream, frame.meta.frame))
                {
                    assert_eq!(
                        &frame.meta, meta,
                        "a frame handed over with another's header"
                    );
                    assert!(
                        &frame.data == data,
                        "a frame handed over with other contents"
                    );
                }
                if let Some(id) = Some(frame.meta.frame) {
                    report.decoded(frame.meta.stream, id);
                }
                last_handed = Some(frame.meta);
            }
        }
        let _ = (r.next_deadline(), r.waiting_for_recovery(), r.stats());
        let us = now.duration_since(start).as_micros() as u64;
        let _ = (report.take(us), report.take_probe(us));
    }
});
