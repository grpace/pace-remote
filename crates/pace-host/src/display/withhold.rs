//! What a session is sent: the screen it chose, or a black picture.
//!
//! A viewer that chose a screen made for it (`Shown::Fitted`: an added
//! screen, or a device opened as a second screen) is sent that screen and
//! nothing else. The screen can fail to appear: at the start, when the
//! device turns or its screen changes size and the screen is made again,
//! after the computer sleeps, or when something else takes it away. The
//! capture under it then reads one of the computer's own monitors, or
//! nothing, and must never send that.
//!
//! [`Withhold`] sits between every platform's capture and the session
//! (`crate::platform::Capture` is one), and [`verdict`] is the one place
//! the host decides what may be sent. While the screen chosen is not what
//! the capture shows, the session gets a black picture the viewer's size,
//! the monitor list says why (`Monitors::withheld`), and the viewer's
//! keyboard and mouse reach nothing (`ScreenCapture::withheld`): they
//! would land on a screen it cannot see. Asking for the screen again (a
//! viewer's Try Again) makes it again, as does the device turning.
//!
//! The privacy screen is the captures' own: none of them shows the
//! computer's monitors again because a screen could not be made.

use super::{ViewerScreen, plan};
use crate::platform::{DesktopArea, Grab, Monitors, Piece, Rect, Screen, ScreenCapture, Shown};
use pace_protocol::monitor::{Join, Offer};
use std::{
    cell::{Cell, RefCell},
    time::Instant,
};

/// Whether the picture may show what `list` says the capture shows, for a
/// session that last asked for `wanted`: `None` when it may, else why
/// not, for the viewer. A session that chose a made screen is sent it only
/// while the capture shows it and says it could make it; a capture that
/// itself withholds (a helper's, read by the system service) is believed.
/// Anything else a session chose is the computer's own to show.
pub fn verdict(wanted: Option<&Shown>, list: &Monitors) -> Option<String> {
    if wanted != Some(&Shown::Fitted) {
        return None;
    }
    if let Some(why) = &list.withheld {
        return Some(why.clone());
    }
    match (&list.shown, &list.fitted) {
        (Shown::Fitted, Some(Offer::Yes)) => None,
        (_, Some(Offer::No(why))) => Some(why.clone()),
        (Shown::Fitted, _) => Some(GONE.to_owned()),
        _ => Some(NOT_MADE.to_owned()),
    }
}

/// Why, when the capture shows something else and does not say why.
const NOT_MADE: &str = "the screen made for this device is not there";
const GONE: &str = "the screen made for this device went away";

/// Where a black picture is said to be on the desktop: far off it, so the
/// pointer's place and the caret are never in it.
const OFF_DESKTOP: i32 = -(1 << 28);

/// The size of a black picture for a viewer that never said its own.
const NO_SIZE: (u32, u32) = (1280, 720);

/// A black picture, sent instead of the capture's.
struct Black {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Black {
    fn new((width, height): (u32, u32)) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; width as usize * height as usize * 4],
        }
    }

    fn area(&self) -> DesktopArea {
        DesktopArea {
            left: OFF_DESKTOP,
            top: OFF_DESKTOP,
            width: self.width,
            height: self.height,
        }
    }
}

/// A capture that sends what its session chose, or black.
pub struct Withhold<C> {
    inner: C,
    /// What the session last asked to be shown.
    wanted: Option<Shown>,
    /// The viewer's own screen, which a black picture is the size of.
    viewer: Option<ViewerScreen>,
    /// The black picture, while it is sent instead of the capture's.
    black: Option<Black>,
    /// Why the capture's picture may not be sent now, as last judged.
    why: RefCell<Option<String>>,
    /// The capture's monitors epoch when last judged.
    seen: Cell<u32>,
    /// What is sent is to change at the next `resize`.
    due: Cell<bool>,
    /// Counts this capture's own changes to the monitor list.
    epoch: u32,
}

impl<C: ScreenCapture> Withhold<C> {
    pub fn new(inner: C) -> Self {
        let seen = inner.monitors_epoch();
        Self {
            inner,
            wanted: None,
            viewer: None,
            black: None,
            why: RefCell::new(None),
            seen: Cell::new(seen),
            due: Cell::new(false),
            epoch: 0,
        }
    }

    /// The capture itself.
    #[cfg(target_os = "linux")]
    pub fn inner(&self) -> &C {
        &self.inner
    }

    /// The size a black picture is: the viewer's, as a screen made for it
    /// would be.
    fn black_size(&self) -> (u32, u32) {
        self.viewer.map_or(NO_SIZE, |v| {
            let fit = plan(v, true);
            (fit.width, fit.height)
        })
    }

