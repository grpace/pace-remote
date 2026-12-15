//! One Screen (protocol section 5.6, `monitor::OneScreen`): while a viewer
//! has it on, the computer's desktop has just one screen. Every other
//! monitor is turned off, so every window is on the one kept, and with
//! "sized" that one takes the mode nearest the viewer's shape.
//!
//! Each system does it its own way (`desk` on Wayland, `x11`, `windows`,
//! `mac`); what they share is here: which screen is kept, which mode is
//! nearest, and what the viewer is told. Nothing a system changes outlives
//! the session: every change is put back when its handle is dropped, by
//! the watcher (`guard`) if the host dies first, and from the record the
//! watcher leaves if both die (`guard::replay_left`). A Mac's changes are
//! made for the host process alone, which macOS undoes as it ends.

use pace_protocol::monitor::{Monitors, Offer, OneScreen, Shown};

/// What a viewer asked for: One Screen, and with `sized` the viewer's own
/// screen in pixels, whose shape the kept monitor takes. `keep` names the
/// monitor the picture showed as it was asked, for a capture that takes
/// over from another (the system service handing over to the owner's
/// desktop), which has not shown it yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Want {
    pub sized: Option<(u32, u32)>,
    pub keep: Option<String>,
}

/// The screen kept, by the id the capture lists it under: the one `want`
/// names when the capture has it, else the one shown, the screen made for
/// the viewer, or with every monitor shown the primary one (else the first
/// in screen order).
pub fn kept(list: &Monitors, made: Option<&str>, want: Option<&Want>) -> Option<String> {
    if let Some(keep) = want.and_then(|w| w.keep.as_deref())
        && list.monitors.iter().any(|m| m.id == keep)
    {
        return Some(keep.to_owned());
    }
    match &list.shown {
        Shown::Monitor(id) => Some(id.clone()),
        Shown::Fitted => made.map(str::to_owned),
        Shown::All => list
            .monitors
            .iter()
            .find(|m| m.primary)
            .or_else(|| list.monitors.iter().min_by_key(|m| (m.x, m.y)))
            .map(|m| m.id.clone()),
    }
}

/// One mode a monitor can take: what the system calls it, and its size in
/// pixels as the monitor stands (turned, for a monitor on its side).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mode<Id> {
    pub id: Id,
    pub width: u32,
    pub height: u32,
}

/// How far a mode's shape may be from the viewer's and still be its shape:
/// 16:10 against 16:9 is 11% off, 1366x768 against 16:9 is under 1%.
const SAME_SHAPE: f64 = 0.03;

/// The mode of `modes` nearest `viewer`'s shape: within 3% of it, the
/// largest that is no larger than the monitor is now (`current`), so the
/// desk is never given more pixels than its panel shows. Otherwise why
/// none is taken: no mode has that shape, or the current one already does.
pub fn nearest_mode<Id: Clone>(
    modes: &[Mode<Id>],
    current: (u32, u32),
    viewer: (u32, u32),
) -> Result<Mode<Id>, &'static str> {
    let shape = |w: u32, h: u32| w as f64 / h.max(1) as f64;
    let want = shape(viewer.0, viewer.1);
    let fits = |w: u32, h: u32| ((shape(w, h) - want) / want).abs() <= SAME_SHAPE;
    if fits(current.0, current.1) {
        return Err(SAME);
    }
    let area = current.0 as u64 * current.1 as u64;
    modes
        .iter()
        .filter(|m| fits(m.width, m.height) && m.width as u64 * m.height as u64 <= area)
        .max_by_key(|m| m.width as u64 * m.height as u64)
        .cloned()
        .ok_or(NO_SHAPE)
}

/// Why a size was not changed, in the viewer's words.
pub const NO_SHAPE: &str = "its monitor has no mode of this device's shape, so its size stays";
/// Why it was not changed because it already had the shape.
pub const SAME: &str = "its monitor already has this device's shape";
/// Why a monitor shared through a desktop portal keeps its size: the
/// portal's picture of it stays at the size it was shared at.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const PORTAL_SIZE: &str =
    "its desktop's portal keeps sending the size it was shared at, so its size stays";

/// What came of the size asked for: the mode taken, in pixels, or why
/// none was.
pub type Sized = Result<(u32, u32), String>;

/// Why One Screen did not go on, in words for the person who asked
/// (`OneScreen::failed`): a sentence without a full stop. A system's way
/// of doing it puts one in its error's chain where it knows the cause;
/// anything else is told as [`REFUSED`], and logged as it was.
#[derive(Debug)]
pub struct Why(pub String);

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Why {}

/// Why, when the system did not say anything a person can act on.
pub const REFUSED: &str = "its display settings refused the change";

/// Why nothing changed when what puts the monitors back if the host stops
/// could not be readied: a monitor must never stay off because a program
/// crashed. A Mac needs none: macOS undoes the change as the host ends.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub const SAFETY_NET: &str =
    "it could not make sure its monitors come back if Pace Remote stops, so nothing changed";

/// Why, for a viewer that asked while nothing was shown to keep.
const NO_KEEP: &str = "it could not tell which screen to keep";

