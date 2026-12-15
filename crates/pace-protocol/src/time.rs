//! The clocks this crate is handed times from: the standard library's, and
//! in a web browser, where it has none, the same types over the page's own
//! (`apps/web` runs this crate there).

#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
pub use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub use web_time::{Duration, Instant, SystemTime, UNIX_EPOCH};
