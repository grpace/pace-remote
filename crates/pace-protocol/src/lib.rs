//! Wire format of the stream protocol. No I/O lives here: both ends encode
//! and decode with these types, so the format has exactly one definition.
//!
//! The format is unstable and changes without notice; `VERSION` says which
//! one a peer speaks.

pub mod audio;
pub mod av1;
// Built for the fuzz targets too (`fuzz/`): a peer's clipboard image.
#[cfg(any(windows, fuzzing))]
pub mod bitmap;
pub mod control;
pub mod gamepad;
pub mod guest;
pub mod h264;
pub mod input;
pub mod monitor;
pub mod pointer;
pub mod report;
pub mod share;
pub mod text;
pub mod time;
pub mod video;
pub mod wake;

/// ALPN protocol name offered in the QUIC handshake.
pub const ALPN: &[u8] = b"paceremote/0";

/// Protocol version carried in `Hello` and `Welcome`. Version 1 added
/// parity fragments and resend requests to video.
///
/// Codec negotiation did not need a new version: a viewer has always
/// listed the codecs it decodes and a host has always named the one it
/// chose. The 4:4:4 fields (`Hello::codecs_444`, `Welcome::chroma`) are
/// optional and default to "4:2:0 only", which is what a peer without them
/// means, and a host only picks a codec its viewer listed.
///
/// Sound (`Hello::audio`, `Welcome::audio` and audio datagrams) did not
/// need one either: both fields are optional, and a host sends audio only
/// to a viewer that asked for it.
///
/// Game controllers (`Hello::gamepads`, `Welcome::gamepads`, input event
/// types 7 to 9 and `Control::Rumble`) did not need one: a viewer sends
/// controller events only to a host that accepted them in its `Welcome`,
/// and a host sends rumble only to a viewer that offered to play it.
///
/// Version 2 added the fleet exchange: every connection opens with a
/// `FleetHello` on its first bidirectional stream, before the stream that
/// carries `Hello`. A version 1 peer would read that stream as the control
/// channel, so the version had to change.
///
/// Version 3 lets several devices have one computer's screen open at
/// once: a `view` joins whoever is there instead of being turned away,
/// `take_over` ends the other sessions, a host says who is viewing
/// (`HostServices::viewers`, `Control::Viewers`) and where its pointer is
/// (`crate::pointer`), and close code 1 means the screen is full.
///
/// Version 3 is the first released one. The release that raises it also
/// speaks it (docs/protocol.md, section 13): its host answers a version 3
/// `hello` in version 3, and its viewer, turned away by a version 3 host's
/// `bye`, says hello again in version 3, so a half-updated fleet stays
/// reachable (docs/backlog.md, "The First Release That Raises VERSION").
pub const VERSION: u16 = 3;

/// Default UDP port a host listens on.
pub const DEFAULT_PORT: u16 = 47600;

/// Microseconds since the Unix epoch, the unit of every timestamp on the wire.
pub fn now_micros() -> u64 {
    time::SystemTime::now()
        .duration_since(time::UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}
