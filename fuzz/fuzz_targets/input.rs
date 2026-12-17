//! The input stream (protocol section 6), as a host reads a viewer's:
//! events cut anywhere by the network, each event that decodes encoding
//! back to its own bytes, and a controller's button changes merged as the
//! host merges them. Then the same stream beside repeats of its own
//! bytes (section 6.2), early, late and twice, through the host's merge
//! of the two: every event comes out once, in the stream's order.
#![no_main]

use bytes::Bytes;
use libfuzzer_sys::fuzz_target;
use pace_protocol::{
    gamepad::PadMerge,
    input::{InputDecoder, InputEvent, InputMerge, InputRepeat, MAX_REPEAT_BYTES, MotionTotals},
};
use std::time::{Duration, Instant};

fuzz_target!(|data: &[u8]| {
    // The first byte says where the network cut the stream.
    let Some((&cut, stream)) = data.split_first() else {
        return;
    };
    let cut = usize::from(cut).max(1);
    let mut decoder = InputDecoder::default();
    let mut pads: Vec<PadMerge> = (0..4).map(|_| PadMerge::default()).collect();
    let mut motion = MotionTotals::default();
    let now = Instant::now();
    let mut decoded = 0usize;
    // Every event the stream holds, and where each ends in it.
    let mut events = Vec::new();
    let mut ends = vec![0usize];
    'stream: for piece in stream.chunks(cut) {
        decoder.push(piece);
        loop {
            match decoder.next_event() {
                Ok(Some(event)) => {
                    decoded += 1;
                    let mut wire = Vec::new();
                    event.encode(&mut wire);
                    events.push(event.clone());
                    ends.push(ends[decoded - 1] + wire.len());
                    let mut again = InputDecoder::default();
                    again.push(&wire);
                    assert_eq!(again.next_event(), Ok(Some(event.clone())));
                    assert_eq!(again.next_event(), Ok(None));
                    let at = now + Duration::from_millis(decoded as u64);
                    match event {
                        InputEvent::GamepadButtons {
                            slot,
                            edges,
                            buttons,
                        } => {
                            if let Some(pad) = pads.get_mut(usize::from(slot)) {
                                pad.buttons(edges, buttons, at);
                            }
                        }
                        InputEvent::GamepadState { slot, state } => {
                            if let Some(pad) = pads.get_mut(usize::from(slot)) {
                                pad.whole(state);
                            }
                        }
                        InputEvent::GamepadArrived { slot, .. } => {
                            if let Some(pad) = pads.get_mut(usize::from(slot)) {
                                pad.arrived();
                            }
                        }
                        InputEvent::MotionMark { seq, x, y } => {
                            if let Some((dx, dy)) = motion.take(seq, x, y) {
                                assert!(dx.abs() <= pace_protocol::input::MAX_MOTION_TAKE);
                                assert!(dy.abs() <= pace_protocol::input::MAX_MOTION_TAKE);
                            }
                        }
                        _ => {}
                    }
                }
                Ok(None) => break,
                // A corrupt stream is closed.
                Err(_) => break 'stream,
            }
        }
    }
    for pad in &mut pads {
        pad.drain(now + Duration::from_secs(10));
        let _ = (pad.state(), pad.next_due());
    }

    // The stream again, with a repeat of whole events of its own before
    // each piece: from an event the bytes choose, behind what has come or
    // ahead of it, as far as a repeat may reach.
    let mut merge = InputMerge::default();
    let mut merged = Vec::new();
    let mut pick = cut;
    for (n, piece) in stream.chunks(cut).enumerate() {
        pick = pick
            .wrapping_mul(31)
            .wrapping_add(usize::from(piece[0]))
            .wrapping_add(n);
        let from = pick % ends.len();
        let to = (from..ends.len())
            .rev()
            .find(|&to| ends[to] - ends[from] <= MAX_REPEAT_BYTES)
            .unwrap_or(from);
        if to > from {
            let repeat = InputRepeat {
                offset: ends[from] as u64,
                bytes: Bytes::copy_from_slice(&stream[ends[from]..ends[to]]),
            };
            let sent = InputRepeat::parse(&repeat.encode()).expect("a repeat reads back");
            merge.push_repeat(&sent, &mut merged);
            if n % 3 == 0 {
                merge.push_repeat(&sent, &mut merged);
            }
        }
        if merge.push_stream(piece, &mut merged).is_err() {
            break;
        }
    }
    assert_eq!(merged, events);
});
