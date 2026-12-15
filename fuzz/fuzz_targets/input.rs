//! The input stream (protocol section 6), as a host reads a viewer's:
//! events cut anywhere by the network, each event that decodes encoding
//! back to its own bytes, and a controller's button changes merged as the
//! host merges them.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_protocol::{
    gamepad::PadMerge,
    input::{InputDecoder, InputEvent, MotionTotals},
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
    'stream: for piece in stream.chunks(cut) {
        decoder.push(piece);
        loop {
            match decoder.next_event() {
                Ok(Some(event)) => {
                    decoded += 1;
                    let mut wire = Vec::new();
                    event.encode(&mut wire);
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
});
