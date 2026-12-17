//! Every datagram but video's whole frames (protocol sections 6.2 to 8):
//! controller, sensor and motion datagrams, repeats of the input stream's
//! tail, the pointer's position, receiver reports, resend and recovery
//! requests, and audio. Each that parses must encode back to its own
//! bytes, and the host and viewer code that takes them in must not panic
//! on what a peer can send.
//!
//! A packet whose first byte is 0, which no datagram's is, stands for the
//! next piece of the input stream, so the repeats meet a stream in the
//! host's merge of the two (`InputMerge`) as they do in a session.
#![no_main]

use bytes::BytesMut;
use libfuzzer_sys::fuzz_target;
use pace_protocol::{
    audio::AudioPacket,
    control::Format,
    gamepad::PadMerge,
    input::{
        GamepadDatagram, InputEvent, InputMerge, InputRepeat, MAX_TEXT, MotionTotal, MotionTotals,
        SensorsDatagram,
    },
    pointer::PointerAt,
    report::{ReceiverReport, ReportBuilder},
    video::{FrameMeta, Packetizer, RecoveryRequest, ResendRequest, SendHistory},
};
use std::time::{Duration, Instant};

fuzz_target!(|data: &[u8]| {
    let now = Instant::now();
    let mut pad = PadMerge::default();
    let mut motion = MotionTotals::default();
    let mut input_merge = InputMerge::default();
    let mut input_events: Vec<InputEvent> = Vec::new();
    let mut builder = ReportBuilder::new();
    // The host's memory of frame 7, as its packetizer cut it, for the
    // resend requests to be answered from.
    let mut history = SendHistory::new(64, 1 << 20);
    let mut cut = history.take_buffer();
    let meta = FrameMeta {
        stream: 0,
        frame: 7,
        keyframe: true,
        reduced: false,
        format: Format::H264_420,
        capture_us: 1,
        host_us: 0,
        recovers_from: None,
    };
    let count = Packetizer::new(15).packetize(meta, &[1; 3000], 1200, &mut cut);
    history.record(0, 7, count, cut);
    // Datagrams one after another, each after a 2-byte length.
    let mut rest = data;
    let mut n = 0u64;
    while let Some((len, tail)) = rest.split_first_chunk::<2>() {
        let len = usize::from(u16::from_le_bytes(*len)).min(tail.len());
        let (pkt, tail) = tail.split_at(len);
        rest = tail;
        n += 1;
        let at = now + Duration::from_millis(n);

        if let Some(d) = GamepadDatagram::parse(pkt) {
            assert_eq!(&d.encode()[..], pkt);
            pad.datagram(d.seq, d.edges, d.state, &d.earlier, at);
        }
        if let Some(d) = SensorsDatagram::parse(pkt) {
            let again = SensorsDatagram::parse(&d.encode()).expect("encoded reads back");
            assert_eq!(again, d);
            let _ = d.sensors.let_go();
        }
        if let Some(d) = MotionTotal::parse(pkt) {
            assert_eq!(MotionTotal::parse(&d.encode()), Some(d));
            let _ = motion.take(d.seq, d.x, d.y);
        }
        if let Some(p) = PointerAt::parse(pkt) {
            assert_eq!(PointerAt::parse(&p.encode()), Some(p));
            let _ = p.newer_than(u16::MAX);
        }
        if let Some(r) = ReceiverReport::parse(pkt) {
            assert_eq!(ReceiverReport::parse(&r.encode()), Some(r));
            let _ = r.kbps();
        }
        if let Some(r) = ResendRequest::parse(pkt) {
            assert_eq!(ResendRequest::parse(&r.encode()), Some(r.clone()));
            let _ = history.lookup(&r).count();
        }
        if let Some(r) = RecoveryRequest::parse(pkt) {
            assert_eq!(RecoveryRequest::parse(&r.encode()), Some(r));
        }
        // The host's merge of the input stream and its repeats, fed
        // whatever comes: it holds less than one event however much is
        // sent, and what it hands out is as many bytes of the stream as
        // it says, so nothing is counted twice or passed over.
        let before = (input_merge.delivered(), input_events.len());
        if let Some(r) = InputRepeat::parse(pkt) {
            assert_eq!(InputRepeat::parse(&r.encode()), Some(r.clone()));
            input_merge.push_repeat(&r, &mut input_events);
        } else if let Some((0, piece)) = pkt.split_first() {
            // A stream that does not parse closes the session; nothing
            // is taken after it.
            let _ = input_merge.push_stream(piece, &mut input_events);
        }
        assert!(input_merge.held() < 3 + MAX_TEXT);
        let mut wire = Vec::new();
        for event in &input_events[before.1..] {
            event.encode(&mut wire);
        }
        assert_eq!(input_merge.delivered() - before.0, wire.len() as u64);
        input_events.truncate(64);
        if let Some(a) = AudioPacket::parse(pkt) {
            let mut buf = BytesMut::new();
            let wire = a.encode(&mut buf);
            assert_eq!(AudioPacket::parse(&wire), Some(a));
        }
        // A viewer counts every datagram that comes in its reports.
        builder.on_datagram(pkt, n * 1000);
        let _ = builder.take(n * 1000);
    }
    pad.drain(now + Duration::from_secs(10));
    let _ = builder.take_empty(u64::MAX / 2);
});
