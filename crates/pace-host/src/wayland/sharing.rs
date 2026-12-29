//! The screen-sharing session behind a Wayland host on KDE Plasma and GNOME:
//! the PipeWire streams of what is shared, and the way the viewer's input
//! gets in. Three routes open one:
//!
//! - **GNOME:** Mutter's own D-Bus interfaces (`mutter`).
//! - **KDE Plasma:** KWin's own Wayland protocols (`kwin`).
//! - **The desktop portal** (`portal`), where neither is there or either
//!   refuses: a version that changed them, a sandbox, or
//!   `PACE_WAYLAND_CAPTURE=portal`. It asks at the screen, once.
//!
//! The two direct routes show no dialog: installing the host and turning
//! sharing on is the owner's consent, as on X11 and wlroots desktops, and the
//! connected sign tells whoever is at the computer. Who may connect does not
//! depend on the route: only devices on the fleet's roster and invited
//! guests get this far.
//!
//! One session serves the capture, the input and the pointer of every viewer
//! session open at the same time; it closes when the last of them lets go,
//! so the desktop's "screen is shared" indicator is only on while someone
//! watches. When a portal dialog is up and nobody has answered, a viewer is
//! told so (`owner_asked`) and waits; after `WAIT_FOR_OWNER` it is turned
//! away with that reason and the question stays open: once the owner allows
//! it, the token is saved and the next viewer gets in without one.
//!
//! A viewer that asks for a screen of its own size (`Want::Made`) gets a
//! session of another kind, whose first source is a virtual output the
//! desktop makes for it and takes away when it closes. On the direct routes
//! that session can also carry the computer's own monitors, added when the
//! viewer asks for All Monitors (`add_own`).

