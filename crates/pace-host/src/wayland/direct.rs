//! Screen capture on wlroots desktops (Sway, Hyprland, river, labwc and
//! others), straight from the compositor with `wlr-screencopy`.
//!
//! Their portal backends share one output per session, chosen by someone
//! at the screen, and cannot be pointed at an output made afterward, so a
//! computer nobody sits at could not be opened through them. This protocol
//! has none of those limits: every output is read, including one the host
//! makes for a viewer. Turning sharing on is the owner's consent, as on
//! X11. A compositor that refuses (Hyprland with `enforce_permissions`) or
//! does not offer it leaves the portal, and `PACE_WAYLAND_CAPTURE=portal`
//! asks for the portal outright.
//!
//! The outputs are read on a thread of their own (`super::screencopy`),
//! which keeps the newest picture of each. Here the pictures are taken from
//! it when a frame is to be encoded, and only what changed is drawn into the
//! composite. The pointer is drawn into the picture by the compositor: this
//! protocol does not hand over its shape.

use super::{
    Failure,
    screencopy::{Reader, Seen, Shot},
};
use crate::{
    composite::{self, Composite, Pixels},
    display::{self, Fit, ViewerScreen, desk},
    platform::{DesktopArea, Grab, Monitor, Monitors, Piece, Rect, Screen, ScreenCapture, Shown},
};
use anyhow::{Context, anyhow, bail};
use pace_protocol::{
    control::Control,
    monitor::{Area, Join, Offer, Privacy},
};
use std::{
    sync::{Arc, Mutex, atomic::AtomicBool, atomic::Ordering},
    time::{Duration, Instant},
};

/// How long the first pictures may take.
const FIRST_FRAME: Duration = Duration::from_secs(5);
/// How long the monitors may refuse before they are woken.
const WAKE_AFTER: Duration = Duration::from_millis(250);
/// The screen a computer with no monitor starts with, until the viewer
/// says its own size.
const NO_MONITOR: Fit = Fit {
    width: 1920,
    height: 1080,
    scale: 100,
};

/// Whether the compositor in `WAYLAND_DISPLAY` offers the protocol.
pub fn offered() -> bool {
    super::globals().is_some_and(|g| g.iter().any(|n| n == "zwlr_screencopy_manager_v1"))
}

/// Whether this session's screen is read with screencopy rather than
/// through the portal.
pub fn wanted() -> bool {
    match std::env::var("PACE_WAYLAND_CAPTURE").as_deref() {
        Ok("portal") => false,
        Ok("screencopy") => true,
        _ => {
            matches!(
                super::desktop(),
                super::Desktop::Wlroots | super::Desktop::Other
            ) && offered()
                && !REFUSED.load(Ordering::Relaxed)
        }
    }
}

/// The compositor refused to hand over frames: from now on the portal.
static REFUSED: AtomicBool = AtomicBool::new(false);

