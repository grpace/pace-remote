//! Telling viewers where the pointer is.
//!
//! A viewer draws its own pointer where its own mouse or finger is, so
//! the pointer never waits for the network. That leaves a device that is
//! only watching with no pointer at all, and every viewer blind to a
//! mouse moved at the computer itself. So the picture says where the
//! pointer is (`pace_protocol::pointer`) to every viewer that is not the
//! one moving it: the system's own word where it gives one
//! (`platform::PointerPlace`), and otherwise where a viewer last put it.
//!
//! One thread, asking about sixty times a second while there is someone
//! to tell and the pointer is moving, a quarter as often once it has lain
//! still a while (a game played with a controller, a film), and sending
//! only when the answer changed. Nothing here is on the frame path.

use super::{Picture, Viewer};
use crate::platform::{DesktopArea, Place, PointerAt as SystemAt, PointerPlace};
use pace_protocol::{now_micros, pointer::PointerAt};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

/// How often the pointer's place is read.
const EVERY: Duration = Duration::from_millis(16);

/// A pointer that has been in one place this long is asked after only
/// every `STILL_EVERY`th time: on X11 each asking is a round trip to the
/// server, which a game being played with a controller should not pay
/// sixty times a second. The first move after that is seen at most
/// `EVERY * STILL_EVERY` late, once.
const STILL_AFTER: Duration = Duration::from_secs(2);
const STILL_EVERY: u32 = 4;

/// A viewer that moved the pointer this recently is the one moving it,
/// and is told nothing: its own pointer is where its hand is.
const MOVING_US: u64 = 300_000;

/// The last place is said once more this long after the pointer stopped,
/// in case the datagram that said it was lost.
const AGAIN: Duration = Duration::from_millis(120);

/// Where the pointer is in the picture: whether it is on it, and its
/// place as the wire carries it.
type Told = (bool, u16, u16);

/// A fraction of the picture as the wire carries it.
fn wire(fraction: f64) -> u16 {
    (fraction.clamp(0.0, 1.0) * 65535.0).round() as u16
}

/// A system's word on the pointer, as a place in a picture of `area`.
fn in_picture(at: SystemAt, area: DesktopArea) -> Told {
    let (x, y) = match at {
        SystemAt::Desktop(x, y) => (
            (x - area.left) as f64 / area.width.max(1) as f64,
            (y - area.top) as f64 / area.height.max(1) as f64,
        ),
        SystemAt::Picture(x, y) => (x, y),
    };
    let on = (0.0..1.0).contains(&x) && (0.0..1.0).contains(&y);
    if on {
        (true, wire(x), wire(y))
    } else {
        (false, 0, 0)
    }
}

/// Runs until the picture stops.
pub fn tell(picture: &Picture) {
    let mut place = match Place::for_screen(&picture.settings.screen) {
        Ok(place) => Some(place),
        Err(e) => {
            tracing::info!(
                "this computer does not say where its pointer is ({e:#}): viewers follow each \
                 other's pointer by where each last put it"
            );
            None
        }
    };
    let mut told: Option<Told> = None;
    // The system's last word, when it last changed, and the turns since.
    let mut system: Option<Told> = None;
    let mut moved = Instant::now();
    let mut turn = 0u32;
    let mut hinted = 0u32;
    let mut again: Option<Instant> = None;
    while !picture.stop.load(Ordering::Relaxed) {
        std::thread::sleep(EVERY);
        let now = now_micros();
        // A viewer with the mouse locked is told even while it moves it:
        // it has no pointer of its own to draw.
        let moving = |v: &Viewer| {
            !v.follows_pointer.load(Ordering::Relaxed)
                && now.saturating_sub(v.moved_us.load(Ordering::Relaxed)) < MOVING_US
        };
        // Nobody to tell while every viewer is itself moving the pointer:
        // the one viewer of a computer nobody sits at, most of the time.
        let anyone = picture.lock_viewers().iter().any(|v| !moving(v));
        if !anyone {
            // A viewer is moving it: not still.
            moved = Instant::now();
            continue;
        }
        turn = turn.wrapping_add(1);
        if let Some(place) = place.as_mut()
            && (moved.elapsed() < STILL_AFTER || turn.is_multiple_of(STILL_EVERY))
        {
            let at = place.at().map(|at| in_picture(at, *picture.lock_area()));
            if at != system {
                (system, moved) = (at, Instant::now());
            }
        }
        let at = match system {
            Some(at) => Some(at),
            // A system that does not say: where a viewer last put it.
            None => {
                let (count, x, y) = picture.hint.get();
                (count != 0).then(|| {
                    if count != hinted {
                        hinted = count;
                        // Said afresh, even at the same place.
                        told = None;
                    }
                    (true, x, y)
                })
            }
        };
        let Some(at) = at else { continue };
        let say = if told != Some(at) {
            told = Some(at);
            again = Some(Instant::now() + AGAIN);
            true
        } else if again.is_some_and(|due| Instant::now() >= due) {
            again = None;
            true
        } else {
            false
        };
        if !say {
            continue;
        }
        let (shown, x, y) = at;
        let blind = picture.blind.load(Ordering::Relaxed);
        for viewer in picture.lock_viewers().iter() {
            // Nor is a guest told where it is on a screen it is not shown.
            if moving(viewer) || viewer.shut_out(blind) {
                continue;
            }
            let seq = viewer.pointer_seq.fetch_add(1, Ordering::Relaxed) as u16;
            // No room, or a connection on its way out: the next one says
            // it again.
            let _ = viewer
                .conn
                .send_datagram(PointerAt { seq, shown, x, y }.encode());
        }
    }
}
