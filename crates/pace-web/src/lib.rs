//! A guest's side of a session, for the page that watches a computer in a
//! web browser (`apps/web`, docs/web.md). The page has the browser's own
//! parts: its WebTransport connection, its decoders, its canvas, its
//! controllers. Everything that is Pace Remote's is here, compiled to
//! WebAssembly from the code the apps and the host run: the wire format,
//! loss recovery and receiver reports (`pace-protocol`), the words a guest
//! is shown (`pace_protocol::guest::words`), and the browser's half of an
//! invite's proof ([`proof`]). So there is one implementation of each, and
//! the page has no bytes of the protocol in it.
//!
//! No I/O and no clock of its own: the page hands bytes and the time in,
//! and takes bytes out.

pub mod codec;
pub mod probe;
pub mod proof;
pub mod session;

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod js;