/// One output's place in the compositor's coordinates, for the input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    /// The output's global, which `Piece::key` carries.
    pub key: u32,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Where the outputs are, for each direct capture open (a second screen's
/// picture has one of its own), by its number: each lists every output.
static LAYOUTS: Mutex<Vec<(u64, Arc<Vec<Placed>>)>> = Mutex::new(Vec::new());

/// The next direct capture's number.
static NEXT_CAPTURE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn layouts() -> std::sync::MutexGuard<'static, Vec<(u64, Arc<Vec<Placed>>)>> {
    LAYOUTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The outputs as the direct capture that read them last has them, while
/// one is open.
pub fn layout() -> Option<Arc<Vec<Placed>>> {
    layouts().last().map(|(_, places)| places.clone())
}

pub struct DirectCapture {
    /// Its number, for the layout it reads (`layout`).
    key: u64,
    /// The outputs, read on a thread of their own.
    reader: Reader,
    composite: Composite,
    /// The monitors the composite has, in its order, each with its global.
    monitors: Vec<Monitor>,
    keys: Vec<u32>,
    shown: Shown,
    wanted: Shown,
    limit: Option<(u32, u32)>,
    epoch: u32,
    relayout: bool,
    rebuild: bool,
    viewer: Option<ViewerScreen>,
    can_fit: Offer,
    made: Option<Fit>,
    /// Every monitor as one picture is shown, the made screen among them.
    all_with_made: bool,
    headless: Option<desk::Headless>,
    swap: Option<bool>,
    private: bool,
    blanked: Option<desk::Off>,
    not_blanked: Option<String>,
    /// How the made screen joins the desktop.
    joins: display::join::Joins,
    /// One Screen: the outputs turned off for it.
    one: display::one::Keeper,
    /// `PACE_DAMAGE_AUDIT`: after each copy, the picture kept of an output
    /// is compared with the compositor's whole frame, and a part left
    /// stale (a change the damage did not say) is logged, then copied.
    audit: bool,
    /// Frames drawn since `drawn_since`, and how many of them by their
    /// damage alone: for a debug line now and then.
    drawn: (u32, u32),
    drawn_since: Instant,
    /// How long they waited to be taken, in all.
    waited: Duration,
    /// When the newest picture the last wait was told of arrived.
    arrived: Option<Instant>,
}

pub(super) fn local(e: impl std::fmt::Display) -> anyhow::Error {
    anyhow!(Failure(e.to_string()))
}

impl DirectCapture {
    pub fn open(_: &Screen) -> anyhow::Result<Self> {
        let reader = Reader::open()?;
        let mut capture = Self {
            reader,
            composite: Composite::new(&[], true),
            audit: std::env::var_os("PACE_DAMAGE_AUDIT").is_some_and(|v| v != "0"),
            drawn: (0, 0),
            drawn_since: Instant::now(),
            waited: Duration::ZERO,
            arrived: None,
            monitors: Vec::new(),
            keys: Vec::new(),
            shown: Shown::All,
            wanted: Shown::All,
            limit: None,
            epoch: 0,
            relayout: false,
            rebuild: true,
            viewer: None,
            can_fit: if desk::tiling().is_some() {
                Offer::Yes
            } else {
                Offer::No(
                    "its desktop has no command that makes a screen: of the wlroots desktops \
                     only Sway and Hyprland do"
                        .to_owned(),
                )
            },
            key: NEXT_CAPTURE.fetch_add(1, Ordering::Relaxed),
            made: None,
            all_with_made: false,
            headless: None,
            swap: None,
            private: false,
            blanked: None,
            not_blanked: None,
            joins: Default::default(),
            one: display::one::Keeper::new(match desk::can_blank(super::desktop()) {
                Ok(()) => pace_protocol::monitor::Offer::Yes,
                Err(why) => pace_protocol::monitor::Offer::No(why),
            }),
        };
        if capture.reader.look().is_empty() {
            // A computer with no monitor: a screen of its own to show.
            tracing::info!("this computer has no monitor: making a screen for the session");
            capture.make_at(NO_MONITOR).map_err(|e| {
                local(format!(
                    "this computer has no monitor, and a screen could not be made for the \
                     session: {e:#}"
                ))
            })?;
        } else {
            capture.first_pictures()?;
        }
        capture.resize()?;
        Ok(capture)
    }

    /// Waits until every output has a first picture or refused one. A
    /// monitor that is asleep refuses: it is woken, as a moved mouse would.
    fn first_pictures(&mut self) -> anyhow::Result<()> {
        let start = Instant::now();
        let deadline = start + FIRST_FRAME;
        let mut woke = false;
        loop {
            let (mut got, mut refused) = (false, false);
            let step = Instant::now() + Duration::from_millis(50);
            let all = self.reader.wait_until(step, |outputs| {
                got = outputs.iter().any(|o| o.fresh);
                refused = outputs.iter().any(|o| o.refused);
                got && outputs.iter().all(|o| o.fresh || o.refused)
            })?;
            if all {
                return Ok(());
            }
            if !woke && !got && refused && start.elapsed() > WAKE_AFTER {
                woke = true;
                tracing::info!("no monitor gave a picture: waking them");
                super::virtual_input::nudge();
                desk::wake_outputs();
            }
            if Instant::now() >= deadline {
                if got {
                    return Ok(());
                }
                if desk::outputs_asleep() {
                    bail!(Failure(
                        "its monitors are off and did not wake, and a monitor that is off \
                         sends no picture. Press a key at the computer, or add a screen \
                         from the Monitors menu"
                            .to_owned()
                    ));
                }
                REFUSED.store(true, Ordering::Relaxed);
                bail!(Failure(
                    "the compositor gave no picture of any screen through wlr-screencopy. On \
                     Hyprland with `ecosystem:enforce_permissions` on it must be allowed: \
                     `pace doctor` gives the line to add. The next try goes through the \
                     desktop portal"
                        .to_owned()
                ));
            }
        }
    }

    /// Draws the newest pictures not drawn yet into the composite: those of
    /// the outputs it shows, or of `every` output it knows.
    fn collect(&mut self, every: bool) {
        for source in 0..self.keys.len() {
            if !every && !self.composite.shows(source) {
                continue;
            }
            let key = self.keys[source];
            if let Some(shot) = self.reader.take(key) {
                self.draw(source, &shot);
                self.reader.give_back(key, shot.buffer);
            }
        }
    }

    /// Draws a picture of monitor `source` into the composite: what
    /// changed, or all of it for a first one or one stored bottom-up.
    fn draw(&mut self, source: usize, shot: &Shot) {
        let b = &shot.buffer;
        let (width, height) = b.size();
        let (stride, swap) = (b.stride(), b.red_first());
        let all = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        if shot.y_invert {
            // Row `y` of the picture is row `height - 1 - y` of the buffer.
            for y in 0..height {
                let from = (height - 1 - y) as usize * stride;
                let px = Pixels {
                    data: &b.pixels()[from..from + stride],
                    stride,
                    origin: (0, y),
                    swap,
                };
                let row = Rect {
                    x: 0,
                    y,
                    width,
                    height: 1,
                };
                self.composite.put(source, &px, row);
            }
            return;
        }
        let px = Pixels {
            data: b.pixels(),
            stride,
            origin: (0, 0),
            swap,
        };
        self.drawn.0 += 1;
        self.waited += shot.arrived.elapsed();
        if self.drawn_since.elapsed() >= Duration::from_secs(5) {
            tracing::debug!(
                "drew {} of the {} pictures the compositor finished in the last {:.0} s, {} of \
                 them by their damage, each {:.1} ms after it arrived on average",
                self.drawn.0,
                self.reader.finished(),
                self.drawn_since.elapsed().as_secs_f64(),
                self.drawn.1,
                self.waited.as_secs_f64() * 1000.0 / self.drawn.0 as f64
            );
            (self.drawn, self.drawn_since, self.waited) = ((0, 0), Instant::now(), Duration::ZERO);
        }
        if shot.damage.whole {
            self.composite.put(source, &px, all);
            return;
        }
        self.drawn.1 += 1;
        for d in shot.damage.rects() {
            self.composite.put(source, &px, *d);
        }
        if self.audit
            && let Some(r) = self.composite.unreported(source, &px, None)
        {
            tracing::warn!(
                "PACE_DAMAGE_AUDIT: {} kept a stale picture ({}x{} at {},{} differs from the \
                 compositor's; damage {:?}): copied whole",
                self.monitors
                    .get(source)
                    .map_or("an output", |m| m.id.as_str()),
                r.width,
                r.height,
                r.x,
                r.y,
                shot.damage
                    .rects()
                    .iter()
                    .map(|d| (d.x, d.y, d.width, d.height))
                    .collect::<Vec<_>>(),
            );
            self.composite.put(source, &px, all);
        }
    }

    fn made_name(&self) -> Option<&str> {
        self.headless.as_ref().map(|h| h.name.as_str())
    }

    /// Reads the outputs again into the composite's list. An output another
    /// viewer's session made is not one of this computer's monitors.
    fn build(&mut self) {
        let made = self.made_name().map(str::to_owned);
        let outputs = self.reader.look();
        let mine = |o: &Seen| {
            o.name
                .as_deref()
                .is_none_or(|n| made.as_deref() == Some(n) || !desk::made_here(n))
        };
        // One that is not this capture's is not read for it either.
        for o in outputs.iter().filter(|o| !mine(o)) {
            self.reader.keep(o.global, None);
        }
        let mut listed: Vec<(&Seen, (u32, u32))> = outputs
            .iter()
            .filter(|o| o.size.0 > 0 && mine(o))
            .filter_map(|o| Some((o, o.pixels?)))
            .collect();
        listed.sort_by_key(|(o, _)| o.position);
        let logical: Vec<Area> = listed
            .iter()
            .map(|(o, _)| Area {
                x: o.position.0,
                y: o.position.1,
                width: o.size.0 as u32,
                height: o.size.1 as u32,
            })
            .collect();
        let pixels: Vec<(u32, u32)> = listed.iter().map(|(_, pixels)| *pixels).collect();
        let placed = composite::place(&logical, &pixels);
        let arranged = composite::arranged(&logical, &pixels);
        self.monitors.clear();
        self.keys.clear();
        // Asked only when the outputs change, never per frame.
        let primary = desk::primary_output(super::desktop());
        let mut keyed = Vec::with_capacity(listed.len());
        for ((&(o, pixels), area), arranged) in listed.iter().zip(&placed).zip(arranged) {
            self.reader.keep(o.global, Some(pixels));
            let id = o
                .name
                .clone()
                .unwrap_or_else(|| format!("output-{}", o.global));
            // Hyprland's headless outputs have an empty description.
            let name = o
                .description
                .clone()
                .filter(|d| !d.trim().is_empty())
                .unwrap_or_else(|| id.clone());
            keyed.push((o.global as u64, *area));
            self.keys.push(o.global);
            self.monitors.push(Monitor {
                primary: primary.as_deref() == Some(id.as_str()),
                id,
                name,
                x: area.x,
                y: area.y,
                width: area.width,
                height: area.height,
                arranged,
            });
        }
        self.composite.set_sources(&keyed);
        self.epoch = self.epoch.wrapping_add(1);
        self.rebuild = false;
        let places = outputs
            .iter()
            .filter(|o| o.size.0 > 0)
            .map(|o| Placed {
                key: o.global,
                x: o.position.0,
                y: o.position.1,
                width: o.size.0 as u32,
                height: o.size.1 as u32,
            })
            .collect();
        let mut list = layouts();
        list.retain(|(key, _)| *key != self.key);
        list.push((self.key, Arc::new(places)));
    }

    /// The monitors, leaving out the screen made for the viewer.
    fn own(&self) -> Vec<Monitor> {
        let made = self.made_name();
        self.monitors
            .iter()
            .filter(|m| Some(m.id.as_str()) != made)
            .cloned()
            .collect()
    }

    /// How the made screen joins, as the viewer hears of it. Sway and
    /// Hyprland have no main screen, so it is always beside the others.
    fn joining(&self) -> pace_protocol::monitor::Joining {
        let (main, beside) = desk::join_offers(super::desktop());
        self.joins.listed(main, beside)
    }

    fn privacy(&self) -> Privacy {
        super::privacy(
            self.blanked.is_some(),
            self.not_blanked.as_deref(),
            self.made.is_some(),
        )
    }

    fn apply_privacy(&mut self) {
        self.blanked = None;
        self.not_blanked = None;
        if self.private {
            let desktop = super::desktop();
            let tried = match (self.made, self.made_name()) {
                (Some(_), Some(keep)) => desk::can_blank(desktop)
                    .and_then(|()| desk::blank(desktop, keep).map_err(|e| format!("{e:#}"))),
                _ => Err(super::NEEDS_MADE.to_owned()),
            };
            match tried {
                Ok(off) => self.blanked = Some(off),
                Err(why) => {
                    tracing::warn!("the privacy screen stays off: {why}");
                    self.not_blanked = Some(why);
                }
            }
        }
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// Makes (or resizes) the screen for the viewer.
    fn make_screen(&mut self) -> anyhow::Result<()> {
        let viewer = self
            .viewer
            .context("the viewer did not say how large its own screen is")?;
        self.make_at(display::plan(viewer, true))
    }

    /// Makes (or resizes) the made screen to `fit` and waits for its first
    /// picture.
    fn make_at(&mut self, fit: Fit) -> anyhow::Result<()> {
        display::forced_failure(self.made.is_some())?;
        match &self.headless {
            Some(h) => h.resize(fit)?,
            None => self.headless = Some(desk::Headless::make(fit)?),
        }
        let name = self.made_name().unwrap_or_default().to_owned();
        // A frame already asked for waits for damage in the old size.
        self.reader.again(&name);
        let size = Some((fit.width, fit.height));
        let there = self
            .reader
            .wait_until(Instant::now() + FIRST_FRAME, |outputs| {
                outputs
                    .iter()
                    .any(|o| o.name.as_deref() == Some(name.as_str()) && o.pixels == size)
            })?;
        if !there {
            // The output goes, and nothing stands in for it.
            (self.headless, self.made) = (None, None);
            self.rebuild = true;
            bail!("the compositor made the output but sent no picture of it at that size");
        }
        self.made = Some(fit);
        self.rebuild = true;
        tracing::info!(
            "showing a {}x{} screen made for the viewer ({name}), at {}%",
            fit.width,
            fit.height,
            fit.scale
        );
        Ok(())
    }
}

impl Drop for DirectCapture {
    fn drop(&mut self) {
        // The computer's own monitors come back on before the made screen
        // goes.
        self.blanked = None;
        self.headless = None;
        layouts().retain(|(key, _)| *key != self.key);
    }
}

impl ScreenCapture for DirectCapture {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        Self::open(screen)
    }

    fn made_id(&self) -> Option<String> {
        self.made_name().map(str::to_owned)
    }

    fn describe(&self) -> String {
        format!(
            "the compositor directly (wlr-screencopy, shared memory), {}",
            pace_protocol::text::count(self.monitors.len(), "monitor")
        )
    }

    fn width(&self) -> u32 {
        self.composite.width()
    }

    fn height(&self) -> u32 {
        self.composite.height()
    }

    fn area(&self) -> DesktopArea {
        DesktopArea::of(self.composite.desktop())
    }

    fn monitors(&self) -> Monitors {
        let own = self.own();
        if self.made.is_some() {
            let d = Area::bounding(self.monitors.iter().map(Monitor::area));
            let sent = composite::all_size((d.width, d.height), self.limit);
            return Monitors {
                one_screen: Some(self.one.state()),
                all: !own.is_empty(),
                monitors: own,
                shown: if self.all_with_made {
                    Shown::All
                } else {
                    Shown::Fitted
                },
                chosen_on_host: false,
                all_size: (sent != (d.width & !1, d.height & !1)).then_some([sent.0, sent.1]),
                added: self
                    .made_name()
                    .and_then(|name| self.monitors.iter().find(|m| m.id == name))
                    .map(Monitor::area),
                join: None,
                // No once it could not take a new size: what it shows is
                // not what was asked for, and is not sent.
                fitted: Some(self.can_fit.clone()),
                privacy: Some(self.privacy()),
                withheld: None,
                only_screen: false,
            }
            .with_join(Some(self.joining()));
        }
        let all = own.len() > 1;
        let all_size = all
            .then(|| {
                let d = Area::bounding(own.iter().map(Monitor::area));
                let sent = composite::all_size((d.width, d.height), self.limit);
                (sent != (d.width & !1, d.height & !1)).then_some([sent.0, sent.1])
            })
            .flatten();
        Monitors {
            one_screen: Some(self.one.state()),
            monitors: own,
            shown: self.shown.clone(),
            all,
            chosen_on_host: false,
            all_size,
            added: None,
            join: None,
            fitted: Some(self.can_fit.clone()),
            privacy: Some(self.privacy()),
            withheld: None,
            only_screen: false,
        }
        .with_join(self.can_fit.is_yes().then(|| self.joining()))
    }

    fn monitors_epoch(&self) -> u32 {
        self.epoch
    }

    fn pieces(&self) -> Vec<Piece> {
        self.monitors
            .iter()
            .enumerate()
            .filter(|(i, _)| self.composite.shows(*i))
            .map(|(i, m)| Piece {
                area: DesktopArea::of(m.area()),
                key: self.keys[i],
                within: (0, 0),
                source: (m.width, m.height),
            })
            .collect()
    }

    fn show(&mut self, wanted: &Shown) -> anyhow::Result<bool> {
        match (wanted, self.made.is_some()) {
            // A made screen that could not take a new size (the device
            // turned) is tried once more, as a viewer's Try Again asks.
            (Shown::Fitted, true) if !self.can_fit.is_yes() => {
                self.swap = Some(true);
                return Ok(true);
            }
            (Shown::Fitted, true) => {
                let changes = std::mem::take(&mut self.all_with_made);
                self.relayout |= changes;
                return Ok(changes);
            }
            (Shown::Fitted, false) => {
                self.swap = Some(true);
                return Ok(true);
            }
            // With no monitor of its own, the made screen is all there is.
            (_, true) if self.own().is_empty() => return Ok(false),
            // Every monitor as one picture holds the made screen too.
            (Shown::All, true) => {
                let changes = !std::mem::replace(&mut self.all_with_made, true);
                self.relayout |= changes;
                return Ok(changes);
            }
            (_, true) => {
                self.all_with_made = false;
                self.wanted = wanted.clone();
                self.swap = Some(false);
                return Ok(true);
            }
            (_, false) => {}
        }
        self.wanted = wanted.clone();
        let changes = self.monitors().resolve(wanted) != self.shown;
        self.relayout |= changes;
        Ok(changes)
    }

    fn set_viewer(&mut self, viewer: ViewerScreen) -> anyhow::Result<bool> {
        if self.viewer == Some(viewer) {
            return Ok(false);
        }
        self.viewer = Some(viewer);
        let again = self
            .made
            .is_some_and(|made| made != display::plan(viewer, true));
        if again {
            self.swap = Some(true);
        }
        Ok(again)
    }

    fn set_privacy(&mut self, on: bool) {
        self.private = on;
        self.apply_privacy();
    }

    fn set_one_screen(&mut self, want: Option<display::one::Want>) {
        let keep = display::one::kept(&self.monitors(), self.made_name(), want.as_ref());
        let desktop = super::desktop();
        self.one.set(want, keep, |keep, sized| {
            desk::one_screen(desktop, keep, sized)
        });
        self.rebuild = true;
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn set_join(&mut self, how: Option<Join>, soft: bool, private: bool) {
        self.joins.told(how, soft, private, Default::default);
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn fit_within(&mut self, limit: (u32, u32)) -> anyhow::Result<bool> {
        if self.limit != Some(limit) {
            self.limit = Some(limit);
            self.epoch = self.epoch.wrapping_add(1);
            // The same picture, where the new limit gives the same size.
            self.relayout |=
                self.shown == Shown::All && self.sized_for(limit) != (self.width(), self.height());
        }
        Ok(false)
    }

    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        if self.resized() {
            return Ok(true);
        }
        let news = self.reader.wait_for_news(deadline)?;
        if let Some(arrived) = news.flatten() {
            self.arrived = Some(arrived);
        }
        Ok(news.is_some())
    }

    /// The newest picture is taken at the grab.
    fn grabs_now(&self) -> bool {
        true
    }

    fn arrived(&mut self) -> Option<Instant> {
        self.arrived.take()
    }

    fn pace(&mut self, fps: u32) {
        self.reader.pace(fps);
    }

    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        self.collect(false);
        Ok(self.composite.grab_all())
    }

    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        self.collect(false);
        Ok(self.composite.grab_changed())
    }

    fn pinnable_memory(&self) -> Option<(*mut u8, usize)> {
        Some(self.composite.memory())
    }

    fn resized(&self) -> bool {
        self.relayout || self.rebuild || self.swap.is_some() || self.reader.changed()
    }

    fn resize(&mut self) -> anyhow::Result<()> {
        // What waits is drawn while its place is known, a monitor's not
        // shown too: it may be from here on.
        self.collect(true);
        match self.swap.take() {
            Some(true) => {
                // The privacy screen stays as it is while the screen is made
                // or resized: one that cannot be leaves the monitors blank.
                // A screen resized in place keeps it as it is; a new one is
                // blanked for afresh.
                let new = self.headless.is_none();
                match self.make_screen() {
                    Ok(()) => {
                        self.can_fit = Offer::Yes;
                        self.joins.did(Join::Beside, Ok(()));
                        if self.private && (new || self.blanked.is_none()) {
                            self.blanked = None;
                            self.apply_privacy();
                        }
                    }
                    Err(e) => {
                        let why = format!("{e:#}");
                        tracing::warn!("no screen was made for the viewer: {why}");
                        self.can_fit = Offer::No(why);
                        self.epoch = self.epoch.wrapping_add(1);
                    }
                }
            }
            Some(false) => {
                self.blanked = None;
                (self.made, self.headless) = (None, None);
                self.all_with_made = false;
                self.joins.gone();
                // The outputs as the compositor has them without it.
                self.reader.sync(Instant::now() + FIRST_FRAME)?;
                self.rebuild = true;
                if self.private {
                    self.apply_privacy();
                }
            }
            None => {}
        }
        if self.rebuild || self.reader.changed() {
            self.build();
            if self.monitors.is_empty() {
                bail!(Failure(
                    "the compositor shows no screen to share".to_owned()
                ));
            }
        }
        let made = self.made_name().map(str::to_owned);
        let shown = match (self.made.is_some(), self.all_with_made) {
            (true, true) => Shown::All,
            (true, false) => Shown::Fitted,
            (false, _) => self.monitors().resolve(&self.wanted),
        };
        let index = match &shown {
            Shown::All => None,
            Shown::Monitor(id) => self.monitors.iter().position(|m| &m.id == id),
            Shown::Fitted => self
                .monitors
                .iter()
                .position(|m| Some(&m.id) == made.as_ref()),
        };
        let shown = match (&shown, index) {
            (Shown::Monitor(_), None) => Shown::All,
            _ => shown,
        };
        let index = if self.monitors.len() == 1 {
            Some(0)
        } else {
            index
        };
        self.composite.layout(index, self.limit);
        if shown != self.shown {
            self.shown = shown;
            self.epoch = self.epoch.wrapping_add(1);
        }
        if self.made.is_none() {
            self.wanted = self.shown.clone();
        }
        for (source, key) in self.keys.iter().enumerate() {
            self.reader.show(*key, self.composite.shows(source));
        }
        // Pictures held at a new size are drawn, whole.
        self.collect(true);
        self.reader.followed();
        self.relayout = false;
        Ok(())
    }
}

/// The pointer on a direct capture: the compositor draws it into the
/// picture, so the viewer is told to draw none of its own.
pub struct DirectPointer;

impl crate::platform::PointerWatcher for DirectPointer {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        Ok(Self)
    }

    fn watch(self, stop: &AtomicBool, mut send: impl FnMut(Control) -> bool) -> anyhow::Result<()> {
        let hidden = Control::Cursor {
            width: 1,
            height: 1,
            hot_x: 0,
            hot_y: 0,
            rgba: vec![0; 4],
        };
        if !send(hidden) {
            return Ok(());
        }
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }
}