use super::{Desktop, Failure, compositor, desktop, kwin, mutter, portal};
use anyhow::{Context, anyhow};
use pace_protocol::control::Control;
use std::{
    os::fd::OwnedFd,
    path::Path,
    sync::{
        Arc, Condvar, Mutex, RwLock, Weak,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use zbus::blocking::Connection;

/// How long a connecting viewer waits for the owner to answer a portal
/// dialog: someone may have to walk over to the computer. The viewer is told
/// it is waiting (`Control::AskingOwner`), and waits a little longer than
/// this, so this reason reaches it.
pub const WAIT_FOR_OWNER: Duration = Duration::from_secs(120);
/// How long a question goes unanswered before it counts as a dialog on the
/// screen: a saved token answers within a moment, with none showing.
const ANSWERED_AT_ONCE: Duration = Duration::from_secs(2);
/// When the portal question now open was asked.
static ASKED_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// What a session shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// The computer's own monitors: every one on a direct route, those the
    /// owner picked in the dialog on the portal.
    Own,
    /// A screen the desktop makes for the session, this many pixels.
    Made(u32, u32),
    /// One monitor, asked for anew after the host made an output of this
    /// size itself (Sway, Hyprland): which one is the portal's to choose.
    Chosen(u32, u32),
}

/// The pointer's latest shape, from the stream's metadata, for the
/// watcher that sends it to the viewer.
#[derive(Default)]
pub struct CursorSlot {
    pub state: Mutex<(u64, Option<Control>)>,
    pub changed: Condvar,
}

impl CursorSlot {
    pub fn publish(&self, cursor: Option<Control>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.0 += 1;
        state.1 = cursor;
        self.changed.notify_all();
    }
}

/// One shared source: a monitor, a screen made for the session, or the whole
/// workspace.
pub struct SharedStream {
    /// Its PipeWire node.
    pub node: u32,
    /// It is the screen the desktop made for this session.
    pub made: bool,
    /// Mutter's name for it, which pointer positions are addressed to.
    pub path: Option<String>,
    /// What the route said of it, and its size and place in the
    /// compositor's coordinates, followed while the session lasts.
    pub place: Arc<compositor::Tracked>,
    /// It ended, or its monitor went off and came back as a new output.
    pub gone: AtomicBool,
}

impl SharedStream {
    pub fn geometry(&self) -> &compositor::Geometry {
        &self.place.geometry
    }
}

/// A stream as a route opened it.
pub struct Opened {
    pub node: u32,
    pub made: bool,
    pub path: Option<String>,
    pub name: Option<String>,
    pub position: Option<(i32, i32)>,
    pub size: Option<(u32, u32)>,
}

/// What a route hands back once its session has started.
pub struct Started {
    pub route: Route,
    pub conn: Connection,
    pub streams: Vec<Opened>,
    /// Which devices may be used (keyboard 1, pointer 2).
    pub devices: u32,
    pub clipboard: bool,
    /// The pointer is drawn into the picture.
    pub embedded_cursor: bool,
}

/// How a session reaches the desktop.
pub enum Route {
    Portal(portal::Link),
    Mutter(mutter::Link),
    Kwin(kwin::Link),
}

/// A started sharing session.
pub struct Sharing {
    /// What it shares: the computer's monitors, or a screen made for it.
    pub want: Want,
    route: Route,
    conn: Connection,
    streams: RwLock<Vec<Arc<SharedStream>>>,
    tracked: compositor::TrackedList,
    outputs: compositor::OutputList,
    /// Counts changes to any stream's geometry.
    pub changes: Arc<AtomicU32>,
    /// The desk's keyboard layout, for typed text, once the compositor
    /// has sent it.
    strokes: compositor::Strokes,
    stop_outputs: Arc<AtomicBool>,
    /// Which devices may be used (keyboard 1, pointer 2).
    pub devices: u32,
    pub cursor: CursorSlot,
    /// Whether this session was given the clipboard (`portal_clipboard`).
    pub clipboard: bool,
    /// Where the stream's metadata last put the pointer on the desktop:
    /// `None` until it says, and `Some(None)` while it is on no monitor
    /// the picture shows.
    pub place: Mutex<Option<Option<(i32, i32)>>>,
    /// The monitors that were on before the session made a screen, which
    /// tells the made one apart.
    outputs_before: Vec<String>,
}

impl Sharing {
    /// The route's words, for the log and `describe`.
    pub fn route_name(&self) -> &'static str {
        match self.route {
            Route::Portal(_) => "the Wayland desktop portal",
            Route::Mutter(_) => "GNOME's Mutter directly",
            Route::Kwin(_) => "KDE's KWin directly",
        }
    }

    pub fn route(&self) -> &Route {
        &self.route
    }

    /// A new connection to the PipeWire remote that carries the streams.
    pub fn open_pipewire_remote(&self) -> anyhow::Result<OwnedFd> {
        match &self.route {
            Route::Portal(link) => link.open_pipewire_remote(&self.conn),
            Route::Mutter(_) | Route::Kwin(_) => pipewire_socket(),
        }
    }

    /// The streams, in the order they were opened. An index stays valid for
    /// the life of the session.
    pub fn streams(&self) -> Vec<Arc<SharedStream>> {
        self.streams
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn stream(&self, index: usize) -> Option<Arc<SharedStream>> {
        self.streams
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(index)
            .cloned()
    }

    /// The compositor's outputs now.
    pub fn outputs(&self) -> Vec<compositor::Output> {
        self.outputs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Whether this session can show the computer's own monitors beside the
    /// screen it made: the direct routes can, the portal shares one or the
    /// other.
    pub fn can_hold_all(&self) -> bool {
        matches!(self.want, Want::Made(..)) && !matches!(self.route, Route::Portal(_))
    }

    /// Whether a lone monitor shared was chosen by the owner at the screen,
    /// as it is through the portal. A direct route shares every monitor.
    pub fn chose_on_host(&self) -> bool {
        matches!(self.route, Route::Portal(_))
    }

    /// Opens a stream of each of the computer's own monitors that has none
    /// running, in a session made for a screen of its own, and returns the
    /// index of every own stream there is.
    pub fn add_own(&self) -> anyhow::Result<Vec<usize>> {
        let streams = self.streams();
        let open: Vec<String> = streams
            .iter()
            .filter(|s| !s.made && !s.gone.load(Ordering::Relaxed))
            .filter_map(|s| s.place.name())
            .collect();
        let made = streams.iter().find(|s| s.made).and_then(|s| s.place.name());
        let added = match &self.route {
            Route::Mutter(link) => link.add_monitors(&self.conn, &open, made.as_deref())?,
            Route::Kwin(link) => link.add_outputs(&open, made.as_deref())?,
            Route::Portal(_) => anyhow::bail!("the desktop portal shares one picture at a time"),
        };
        let mut indexes: Vec<usize> = streams
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.made && !s.gone.load(Ordering::Relaxed))
            .map(|(i, _)| i)
            .collect();
        for opened in added {
            indexes.push(self.push(opened));
        }
        Ok(indexes)
    }

    fn push(&self, opened: Opened) -> usize {
        let place = Arc::new(compositor::Tracked::new(
            opened.name,
            opened.position,
            opened.size,
        ));
        self.tracked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(place.clone());
        let mut streams = self.streams.write().unwrap_or_else(|e| e.into_inner());
        streams.push(Arc::new(SharedStream {
            node: opened.node,
            made: opened.made,
            path: opened.path,
            place,
            gone: AtomicBool::new(false),
        }));
        streams.len() - 1
    }

    /// The made screen's output, by the name the desktop's commands take.
    /// Mutter makes its virtual monitor only when the stream first runs, so
    /// the name is found then, as the one output that was not there before.
    pub fn made_output(&self) -> Option<String> {
        let stream = self.streams().into_iter().find(|s| s.made)?;
        if let Some(name) = stream.place.name() {
            return Some(name);
        }
        let found = match &self.route {
            Route::Mutter(_) => crate::display::desk::outputs_on(Desktop::Gnome)
                .ok()?
                .into_iter()
                .find(|name| {
                    crate::display::desk::made_by_gnome(name) && !self.outputs_before.contains(name)
                })?,
            _ => return None,
        };
        stream.place.set_name(found.clone());
        self.changes.fetch_add(1, Ordering::Relaxed);
        Some(found)
    }

    /// Presses or releases the key with this Linux key code.
    pub fn key(&self, code: i32, down: bool) -> anyhow::Result<()> {
        match &self.route {
            Route::Portal(link) => link.key(code, down),
            Route::Mutter(link) => link.key(code, down),
            Route::Kwin(link) => link.key(code, down),
        }
    }

    /// Presses or releases whatever key types this keysym.
    pub fn keysym(&self, keysym: u32, down: bool) -> anyhow::Result<()> {
        match &self.route {
            Route::Portal(link) => link.keysym(keysym, down),
            Route::Mutter(link) => link.keysym(keysym, down),
            Route::Kwin(link) => link.keysym(keysym, down),
        }
    }

    pub fn button(&self, code: i32, down: bool) -> anyhow::Result<()> {
        match &self.route {
            Route::Portal(link) => link.button(code, down),
            Route::Mutter(link) => link.button(code, down),
            Route::Kwin(link) => link.button(code, down),
        }
    }

    /// Whole scroll steps on an axis (0 vertical, 1 horizontal).
    pub fn axis(&self, axis: u32, steps: i32) -> anyhow::Result<()> {
        match &self.route {
            Route::Portal(link) => link.axis(axis, steps),
            Route::Mutter(link) => link.axis(axis, steps),
            Route::Kwin(link) => link.axis(axis, steps as f64),
        }
    }

    /// Whether this route scrolls by parts of a notch ([`Self::glide`]).
    pub fn glides(&self) -> bool {
        matches!(self.route, Route::Kwin(_))
    }

    /// Scrolls `notches`, whole or not, on an axis, as [`Self::axis`] does.
    pub fn glide(&self, axis: u32, notches: f64) -> anyhow::Result<()> {
        match &self.route {
            Route::Kwin(link) => link.axis(axis, notches),
            _ => self.axis(axis, notches as i32),
        }
    }

    pub fn motion(&self, dx: f64, dy: f64) -> anyhow::Result<()> {
        match &self.route {
            Route::Portal(link) => link.motion(dx, dy),
            Route::Mutter(link) => link.motion(dx, dy),
            Route::Kwin(link) => link.motion(dx, dy),
        }
    }

    /// Puts the pointer at a fraction of stream `index`, whose picture is
    /// `pixels` large.
    pub fn point(&self, index: usize, fx: f64, fy: f64, pixels: (u32, u32)) -> anyhow::Result<()> {
        let Some(stream) = self.stream(index) else {
            return Ok(());
        };
        let (lw, lh) = stream.geometry().size().unwrap_or(pixels);
        match &self.route {
            Route::Portal(link) => link.point(stream.node, fx * lw as f64, fy * lh as f64),
            Route::Mutter(link) => {
                let path = stream.path.as_deref().unwrap_or_default();
                // Mutter divides a monitor's stream position by the display
                // scale, and takes a virtual monitor's as it is.
                let (w, h) = if stream.made { (lw, lh) } else { pixels };
                link.point(path, fx * w as f64, fy * h as f64)
            }
            Route::Kwin(link) => {
                let (x, y) = stream.geometry().position();
                link.point(x as f64 + fx * lw as f64, y as f64 + fy * lh as f64)
            }
        }
    }

    /// The key that types `keysym` in the desk's layout, if known.
    pub fn stroke(&self, keysym: u32) -> Option<super::layout::Stroke> {
        let strokes = self.strokes.lock().unwrap_or_else(|e| e.into_inner());
        strokes.as_ref()?.get(&keysym).copied()
    }

    /// The session's D-Bus connection: a portal answers only it, and Mutter
    /// only the connection that made the session.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Whether the desk's screen is locked now (`portal::screen_locked`).
    pub fn screen_locked(&self) -> bool {
        portal::screen_locked(&self.conn)
    }
}

impl Drop for Sharing {
    fn drop(&mut self) {
        self.stop_outputs.store(true, Ordering::Relaxed);
        match &self.route {
            Route::Portal(link) => link.close(&self.conn),
            Route::Mutter(link) => link.close(),
            Route::Kwin(link) => link.close(),
        }
        tracing::info!("screen sharing through {} ended", self.route_name());
    }
}

/// A new connection to this user's PipeWire daemon, for a direct route: its
/// streams are nodes there, with no portal to hand out a remote.
fn pipewire_socket() -> anyhow::Result<OwnedFd> {
    let name = std::env::var("PIPEWIRE_REMOTE").unwrap_or_else(|_| "pipewire-0".to_owned());
    let path = if name.starts_with('/') {
        std::path::PathBuf::from(&name)
    } else {
        let dir = std::env::var_os("PIPEWIRE_RUNTIME_DIR")
            .or_else(|| std::env::var_os("XDG_RUNTIME_DIR"))
            .context("neither PIPEWIRE_RUNTIME_DIR nor XDG_RUNTIME_DIR is set")?;
        std::path::Path::new(&dir).join(&name)
    };
    let socket = std::os::unix::net::UnixStream::connect(&path).map_err(|e| {
        Failure(format!(
            "cannot reach PipeWire at {}, which carries the screen: {e}",
            path.display()
        ))
    })?;
    Ok(socket.into())
}

/// Whether this user's PipeWire daemon answers: what `doctor` checks,
/// since the library being installed says nothing about the daemon.
pub fn pipewire_running() -> anyhow::Result<()> {
    pipewire_socket().map(|_| ())
}

struct Ask {
    state: Mutex<AskState>,
    done: Condvar,
}

#[derive(Default)]
struct AskState {
    waiting: usize,
    finished: bool,
    result: Option<Result<Arc<Sharing>, String>>,
}

#[derive(Default)]
struct Manager {
    /// The newest session started.
    live: Weak<Sharing>,
    /// The question open now: what it asks for, for which picture's lane
    /// (by its address; 0 for none), and its answer.
    asking: Option<(Want, usize, Arc<Ask>)>,
}

static MANAGER: Mutex<Manager> = Mutex::new(Manager {
    live: Weak::new(),
    asking: None,
});

/// The session one picture's capture reads, which that picture's input and
/// pointer follow. Each picture has its own (`Screen::for_picture`): a
/// second screen's capture reads a session of its own, while the
/// computer's own picture's input stays with the session it reads.
#[derive(Clone, Default)]
pub struct Lane(Arc<Mutex<Weak<Sharing>>>);

impl std::fmt::Debug for Lane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Lane")
    }
}

