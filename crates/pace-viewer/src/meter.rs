//! How good the link is, for the Meter beside a session's name.

use pace_protocol::control::RateState;

/// How good the link is, 0 (excellent) to 3 (poor). With a host that has
/// a rate controller, the controller's view of the path (the queue it
/// measures, the loss, whether it had to reduce the stream for this
/// link) decides; until the host says, the round trip does. A stream
/// reduced so a decoder or the host's own encoder keeps up, or for
/// another device's link (`held`), says nothing of this one. `troubled` says frames were given up on in
/// the last few seconds, which costs a level.
pub fn level(rtt_ms: f32, rate: Option<RateState>, held: bool, troubled: bool) -> usize {
    let mut level = match rate {
        Some(r) => {
            let mut level = match r.queue_ms {
                q if q < 10.0 => 0,
                q if q < 30.0 => 1,
                q if q < 100.0 => 2,
                _ => 3,
            };
            if r.loss_percent >= 1.0 {
                level = level.max(1);
            }
            if r.loss_percent >= 5.0 {
                level = level.max(2);
            }
            if r.reduced && !r.decoder && !r.encoder && !held {
                level = level.max(if r.fps >= 30 { 2 } else { 3 });
            }
            level
        }
        None => match rtt_ms {
            r if r < 20.0 => 0,
            r if r < 50.0 => 1,
            r if r < 120.0 => 2,
            _ => 3,
        },
    };
    if troubled {
        level += 1;
    }
    level.min(3)
}

/// The level in a word.
pub fn word(level: usize) -> &'static str {
    ["Excellent", "Good", "Fair", "Poor"][level.min(3)]
}

/// A bitrate for people: "18.4 Mb/s", "850 kb/s".
pub use pace_client::keeping_up::bitrate;