/// The one screen as a capture keeps it: the system's handle that puts
/// everything back when dropped, and what the viewer is told.
pub struct Keeper {
    held: Option<Box<dyn Send>>,
    state: OneScreen,
    /// What was asked and the screen kept, while it is on.
    asked: Option<(Want, String)>,
}

impl Default for Keeper {
    fn default() -> Self {
        Self::new(Offer::Yes)
    }
}

impl Keeper {
    /// Nothing changed yet, on a system that can (`can`) or cannot do it.
    pub fn new(can: Offer) -> Self {
        Self {
            held: None,
            asked: None,
            state: OneScreen {
                on: false,
                sized: false,
                sized_note: None,
                can,
                failed: None,
            },
        }
    }

    /// Whether this system can do it with the monitors it has now: said
    /// before anyone asks, so a device does not ask in vain. Left alone
    /// while One Screen is on.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn offer(&mut self, can: Offer) {
        if !self.state.on {
            self.state.can = can;
        }
    }

    /// What the viewer is told.
    pub fn state(&self) -> OneScreen {
        self.state.clone()
    }

    /// What was asked, and the screen kept, while One Screen is on: a
    /// monitor that comes on meanwhile goes off by asking it again.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn asked(&self) -> Option<(Want, String)> {
        self.asked.clone()
    }

    /// Puts everything back.
    pub fn end(&mut self) {
        self.asked = None;
        if self.held.take().is_some() {
            tracing::info!("One Screen is off: the computer's monitors are as they were");
        }
        self.state.on = false;
        self.state.sized = false;
        self.state.sized_note = None;
        self.state.failed = None;
    }

    /// Turns One Screen on, keeping `keep`, or off with `want` `None`.
    /// Anything kept before is put back first. `apply` is the system's:
    /// it changes the desktop and returns the handle that puts it back,
    /// with what came of the size asked for (`None` when none was).
    pub fn set<H: Send + 'static>(
        &mut self,
        want: Option<Want>,
        keep: Option<String>,
        apply: impl FnOnce(&str, Option<(u32, u32)>) -> anyhow::Result<(H, Option<Sized>)>,
    ) {
        self.end();
        let Some(want) = want else {
            return;
        };
        if let Offer::No(why) = &self.state.can {
            tracing::info!("One Screen stays off: {why}");
            self.state.failed = Some(why.clone());
            return;
        }
        let Some(keep) = keep else {
            tracing::warn!("One Screen stays off: no screen to keep");
            self.state.failed = Some(NO_KEEP.to_owned());
            return;
        };
        match apply(&keep, want.sized) {
            Ok((held, sized)) => {
                self.held = Some(Box::new(held));
                self.asked = Some((want.clone(), keep.clone()));
                self.state.on = true;
                self.state.sized = matches!(sized, Some(Ok(_)));
                self.state.sized_note = sized.map(|s| match s {
                    Ok((w, h)) => format!("{w} × {h}"),
                    Err(why) => why,
                });
                tracing::info!(
                    "One Screen is on: the desktop has {keep} alone{}",
                    self.state
                        .sized_note
                        .as_deref()
                        .map(|n| format!(" ({n})"))
                        .unwrap_or_default()
                );
            }
            // Told to the device that asked, once, in its own words; the
            // switch stays there to try again, since what refused may not
            // refuse next time.
            Err(e) => {
                tracing::warn!("One Screen stays off: {e:#}");
                let why = e
                    .downcast_ref::<Why>()
                    .map_or_else(|| REFUSED.to_owned(), |why| why.0.clone());
                self.state.failed = Some(why);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(id: u32, width: u32, height: u32) -> Mode<u32> {
        Mode { id, width, height }
    }

    /// The desk is never given a mode larger than it shows, and only a mode
    /// of the viewer's shape: a size a panel cannot show is never set.
    #[test]
    fn the_nearest_mode_has_the_viewers_shape_and_no_more_pixels() {
        let modes = [
            mode(1, 3840, 2160),
            mode(2, 2560, 1600),
            mode(3, 1920, 1200),
            mode(4, 1920, 1080),
            mode(5, 1680, 1050),
            mode(6, 1024, 768),
        ];
        // A 16:10 laptop viewing a 4K monitor: the largest 16:10 mode.
        let laptop = nearest_mode(&modes, (3840, 2160), (2880, 1800)).unwrap();
        assert_eq!(laptop.id, 2);
        // A 4:3 iPad: 1024x768 is the only 4:3 one.
        assert_eq!(
            nearest_mode(&modes, (3840, 2160), (2048, 1536)).unwrap().id,
            6
        );
        // Already the shape: nothing changes.
        assert_eq!(nearest_mode(&modes, (3840, 2160), (1920, 1080)), Err(SAME));
        // No mode of the shape (a phone held upright): nothing changes.
        assert_eq!(
            nearest_mode(&modes, (3840, 2160), (1179, 2556)),
            Err(NO_SHAPE)
        );
        // Never more pixels than the monitor shows now.
        assert_eq!(
            nearest_mode(&modes, (1920, 1080), (2880, 1800)).unwrap().id,
            5
        );
    }
}