    /// Judges what may be sent from the capture's list as it is now, and
    /// notes whether that changes what is sent.
    fn judge(&self) {
        self.seen.set(self.inner.monitors_epoch());
        let why = verdict(self.wanted.as_ref(), &self.inner.monitors());
        let change = match (&why, &self.black) {
            (None, None) => false,
            (Some(_), Some(black)) => (black.width, black.height) != self.black_size(),
            _ => true,
        };
        *self.why.borrow_mut() = why;
        self.due.set(self.due.get() | change);
    }

    /// Judges again if the capture's list changed since.
    fn judge_if_changed(&self) {
        if self.inner.monitors_epoch() != self.seen.get() {
            self.judge();
        }
    }
}

impl<C: ScreenCapture> ScreenCapture for Withhold<C> {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        Ok(Self::new(C::for_screen(screen)?))
    }

    fn describe(&self) -> String {
        match &self.black {
            Some(_) => format!(
                "{}, sending a black picture: the screen chosen is not there",
                self.inner.describe()
            ),
            None => self.inner.describe(),
        }
    }

    fn width(&self) -> u32 {
        self.black.as_ref().map_or(self.inner.width(), |b| b.width)
    }

    fn height(&self) -> u32 {
        self.black
            .as_ref()
            .map_or(self.inner.height(), |b| b.height)
    }

    fn area(&self) -> DesktopArea {
        self.black.as_ref().map_or(self.inner.area(), Black::area)
    }

    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        if self.black.is_none() {
            let changed = self.inner.wait_for_change(deadline)?;
            self.judge_if_changed();
            return Ok(changed || self.due.get());
        }
        // The capture still keeps what it keeps (the privacy screen, the
        // list of monitors), but what it reads goes nowhere. One that has
        // news it is never asked for (Desktop Duplication) answers at once,
        // so it is asked once a turn, and the rest of the turn is slept.
        self.inner.wait_for_change(deadline)?;
        if !self.resized() {
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        }
        Ok(false)
    }

    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        match &self.black {
            Some(black) => Ok(Grab {
                rect: Rect {
                    x: 0,
                    y: 0,
                    width: black.width,
                    height: black.height,
                },
                pixels: &black.pixels,
                stride: black.width as usize * 4,
            }),
            None => self.inner.grab_all(),
        }
    }

    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        match &self.black {
            Some(_) => Ok(None),
            None => self.inner.grab_changed(),
        }
    }

    fn pinnable_memory(&self) -> Option<(*mut u8, usize)> {
        match &self.black {
            Some(_) => None,
            None => self.inner.pinnable_memory(),
        }
    }

    fn link(&mut self) -> crate::encode::Link {
        match &self.black {
            Some(_) => crate::encode::Link::None,
            None => self.inner.link(),
        }
    }

    fn set_direct(&mut self, direct: bool) -> anyhow::Result<()> {
        match &self.black {
            Some(_) => Ok(()),
            None => self.inner.set_direct(direct),
        }
    }

    fn fit_within(&mut self, limit: (u32, u32)) -> anyhow::Result<bool> {
        let scaled = self.inner.fit_within(limit)?;
        self.judge_if_changed();
        Ok(scaled && self.black.is_none())
    }

    fn grabs_now(&self) -> bool {
        self.black.is_none() && self.inner.grabs_now()
    }

    fn arrived(&mut self) -> Option<std::time::Instant> {
        self.inner.arrived()
    }

    fn sized_for(&self, limit: (u32, u32)) -> (u32, u32) {
        match &self.black {
            Some(_) => (self.width(), self.height()),
            None => self.inner.sized_for(limit),
        }
    }

    fn resized(&self) -> bool {
        self.judge_if_changed();
        self.due.get() || self.inner.resized()
    }

    fn retarget(&mut self) -> anyhow::Result<bool> {
        if self.black.is_some() || self.due.get() || !self.inner.retarget()? {
            return Ok(false);
        }
        // A screen it shows now that is not there takes the black picture
        // at the next `resize`.
        self.judge();
        Ok(true)
    }

    fn resize(&mut self) -> anyhow::Result<()> {
        if self.inner.resized() {
            self.inner.resize()?;
        }
        self.judge();
        self.due.set(false);
        let why = self.why.borrow().clone();
        let was = self.black.is_some();
        self.black = why.is_some().then(|| Black::new(self.black_size()));
        match (&why, was) {
            (Some(why), false) => tracing::warn!(
                "the screen this viewer chose is not there ({why}): it is sent a black picture, \
                 never another screen, until the screen is back"
            ),
            (None, true) => tracing::info!("the screen this viewer chose is back"),
            _ => {}
        }
        if why.is_some() != was {
            self.epoch = self.epoch.wrapping_add(1);
        }
        Ok(())
    }

    fn monitors(&self) -> Monitors {
        let mut list = self.inner.monitors();
        if self.black.is_some()
            && let Some(wanted) = &self.wanted
        {
            list.shown = wanted.clone();
            list.withheld = Some(
                self.why
                    .borrow()
                    .clone()
                    .unwrap_or_else(|| NOT_MADE.to_owned()),
            );
        }
        list
    }

    fn pieces(&self) -> Vec<Piece> {
        match &self.black {
            Some(black) => vec![Piece::whole(black.area())],
            None => self.inner.pieces(),
        }
    }

    fn monitors_epoch(&self) -> u32 {
        self.inner.monitors_epoch().wrapping_add(self.epoch)
    }

    fn show(&mut self, wanted: &Shown) -> anyhow::Result<bool> {
        self.wanted = Some(wanted.clone());
        let changes = self.inner.show(wanted)?;
        self.judge();
        Ok(changes || self.due.get())
    }

    fn set_viewer(&mut self, viewer: ViewerScreen) -> anyhow::Result<bool> {
        self.viewer = Some(viewer);
        let mut changes = self.inner.set_viewer(viewer)?;
        // The device turned or moved to another screen while its own was
        // not there: it is made again at the new size.
        if self.black.is_some() && self.wanted == Some(Shown::Fitted) {
            changes |= self.inner.show(&Shown::Fitted)?;
        }
        self.judge();
        Ok(changes || self.due.get())
    }

    fn set_privacy(&mut self, on: bool) {
        self.inner.set_privacy(on);
        self.judge();
    }

    fn draw_pointer(&mut self, on: bool) -> bool {
        self.inner.draw_pointer(on)
    }

    fn set_one_screen(&mut self, want: Option<super::one::Want>) {
        self.inner.set_one_screen(want);
        self.judge();
    }

    fn set_join(&mut self, how: Option<Join>, soft: bool, private: bool) {
        self.inner.set_join(how, soft, private);
        self.judge();
    }

    fn someone_here(&mut self) -> bool {
        self.inner.someone_here()
    }

    fn withheld(&self) -> bool {
        self.black.is_some()
    }

    fn made_id(&self) -> Option<String> {
        self.inner.made_id()
    }

    fn pace(&mut self, fps: u32) {
        self.inner.pace(fps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pace_protocol::monitor::Monitor;

    fn list(shown: Shown, fitted: Option<Offer>) -> Monitors {
        Monitors {
            one_screen: None,
            monitors: vec![Monitor {
                id: "1".into(),
                name: "Built-in Display".into(),
                x: 0,
                y: 0,
                width: 3024,
                height: 1964,
                primary: true,
                arranged: None,
            }],
            shown,
            all: false,
            chosen_on_host: false,
            all_size: None,
            added: None,
            join: None,
            fitted,
            privacy: None,
            withheld: None,
            only_screen: false,
        }
    }

    fn built_in() -> Shown {
        Shown::Monitor("1".into())
    }

    /// The decision that keeps a device that chose an added screen, or
    /// opened the computer as a second screen, from ever being sent one of
    /// the computer's own monitors: whatever the capture fell back to
    /// when the screen could not be made, at the start or after the
    /// device turned, is withheld, with the capture's own reason.
    #[test]
    fn a_made_screen_that_is_not_there_is_never_stood_in_for() {
        let fitted = Some(&Shown::Fitted);
        // Shown, and made: sent.
        assert_eq!(
            verdict(fitted, &list(Shown::Fitted, Some(Offer::Yes))),
            None
        );
        // Not made at the start: the capture still reads the built-in
        // display, which is withheld, saying why.
        let why = "macOS made the display but never listed it";
        assert_eq!(
            verdict(fitted, &list(built_in(), Some(Offer::No(why.into())))),
            Some(why.to_owned())
        );
        // Made again after the device turned, and that failed while the
        // capture still says it shows the old one.
        assert_eq!(
            verdict(fitted, &list(Shown::Fitted, Some(Offer::No(why.into())))),
            Some(why.to_owned())
        );
        // A capture that shows a monitor and says nothing: withheld.
        assert!(verdict(fitted, &list(built_in(), Some(Offer::Yes))).is_some());
        assert!(verdict(fitted, &list(Shown::All, None)).is_some());
        // One that says it shows the made screen but not that it can.
        assert!(verdict(fitted, &list(Shown::Fitted, None)).is_some());
        // A helper's capture that withholds is believed, even when its
        // list reads as shown.
        let mut helper = list(Shown::Fitted, Some(Offer::Yes));
        helper.withheld = Some("the screen made for this device went away".into());
        assert_eq!(
            verdict(fitted, &helper).as_deref(),
            Some("the screen made for this device went away")
        );
    }

    /// The computer's own monitors are sent when they are what was
    /// chosen, or when nothing was chosen yet.
    #[test]
    fn a_session_that_chose_the_computers_own_monitors_is_sent_them() {
        let own = list(built_in(), Some(Offer::No("no driver".into())));
        assert_eq!(verdict(None, &own), None);
        assert_eq!(verdict(Some(&built_in()), &own), None);
        assert_eq!(verdict(Some(&Shown::All), &list(Shown::All, None)), None);
    }

    /// A capture that stands in for a made screen with a monitor, as every
    /// platform's did, is never read while it does: the session's grabs
    /// are black, its input lands nowhere, and the list says why.
    #[test]
    fn a_capture_that_falls_back_is_never_read() {
        let mut capture = Withhold::new(FallsBack::default());
        capture
            .set_viewer(ViewerScreen {
                width: 2420,
                height: 1668,
                scale: 200,
            })
            .unwrap();
        assert!(capture.show(&Shown::Fitted).unwrap());
        assert!(capture.resized());
        capture.resize().unwrap();
        assert!(capture.withheld());
        assert!(!capture.resized());
        let grab = capture.grab_all().unwrap();
        assert!(grab.pixels.iter().all(|&b| b == 0));
        assert_eq!((grab.rect.width, grab.rect.height), (2420, 1668));
        assert!(capture.grab_changed().unwrap().is_none());
        assert_eq!(capture.inner.grabs, 0);
        let list = capture.monitors();
        assert_eq!(list.shown, Shown::Fitted);
        assert_eq!(list.withheld.as_deref(), Some("no screen could be made"));
        assert!(capture.area().left < -1_000_000);
        // The device turned: it is tried again, and still black, now
        // upright.
        assert!(
            capture
                .set_viewer(ViewerScreen {
                    width: 1668,
                    height: 2420,
                    scale: 200,
                })
                .unwrap()
        );
        assert_eq!(capture.inner.asked, 2);
        capture.resize().unwrap();
        assert_eq!((capture.width(), capture.height()), (1668, 2420));
        assert_eq!(capture.inner.grabs, 0);
        // Its own monitor, chosen: sent.
        capture.show(&Shown::Monitor("1".into())).unwrap();
        capture.resize().unwrap();
        assert!(!capture.withheld());
        capture.grab_all().unwrap();
        assert_eq!(capture.inner.grabs, 1);
    }

    /// A capture that cannot make a screen and shows the built-in display
    /// instead, as the Mac's did when a turned iPad's screen was made again.
    #[derive(Default)]
    struct FallsBack {
        asked: u32,
        grabs: u32,
        epoch: u32,
        pixels: Vec<u8>,
    }

    impl ScreenCapture for FallsBack {
        fn for_screen(_: &Screen) -> anyhow::Result<Self> {
            Ok(Self::default())
        }
        fn describe(&self) -> String {
            "a capture that falls back".into()
        }
        fn width(&self) -> u32 {
            2
        }
        fn height(&self) -> u32 {
            2
        }
        fn area(&self) -> DesktopArea {
            DesktopArea {
                left: 0,
                top: 0,
                width: 2,
                height: 2,
            }
        }
        fn wait_for_change(&mut self, _: Instant) -> anyhow::Result<bool> {
            Ok(true)
        }
        fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
            self.grabs += 1;
            self.pixels = vec![255; 16];
            Ok(Grab {
                rect: Rect {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 2,
                },
                pixels: &self.pixels,
                stride: 8,
            })
        }
        fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
            self.grab_all().map(Some)
        }
        fn resized(&self) -> bool {
            false
        }
        fn resize(&mut self) -> anyhow::Result<()> {
            Ok(())
        }
        fn monitors(&self) -> Monitors {
            list(
                built_in(),
                Some(Offer::No("no screen could be made".into())),
            )
        }
        fn monitors_epoch(&self) -> u32 {
            self.epoch
        }
        fn show(&mut self, wanted: &Shown) -> anyhow::Result<bool> {
            if *wanted == Shown::Fitted {
                self.asked += 1;
                self.epoch += 1;
            }
            Ok(false)
        }
    }
}
