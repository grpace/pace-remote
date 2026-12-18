//! Screen capture on Wayland: the sharing session's PipeWire streams, one
//! per shared monitor, read on the capture thread (which runs each stream's
//! loop itself, waiting on all of them at once, so a frame is taken the
//! moment it lands) and composed into one picture (`crate::composite`).
//! When the compositor sends damage, only the damaged rectangles are
//! copied; otherwise every frame counts as whole.
//!
//! **Several monitors.** The desktop's direct route shares every monitor.
//! Through the portal the owner picks in its dialog: one monitor, several,
//! or (on KDE) the whole workspace as one stream. Each stream says where
//! its monitor is on the desktop in the
//! compositor's (logical) coordinates; the monitors are placed on one grid
//! of physical pixels from those (`composite::place`), each at its own
//! pixel size and touching where they touch on the desktop, and listed so a
//! viewer can show one or all. `PACE_DAMAGE_AUDIT=1` compares each buffer
//! whole with the picture kept of it and logs a change the compositor's
//! damage left out (a stale window kept in the picture would be one). A stream of the
//! whole workspace is cut into the compositor's outputs (`xdg-output`)
//! instead, so that one too can be shown alone.
//!
//! A new size (a resolution or scale change) arrives as a new format. The
//! first buffer at that size is held until `resize`, which then copies it
//! whole, so the picture after a change never waits for the next damage.
//! A stream that ends (its monitor unplugged) leaves the others shown.
//!
//! **A screen the viewer's size** (`Shown::Fitted`) is another session,
//! whose first source is an output the desktop makes for it
//! (`sharing::Want::Made`); on Sway and Hyprland the host makes a headless
//! output itself and asks the portal for a monitor again. The capture
//! moves to that session at the next `resize` and back when the viewer
//! chooses one of the computer's own monitors; the input and the pointer
//! follow whichever session is live. The privacy screen then turns the
//! computer's own outputs off (`crate::display::desk`), which is only
//! possible while the session works in a screen of its own: an output
//! that is off sends no picture.
//!
//! **All Monitors with an added screen.** A direct route can stream the
//! computer's own monitors in the same session as the made screen, so All
//! Monitors holds both. Those streams are read only while All Monitors is
//! shown: a stream nobody reads costs the compositor nothing. Through the
//! portal, which shares one or the other, All Monitors goes back to the
//! computer's own.

use super::{
    Failure, portal,
    sharing::{self, Sharing},
    stream::{self, RawFrame, Stream},
};
use crate::{
    composite::{self, Composite, Pixels},
    display::{self, Fit, ViewerScreen, desk},
    encode::{Link, dmabuf},
    platform::{DesktopArea, Grab, Monitor, Monitors, Piece, Rect, Screen, ScreenCapture, Shown},
};
use anyhow::{anyhow, bail};
use pace_protocol::{
    control::{Control, MAX_CURSOR_SIDE},
    monitor::{Area, Join, Offer, Privacy},
};
use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

/// How long the first frame may take after a stream starts.
const FIRST_FRAME: Duration = Duration::from_secs(5);

/// How long after the monitors change every buffer is copied whole.
const WHOLE_AFTER_CHANGE: Duration = Duration::from_secs(2);

/// The frame rate asked of the compositor when the host's settings do not
/// say, and the highest it is ever asked for.
const DEFAULT_FPS: u32 = 60;
const MOST_FPS: u32 = 240;

/// A pointer's image as the picture carries it: its width, height, hot
/// spot and pixels (premultiplied BGRA).
type PointerImage = (u32, u32, (i32, i32), Vec<u8>);

/// One PipeWire stream and what of the picture it feeds.
struct Feed {
    stream: Stream,
    /// The session's stream it reads (`Sharing::stream`).
    index: usize,
    /// Its picture's size in pixels and format, as last negotiated.
    width: u32,
    height: u32,
    format: u32,
    serial: u32,
    /// A buffer at a new size, held for `resize`.
    held: Option<(RawFrame, stream::Info)>,
    /// The stream reached the streaming state at least once.
    streamed: bool,
    /// The stream ended (its monitor went away): dropped at `resize`.
    ended: bool,
    /// The compositor paused the stream after it had streamed (its monitor
    /// was turned off or disabled): left out of the picture until it
    /// streams again.
    paused: bool,
    /// The stream's state and format last logged.
    seen: (i32, u32),
    /// The composite's sources it feeds, and where each lies in its
    /// picture: the whole picture, or one output of a whole workspace.
    parts: Vec<(usize, Rect)>,
    /// The compositor's count of the last buffer taken (`RawFrame::seq`).
    seq: Option<u64>,
    /// The next picture is copied whole: a buffer before it was lost on
    /// the way, or came with no picture, and its damage with it.
    owed: bool,
    /// The compositor's damage is not exact for this stream (KWin's): each
    /// picture is compared for what changed outside it.
    check: bool,
}

pub struct WaylandCapture {
    session: Arc<Sharing>,
    /// Which session this picture reads, for its input and pointer.
    lane: sharing::Lane,
    feeds: Vec<Feed>,
    /// What `pump` waits on, kept between waits: one entry a feed.
    waits: Vec<libc::pollfd>,
    composite: Composite,
    /// The composite's sources as monitors, in order, with the feed each
    /// comes from.
    monitors: Vec<Monitor>,
    from: Vec<usize>,
    /// One stream is the whole workspace, cut into outputs.
    workspace: bool,
    shown: Shown,
    wanted: Shown,
    limit: Option<(u32, u32)>,
    epoch: u32,
    /// What is shown, or how, is to change at the next `resize`.
    relayout: bool,
    /// The places of the monitors changed: they are read again at `resize`.
    rebuild: bool,
    /// The compositor's changes to the monitors' places last seen.
    changes: u32,
    /// `PACE_DAMAGE_AUDIT`: each buffer is compared whole with the picture
    /// kept of it, and a change outside the damage the compositor said is
    /// logged, then copied (a stale window left in the picture is such a
    /// change).
    audit: bool,
    /// Buffers the compositor sent that never arrived, and pictures that
    /// changed outside the damage it said (found where it is compared),
    /// since `copy_since`.
    lost: u32,
    unsaid: u32,
    /// Pictures whose damage listed nothing, copied whole.
    unlisted: u32,
    /// Until then every buffer is copied whole: after a change of scale
    /// KWin says only part of a repainted output is damaged, which would
    /// leave the old picture around the new one.
    whole_until: Option<Instant>,
    /// The feed that last sent the pointer's image: only it may hide it.
    cursor_from: Option<usize>,
    /// Whether the picture carries the pointer (`draw_pointer`), and the
    /// pointer as the streams last said: its image (premultiplied BGRA,
    /// with its hot spot) and where it is on the desktop.
    draws_pointer: bool,
    pointer_image: Option<PointerImage>,
    pointer_at: Option<(i32, i32)>,
    /// How many images the streams have said, and what the composite was
    /// last given: so the pointer is handed over only when it changed.
    pointer_images: u64,
    pointer_laid: Option<(u64, (i32, i32))>,
    /// Time spent copying (and scaling) pictures into the composite, and
    /// how many buffers, since `copy_since`: logged now and then.
    copy_time: Duration,
    copies: u32,
    copy_since: Instant,
    /// Where the owner's consent is kept, for the sessions opened later.
    data_dir: Option<std::path::PathBuf>,
    /// The highest frame rate asked of the compositor.
    fps: u32,
    /// The stream that last said the pointer is on it.
    place_from: Option<usize>,
    /// The viewer's own screen, once it said.
    viewer: Option<ViewerScreen>,
    /// Whether a screen can be made for the viewer here, or why not.
    can_fit: Offer,
    /// The screen made for the viewer, while the picture shows it: what it
    /// was made to, and on Sway and Hyprland the output itself.
    made: Option<Fit>,
    /// Where the desktop put the made screen, read when it joined.
    added_at: Option<pace_protocol::monitor::Area>,
    headless: Option<desk::Headless>,
    /// The computer's own monitors as last listed, for the viewer's menu
    /// while the picture shows the made screen.
    own: Vec<Monitor>,
    /// A move to the made screen (true) or back to the computer's own
    /// (false) is due at the next `resize`.
    swap: Option<bool>,
    /// All Monitors, with the made screen among them (direct routes only).
    all_with_made: bool,
    /// The privacy screen: whether the viewer wants it, the outputs turned
    /// off for it, and why they could not be.
    private: bool,
    blanked: Option<desk::Off>,
    not_blanked: Option<String>,
    /// One Screen: the outputs turned off for it, and the mode changed.
    one: display::one::Keeper,
    /// Streams paused when last looked at while One Screen is on: one more
    /// is looked into (GNOME pauses the kept monitor's as its mode changes).
    paused_seen: usize,
    /// How the made screen joins the desktop, and what holds it as the
    /// main screen while it is.
    joins: display::join::Joins,
    main: Option<desk::MainOutput>,
    /// One monitor's stream of DMA-BUFs: where its newest picture is left
    /// for an encoder on the GPU, whether the encoder reads it there, and
    /// what changed since the last grab.
    slot: Arc<dmabuf::Slot>,
    direct: bool,
    gpu_dirty: Option<Rect>,
}