impl Lane {
    /// The picture's capture reads `session` from now on.
    pub fn set(&self, session: &Arc<Sharing>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(session);
    }

    /// The session this picture's capture reads, if it read one.
    fn mine(&self) -> Option<Arc<Sharing>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).upgrade()
    }

    /// Which lane it is, for telling two pictures' questions apart.
    fn key(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    /// The session the picture's capture reads, else (before it read any)
    /// the newest open. Takes a hold only as long as the caller keeps it.
    pub fn current(&self) -> Option<Arc<Sharing>> {
        let mine = self.0.lock().unwrap_or_else(|e| e.into_inner()).upgrade();
        mine.or_else(current)
    }
}

/// The newest session open, if any: what follows no picture in particular
/// (the clipboard) joins it.
pub fn current() -> Option<Arc<Sharing>> {
    MANAGER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .live
        .upgrade()
}

/// Whether `session` is the session open now. Takes no hold on it, so
/// something that only follows the session never keeps it open.
pub fn is_current(session: &Weak<Sharing>) -> bool {
    let manager = MANAGER.lock().unwrap_or_else(|e| e.into_inner());
    session.strong_count() > 0 && Weak::ptr_eq(&manager.live, session)
}

/// The words for a viewer, while the owner has a dialog on the screen to
/// answer.
pub fn owner_asked() -> Option<String> {
    let asked = *ASKED_AT.lock().unwrap_or_else(|e| e.into_inner());
    asked
        .filter(|at| at.elapsed() >= ANSWERED_AT_ONCE)
        .map(|_| {
            format!(
                "{} is waiting for its owner to allow screen sharing: a dialog on its screen asks",
                crate::platform::hostname()
            )
        })
}

