//! The control channel (protocol section 5): a stream of length-prefixed
//! JSON messages, as either side reads the other's, the hello and welcome
//! included. Each message that decodes must encode and decode again to
//! the same thing, and what a viewer does with a host's monitor list must
//! not panic on any list a host could send.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_protocol::{control::Control, monitor::Monitors};

fuzz_target!(|data: &[u8]| {
    for body in pace_fuzz::framed(data, Control::body_len) {
        let Ok(message) = Control::decode_body(body) else {
            continue;
        };
        let wire = message.encode();
        let again = Control::decode_body(&wire[4..]).expect("what was encoded decodes");
        assert_eq!(
            again.encode(),
            wire,
            "a message changes on its way round: {message:?}"
        );
        match message {
            Control::Welcome { monitors, .. } | Control::Monitors(monitors) => {
                monitors_shown(monitors)
            }
            _ => {}
        }
    }
});

/// Everything a viewer works out from a host's monitors.
fn monitors_shown(monitors: Monitors) {
    let monitors = monitors.names_made_safe();
    let desktop = monitors.desktop();
    let _ = (desktop.right(), desktop.bottom());
    for (fx, fy) in [(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)] {
        let _ = monitors.at_fraction(fx, fy);
    }
    let _ = monitors.all_scale();
    let _ = (monitors.choosable(), monitors.has_menu(), monitors.next());
    let _ = monitors.current();
    let _ = monitors.standard(Some([2420, 1668]), 200);
    for wanted in monitors.choices() {
        let _ = monitors.resolve(&wanted);
    }
    let areas: Vec<_> = monitors.monitors.iter().map(|m| m.area()).collect();
    for (x, y) in [(0, 0), (i32::MIN, i32::MAX), (desktop.x, desktop.y)] {
        for area in &areas {
            let _ = area.nearest(x, y);
        }
    }
}