/// A stream reading source `index` of `session`, offering `size` when it
/// is a screen made for the viewer. `gpu`: the pictures may come as
/// DMA-BUFs, for an encoder that reads them on the GPU (one stream alone,
/// whose picture is not composed with others).
fn feed_of(
    session: &Sharing,
    index: usize,
    size: Option<(u32, u32)>,
    fps: u32,
    gpu: bool,
) -> anyhow::Result<Feed> {
    let s = session
        .stream(index)
        .ok_or_else(|| anyhow!(Failure("that shared screen has gone".to_owned())))?;
    let remote = session.open_pipewire_remote()?;
    let stream = Stream::open(
        remote,
        s.node,
        fps,
        size.filter(|_| s.made),
        gpu && dmabuf::allowed(),
    )
    .map_err(|e| anyhow!(Failure(format!("{e:#}"))))?;
    Ok(Feed {
        stream,
        index,
        width: 0,
        height: 0,
        format: 0,
        serial: 0,
        held: None,
        streamed: false,
        ended: false,
        paused: false,
        seen: (0, 0),
        parts: Vec::new(),
        seq: None,
        owed: false,
        check: false,
    })
}

/// A stream for each source of `session` that is read from the start: in a
/// session with a made screen that is the screen alone, as the computer's
/// own monitors are read only for All Monitors.
fn feeds_of(session: &Sharing, size: Option<(u32, u32)>, fps: u32) -> anyhow::Result<Vec<Feed>> {
    let made_session = matches!(session.want, sharing::Want::Made(..));
    let streams = session.streams();
    let read: Vec<usize> = streams
        .iter()
        .enumerate()
        .filter(|(_, s)| !made_session || s.made)
        .map(|(index, _)| index)
        .collect();
    let gpu = read.len() == 1;
    read.into_iter()
        .map(|index| feed_of(session, index, size, fps, gpu))
        .collect()
}

/// Whether this desktop makes a screen for a viewer, or why not.
fn can_fit() -> Offer {
    match super::desktop() {
        super::Desktop::Wlroots if desk::tiling().is_some() => Offer::Yes,
        super::Desktop::Wlroots => Offer::No(
            "its desktop has no command that makes a screen: of the wlroots desktops only Sway \
             and Hyprland do"
                .to_owned(),
        ),
        _ if sharing::direct().is_some() => Offer::Yes,
        _ => match portal::probe().map(|p| p.screencast) {
            Ok(Ok((_, types))) if types & portal::SOURCE_VIRTUAL != 0 => Offer::Yes,
            _ => Offer::No("its desktop's portal makes no screens of its own".to_owned()),
        },
    }
}

impl WaylandCapture {
    pub fn open(screen: &Screen) -> anyhow::Result<Self> {
        let session = sharing::acquire(
            screen.data_dir.as_deref(),
            sharing::WAIT_FOR_OWNER,
            sharing::Want::Own,
            Some(&screen.lane),
        )?;
        // This picture's input and pointer follow what it reads.
        screen.lane.set(&session);
        let fps = screen.max_fps.unwrap_or(DEFAULT_FPS).clamp(1, MOST_FPS);
        let feeds = feeds_of(&session, None, fps)?;
        let changes = session.changes.load(Ordering::Relaxed);
        let mut capture = Self {
            session,
            lane: screen.lane.clone(),
            feeds,
            waits: Vec::new(),
            composite: Composite::new(&[], true),
            monitors: Vec::new(),
            from: Vec::new(),
            workspace: false,
            shown: Shown::All,
            wanted: Shown::All,
            limit: None,
            epoch: 0,
            relayout: false,
            rebuild: true,
            changes,
            whole_until: None,
            audit: std::env::var_os("PACE_DAMAGE_AUDIT").is_some_and(|v| v != "0"),
            lost: 0,
            unsaid: 0,
            unlisted: 0,
            cursor_from: None,
            draws_pointer: false,
            pointer_image: None,
            pointer_at: None,
            pointer_images: 0,
            pointer_laid: None,
            copy_time: Duration::ZERO,
            copies: 0,
            copy_since: Instant::now(),
            data_dir: screen.data_dir.clone(),
            fps,
            place_from: None,
            viewer: None,
            can_fit: can_fit(),
            made: None,
            added_at: None,
            headless: None,
            own: Vec::new(),
            paused_seen: 0,
            one: display::one::Keeper::new(match desk::can_blank(super::desktop()) {
                Ok(()) => pace_protocol::monitor::Offer::Yes,
                Err(why) => pace_protocol::monitor::Offer::No(why),
            }),
            swap: None,
            all_with_made: false,
            private: false,
            blanked: None,
            not_blanked: None,
            joins: Default::default(),
            main: None,
            slot: Arc::default(),
            direct: false,
            gpu_dirty: None,
        };
        capture.first_pictures(0)?;
        capture.resize()?;
        Ok(capture)
    }

    /// Waits for the first picture of every stream from feed `from` on,
    /// which gives its size.
    fn first_pictures(&mut self, from: usize) -> anyhow::Result<()> {
        let deadline = Instant::now() + FIRST_FRAME;
        // A wlroots portal sends nothing until the output next repaints.
        let mut wake = (super::desktop() == super::Desktop::Wlroots)
            .then(|| Instant::now() + Duration::from_millis(500));
        while self.feeds[from..]
            .iter()
            .any(|f| f.held.is_none() && !f.ended)
        {
            if wake.is_some_and(|at| Instant::now() > at) {
                wake = None;
                super::virtual_input::nudge();
            }
            if Instant::now() > deadline {
                let waiting = self.feeds[from..]
                    .iter()
                    .filter(|f| f.held.is_none() && !f.ended)
                    .count();
                if waiting == self.feeds.len() {
                    bail!(Failure(format!(
                        "the compositor sent no picture within {} s of starting the \
                         screen-sharing stream",
                        FIRST_FRAME.as_secs()
                    )));
                }
                tracing::warn!(
                    "{} sent no picture; showing the others",
                    pace_protocol::text::count(waiting, "shared monitor")
                );
                for f in &mut self.feeds[from..] {
                    f.ended |= f.held.is_none();
                }
                break;
            }
            self.pump(50)?;
        }
        Ok(())
    }

    /// Moves the capture to `session`, whose streams offer `size`. On
    /// failure the capture reads what it read before.
    fn move_to(&mut self, session: Arc<Sharing>, size: Option<(u32, u32)>) -> anyhow::Result<()> {
        let feeds = feeds_of(&session, size, self.fps)?;
        let was = (
            std::mem::replace(&mut self.session, session),
            std::mem::replace(&mut self.feeds, feeds),
        );
        if let Err(e) = self.first_pictures(0) {
            for f in &mut self.feeds {
                f.held = None;
                f.stream.give_back();
            }
            (self.session, self.feeds) = was;
            return Err(e);
        }
        // The old streams' lent buffers go back before the streams do.
        let (_, mut old) = was;
        for f in &mut old {
            f.held = None;
            f.stream.give_back();
        }
        self.changes = self.session.changes.load(Ordering::Relaxed);
        self.cursor_from = None;
        self.rebuild = true;
        self.lane.set(&self.session);
        Ok(())
    }

    /// Moves to a screen made for the viewer. Says why not, for the
    /// viewer's menu; the picture then stays as it was.
    fn move_to_made(&mut self) -> Result<(), String> {
        let viewer = self
            .viewer
            .ok_or("the viewer did not say how large its own screen is")?;
        let desktop = super::desktop();
        let fit = display::plan(viewer, true);
        let size = (fit.width, fit.height);
        let words = |e: anyhow::Error| format!("{e:#}");
        display::forced_failure(self.made.is_some()).map_err(words)?;
        // What is on now must still be on, and where it is, once the new
        // screen is there. Only the computer's own: a screen made before
        // goes as the new one comes.
        let old = self.made_output();
        let were: Vec<desk::OutputPlace> = desk::places(desktop)
            .unwrap_or_default()
            .into_iter()
            .filter(|(name, ..)| Some(name) != old.as_ref())
            .collect();
        if self.made.is_none() {
            self.own = self.monitors.clone();
        }
        let (want, headless, offered) = if desktop == super::Desktop::Wlroots {
            // The old output goes before the new one is made.
            self.headless = None;
            let made = desk::Headless::make(fit).map_err(words)?;
            (sharing::Want::Chosen(size.0, size.1), Some(made), None)
        } else {
            (sharing::Want::Made(size.0, size.1), None, Some(size))
        };
        let session = sharing::acquire(
            self.data_dir.as_deref(),
            sharing::WAIT_FOR_OWNER,
            want,
            Some(&self.lane),
        )
        .map_err(words)?;
        // The new screen is there. The privacy screen and the main screen
        // let go of the old one now, while it still is (GNOME's way back
        // names it), and not before: a screen that cannot be made leaves
        // the monitors as blank as they were. They are blanked again for
        // the new one once the picture moves to it. On Sway and Hyprland
        // the old one is gone already, and they hold on until the portal
        // is known to share the new one.
        if headless.is_none() {
            self.blanked = None;
            self.main = None;
        }
        self.all_with_made = false;
        self.move_to(session, offered).map_err(words)?;
        if let Some(made) = &headless {
            // The portal chose a monitor itself: it must be the new one.
            let got = self
                .feeds
                .first()
                .and_then(|f| f.held.as_ref())
                .map(|(_, info)| (info.width, info.height));
            if got != Some(size) {
                self.swap = Some(false);
                return Err(format!(
                    "its portal shared another monitor than the screen made for you: name \
                     that screen in the portal's own settings (in xdg-desktop-portal-wlr's \
                     config, `chooser_type=none` and `output_name={}`)",
                    made.name
                ));
            }
            self.blanked = None;
            self.main = None;
        }
        // Always said, even at 100%: KWin remembers each output's scale,
        // and a made screen comes back under the name it had last time.
        let made = self.made_output();
        if let Some(name) = &made
            && let Err(e) = desk::set_scale(desktop, name, fit.scale)
        {
            tracing::info!("the viewer's screen keeps the desktop's own scale: {e:#}");
        }
        // At its size now, so a place that overlaps a monitor is seen.
        desk::heal(desktop, &were, made.as_deref());
        (self.made, self.headless) = (Some(fit), headless);
        let (main, beside) = desk::join_offers(desktop);
        let how = self.joins.settle(self.private, &main, &beside, || {
            display::join::read_wayland(desktop)
        });
        self.join(how);
        tracing::info!(
            "showing a {}x{} screen made for the viewer, at {}%",
            fit.width,
            fit.height,
            fit.scale
        );
        Ok(())
    }