/// Which direct route this desktop has now, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direct {
    Mutter,
    Kwin,
}

impl Direct {
    pub fn words(self) -> &'static str {
        match self {
            Direct::Mutter => "GNOME's Mutter (its ScreenCast and RemoteDesktop interfaces)",
            Direct::Kwin => "KDE's KWin (its screencast and fake input protocols)",
        }
    }
}

/// Whether the portal was asked for outright.
pub fn portal_forced() -> bool {
    std::env::var("PACE_WAYLAND_CAPTURE").is_ok_and(|v| v == "portal")
}

/// The direct route this desktop offers, read without opening anything, so
/// nothing shows. `None` on another desktop, when it does not offer one, or
/// when the portal was asked for.
pub fn direct() -> Option<Direct> {
    if portal_forced() {
        return None;
    }
    match desktop() {
        Desktop::Gnome if mutter::offered() => Some(Direct::Mutter),
        Desktop::Kde if kwin::offered() => Some(Direct::Kwin),
        _ => None,
    }
}

/// The session `lane`'s picture reads, when it shares `want`, or a new
/// one: by the desktop's direct route with no dialog where it has one,
/// otherwise through the portal, restored from the saved token when the
/// owner allowed it before and after the owner answers the dialog on this
/// screen if not. Gives up waiting after `wait`, leaving the question open.
/// A new session takes the place of one that shares something else, which
/// closes when whoever still reads it lets go. Another picture's session is
/// never used: a compositor's stream feeds one reader (a second screen's
/// picture opens sessions of its own).
pub fn acquire(
    data_dir: Option<&Path>,
    wait: Duration,
    want: Want,
    lane: Option<&Lane>,
) -> anyhow::Result<Arc<Sharing>> {
    if let Some(mine) = lane.and_then(Lane::mine).filter(|s| s.want == want) {
        return Ok(mine);
    }
    let key = lane.map_or(0, Lane::key);
    let ask = {
        let mut manager = MANAGER.lock().unwrap_or_else(|e| e.into_inner());
        match &manager.asking {
            Some((asked, by, ask)) if *asked == want && *by == key => ask.clone(),
            _ => {
                let ask = Arc::new(Ask {
                    state: Mutex::new(AskState::default()),
                    done: Condvar::new(),
                });
                manager.asking = Some((want, key, ask.clone()));
                // A monitor asked for anew is chosen anew: no token.
                let file = match want {
                    Want::Own => Some(portal::TOKEN_FILE),
                    Want::Made(..) => Some(portal::MADE_TOKEN_FILE),
                    Want::Chosen(..) => None,
                };
                let token_path = data_dir.zip(file).map(|(d, f)| d.join(f));
                let ask2 = ask.clone();
                std::thread::Builder::new()
                    .name("sharing".into())
                    .spawn(move || finish_asking(&ask2, start(token_path.as_deref(), want)))
                    .context("cannot start the screen-sharing thread")?;
                ask
            }
        }
    };
    let mut state = ask.state.lock().unwrap_or_else(|e| e.into_inner());
    state.waiting += 1;
    let (mut state, _) = ask
        .done
        .wait_timeout_while(state, wait, |s| !s.finished)
        .unwrap_or_else(|e| e.into_inner());
    state.waiting -= 1;
    match &state.result {
        Some(Ok(session)) => Ok(session.clone()),
        Some(Err(e)) => Err(anyhow!(Failure(e.clone()))),
        None if state.finished => Err(anyhow!(Failure(
            "the screen-sharing session ended before it could be used".to_owned()
        ))),
        None => Err(anyhow!(Failure(format!(
            "{} is waiting for its owner to allow screen sharing: a dialog on its screen \
             asks. Connect again once they have",
            crate::platform::hostname()
        )))),
    }
}

