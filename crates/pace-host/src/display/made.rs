//! The screens this host has made for devices, whichever picture made
//! them.
//!
//! A device opened as a second screen has a picture of its own
//! (`crate::picture::Hub`), whose capture makes its screen beside the
//! computer's monitors while other devices view those. To every other
//! picture that screen is one more monitor of the desktop, and the
//! system's own commands see it as one: this list is how each of them
//! knows it is a device's and not the computer's. One Screen never turns
//! it off and the privacy screen never blanks it (`others`), and the
//! other devices' Monitors menus name it for the device it was made for
//! (`named`).

use std::sync::{
    Mutex,
    atomic::{AtomicU32, Ordering},
};

struct Entry {
    /// The picture whose capture made it.
    picture: u64,
    /// The id the system lists it under, as a monitor.
    id: String,
    /// The device it was made for, by its name in the fleet.
    device: String,
}

static MADE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

/// Moves whenever the list changes, so every picture tells its viewers.
static EPOCH: AtomicU32 = AtomicU32::new(0);

fn made() -> std::sync::MutexGuard<'static, Vec<Entry>> {
    MADE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The screen `picture` made is now the monitor `id`, made for `device`,
/// or (`None`) it has none.
pub fn set(picture: u64, now: Option<(String, String)>) {
    let mut list = made();
    let before = list
        .iter()
        .find(|e| e.picture == picture)
        .map(|e| (e.id.clone(), e.device.clone()));
    if before == now {
        return;
    }
    list.retain(|e| e.picture != picture);
    if let Some((id, device)) = now {
        list.push(Entry {
            picture,
            id,
            device,
        });
    }
    EPOCH.fetch_add(1, Ordering::Relaxed);
}

/// The monitors, by id, that are screens made for a device: never turned
/// off or blanked for anyone else.
pub fn ids() -> Vec<String> {
    made().iter().map(|e| e.id.clone()).collect()
}

/// A count that moves when the list changes. One atomic load: read once a
/// frame.
pub fn epoch() -> u32 {
    EPOCH.load(Ordering::Relaxed)
}

/// The name a monitor is listed under for `picture`'s viewers: a screen
/// another picture made is named for the device it was made for, as the
/// brand's words call it ("Added Screen (ipad)"). `None` for one of the
/// computer's own.
pub fn named(picture: u64, id: &str) -> Option<String> {
    made()
        .iter()
        .find(|e| e.id == id && e.picture != picture)
        .map(|e| format!("Added Screen ({})", e.device))
}