    /// Moves back to the monitors the owner shared.
    fn move_to_own(&mut self) -> anyhow::Result<()> {
        // The computer's own monitors come back on before the picture
        // moves to them, and the main screen is theirs again.
        self.blanked = None;
        self.main = None;
        self.joins.gone();
        self.all_with_made = false;
        let session = sharing::acquire(
            self.data_dir.as_deref(),
            sharing::WAIT_FOR_OWNER,
            sharing::Want::Own,
            Some(&self.lane),
        )?;
        self.move_to(session, None)?;
        (self.made, self.headless) = (None, None);
        Ok(())
    }

    /// Whether feed `f` reads one of the computer's own monitors in a
    /// session that made a screen.
    fn is_own_feed(&self, f: &Feed) -> bool {
        self.made.is_some() && self.session.stream(f.index).is_some_and(|s| !s.made)
    }

    /// Stops reading the computer's own monitors beside the made screen.
    /// With `again`, their streams are not used anymore either: a monitor
    /// turned off and on comes back as a new output.
    fn close_own_feeds(&mut self, again: bool) {
        let session = self.session.clone();
        let mut kept = Vec::with_capacity(self.feeds.len());
        for mut f in std::mem::take(&mut self.feeds) {
            if self.made.is_some() && session.stream(f.index).is_some_and(|s| !s.made) {
                if again && let Some(s) = session.stream(f.index) {
                    s.gone.store(true, Ordering::Relaxed);
                }
                f.held = None;
                f.stream.give_back();
            } else {
                kept.push(f);
            }
        }
        self.feeds = kept;
        self.rebuild = true;
    }

    /// Reads the computer's own monitors while All Monitors shows them
    /// beside the made screen, and stops when it does not.
    fn settle_own_feeds(&mut self) {
        if !self.session.can_hold_all() {
            return;
        }
        let open = self.feeds.iter().any(|f| !f.ended && self.is_own_feed(f));
        if !self.all_with_made {
            if open {
                self.close_own_feeds(false);
            }
            return;
        }
        if open {
            return;
        }
        let from = self.feeds.len();
        let opened = self.session.add_own().and_then(|indexes| {
            for index in indexes {
                if !self.feeds.iter().any(|f| f.index == index && !f.ended) {
                    self.feeds
                        .push(feed_of(&self.session, index, None, self.fps, false)?);
                }
            }
            self.first_pictures(from)
        });
        match opened {
            Ok(()) => self.rebuild = true,
            Err(e) => {
                tracing::warn!("All Monitors shows only the added screen: {e:#}");
                for mut f in self.feeds.drain(from..) {
                    f.held = None;
                    f.stream.give_back();
                }
                self.all_with_made = false;
                self.rebuild = true;
            }
        }
    }

    /// Streams the computer's monitors that are on and have no stream that
    /// works: a compositor ends or pauses the stream of an output turned off
    /// (or, GNOME, one whose mode changed), and never resumes it. The direct
    /// routes open them anew; the portal shares what its dialog gave, so
    /// there the next connection gets them.
    fn reopen_own(&mut self) {
        if self.session.chose_on_host() || self.made.is_some() {
            return;
        }
        let on = desk::outputs_on(super::desktop()).unwrap_or_default();
        for f in &mut self.feeds {
            let Some(s) = self.session.stream(f.index) else {
                continue;
            };
            let lit = s.place.name().is_some_and(|n| on.contains(&n));
            if f.ended || (f.paused && lit) {
                s.gone.store(true, Ordering::Relaxed);
                f.ended = true;
                f.held = None;
                f.stream.give_back();
            }
        }
        self.feeds.retain(|f| !f.ended);
        let from = self.feeds.len();
        let opened = self.session.add_own().and_then(|indexes| {
            for index in indexes {
                if !self.feeds.iter().any(|f| f.index == index) {
                    self.feeds
                        .push(feed_of(&self.session, index, None, self.fps, false)?);
                }
            }
            self.first_pictures(from)
        });
        if let Err(e) = opened {
            tracing::warn!("the monitors that came back are not streamed yet: {e:#}");
        }
        self.rebuild = true;
    }

    /// Where the made screen is in the list of monitors.
    fn made_index(&self) -> Option<usize> {
        self.from
            .iter()
            .position(|&i| {
                self.feeds
                    .get(i)
                    .and_then(|f| self.session.stream(f.index))
                    .is_some_and(|s| s.made)
            })
            .or(Some(0))
    }

