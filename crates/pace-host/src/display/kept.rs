//! A screen made for a viewer, kept for a moment after its connection
//! dropped.
//!
//! A made screen goes with the capture that made it, and windows on it move
//! when it does. So when the last viewer's connection is lost (not when it
//! chose to leave), the whole capture waits here for that device to come
//! back. Nothing but the same device takes it, and after [`KEPT_FOR`] it is
//! dropped, which takes the screen away as a session's end would. Each
//! device's waits on its own, so a second screen's waits beside another's.
//!
//! The privacy screen does not wait with it: the computer's own monitors
//! come back at once, and a viewer that reconnects asks for it again.

use crate::platform::{Capture, ScreenCapture, Shown};
use pace_network::Fingerprint;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

/// How long a made screen waits for its device: longer than a viewer takes
/// to notice a dropped connection and come back.
const KEPT_FOR: Duration = Duration::from_secs(60);

struct Parked {
    /// Taken by the device that comes back.
    capture: Option<Capture>,
    device: Fingerprint,
    /// It was a second screen's: another device opening the computer's
    /// own picture leaves it be.
    second: bool,
    /// The picture it was made in, as the list of made screens names it
    /// (`super::made`) while it waits.
    picture: u64,
    until: Instant,
}

impl Drop for Parked {
    fn drop(&mut self) {
        super::made::set(self.picture, None);
    }
}

/// One for each device at most: a second screen's beside another device's.
static PARKED: Mutex<Vec<Parked>> = Mutex::new(Vec::new());

fn parked() -> std::sync::MutexGuard<'static, Vec<Parked>> {
    PARKED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Keeps `capture` for `device` if it is showing a made screen, and drops
/// it otherwise: also when the picture is black in place of one that is
/// not there, which a device that comes back asks for anew. `second`: it
/// was the device's second screen.
pub fn keep(mut capture: Capture, device: Fingerprint, second: bool, picture: u64) {
    if capture.monitors().shown != Shown::Fitted || capture.withheld() {
        drop(capture);
        super::made::set(picture, None);
        return;
    }
    capture.set_privacy(false);
    let until = Instant::now() + KEPT_FOR;
    // One screen is kept for a device at a time: the one before goes
    // outside the lock.
    let before = {
        let mut list = parked();
        let at = list.iter().position(|p| p.device == device);
        let before = at.map(|at| list.remove(at));
        list.push(Parked {
            capture: Some(capture),
            device,
            second,
            picture,
            until,
        });
        before
    };
    drop(before);
    tracing::info!(
        "keeping the screen made for this viewer for {} s, in case it comes back",
        KEPT_FOR.as_secs()
    );
    let spawned = std::thread::Builder::new()
        .name("kept-screen".into())
        .spawn(move || {
            std::thread::sleep(KEPT_FOR);
            let due = {
                let mut list = parked();
                let at = list
                    .iter()
                    .position(|p| p.device == device && p.until <= Instant::now());
                at.map(|at| list.remove(at))
            };
            if due.is_some() {
                tracing::info!("the viewer did not come back: its screen goes");
            }
        });
    // With no thread to end the wait it is not kept at all.
    if spawned.is_err() {
        let gone = {
            let mut list = parked();
            let at = list.iter().position(|p| p.device == device);
            at.map(|at| list.remove(at))
        };
        drop(gone);
    }
}

/// The screen kept for `device`, if there is one.
pub fn take(device: Fingerprint) -> Option<Capture> {
    let found = {
        let mut list = parked();
        let at = list.iter().position(|p| p.device == device)?;
        list.remove(at)
    };
    tracing::info!("the viewer came back: it has the screen made for it");
    let mut found = found;
    found.capture.take()
}

/// Lets go of what is kept for the computer's own picture: another device
/// is about to open it and needs what the kept capture holds. A second
/// screen's stays, for its device.
pub fn clear_own() {
    let gone: Vec<Parked> = {
        let mut list = parked();
        let (gone, stay) = std::mem::take(&mut *list)
            .into_iter()
            .partition(|p| !p.second);
        *list = stay;
        gone
    };
    drop(gone);
}

/// Lets go of everything kept: the host is stopping.
pub fn clear() {
    let gone = std::mem::take(&mut *parked());
    drop(gone);
}