/// Hands the result of opening a session to whoever still waits. With
/// nobody waiting the session is closed again: a portal's token is saved, so
/// the next viewer opens it without a dialog.
fn finish_asking(ask: &Ask, result: anyhow::Result<Sharing>) {
    let result = result.map(Arc::new).map_err(|e| format!("{e:#}"));
    let mut unused = None;
    {
        let mut manager = MANAGER.lock().unwrap_or_else(|e| e.into_inner());
        if manager
            .asking
            .as_ref()
            .is_some_and(|(_, _, asking)| std::ptr::eq(Arc::as_ptr(asking), ask))
        {
            manager.asking = None;
            *ASKED_AT.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        let mut state = ask.state.lock().unwrap_or_else(|e| e.into_inner());
        match result {
            Ok(session) if state.waiting == 0 => {
                tracing::info!(
                    "screen sharing was allowed after the viewer stopped waiting; \
                     the next viewer to connect will see the screen"
                );
                unused = Some(session);
            }
            Ok(session) => {
                manager.live = Arc::downgrade(&session);
                state.result = Some(Ok(session));
            }
            Err(e) => {
                tracing::warn!("{e}");
                state.result = Some(Err(e));
            }
        }
        state.finished = true;
        ask.done.notify_all();
    }
    drop(unused);
}

/// Opens a session by the desktop's direct route, and through the portal
/// when it has none or the route refuses.
fn start(token_path: Option<&Path>, want: Want) -> anyhow::Result<Sharing> {
    let outputs_before = match desktop() {
        Desktop::Gnome => crate::display::desk::outputs_on(Desktop::Gnome).unwrap_or_default(),
        _ => Vec::new(),
    };
    let direct_route = if matches!(want, Want::Chosen(..)) {
        None
    } else {
        direct()
    };
    if let Some(route) = direct_route {
        let tried = match route {
            Direct::Mutter => mutter::start(want),
            Direct::Kwin => kwin::start(want),
        };
        match tried {
            Ok(started) => {
                tracing::info!(
                    "sharing the screen through {}, with no dialog: turning sharing on is the \
                     owner's consent",
                    route.words()
                );
                return Ok(assemble(started, want, outputs_before));
            }
            // The portal could only say the same, after showing nothing.
            Err(e) if portal_locked() => {
                tracing::debug!("the direct route stopped at a locked screen: {e:#}");
                anyhow::bail!(Failure(portal::locked_words(&format!(
                    "{}'s",
                    crate::platform::hostname()
                ))));
            }
            Err(e) => tracing::warn!(
                "{} would not share the screen directly ({e:#}). Falling back to the desktop's \
                 screen-sharing portal, which asks once at the screen; `pace doctor` says more",
                route.words()
            ),
        }
    } else if portal_forced() && matches!(desktop(), Desktop::Gnome | Desktop::Kde) {
        tracing::info!(
            "PACE_WAYLAND_CAPTURE=portal: sharing through the desktop portal, which asks at \
             the screen"
        );
    } else if matches!(desktop(), Desktop::Gnome | Desktop::Kde) {
        tracing::warn!(
            "{} does not offer its direct screen-sharing route to this program. Using the \
             desktop's portal, which asks once at the screen",
            desktop().name()
        );
    }
    *ASKED_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    let started = portal::start(token_path, want)?;
    Ok(assemble(started, want, outputs_before))
}

fn portal_locked() -> bool {
    Connection::session().is_ok_and(|conn| portal::screen_locked(&conn))
}

/// A started route as a session: its outputs followed, its pointer set up.
fn assemble(started: Started, want: Want, outputs_before: Vec<String>) -> Sharing {
    let Started {
        route,
        conn,
        streams,
        devices,
        clipboard,
        embedded_cursor,
    } = started;
    let stop_outputs = Arc::new(AtomicBool::new(false));
    let strokes = compositor::Strokes::default();
    let changes = Arc::new(AtomicU32::new(0));
    let outputs = compositor::OutputList::default();
    let shared: Vec<Arc<SharedStream>> = streams
        .into_iter()
        .map(|o| {
            Arc::new(SharedStream {
                node: o.node,
                made: o.made,
                path: o.path,
                place: Arc::new(compositor::Tracked::new(o.name, o.position, o.size)),
                gone: AtomicBool::new(false),
            })
        })
        .collect();
    let tracked: compositor::TrackedList =
        Arc::new(Mutex::new(shared.iter().map(|s| s.place.clone()).collect()));
    compositor::follow(
        tracked.clone(),
        outputs.clone(),
        changes.clone(),
        strokes.clone(),
        stop_outputs.clone(),
    );
    let cursor = CursorSlot::default();
    if embedded_cursor {
        // It is in the picture: the viewer draws none of its own.
        cursor.publish(Some(Control::Cursor {
            width: 1,
            height: 1,
            hot_x: 0,
            hot_y: 0,
            rgba: vec![0; 4],
        }));
    }
    Sharing {
        want,
        route,
        conn,
        streams: RwLock::new(shared),
        tracked,
        outputs,
        changes,
        strokes,
        stop_outputs,
        devices,
        cursor,
        clipboard,
        place: Mutex::default(),
        outputs_before,
    }
}