    /// Joins the made screen to the desktop as `how`.
    fn join(&mut self, how: Join) {
        self.main = None;
        let joined = match (how, self.made_output()) {
            (Join::Beside, _) => Ok(()),
            (Join::Main, Some(name)) => {
                desk::make_main(super::desktop(), &name).map(|main| self.main = Some(main))
            }
            (Join::Main, None) => Err(anyhow!("the desktop did not name the made screen")),
        };
        self.joins.did(how, joined);
        self.added_at = self
            .made_output()
            .and_then(|name| desk::place_of(super::desktop(), &name));
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// The made screen's output, by the name the desktop's commands take.
    fn made_output(&self) -> Option<String> {
        self.headless
            .as_ref()
            .map(|h| h.name.clone())
            .or_else(|| self.session.made_output())
    }

    /// Turns the computer's own outputs off, or on again, as the viewer
    /// last asked and for the screen the picture shows now.
    fn apply_privacy(&mut self) {
        self.blanked = None;
        self.not_blanked = None;
        if self.private {
            let desktop = super::desktop();
            let tried = match (self.made, self.made_output()) {
                (Some(_), Some(keep)) => desk::can_blank(desktop)
                    .and_then(|()| desk::blank(desktop, &keep).map_err(|e| format!("{e:#}"))),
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
        // The monitors went off or came back: their streams do not follow,
        // and All Monitors opens new ones of what is on now.
        if self.all_with_made {
            self.close_own_feeds(true);
        }
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn privacy(&self) -> Privacy {
        super::privacy(
            self.blanked.is_some(),
            self.not_blanked.as_deref(),
            self.made.is_some(),
        )
    }

    /// Runs every stream's loop once without waiting and takes what they
    /// filled; when nothing came, waits up to `timeout_ms` for any of them.
    /// Returns whether the picture changed.
    fn pump(&mut self, timeout_ms: i32) -> anyhow::Result<bool> {
        let mut changed = self.drain_all()?;
        if changed || timeout_ms <= 0 {
            return Ok(changed);
        }
        self.waits.clear();
        self.waits.extend(self.feeds.iter().map(|f| libc::pollfd {
            fd: f.stream.fd(),
            events: libc::POLLIN,
            revents: 0,
        }));
        // SAFETY: `waits` holds one valid pollfd per live stream loop, and
        // its length is passed.
        unsafe {
            libc::poll(
                self.waits.as_mut_ptr(),
                self.waits.len() as libc::nfds_t,
                timeout_ms,
            )
        };
        changed |= self.drain_all()?;
        Ok(changed)
    }

    fn drain_all(&mut self) -> anyhow::Result<bool> {
        let mut changed = false;
        for i in 0..self.feeds.len() {
            if self.feeds[i].ended {
                continue;
            }
            self.feeds[i].stream.iterate(0)?;
            changed |= self.drain(i)?;
        }
        Ok(changed)
    }

    /// Takes every buffer feed `i` has filled. Returns whether the picture
    /// changed.
    fn drain(&mut self, i: usize) -> anyhow::Result<bool> {
        let info = self.feeds[i].stream.info();
        let f = &mut self.feeds[i];
        if (info.state, info.serial) != f.seen {
            f.seen = (info.state, info.serial);
            tracing::debug!(
                "PipeWire stream {} state {}, format {} ({}x{}{})",
                f.index,
                info.state,
                info.serial,
                info.width,
                info.height,
                if info.dmabuf != 0 {
                    format!(", DMA-BUFs laid out as {:#x}", info.modifier)
                } else {
                    String::new()
                }
            );
        }
        let ended = match info.state {
            stream::STATE_ERROR => Some(format!(
                "the screen-sharing stream failed: {}",
                info.error()
            )),
            stream::STATE_UNCONNECTED if f.streamed => Some(
                "screen sharing ended on this machine: its owner stopped it, or the desktop \
                 ended the session"
                    .to_owned(),
            ),
            stream::STATE_STREAMING => {
                f.streamed = true;
                if std::mem::take(&mut f.paused) {
                    tracing::info!("a shared monitor's stream runs again; showing it");
                    self.rebuild = true;
                }
                None
            }
            // GNOME ends screen sharing when the screen locks, and the
            // stream only pauses: say so, rather than show the last picture
            // as if it were live. Unlocked, the next connection starts it
            // again, with no dialog.
            stream::STATE_PAUSED if f.streamed && !f.paused && self.session.screen_locked() => {
                Some(portal::locked_words(&format!(
                    "{}'s",
                    crate::platform::hostname()
                )))
            }
            stream::STATE_PAUSED if f.streamed && !f.paused => {
                tracing::info!("a shared monitor's stream paused (it was turned off or disabled)");
                f.paused = true;
                self.rebuild = true;
                None
            }
            _ => None,
        };
        if let Some(why) = ended {
            let live = self.feeds.iter().filter(|f| !f.ended).count();
            if live <= 1 {
                bail!(Failure(why));
            }
            // One monitor of several went away: the others stay.
            tracing::info!("a shared monitor's stream ended ({why}); showing the others");
            self.feeds[i].ended = true;
            if let Some(s) = self.session.stream(self.feeds[i].index) {
                s.gone.store(true, Ordering::Relaxed);
            }
            self.rebuild = true;
            return Ok(true);
        }
        // An encoder could not read the DMA-BUFs: shared memory from now
        // on, and the encoder opens again (as at a new size) to be handed
        // pixels.
        if info.dmabuf != 0 && self.slot.refused() && self.direct {
            self.direct = false;
            self.slot.clear();
            self.feeds[i].stream.use_shm();
            self.rebuild = true;
            return Ok(true);
        }
        let mut changed = false;
        while self.feeds[i].held.is_none() {
            let Some(frame) = self.feeds[i].stream.take() else {
                break;
            };
            changed |= self.absorb(i, frame, info);
        }
        Ok(changed)
    }

    /// Where a place in feed `i`'s pixels is on the desktop, when a monitor
    /// the picture shows has it.
    fn on_desktop(&self, i: usize, x: i32, y: i32) -> Option<(i32, i32)> {
        let feed = self.feeds.get(i)?;
        self.monitors
            .iter()
            .enumerate()
            .filter(|(m, _)| self.composite.shows(*m) && self.from.get(*m) == Some(&i))
            .find_map(|(m, monitor)| {
                let within = feed.parts.iter().find(|(s, _)| *s == m)?.1;
                let area = DesktopArea::of(monitor.area());
                let (px, py) = (x - within.x as i32, y - within.y as i32);
                ((0..area.width as i32).contains(&px) && (0..area.height as i32).contains(&py))
                    .then_some((area.left + px, area.top + py))
            })
    }

    /// Reads one lent buffer of feed `i`: the pointer, then the picture.
    /// Returns whether the picture changed.
    fn absorb(&mut self, i: usize, f: RawFrame, info: stream::Info) -> bool {
        match f.cursor {
            1 => {
                self.cursor_from = Some(i);
                self.session.cursor.publish(cursor_from(&f));
            }
            // Hidden: on the stream it was last shown on, or the pointer
            // only left that monitor for another.
            2 if self.cursor_from.is_none_or(|from| from == i) => {
                self.session.cursor.publish(cursor_from(&f));
            }
            _ => {}
        }
        match f.cursor_place {
            1 => {
                self.place_from = Some(i);
                let at = self.on_desktop(i, f.cursor_x, f.cursor_y);
                *self.session.place.lock().unwrap_or_else(|e| e.into_inner()) = Some(at);
            }
            // Off this stream: gone, unless another has it by now.
            2 if self.place_from.is_none_or(|from| from == i) => {
                *self.session.place.lock().unwrap_or_else(|e| e.into_inner()) = Some(None);
            }
            _ => {}
        }
        let moved = self.note_pointer(i, &f);
        self.absorb_picture(i, f, info) || moved
    }

    /// Notes the pointer one buffer of feed `i` says of, for a picture that
    /// carries it. Returns whether that changed the picture.
    fn note_pointer(&mut self, i: usize, f: &RawFrame) -> bool {
        if !self.draws_pointer {
            return false;
        }
        match f.cursor {
            1 => {
                self.pointer_image = pointer_image(f);
                self.pointer_images += 1;
            }
            2 if self.cursor_from.is_none_or(|from| from == i) => {
                self.pointer_image = None;
                self.pointer_images += 1;
            }
            _ => {}
        }
        match f.cursor_place {
            1 => self.pointer_at = self.on_desktop(i, f.cursor_x, f.cursor_y),
            2 if self.place_from.is_none_or(|from| from == i) => self.pointer_at = None,
            _ => {}
        }
        self.lay_pointer()
    }

    /// Gives the composite the pointer as last said. Returns whether that
    /// changed the picture.
    fn lay_pointer(&mut self) -> bool {
        let now = self
            .pointer_at
            .filter(|_| self.draws_pointer)
            .map(|at| (self.pointer_images, at));
        if now == self.pointer_laid {
            return false;
        }
        self.pointer_laid = now;
        let pointer = match (&self.pointer_image, self.pointer_at) {
            (Some((w, h, hot, pixels)), Some((x, y))) if self.draws_pointer => {
                Some(composite::Pointer {
                    x: x - hot.0,
                    y: y - hot.1,
                    width: *w,
                    height: *h,
                    pixels: pixels.clone(),
                })
            }
            _ => None,
        };
        let was = self.composite.changed();
        self.composite.set_pointer(pointer);
        !was && self.composite.changed()
    }

    /// Reads the picture of one lent buffer of feed `i`. Returns whether it
    /// changed.
    fn absorb_picture(&mut self, i: usize, f: RawFrame, info: stream::Info) -> bool {
        let feed = &mut self.feeds[i];
        // A compositor's damage says what changed since the buffer it sent
        // before. When one of those never arrived (PipeWire hands a slow
        // reader only the newest), what it changed is in no damage this
        // side sees, and would stay stale: the next picture goes whole.
        if f.has_seq != 0
            && feed
                .seq
                .replace(f.seq)
                .is_some_and(|last| f.seq.wrapping_sub(last) > 1)
        {
            feed.owed = true;
            self.lost += 1;
        }
        if info.dmabuf != 0 && feed.width == 0 {
            tracing::debug!(
                "a first DMA-BUF buffer: descriptor {}, {} bytes, {} a row",
                f.dmabuf_fd,
                f.size,
                f.stride
            );
        }
        if f.dmabuf_fd >= 0 {
            if f.serial != feed.serial || feed.width == 0 {
                // A new size: kept for `resize`, which publishes it.
                feed.held = Some((f, info));
                return true;
            }
            return self.publish(i, &f, info, false);
        }
        if info.dmabuf != 0 {
            // A DMA-BUF stream's buffer with no picture (the pointer
            // moved): kept lent, as the newest picture is in the one before.
            return false;
        }
        if f.pixels.is_null() {
            feed.stream.give_back();
            // Its damage would be lost: the next buffer's is counted from
            // this one, so the next is copied whole.
            if f.damage_count != 0 {
                feed.owed = true;
                tracing::debug!("a buffer with damage and no picture: the next is copied whole");
            }
            return false;
        }
        if f.serial != feed.serial || feed.width == 0 {
            // A new size: kept for `resize`.
            feed.held = Some((f, info));
            return true;
        }
        let started = Instant::now();
        let owed = std::mem::take(&mut feed.owed);
        // A picture whose damage lists nothing at all: GNOME's Mutter sent
        // one now and then for a change it did not say (a window of a few
        // hundred pixels gone, seen by PACE_DAMAGE_AUDIT at 150%), so it is
        // not taken to mean nothing changed.
        let unlisted = f.damage_count == 0;
        self.unlisted += unlisted as u32;
        let whole = owed
            || unlisted
            || f.damage_count < 0
            || self.whole_until.is_some_and(|until| started < until);
        let changed = if !whole && self.feeds[i].check {
            self.copy_compared(i, &f, info.format)
        } else {
            self.copy(i, &f, info.format, whole)
        };
        if self.audit {
            self.audit(i, &f, info.format);
        }
        self.feeds[i].stream.give_back();
        self.copy_time += started.elapsed();
        self.copies += 1;
        if self.copy_since.elapsed() >= Duration::from_secs(5) {
            tracing::debug!(
                "composed {} buffers in the last {:.0} s, {:.2} ms each; {} lost on the way, \
                 {} changed outside the damage said, {} said no damage (copied whole)",
                self.copies,
                self.copy_since.elapsed().as_secs_f64(),
                self.copy_time.as_secs_f64() * 1000.0 / self.copies.max(1) as f64,
                self.lost,
                self.unsaid,
                self.unlisted
            );
            (self.copy_time, self.copies, self.copy_since) = (Duration::ZERO, 0, Instant::now());
            (self.lost, self.unsaid, self.unlisted) = (0, 0, 0);
        }
        changed
    }

    /// Whether the picture can stay on the GPU: one stream, shown whole and
    /// unscaled, and no encoder has refused its DMA-BUFs.
    fn gpu_ok(&self) -> bool {
        let [feed] = &self.feeds[..] else {
            return false;
        };
        let whole = |r: &Rect| (r.x, r.y, r.width, r.height) == (0, 0, feed.width, feed.height);
        matches!(&feed.parts[..], [(_, r)] if whole(r))
            && !self.composite.scaled()
            && !self.slot.refused()
    }

    /// Feed `i`'s picture is a DMA-BUF: left for the encoder with what
    /// changed (all of it when `whole`), or, where it cannot stay on the
    /// GPU, the stream is asked for shared memory instead. Returns whether
    /// the picture changed.
    fn publish(&mut self, i: usize, f: &RawFrame, info: stream::Info, whole: bool) -> bool {
        if !self.gpu_ok() {
            self.feeds[i].stream.use_shm();
            return false;
        }
        let (width, height) = (self.feeds[i].width, self.feeds[i].height);
        let all = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        let whole = whole
            || std::mem::take(&mut self.feeds[i].owed)
            || self.feeds[i].check
            // A picture whose damage lists nothing (`unlisted` in `take`).
            || f.damage_count <= 0
            || self.whole_until.is_some_and(|until| Instant::now() < until);
        let changed = if whole {
            Some(all)
        } else {
            f.damage[..f.damage_count.max(0) as usize]
                .iter()
                .filter_map(|d| {
                    let left = d.x.clamp(0, width as i32) as u32;
                    let top = d.y.clamp(0, height as i32) as u32;
                    let right = (d.x as i64 + d.width as i64).clamp(0, width as i64) as u32;
                    let bottom = (d.y as i64 + d.height as i64).clamp(0, height as i64) as u32;
                    (right > left && bottom > top).then_some(Rect {
                        x: left,
                        y: top,
                        width: right - left,
                        height: bottom - top,
                    })
                })
                .reduce(Rect::union)
        };
        let Some(changed) = changed else {
            return false;
        };
        let buffer = dmabuf::Buffer {
            fd: f.dmabuf_fd,
            fourcc: if info.format == stream::FORMAT_BGRA {
                stream::DRM_ARGB8888
            } else {
                stream::DRM_XRGB8888
            },
            modifier: info.modifier,
            offset: f.dmabuf_offset,
            stride: f.stride.max(0) as u32,
            width,
            height,
            serial: f.serial,
        };
        self.slot.publish(buffer, changed);
        self.gpu_dirty = Some(self.gpu_dirty.map_or(changed, |d| d.union(changed)));
        true
    }

    /// `PACE_DAMAGE_AUDIT`: after `f` was copied, says where the picture
    /// kept of each monitor it feeds still differs from it: a ghost, which
    /// would stay until something redrew that part. Copying it whole
    /// afterwards puts that right.
    fn audit(&mut self, i: usize, f: &RawFrame, format: u32) {
        let feed = &self.feeds[i];
        let stride = f.stride.max(0) as usize;
        if feed.width == 0
            || stride < feed.width as usize * 4
            || (f.size as usize)
                < stride * (feed.height as usize).saturating_sub(1) + feed.width as usize * 4
        {
            return;
        }
        // SAFETY: as in `copy`: lent until `give_back`, `size` bytes, every
        // row inside (checked above).
        let src = unsafe { std::slice::from_raw_parts(f.pixels, f.size as usize) };
        let damage: Vec<_> = f.damage[..f.damage_count.max(0) as usize]
            .iter()
            .map(|d| (d.x, d.y, d.width, d.height))
            .collect();
        for &(source, within) in &feed.parts {
            let px = Pixels {
                data: &src[within.y as usize * stride + within.x as usize * 4..],
                stride,
                origin: (0, 0),
                swap: matches!(format, stream::FORMAT_RGBX | stream::FORMAT_RGBA),
            };
            if let Some(r) = self.composite.unreported(source, &px, None) {
                tracing::warn!(
                    "PACE_DAMAGE_AUDIT: {} kept a stale picture ({}x{} at {},{} differs from the \
                     compositor's; damage {:?}{}): copied whole",
                    self.monitors
                        .get(source)
                        .map_or("a monitor", |m| m.id.as_str()),
                    r.width,
                    r.height,
                    r.x,
                    r.y,
                    damage,
                    if feed.check { ", compared" } else { "" },
                );
                let whole = Rect {
                    x: 0,
                    y: 0,
                    width: within.width,
                    height: within.height,
                };
                self.composite.put(source, &px, whole);
            }
        }
    }

    /// Copies what `f` changed into the composite, for a stream whose
    /// damage is not exact: the box around the damage, then what changed
    /// outside it, found by comparing the rest with the picture kept.
    fn copy_compared(&mut self, i: usize, f: &RawFrame, format: u32) -> bool {
        let mut changed = false;
        let feed = &self.feeds[i];
        let stride = f.stride.max(0) as usize;
        if feed.width == 0
            || stride < feed.width as usize * 4
            || (f.size as usize)
                < stride * (feed.height as usize).saturating_sub(1) + feed.width as usize * 4
        {
            return changed;
        }
        // SAFETY: as in `copy`: lent until `give_back`, `size` bytes, every
        // row inside (checked above).
        let src = unsafe { std::slice::from_raw_parts(f.pixels, f.size as usize) };
        let damage = f.damage[..f.damage_count.max(0) as usize]
            .iter()
            .filter(|d| d.width > 0 && d.height > 0)
            .map(|d| Rect {
                x: d.x.max(0) as u32,
                y: d.y.max(0) as u32,
                width: d.width,
                height: d.height,
            })
            .reduce(Rect::union);
        let mut unsaid = false;
        for &(source, within) in &feed.parts {
            let px = Pixels {
                data: &src[within.y as usize * stride + within.x as usize * 4..],
                stride,
                origin: (0, 0),
                swap: matches!(format, stream::FORMAT_RGBX | stream::FORMAT_RGBA),
            };
            // The damage's box, in the part's own pixels.
            let skip = damage.and_then(|d| {
                let (x0, y0) = (d.x.max(within.x), d.y.max(within.y));
                let x1 = (d.x + d.width).min(within.x + within.width);
                let y1 = (d.y + d.height).min(within.y + within.height);
                (x1 > x0 && y1 > y0).then(|| Rect {
                    x: x0 - within.x,
                    y: y0 - within.y,
                    width: x1 - x0,
                    height: y1 - y0,
                })
            });
            if let Some(r) = skip {
                changed |= self.composite.put(source, &px, r);
            }
            let (drawn, found) = self.composite.put_changed(source, &px, skip);
            changed |= drawn;
            unsaid |= found.is_some();
        }
        self.unsaid += unsaid as u32;
        changed
    }

    /// Copies what `f` changed (all of it when `whole`) into the composite.
    fn copy(&mut self, i: usize, f: &RawFrame, format: u32, whole: bool) -> bool {
        let feed = &self.feeds[i];
        let (width, height) = (feed.width, feed.height);
        let stride = f.stride.max(0) as usize;
        if width == 0
            || stride < width as usize * 4
            || (f.size as usize) < stride * (height as usize).saturating_sub(1) + width as usize * 4
        {
            return false;
        }
        // SAFETY: the buffer is lent until `give_back`, which the caller
        // calls after this, and holds `size` bytes, which covers every row
        // of the picture (checked above).
        let src = unsafe { std::slice::from_raw_parts(f.pixels, f.size as usize) };
        let swap = matches!(format, stream::FORMAT_RGBX | stream::FORMAT_RGBA);
        let all = [stream::RawRect {
            x: 0,
            y: 0,
            width,
            height,
        }];
        let damage = if whole {
            &all[..]
        } else {
            &f.damage[..f.damage_count.max(0) as usize]
        };
        let mut changed = false;
        for &(source, within) in &feed.parts {
            let px = Pixels {
                data: &src[within.y as usize * stride + within.x as usize * 4..],
                stride,
                origin: (0, 0),
                swap,
            };
            for d in damage {
                // The damage inside this part, in the part's own pixels.
                let left = (d.x.max(within.x as i32) as u32).min(within.x + within.width);
                let top = (d.y.max(within.y as i32) as u32).min(within.y + within.height);
                let right = ((d.x as i64 + d.width as i64).max(0) as u32)
                    .min(within.x + within.width)
                    .min(width);
                let bottom = ((d.y as i64 + d.height as i64).max(0) as u32)
                    .min(within.y + within.height)
                    .min(height);
                if right <= left || bottom <= top {
                    continue;
                }
                let r = Rect {
                    x: left - within.x,
                    y: top - within.y,
                    width: right - left,
                    height: bottom - top,
                };
                changed |= self.composite.put(source, &px, r);
            }
        }
        changed
    }

    /// Reads the monitors again from the streams' sizes and the
    /// compositor's places, and hands the composite the new list.
    fn build(&mut self) {
        // Streams that ended go; new sizes are taken from held buffers.
        self.feeds.retain(|f| !f.ended);
        for f in &mut self.feeds {
            if let Some((frame, info)) = &f.held {
                (f.width, f.height, f.format, f.serial) =
                    (info.width, info.height, info.format, frame.serial);
            }
        }
        let outputs = self.session.outputs();
        let streams = self.session.streams();
        let logical = |f: &Feed| {
            let g = streams[f.index].geometry();
            let (x, y) = g.position();
            let (w, h) = g.size().unwrap_or((f.width, f.height));
            Area {
                x,
                y,
                width: w,
                height: h,
            }
        };
        // KWin's damage is not exact: at a fractional scale it is off by a
        // few pixels at the edges of what moved and, after a window's
        // resize, can cover two thirds of it; at 100% a moved window's
        // corner pixel goes unsaid. Its pictures are compared for what
        // changed (`copy_compared`), or handed to the GPU whole.
        let kwin = matches!(super::desktop(), super::Desktop::Kde);
        if kwin && self.feeds.iter().any(|f| !f.check) {
            tracing::debug!(
                "KWin's damage is not exact: each picture is compared for what changed"
            );
        }
        for f in &mut self.feeds {
            f.check = kwin;
        }
        let out_area = |o: &super::compositor::Output| {
            let (x, y) = o.position.unwrap_or_default();
            let (w, h) = o.size.unwrap_or_default();
            Area {
                x,
                y,
                width: w.max(0) as u32,
                height: h.max(0) as u32,
            }
        };
        // Asked only when the streams change, never per frame.
        let primary = crate::display::desk::primary_output(super::desktop());
        let named = |o: &super::compositor::Output, i: usize| {
            let id = o
                .name
                .clone()
                .unwrap_or_else(|| format!("output-{}", i + 1));
            let name = o.description.clone().unwrap_or_else(|| id.clone());
            (id, name)
        };
        // One stream the size of every output together: the workspace.
        let bounds = Area::bounding(outputs.iter().map(out_area));
        self.workspace = self.feeds.len() == 1
            && outputs.len() > 1
            && outputs.iter().all(|o| o.size.is_some())
            && {
                let l = logical(&self.feeds[0]);
                l.width.abs_diff(bounds.width) <= 1 && l.height.abs_diff(bounds.height) <= 1
            };
        self.monitors.clear();
        self.from.clear();
        let mut keyed: Vec<(u64, Area)> = Vec::new();
        if self.workspace {
            let f = &mut self.feeds[0];
            let (kx, ky) = (
                f.width as f64 / bounds.width.max(1) as f64,
                f.height as f64 / bounds.height.max(1) as f64,
            );
            f.parts.clear();
            for (i, o) in outputs.iter().enumerate() {
                let a = out_area(o);
                let x0 = (((a.x - bounds.x) as f64 * kx).round() as u32).min(f.width);
                let y0 = (((a.y - bounds.y) as f64 * ky).round() as u32).min(f.height);
                let x1 = (((a.right() - bounds.x) as f64 * kx).round() as u32).min(f.width);
                let y1 = (((a.bottom() - bounds.y) as f64 * ky).round() as u32).min(f.height);
                if x1 <= x0 + 1 || y1 <= y0 + 1 {
                    continue;
                }
                let within = Rect {
                    x: x0,
                    y: y0,
                    width: x1 - x0,
                    height: y1 - y0,
                };
                let (id, name) = named(o, i);
                let area = Area {
                    x: x0 as i32,
                    y: y0 as i32,
                    width: within.width,
                    height: within.height,
                };
                f.parts.push((keyed.len(), within));
                keyed.push((i as u64, area));
                self.from.push(0);
                self.monitors.push(Monitor {
                    primary: primary.as_deref() == Some(id.as_str()),
                    id,
                    name,
                    x: area.x,
                    y: area.y,
                    width: area.width,
                    height: area.height,
                    arranged: None,
                });
            }
        } else {
            // A paused stream (its monitor turned off or disabled) is left
            // out until it streams again, unless every one is paused.
            let mut active: Vec<usize> = (0..self.feeds.len())
                .filter(|&i| !self.feeds[i].paused)
                .collect();
            if active.is_empty() {
                active = (0..self.feeds.len()).collect();
            }
            let logical_areas: Vec<Area> =
                active.iter().map(|&i| logical(&self.feeds[i])).collect();
            let pixels: Vec<(u32, u32)> = active
                .iter()
                .map(|&i| (self.feeds[i].width, self.feeds[i].height))
                .collect();
            let placed = composite::place(&logical_areas, &pixels);
            let arranged = composite::arranged(&logical_areas, &pixels);
            let single = self.feeds.len() == 1;
            for f in &mut self.feeds {
                f.parts.clear();
            }
            for (n, (&i, area)) in active.iter().zip(&placed).enumerate() {
                let f = &mut self.feeds[i];
                let l = logical_areas[n];
                // The output it shows, by the portal's name, else by place.
                let stream = &streams[f.index];
                let stream_name = stream.place.name();
                let output = outputs.iter().position(|o| {
                    (stream_name.is_some() && o.name == stream_name) || out_area(o) == l
                });
                let (id, name) = match output {
                    _ if stream.made => ("added-screen".to_owned(), "Added Screen".to_owned()),
                    Some(o) => named(&outputs[o], o),
                    None if single => ("portal".to_owned(), "Chosen on the Computer".to_owned()),
                    None => (
                        format!("stream-{}", stream.node),
                        format!("Monitor {}", f.index + 1),
                    ),
                };
                f.parts = vec![(
                    n,
                    Rect {
                        x: 0,
                        y: 0,
                        width: f.width,
                        height: f.height,
                    },
                )];
                keyed.push((stream.node as u64, *area));
                self.from.push(i);
                self.monitors.push(Monitor {
                    primary: primary.as_deref() == Some(id.as_str()),
                    id,
                    name,
                    x: area.x,
                    y: area.y,
                    width: area.width,
                    height: area.height,
                    // The made screen is drawn in pixels: the map is
                    // then.
                    arranged: arranged[n].filter(|_| !stream.made),
                });
            }
        }
        self.composite.set_sources(&keyed);
        self.epoch = self.epoch.wrapping_add(1);
        self.rebuild = false;
    }

    /// Where the made screen is among the computer's own monitors, on the
    /// grid of pixels they are listed on: the desktop says where it put it
    /// in its own units, which on a scaled desktop are not the monitors'.
    fn added_in_pixels(&self) -> Option<Area> {
        let at = self.added_at?;
        if self.own.iter().all(|m| m.arranged.is_none()) {
            return Some(at);
        }
        let logical: Vec<Area> = self
            .own
            .iter()
            .map(|m| m.arranged.unwrap_or(m.area()))
            .chain([at])
            .collect();
        let pixels: Vec<(u32, u32)> = self
            .own
            .iter()
            .map(|m| (m.width, m.height))
            .chain([(at.width, at.height)])
            .collect();
        composite::place(&logical, &pixels).pop()
    }

    /// The list `resolve` works on.
    fn listed(&self) -> Monitors {
        let one = self.monitors.len() == 1;
        let all = self.monitors.len() > 1;
        let all_size = all
            .then(|| {
                let d = Area::bounding(self.monitors.iter().map(Monitor::area));
                let sent = composite::all_size((d.width, d.height), self.limit);
                (sent != (d.width & !1, d.height & !1)).then_some([sent.0, sent.1])
            })
            .flatten();
        Monitors {
            monitors: self.monitors.clone(),
            shown: self.shown.clone(),
            all,
            // One monitor shared through the portal is the one the owner
            // picked in its dialog: nothing to choose from here.
            chosen_on_host: one && !self.workspace && self.session.chose_on_host(),
            all_size,
            added: None,
            join: None,
            fitted: Some(self.can_fit.clone()),
            privacy: Some(self.privacy()),
            one_screen: Some(self.one.state()),
            withheld: None,
            only_screen: false,
        }
        .with_join(self.can_fit.is_yes().then(|| self.joining()))
    }

    /// How the made screen joins, as the viewer hears of it.
    fn joining(&self) -> pace_protocol::monitor::Joining {
        let (main, beside) = desk::join_offers(super::desktop());
        self.joins.listed(main, beside)
    }

    /// What the viewer hears while the picture shows the made screen: the
    /// computer's own monitors as they were, any of which takes it back.
    fn listed_beside_made(&self) -> Monitors {
        let holds_all = self.session.can_hold_all();
        let all_size = self.all_with_made.then(|| {
            let d = Area::bounding(self.monitors.iter().map(Monitor::area));
            let sent = composite::all_size((d.width, d.height), self.limit);
            (sent != (d.width & !1, d.height & !1)).then_some([sent.0, sent.1])
        });
        // In the picture of them all, the made screen's place in it.
        let added = if self.all_with_made {
            self.made_index()
                .and_then(|i| self.monitors.get(i))
                .map(Monitor::area)
                .or_else(|| self.added_in_pixels())
        } else {
            self.added_in_pixels()
        };
        Monitors {
            monitors: self.own.clone(),
            shown: if self.all_with_made {
                Shown::All
            } else {
                Shown::Fitted
            },
            all: if holds_all {
                !self.own.is_empty()
            } else {
                self.own.len() > 1
            },
            chosen_on_host: false,
            all_size: all_size.flatten(),
            added,
            join: None,
            // No once it could not be made again (the device turned): the
            // old one is not what was asked for, and is not sent.
            fitted: Some(self.can_fit.clone()),
            privacy: Some(self.privacy()),
            one_screen: Some(self.one.state()),
            withheld: None,
            only_screen: false,
        }
        .with_join(Some(self.joining()))
    }
}

// SAFETY: the held frames' pointers point into buffers the streams lent,
// which stay lent, and the streams themselves are `Send`; all move
// together and are used by one thread at a time through `&mut self`.
unsafe impl Send for WaylandCapture {}

impl Drop for WaylandCapture {
    fn drop(&mut self) {
        // The computer's own monitors come back on, and the main screen is
        // theirs again, before the screen made for the viewer goes with its
        // session: a layout sent to Mutter while it removes that monitor can
        // crash GNOME Shell, which ends the person's whole desktop session.
        self.blanked = None;
        self.main = None;
        for f in &mut self.feeds {
            f.held = None;
            f.stream.give_back();
        }
    }
}

/// The pointer's image from a buffer's metadata, as the picture carries it:
/// its size, hot spot and pixels, BGRA with the color multiplied by alpha
/// as the compositor hands it.
fn pointer_image(f: &RawFrame) -> Option<PointerImage> {
    let (w, h) = (f.cursor_width, f.cursor_height);
    let side = MAX_CURSOR_SIDE as u32;
    if w == 0 || h == 0 || w > side || h > side || f.cursor_pixels.is_null() {
        return None;
    }
    let swap = match f.cursor_format {
        stream::FORMAT_RGBA => true,
        stream::FORMAT_BGRA => false,
        _ => return None,
    };
    let stride = (f.cursor_stride.max(0) as usize).max(w as usize * 4);
    // SAFETY: as in `cursor_from`: the bitmap lies in the buffer's cursor
    // metadata, lent with the buffer, `h` rows of `stride` bytes.
    let src = unsafe { std::slice::from_raw_parts(f.cursor_pixels, stride * h as usize) };
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for row in src.chunks(stride).take(h as usize) {
        for p in row[..w as usize * 4].as_chunks::<4>().0 {
            out.extend_from_slice(&if swap { [p[2], p[1], p[0], p[3]] } else { *p });
        }
    }
    Some((w, h, (f.cursor_hot_x, f.cursor_hot_y), out))
}

/// The shape the session last published, as the picture carries it, for a
/// picture that starts carrying the pointer between shapes.
fn last_image(session: &Sharing) -> Option<PointerImage> {
    let state = session
        .cursor
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(Control::Cursor {
        width,
        height,
        hot_x,
        hot_y,
        rgba,
    }) = &state.1
    else {
        return None;
    };
    let mut out = Vec::with_capacity(rgba.len());
    for p in rgba.as_chunks::<4>().0 {
        let a = p[3] as u32;
        let pre = |c: u8| ((c as u32 * a + 127) / 255) as u8;
        out.extend_from_slice(&[pre(p[2]), pre(p[1]), pre(p[0]), p[3]]);
    }
    Some((
        *width as u32,
        *height as u32,
        (*hot_x as i32, *hot_y as i32),
        out,
    ))
}

/// The pointer's shape from a buffer's metadata, as the viewer takes it.
/// A hidden pointer is a transparent pixel.
fn cursor_from(f: &RawFrame) -> Option<Control> {
    if f.cursor == 2 {
        return Some(Control::Cursor {
            width: 1,
            height: 1,
            hot_x: 0,
            hot_y: 0,
            rgba: vec![0; 4],
        });
    }
    let (w, h) = (f.cursor_width, f.cursor_height);
    let side = MAX_CURSOR_SIDE as u32;
    if w == 0 || h == 0 || w > side || h > side || f.cursor_pixels.is_null() {
        return None;
    }
    let order = match f.cursor_format {
        stream::FORMAT_RGBA => [0, 1, 2, 3],
        stream::FORMAT_BGRA => [2, 1, 0, 3],
        _ => return None,
    };
    let stride = (f.cursor_stride.max(0) as usize).max(w as usize * 4);
    // SAFETY: the bitmap lies in the buffer's cursor metadata, which is
    // lent with the buffer, `h` rows of `stride` bytes as the compositor
    // wrote them; the metadata was sized for a 256-pixel square.
    let src = unsafe { std::slice::from_raw_parts(f.cursor_pixels, stride * h as usize) };
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for row in src.chunks(stride).take(h as usize) {
        for p in row[..w as usize * 4].as_chunks::<4>().0 {
            let (r, g, b, a) = (p[order[0]], p[order[1]], p[order[2]], p[order[3]]);
            // Compositors hand the pointer premultiplied, as X does; the
            // wire carries straight alpha.
            let straight = |c: u8| match a {
                0 => 0,
                255 => c,
                a => ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8,
            };
            rgba.extend_from_slice(&[straight(r), straight(g), straight(b), a]);
        }
    }
    Some(Control::Cursor {
        width: w as u16,
        height: h as u16,
        hot_x: (f.cursor_hot_x.max(0) as u16).min(w as u16 - 1),
        hot_y: (f.cursor_hot_y.max(0) as u16).min(h as u16 - 1),
        rgba,
    })
}

impl ScreenCapture for WaylandCapture {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        Self::open(screen)
    }

    fn describe(&self) -> String {
        format!(
            "{} through PipeWire ({}), {}",
            self.session.route_name(),
            if self.direct {
                "DMA-BUFs, read by the encoder on the GPU"
            } else {
                "shared memory"
            },
            match (self.workspace, self.feeds.len()) {
                (true, _) => "the whole workspace as one stream".to_owned(),
                (false, 1) => "one stream".to_owned(),
                (false, n) => format!("{n} streams"),
            }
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

    /// The monitors shared, at their places. Through the portal, one alone
    /// was the owner's pick, which a viewer cannot change from here.
    fn monitors(&self) -> Monitors {
        if self.made.is_some() {
            self.listed_beside_made()
        } else {
            self.listed()
        }
    }

    fn monitors_epoch(&self) -> u32 {
        self.epoch
    }

    fn pieces(&self) -> Vec<Piece> {
        self.monitors
            .iter()
            .enumerate()
            .filter(|(i, _)| self.composite.shows(*i))
            .filter_map(|(i, m)| {
                let feed = self.feeds.get(self.from[i])?;
                let within = feed.parts.iter().find(|(s, _)| *s == i)?.1;
                Some(Piece {
                    area: DesktopArea::of(m.area()),
                    key: feed.index as u32,
                    within: (within.x, within.y),
                    source: (feed.width, feed.height),
                })
            })
            .collect()
    }

    fn show(&mut self, wanted: &Shown) -> anyhow::Result<bool> {
        match (wanted, self.made.is_some()) {
            // A made screen that could not be made again (the device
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
            // Every monitor as one picture holds the made screen too, where
            // the session can show both.
            (Shown::All, true) if self.session.can_hold_all() && !self.own.is_empty() => {
                let changes = !std::mem::replace(&mut self.all_with_made, true);
                self.relayout |= changes;
                return Ok(changes);
            }
            // One of the computer's own again.
            (_, true) => {
                self.all_with_made = false;
                self.wanted = wanted.clone();
                self.swap = Some(false);
                return Ok(true);
            }
            (_, false) => {}
        }
        self.wanted = wanted.clone();
        let changes = self.listed().resolve(wanted) != self.shown;
        self.relayout |= changes;
        Ok(changes)
    }

    fn set_viewer(&mut self, viewer: ViewerScreen) -> anyhow::Result<bool> {
        if self.viewer == Some(viewer) {
            return Ok(false);
        }
        self.viewer = Some(viewer);
        // A made screen of another size is made anew.
        let again = self
            .made
            .is_some_and(|made| made != display::plan(viewer, true));
        if again {
            self.swap = Some(true);
        }
        Ok(again)
    }

    fn draw_pointer(&mut self, on: bool) -> bool {
        self.draws_pointer = on;
        if !on {
            self.pointer_image = None;
            self.pointer_at = None;
        }
        // The image comes with the next shape the streams say: ask the
        // compositor's latest of it by taking the shape already sent.
        if on && self.pointer_image.is_none() {
            self.pointer_image = last_image(&self.session);
        }
        self.lay_pointer();
        on
    }

    fn set_privacy(&mut self, on: bool) {
        self.private = on;
        self.apply_privacy();
        if let Some(how) = self.joins.privacy_changed(on) {
            self.join(how);
        }
    }

    fn set_one_screen(&mut self, want: Option<display::one::Want>) {
        let keep = display::one::kept(
            &self.monitors(),
            self.made_output().as_deref(),
            want.as_ref(),
        );
        let desktop = super::desktop();
        // The kept monitor's mode changes when it is sized and when that
        // is put back: before and after, whichever applies.
        let mut resized: Vec<String> = Vec::new();
        if self.one.state().sized
            && let Some((_, was)) = self.one.asked()
        {
            resized.push(was);
        }
        // A monitor shared through the portal goes on at the size it was
        // shared at, and its stream cannot be opened again: it is not sized.
        let portal = self.session.chose_on_host();
        self.one.set(want, keep.clone(), |keep, sized| {
            if portal && sized.is_some() {
                let (held, _) = desk::one_screen(desktop, keep, None)?;
                return Ok((held, Some(Err(display::one::PORTAL_SIZE.to_owned()))));
            }
            desk::one_screen(desktop, keep, sized)
        });
        if self.one.state().sized
            && let Some(keep) = keep
        {
            resized.push(keep);
        }
        // Outputs went off or came back: their streams pause or stream
        // again, and All Monitors with a made screen opens new ones.
        if self.all_with_made {
            self.close_own_feeds(true);
        }
        // A monitor whose mode changed is streamed anew: GNOME pauses its
        // stream, and KWin goes on sending it at the old size. So is every
        // monitor that is off now: a change of size puts the others back
        // for a moment first, and the stream of one that came on and went
        // off again is not always told it paused.
        // (Only where they can be opened again: the portal's cannot.)
        let reopens = !portal && self.made.is_none();
        let on = desk::outputs_on(desktop).unwrap_or_default();
        for f in self.feeds.iter_mut().filter(|_| reopens) {
            let Some(s) = self.session.stream(f.index) else {
                continue;
            };
            if s.made {
                continue;
            }
            if s.place
                .name()
                .is_some_and(|n| resized.contains(&n) || (!on.is_empty() && !on.contains(&n)))
            {
                f.ended = true;
            }
        }
        // Monitors that came back, and the one whose mode changed, are
        // streamed anew.
        self.reopen_own();
        self.rebuild = true;
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn someone_here(&mut self) -> bool {
        display::join::someone_here(display::join::read_wayland(super::desktop()))
    }

    fn made_id(&self) -> Option<String> {
        self.made.and(self.made_output())
    }

    fn set_join(&mut self, how: Option<Join>, soft: bool, private: bool) {
        let desktop = super::desktop();
        self.joins
            .told(how, soft, private, || display::join::read_wayland(desktop));
        if self.made.is_some()
            && let Some(how) = self.joins.change()
        {
            self.join(how);
        }
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// Fits every monitor as one picture within `limit`, from the next
    /// `resize`. Returns false: the size changes only then.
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
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let ms = if left.is_zero() {
                0
            } else {
                left.as_millis().clamp(1, 1000) as i32
            };
            let changed = self.pump(ms)?;
            let paused = self.feeds.iter().filter(|f| f.paused).count();
            if paused > self.paused_seen && self.one.asked().is_some() {
                self.reopen_own();
            }
            self.paused_seen = self.feeds.iter().filter(|f| f.paused).count();
            let changes = self.session.changes.load(Ordering::Relaxed);
            if changes != self.changes {
                // The owner rearranged or rescaled the monitors.
                self.changes = changes;
                self.rebuild = true;
                self.whole_until = Some(Instant::now() + WHOLE_AFTER_CHANGE);
                // A monitor that came on while One Screen is on (plugged
                // in, turned on) goes off with the rest. No stream of this
                // session reads it, so the desktop is asked.
                if let Some((want, keep)) = self.one.asked() {
                    let desktop = super::desktop();
                    let others = desk::outputs_on(desktop)
                        .is_ok_and(|on| on.iter().any(|o| *o != keep && !desk::made_here(o)));
                    if others {
                        tracing::info!(
                            "a monitor came on while One Screen is on: turning it off too"
                        );
                        self.set_one_screen(Some(want));
                    }
                }
            }
            if changed || self.resized() {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
        }
    }

    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        if self.direct {
            // The encoder copies from the DMA-BUF itself: only what
            // changed is said.
            self.gpu_dirty = None;
            return Ok(Grab {
                rect: Rect {
                    x: 0,
                    y: 0,
                    width: self.composite.width(),
                    height: self.composite.height(),
                },
                pixels: &[],
                stride: 0,
            });
        }
        Ok(self.composite.grab_all())
    }

    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        if self.direct {
            return Ok(self.gpu_dirty.take().map(|rect| Grab {
                rect,
                pixels: &[],
                stride: 0,
            }));
        }
        Ok(self.composite.grab_changed())
    }

    fn pinnable_memory(&self) -> Option<(*mut u8, usize)> {
        Some(self.composite.memory())
    }

    /// The newest DMA-BUF, for an encoder on the GPU, while the one stream
    /// sends them.
    fn link(&mut self) -> Link {
        let dmabuf = self
            .feeds
            .first()
            .is_some_and(|f| f.stream.info().dmabuf != 0);
        tracing::debug!(
            "the stream sends {}; the picture {} stay on the GPU",
            if dmabuf { "DMA-BUFs" } else { "shared memory" },
            if self.gpu_ok() { "can" } else { "cannot" }
        );
        if dmabuf && self.gpu_ok() {
            Link::Dmabuf {
                slot: self.slot.clone(),
                beside: false,
            }
        } else {
            Link::None
        }
    }

    /// An encoder that reads the DMA-BUFs is handed no pixels; one that
    /// cannot (another kind, or a scaled picture) has the stream send
    /// shared memory instead, which arrives as a new format and so a
    /// resize, after which it is handed pixels as before.
    fn set_direct(&mut self, direct: bool) -> anyhow::Result<()> {
        self.direct = direct;
        if !direct {
            self.slot.clear();
            for f in &mut self.feeds {
                if f.stream.info().dmabuf != 0 {
                    f.stream.use_shm();
                }
            }
        }
        Ok(())
    }

    fn resized(&self) -> bool {
        self.relayout
            || self.rebuild
            || self.swap.is_some()
            || self.feeds.iter().any(|f| f.held.is_some() || f.ended)
    }

    fn resize(&mut self) -> anyhow::Result<()> {
        match self.swap.take() {
            Some(true) => {
                if let Err(why) = self.move_to_made() {
                    tracing::warn!("no screen was made for the viewer: {why}");
                    self.can_fit = Offer::No(why);
                    self.epoch = self.epoch.wrapping_add(1);
                    // Back on the screen made before, if the picture could
                    // not move to the new one: blanked for it again.
                    if self.private && self.blanked.is_none() {
                        self.apply_privacy();
                    }
                } else {
                    self.can_fit = Offer::Yes;
                    if self.private {
                        self.apply_privacy();
                    }
                }
                // A made screen that turned out not to be the one shown
                // (Sway, Hyprland) is left again at once. The session it
                // read shows one of the computer's own monitors, which is
                // never sent for it (`crate::display::withhold`); it moves
                // back to the owner's own session unless their monitors are
                // to stay blank.
                if self.swap.take() == Some(false) {
                    (self.made, self.headless) = (None, None);
                    if !self.private {
                        self.move_to_own()?;
                    }
                }
            }
            Some(false) => {
                self.move_to_own()?;
                if self.private {
                    self.apply_privacy();
                }
            }
            None => {}
        }
        self.settle_own_feeds();
        if self.rebuild || self.feeds.iter().any(|f| f.held.is_some() || f.ended) {
            for f in &self.feeds {
                if let Some((_, info)) = &f.held
                    && (info.width < 2 || info.height < 2)
                {
                    bail!(Failure(format!(
                        "the compositor sent an unusable screen size, {}x{}",
                        info.width, info.height
                    )));
                }
            }
            self.build();
            if self.monitors.is_empty() {
                bail!(Failure(
                    "the shared screens are too small to show".to_owned()
                ));
            }
        }
        let shown = match (self.made.is_some(), self.all_with_made) {
            (true, true) => Shown::All,
            (true, false) => Shown::Fitted,
            (false, _) => self.listed().resolve(&self.wanted),
        };
        let index = match &shown {
            Shown::All => None,
            Shown::Monitor(id) => self.monitors.iter().position(|m| &m.id == id),
            Shown::Fitted => self.made_index(),
        };
        let shown = match (&shown, index) {
            (Shown::Monitor(_), None) => Shown::All,
            _ => shown,
        };
        let one = self.monitors.len() == 1;
        // One monitor shared is shown as itself, unscaled, as before.
        let index = if one { Some(0) } else { index };
        self.composite.layout(index, self.limit);
        if shown != self.shown {
            self.shown = shown;
            self.epoch = self.epoch.wrapping_add(1);
        }
        // What stands in for a monitor that went away stays. (While the
        // made screen shows, `wanted` waits for the way back.)
        if self.made.is_none() {
            self.wanted = self.shown.clone();
        }
        // Buffers at a new size: drawn whole, then handed back (a DMA-BUF
        // is kept lent, left for the encoder).
        self.slot.clear();
        self.gpu_dirty = None;
        for i in 0..self.feeds.len() {
            if let Some((frame, info)) = self.feeds[i].held.take() {
                if frame.dmabuf_fd >= 0 {
                    self.publish(i, &frame, info, true);
                } else {
                    self.copy(i, &frame, info.format, true);
                    self.feeds[i].stream.give_back();
                }
            }
        }
        self.relayout = false;
        tracing::debug!(
            "the Wayland picture is {}x{}{}",
            self.composite.width(),
            self.composite.height(),
            if self.composite.scaled() {
                ", scaled down"
            } else {
                ""
            }
        );
        Ok(())
    }
}
