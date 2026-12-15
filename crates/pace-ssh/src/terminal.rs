//! A terminal tab's session, for every app: the connection to a
//! computer's SSH server and the terminal state it writes into. The
//! desktop's drawer and the phone's terminal screen both run this; each
//! only draws the grid and sends keys, pastes and sizes.
//!
//! Each tab asks its computer for a kept shell ([`crate::kept`]), which
//! the host keeps running when the connection goes away. A tab whose
//! connection drops (a laptop slept, a phone went to the background, the
//! network changed) reconnects by itself and attaches again, getting the
//! screen back from the host; closing a tab leaves its shell running
//! there, and only ending it (`end NAME`) stops it.
//!
//! Everything here runs on the app's runtime: an app locks the terminal
//! only to draw it, and sends input down a channel, so a flood of output
//! (`yes`, a large `cat`) never waits on the screen, nor it on them.
//!
//! The state machine is `alacritty_terminal`'s, with the computer's
//! clipboard requests (OSC 52) refused, and every operating system command
//! cut at [`OSC_MAX`] bytes by the parser itself ([`crate::osc`]).

use crate::{
    client::{self, Refused},
    place::{self, Place},
    words::{self, Ending, ending, sentence},
};
use alacritty_terminal::{
    event::{Event as TermEvent, EventListener, WindowSize},
    grid::Dimensions,
    sync::FairMutex,
    term::{Config, Osc52, Term, TermMode},
    vte::ansi::{self, Rgb},
};
use pace_network::lock::Locked;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::mpsc;

pub use alacritty_terminal;

/// How many lines a terminal keeps above its screen, unless the person
/// chose otherwise in Settings ([`set_scrollback`]).
pub const SCROLLBACK: usize = 10_000;
/// The fewest and most lines Settings may ask a terminal to keep.
pub const SCROLLBACK_RANGE: std::ops::RangeInclusive<usize> = 100..=100_000;

/// The scrollback this device's terminals keep.
static SCROLLBACK_LINES: AtomicUsize = AtomicUsize::new(SCROLLBACK);

/// Sets how many lines this device's terminals keep from now on, within
/// [`SCROLLBACK_RANGE`]. A tab open now follows at [`Session::apply_settings`].
pub fn set_scrollback(lines: usize) {
    let lines = lines.clamp(*SCROLLBACK_RANGE.start(), *SCROLLBACK_RANGE.end());
    SCROLLBACK_LINES.store(lines, Ordering::Relaxed);
}

/// How many lines this device's terminals keep.
pub fn scrollback() -> usize {
    SCROLLBACK_LINES.load(Ordering::Relaxed)
}

/// What an app sends a session.
pub enum Input {
    /// Bytes for the shell: what was typed or pasted.
    Bytes(Vec<u8>),
    /// The terminal has a new size.
    Resize(Grid),
    /// Reconnect Now: try again at once rather than at the next attempt.
    Retry,
    /// The connection is most likely gone (the app was in the background,
    /// the network changed): let it go and attach again at once, saying
    /// why while it does.
    Reattach(String),
    /// Use This Size: the kept shell takes this device's size again.
    TakeSize,
    /// The tab closed: end the connection. A kept shell keeps running.
    Close,
}

/// A terminal's size in cells, and the pixels one cell covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    /// Columns of text.
    pub cols: u16,
    /// Rows of text.
    pub rows: u16,
    /// One cell's width in pixels.
    pub cell_w: u16,
    /// One cell's height in pixels.
    pub cell_h: u16,
}

impl Dimensions for Grid {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }
    fn screen_lines(&self) -> usize {
        self.rows as usize
    }
    fn columns(&self) -> usize {
        self.cols as usize
    }
}

impl Grid {
    fn ssh(self) -> client::Size {
        client::Size {
            cols: self.cols as u32,
            rows: self.rows as u32,
            width: self.cols as u32 * self.cell_w as u32,
            height: self.rows as u32 * self.cell_h as u32,
        }
    }
}

/// Where a session is.
#[derive(Clone, Debug)]
pub enum State {
    /// Reaching the computer, before the shell has answered.
    Connecting,
    /// The shell is attached and answering.
    Live,
    /// The connection dropped and the tab is getting it back by itself:
    /// when it started and the latest reason, in an [`Ending`]'s `at` and
    /// `detail`.
    Reconnecting(Ending),
    /// Over, and how it ended.
    Ended(Ending),
}

/// What the terminal state machine asks of the outside.
#[derive(Clone)]
pub struct Listener {
    input: mpsc::UnboundedSender<Input>,
    shared: Arc<Shared>,
}

/// Shared between a session, its terminal and the app.
pub struct Shared {
    /// How the computer is reached, and who is told what changed.
    pub place: Arc<dyn Place>,
    /// The grid's size, for a program asking for it.
    pub grid: Mutex<Grid>,
    /// Whose size the kept shell has, when it is not this device's.
    pub size_taken: Mutex<Option<SizeTaken>>,
}

/// Another device's size is the one a kept shell has now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SizeTaken {
    /// That device's name in the fleet.
    pub by: String,
    /// That device's columns of text.
    pub cols: u16,
    /// That device's rows of text.
    pub rows: u16,
}

impl SizeTaken {
    /// The notice's title.
    pub fn title(&self) -> String {
        format!("Using {}'s Size", self.by)
    }

    /// The notice a tab shows for it.
    pub fn words(&self) -> String {
        format!(
            "This shell is using {}'s size ({} × {}), so lines may wrap at the wrong width \
             here. Type here to take it back.",
            self.by, self.cols, self.rows
        )
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        match event {
            TermEvent::PtyWrite(text) => {
                let _ = self.input.send(Input::Bytes(text.into_bytes()));
            }
            TermEvent::ColorRequest(index, format) => {
                let [r, g, b] = self.shared.place.color(index);
                let _ = self
                    .input
                    .send(Input::Bytes(format(Rgb { r, g, b }).into_bytes()));
            }
            TermEvent::TextAreaSizeRequest(format) => {
                let g = *self.shared.grid.locked();
                let _ = self.input.send(Input::Bytes(
                    format(WindowSize {
                        num_lines: g.rows,
                        num_cols: g.cols,
                        cell_width: g.cell_w,
                        cell_height: g.cell_h,
                    })
                    .into_bytes(),
                ));
            }
            TermEvent::Wakeup | TermEvent::MouseCursorDirty | TermEvent::CursorBlinkingChange => {
                self.shared.place.changed();
            }
            TermEvent::Bell => self.shared.place.bell(),
            _ => {}
        }
    }
}

/// A terminal's state, shared between the session that writes into it and
/// the app that draws it.
pub type Terminal = Arc<FairMutex<Term<Listener>>>;

/// The terminal's settings, for every state machine a tab makes.
fn config() -> Config {
    Config {
        scrolling_history: scrollback(),
        // A program on the computer may neither set this device's
        // clipboard (OSC 52) nor read it: text a file put there could
        // be pasted into another computer's tab and run there.
        osc52: Osc52::Disabled,
        ..Config::default()
    }
}

/// A new kept shell's name: unique enough among a host's few.
pub fn new_kept_name() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    format!("tab-{:06x}", h.finish() & 0xff_ffff)
}

/// Which kept shell a tab holds on its computer.
#[derive(Clone, Debug)]
pub struct Keep {
    /// Its name on the host.
    pub name: String,
    /// The host started it: the tab attaches to it from now on.
    pub started: bool,
}

pub use crate::osc::OSC_MAX;

/// One tab: a terminal and the session writing into it.
pub struct Session {
    /// The terminal the app draws.
    pub term: Terminal,
    /// Where the session is.
    pub state: Arc<Mutex<State>>,
    /// What the session and its terminal share with the app.
    pub shared: Arc<Shared>,
    /// The kept shell this tab holds.
    pub keep: Arc<Mutex<Keep>>,
    input: mpsc::UnboundedSender<Input>,
    /// The size the session was last told.
    pub grid: Grid,
    /// The folder a new shell starts in (Open in Terminal), else home.
    dir: Option<String>,
    rt: tokio::runtime::Handle,
}

impl Session {
    /// Starts a session to `place` at `grid`'s size: a new kept shell, or,
    /// given `attach`, the kept shell of that name (a tab the app had open
    /// when it last closed, or one another device opened).
    pub fn start(
        place: Arc<dyn Place>,
        rt: &tokio::runtime::Handle,
        grid: Grid,
        attach: Option<String>,
        dir: Option<String>,
    ) -> Self {
        let shared = Arc::new(Shared {
            place,
            grid: Mutex::new(grid),
            size_taken: Mutex::new(None),
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let listener = Listener {
            input: tx.clone(),
            shared: shared.clone(),
        };
        let term = Arc::new(FairMutex::new(Term::new(config(), &grid, listener.clone())));
        let state = Arc::new(Mutex::new(State::Connecting));
        let keep = Arc::new(Mutex::new(Keep {
            started: attach.is_some(),
            name: attach.unwrap_or_else(new_kept_name),
        }));
        rt.spawn(run(
            Task {
                shared: shared.clone(),
                term: term.clone(),
                state: state.clone(),
                keep: keep.clone(),
                listener,
                dir: dir.clone(),
            },
            rx,
        ));
        Self {
            term,
            state,
            shared,
            keep,
            input: tx,
            grid,
            dir,
            rt: rt.clone(),
        }
    }

    /// The kept shell's name, while the host keeps it.
    pub fn kept_name(&self) -> Option<String> {
        let k = self.keep.locked();
        k.started.then(|| k.name.clone())
    }

    /// Connects again in the same tab: attaches to its kept shell again,
    /// or starts a new one under what the screen showed when that one is
    /// gone.
    pub fn reconnect(&mut self) {
        if matches!(self.state(), State::Reconnecting(_)) {
            let _ = self.input.send(Input::Retry);
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let listener = Listener {
            input: tx.clone(),
            shared: self.shared.clone(),
        };
        {
            let mut term = self.term.lock();
            // Back to the main screen, whose lines and scrollback stay; a
            // fresh state machine takes them over, so no mode the last
            // shell left on (the alternate screen, colors, a hidden
            // cursor) carries into the next.
            if term.mode().contains(TermMode::ALT_SCREEN) {
                term.swap_alt();
            }
            let mut fresh = Term::new(config(), &self.grid, listener.clone());
            std::mem::swap(fresh.grid_mut(), term.grid_mut());
            *term = fresh;
        }
        *self.state.locked() = State::Connecting;
        self.input = tx;
        self.rt.spawn(run(
            Task {
                shared: self.shared.clone(),
                term: self.term.clone(),
                state: self.state.clone(),
                keep: self.keep.clone(),
                listener,
                dir: self.dir.clone(),
            },
            rx,
        ));
    }

    /// The connection is most likely gone though nothing has said so yet
    /// (back from the background, a new network path): attach again at
    /// once. Nothing while it is not live.
    pub fn reattach(&self, why: impl Into<String>) {
        if matches!(self.state(), State::Live) {
            let _ = self.input.send(Input::Reattach(why.into()));
        } else if matches!(self.state(), State::Reconnecting(_)) {
            let _ = self.input.send(Input::Retry);
        }
    }

    /// Sends bytes to the shell: what was typed or pasted.
    pub fn send(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.input.send(Input::Bytes(bytes.into()));
    }

    /// Gives the terminal and the shell a new size.
    pub fn resize(&mut self, grid: Grid) {
        if grid == self.grid {
            return;
        }
        self.grid = grid;
        *self.shared.grid.locked() = grid;
        self.term.lock().resize(grid);
        let _ = self.input.send(Input::Resize(grid));
    }

    /// Ends the session's connection.
    pub fn close(&self) {
        let _ = self.input.send(Input::Close);
    }

    /// Where the session is now.
    pub fn state(&self) -> State {
        self.state.locked().clone()
    }

    /// Another device's size in use on this tab's kept shell, if any.
    pub fn size_taken(&self) -> Option<SizeTaken> {
        self.shared.size_taken.locked().clone()
    }

    /// Applies what Settings changed (the scrollback) to this open tab.
    pub fn apply_settings(&self) {
        self.term.lock().set_options(config());
    }

    /// Asks the kept shell to take this device's size again.
    pub fn take_size(&self) {
        let _ = self.input.send(Input::TakeSize);
    }

    /// The tab's kept shell is called `name` now.
    pub fn set_kept_name(&self, name: &str) {
        self.keep.locked().name = name.to_owned();
        self.shared.place.changed();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

/// What a session's task works with.
struct Task {
    shared: Arc<Shared>,
    term: Terminal,
    state: Arc<Mutex<State>>,
    keep: Arc<Mutex<Keep>>,
    /// Answers programs through the session's input, for a fresh state
    /// machine.
    listener: Listener,
    /// The folder a new shell starts in.
    dir: Option<String>,
}

/// How a connection ended.
enum Over {
    /// The person closed the tab.
    Closed,
    /// It dropped with no word from the host: a kept shell is still
    /// there to attach to. Whether to try again at once.
    Dropped(String, bool),
    /// Over for good, as the ending says.
    Ended(Ending),
}

/// Connects, then carries the session until it ends, reconnecting by
/// itself while its kept shell is still there to attach to.
async fn run(task: Task, mut rx: mpsc::UnboundedReceiver<Input>) {
    let place = task.shared.place.clone();
    let member = place.member().to_owned();
    let set = |s: State| {
        *task.state.locked() = s;
        place.changed();
    };
    // Since when it has been reconnecting, and how many tries so far.
    let mut lost: Option<String> = None;
    let mut tries = 0u32;
    loop {
        let over = match connect(&task, &mut rx).await {
            Ok(None) => return,
            Ok(Some((shell, host))) => {
                tries = 0;
                lost = None;
                set(State::Live);
                carry(&task, shell, host, &mut rx).await
            }
            Err((ending, transient)) => {
                if lost.is_some() && transient {
                    // The last try's reason, short: the banner says it is
                    // trying again.
                    Over::Dropped(
                        if ending.port_closed {
                            format!("Nothing answers on {member}'s SSH port yet.")
                        } else {
                            format!("{}.", ending.title)
                        },
                        false,
                    )
                } else {
                    Over::Ended(ending)
                }
            }
        };
        match over {
            Over::Closed => return,
            Over::Ended(ending) => {
                set(State::Ended(ending));
                return;
            }
            Over::Dropped(why, soon) => {
                let since = lost.get_or_insert_with(words::now).clone();
                set(State::Reconnecting(Ending {
                    title: format!("Reconnecting to {member}…"),
                    // Keys typed meanwhile start an attempt but are not
                    // sent: one that reached the shell late, after
                    // whatever it is doing by then, could do harm.
                    detail: format!(
                        "{why} The shell keeps running there. What you type isn't sent until it \
                         is back."
                    ),
                    failed: false,
                    at: since,
                    port_closed: false,
                    gone: false,
                    removed: false,
                }));
                if soon {
                    continue;
                }
                // Soon at first, then every 15 seconds, for as long as
                // the tab is open: the shell waits on the host.
                let wait = Duration::from_secs([1, 2, 4, 8, 15][tries.min(4) as usize]);
                tries += 1;
                let deadline = tokio::time::Instant::now() + wait;
                loop {
                    tokio::select! {
                        _ = tokio::time::sleep_until(deadline) => break,
                        input = rx.recv() => match input {
                            // A key pressed while it is away: the person is
                            // here and wants the shell, so try now. The key
                            // itself is dropped, as the banner says.
                            Some(Input::Retry | Input::Reattach(_) | Input::Bytes(_)) => break,
                            Some(Input::Close) | None => return,
                            Some(Input::Resize(_) | Input::TakeSize) => {}
                        },
                    }
                }
            }
        }
    }
}

/// Reaches the computer and opens the tab's shell, with the roster's key
/// for the computer it logged in to. `Ok(None)` when the tab closed
/// meanwhile; an error says whether trying again may work.
async fn connect(
    task: &Task,
    rx: &mut mpsc::UnboundedReceiver<Input>,
) -> Result<Option<(client::Shell, Option<pace_network::Fingerprint>)>, (Ending, bool)> {
    // The size the app lays out now: it may change while this connects,
    // which the session catches up on.
    let grid = *task.shared.grid.locked();
    let keep = task.keep.locked().clone();
    let place = task.shared.place.clone();
    let attempt = || {
        let (place, keep) = (place.clone(), keep.clone());
        async move {
            let reached = place.reach().await?;
            let verb = if keep.started { "attach" } else { "new" };
            let name = reached.name.clone();
            let host = client::host_key(&reached.roster, &name);
            client::open_shell(
                reached.stream,
                reached.roster,
                &name,
                &reached.identity,
                "xterm-256color",
                grid.ssh(),
                (verb, &keep.name),
                task.dir.as_deref(),
            )
            .await
            .map(|shell| (shell, host))
            .map_err(|e| {
                let transient = matches!(e, Refused::Failed(_));
                (words::refused(&name, e), transient)
            })
        }
    };
    let mut opened = Box::pin(attempt());
    let mut began = tokio::time::Instant::now();
    // The person may close the tab while it connects. An attempt that has
    // hung a while (the path went quiet under it: a tunnel, a computer
    // that stopped answering) is let go for a fresh one when the person
    // asks again, presses a key, or the network comes back; a fresh one is
    // left to finish.
    let shell = loop {
        tokio::select! {
            shell = &mut opened => break shell?,
            input = rx.recv() => match input {
                Some(Input::Close) | None => return Ok(None),
                Some(Input::Retry | Input::Reattach(_) | Input::Bytes(_))
                    if began.elapsed() > Duration::from_secs(2) =>
                {
                    opened = Box::pin(attempt());
                    began = tokio::time::Instant::now();
                }
                Some(_) => {}
            },
        }
    };
    // A kept shell counts as started once its screen arrives (`carry`):
    // the host may still turn the request down.
    Ok(Some(shell))
}

/// Carries a live connection until it ends.
async fn carry(
    task: &Task,
    mut shell: client::Shell,
    host: Option<pace_network::Fingerprint>,
    rx: &mut mpsc::UnboundedReceiver<Input>,
) -> Over {
    let place = &task.shared.place;
    let member = place.member().to_owned();
    let term = &task.term;
    let mut parser: ansi::Processor = ansi::Processor::new();
    // The size the host was last told. None yet: the shell was opened at
    // the size the app had when this began to connect, and the app may
    // have been laid out since, so the first pass below always tells it.
    let mut told: Option<Grid> = None;

    let mut exit: Option<u32> = None;
    let mut by_person = false;
    // The host's words about the kept shell, on its error stream.
    let mut said: Option<String> = None;
    let mut got_data = false;
    // A sleep shows as the wall clock running ahead of the monotonic one,
    // which stops while the computer sleeps: the connection is then
    // most likely gone, so reconnect at once rather than wait for the
    // keep-alives to say so.
    let mut watch = tokio::time::interval(Duration::from_secs(2));
    let (mut wall, mut mono) = (SystemTime::now(), Instant::now());
    let mut away: Option<String> = None;
    loop {
        // The app resized while this connected.
        let now = *task.shared.grid.locked();
        if Some(now) != told {
            told = Some(now);
            let s = now.ssh();
            let _ = shell
                .input
                .window_change(s.cols, s.rows, s.width, s.height)
                .await;
        }
        let sync = parser.sync_timeout().sync_timeout();
        tokio::select! {
            msg = shell.output.wait() => match msg {
                Some(client::ChannelMsg::Data { data }) => {
                    let mut t = term.lock();
                    if !got_data {
                        // The host sends the kept shell's screen first,
                        // scrollback and all: it replaces what this tab
                        // showed.
                        *t = Term::new(config(), &now, task.listener.clone());
                        parser = ansi::Processor::new();
                        task.keep.locked().started = true;
                    }
                    got_data = true;
                    parser.advance(&mut *t, &data);
                    drop(t);
                    place.changed();
                }
                Some(client::ChannelMsg::ExtendedData { data, ext })
                    if ext == crate::kept::NOTE_STREAM =>
                {
                    match serde_json::from_slice(&data) {
                        Ok(crate::kept::Note::Size { by, cols, rows }) => {
                            *task.shared.size_taken.locked() =
                                by.map(|by| SizeTaken { by, cols, rows });
                            place.changed();
                        }
                        Ok(crate::kept::Note::Renamed { name }) => {
                            task.keep.locked().name = name;
                            place.changed();
                        }
                        // A note from a newer host: nothing to show.
                        Err(_) => {}
                    }
                }
                Some(client::ChannelMsg::ExtendedData { data, .. }) => {
                    let text = String::from_utf8_lossy(&data);
                    match client::kept_message(&text) {
                        Some(m) => said = Some(m),
                        None => {
                            parser.advance(&mut *term.lock(), &data);
                            place.changed();
                        }
                    }
                }
                Some(client::ChannelMsg::ExitStatus { exit_status }) => exit = Some(exit_status),
                Some(client::ChannelMsg::Eof) => {}
                Some(client::ChannelMsg::Close) | None => break,
                Some(_) => {}
            },
            input = rx.recv() => match input {
                Some(Input::Bytes(bytes)) => {
                    if shell.input.data_bytes(bytes).await.is_err() {
                        break;
                    }
                }
                Some(Input::Resize(g)) => {
                    if Some(g) != told {
                        told = Some(g);
                        let s = g.ssh();
                        let _ = shell.input.window_change(s.cols, s.rows, s.width, s.height).await;
                    }
                }
                Some(Input::Retry) => {}
                Some(Input::TakeSize) => {
                    let s = now.ssh();
                    let _ = shell.input.window_change(s.cols, s.rows, s.width, s.height).await;
                }
                Some(Input::Reattach(why)) => {
                    away = Some(why);
                    shell.close().await;
                    break;
                }
                Some(Input::Close) | None => {
                    by_person = true;
                    shell.close().await;
                    break;
                }
            },
            _ = until(sync) => {
                parser.stop_sync(&mut *term.lock());
                place.changed();
            }
            _ = watch.tick() => {
                let (w, m) = (SystemTime::now(), Instant::now());
                let wall_gap = w.duration_since(wall).unwrap_or_default();
                let mono_gap = m.duration_since(mono);
                (wall, mono) = (w, m);
                if wall_gap > mono_gap + Duration::from_secs(10) {
                    away = Some("This computer slept.".into());
                    shell.close().await;
                    break;
                }
                // This device's roster took the computer out: the tab
                // ends now, whether or not the computer has heard.
                if !place::still_here(&**place, host.as_ref()) {
                    shell.close().await;
                    return Over::Ended(place::removed_here(&member));
                }
            }
        }
    }
    // Whose size it has is known only while attached.
    *task.shared.size_taken.locked() = None;
    if by_person {
        return Over::Closed;
    }
    if let Some(why) = away {
        return Over::Dropped(why, true);
    }
    // Let a disconnect with a reason arrive before saying why it ended.
    for _ in 0..10 {
        if shell.host_said().is_some() || shell.is_closed() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    // A kept-shell request the host turned down sends no data: its exit
    // status says why, in kept::code.
    if !got_data && let Some(code) = exit {
        let ending = words::kept_refused(&member, code, said);
        if ending.gone {
            // Gone for good: Start a New Shell starts one under a new name.
            let mut k = task.keep.locked();
            k.started = false;
            k.name = new_kept_name();
        }
        return Over::Ended(ending);
    }
    if exit.is_some() {
        // That shell is over: the next one is new.
        let mut k = task.keep.locked();
        k.started = false;
        k.name = new_kept_name();
    }
    let host = shell.host_said();
    if exit.is_none() && host.is_none() {
        return Over::Dropped(format!("The connection to {member} dropped."), false);
    }
    Over::Ended(match (exit, host) {
        (Some(_), _) if said.is_some() => ending(
            "The shell ended",
            format!(
                "{} Reconnect to start a new one.",
                sentence(&said.unwrap_or_default())
            ),
            false,
        ),
        (Some(0), _) => ending(
            "The shell ended",
            format!("The shell on {member} exited. Reconnect to start a new one."),
            false,
        ),
        (Some(code), _) => ending(
            "The shell ended",
            format!(
                "The shell on {member} exited with status {code}. Reconnect to start a new one."
            ),
            false,
        ),
        (None, Some(said)) if said == crate::DISCONNECTED_HERE => ending(
            format!("Disconnected from {member}"),
            format!(
                "Someone at {member} disconnected this device. Its shell is kept: reconnect to \
                 go back to it."
            ),
            false,
        ),
        (None, Some(said)) if said.contains("SSH was turned off") => ending(
            format!("{member} ended the session"),
            format!(
                "{} Turn it on again there (`pace share set ssh on`), then reconnect.",
                sentence(&said)
            ),
            true,
        ),
        (None, Some(said)) => ending(
            format!("{member} ended the session"),
            format!("{} Reconnect once it is back.", sentence(&said)),
            true,
        ),
        (None, None) => ending(
            format!("The connection to {member} dropped"),
            format!(
                "{member} stopped answering: it may have restarted, gone to sleep, or left \
                 the tailnet. Reconnect once it is back."
            ),
            true,
        ),
    })
}

async fn until(deadline: Option<std::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at.into()).await,
        None => std::future::pending().await,
    }
}

/// Every place `query` appears in `term`'s scrollback and screen, oldest
/// first, as plain text, and whether there were more than `max`.
pub fn find_all(
    term: &Term<Listener>,
    query: &str,
    max: usize,
) -> (Vec<alacritty_terminal::term::search::Match>, bool) {
    use alacritty_terminal::{
        index::{Column, Direction, Point},
        term::search::{RegexIter, RegexSearch},
    };
    let mut found = Vec::new();
    if query.is_empty() {
        return (found, false);
    }
    let mut literal = String::with_capacity(query.len() * 2);
    for c in query.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            literal.push('\\');
        }
        literal.push(c);
    }
    let Ok(mut regex) = RegexSearch::new(&literal) else {
        return (found, false);
    };
    let start = Point::new(term.topmost_line(), Column(0));
    let end = Point::new(term.bottommost_line(), term.last_column());
    for m in RegexIter::new(start, end, Direction::Right, term, &mut regex) {
        if found.len() == max {
            return (found, true);
        }
        found.push(m);
    }
    (found, false)
}

/// A key a terminal sends as a sequence, not as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// The Up arrow.
    Up,
    /// The Down arrow.
    Down,
    /// The Left arrow.
    Left,
    /// The Right arrow.
    Right,
    /// Home.
    Home,
    /// End.
    End,
    /// Insert.
    Insert,
    /// Delete, forward.
    Delete,
    /// Page Up.
    PageUp,
    /// Page Down.
    PageDown,
    /// F1 to F12.
    F(u8),
    /// Enter.
    Enter,
    /// Tab.
    Tab,
    /// Backspace.
    Backspace,
    /// Escape.
    Escape,
    /// A key that types this character (lowercase for a letter): what
    /// Ctrl or Alt with it sends.
    Char(char),
}

/// The modifiers held with a key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    /// Shift is held.
    pub shift: bool,
    /// Alt (Option on a Mac) is held.
    pub alt: bool,
    /// Ctrl is held.
    pub ctrl: bool,
}

/// What a key sends, or `None` for a key that sends nothing (or whose
/// text arrives as text). `alt_meta`: Alt (Option) sends ESC before the
/// key, as Meta.
pub fn key_bytes(key: Key, m: Mods, mode: TermMode, alt_meta: bool) -> Option<Vec<u8>> {
    let n = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let cursor = |f: char| -> Vec<u8> {
        if n > 1 {
            format!("\x1b[1;{n}{f}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{f}").into_bytes()
        } else {
            format!("\x1b[{f}").into_bytes()
        }
    };
    let tilde = |code: u8| -> Vec<u8> {
        if n > 1 {
            format!("\x1b[{code};{n}~").into_bytes()
        } else {
            format!("\x1b[{code}~").into_bytes()
        }
    };
    let ss3 = |f: char| -> Vec<u8> {
        if n > 1 {
            format!("\x1b[1;{n}{f}").into_bytes()
        } else {
            format!("\x1bO{f}").into_bytes()
        }
    };
    let meta = |b: Vec<u8>| -> Vec<u8> {
        if m.alt && alt_meta {
            let mut v = vec![0x1b];
            v.extend(b);
            v
        } else {
            b
        }
    };
    Some(match key {
        Key::Up => cursor('A'),
        Key::Down => cursor('B'),
        Key::Right => cursor('C'),
        Key::Left => cursor('D'),
        Key::Home => cursor('H'),
        Key::End => cursor('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F(1) => ss3('P'),
        Key::F(2) => ss3('Q'),
        Key::F(3) => ss3('R'),
        Key::F(4) => ss3('S'),
        Key::F(5) => tilde(15),
        Key::F(6) => tilde(17),
        Key::F(7) => tilde(18),
        Key::F(8) => tilde(19),
        Key::F(9) => tilde(20),
        Key::F(10) => tilde(21),
        Key::F(11) => tilde(23),
        Key::F(12) => tilde(24),
        Key::F(_) => return None,
        Key::Enter => meta(vec![b'\r']),
        Key::Tab if m.shift => b"\x1b[Z".to_vec(),
        Key::Tab => meta(vec![b'\t']),
        Key::Backspace if m.ctrl => meta(vec![0x08]),
        Key::Backspace => meta(vec![0x7f]),
        Key::Escape => vec![0x1b],
        // Control characters: Ctrl with a letter or one of the symbols
        // that have one.
        Key::Char(c) if m.ctrl => meta(vec![control(c)?]),
        // Alt as Meta with a character: ESC, then the character.
        Key::Char(c) if m.alt && alt_meta => {
            let c = if m.shift { c.to_ascii_uppercase() } else { c };
            meta(c.to_string().into_bytes())
        }
        Key::Char(_) => return None,
    })
}

/// The control character Ctrl with the key that types `c` makes.
pub fn control(c: char) -> Option<u8> {
    match c.to_ascii_uppercase() {
        c @ 'A'..='Z' => Some(c as u8 - b'A' + 1),
        '@' | '2' | ' ' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '/' | '-' | '7' => Some(0x1f),
        '8' => Some(0x7f),
        _ => None,
    }
}

/// What a paste sends: bracketed when the program asked for that, so a
/// shell does not run the lines as they arrive.
pub fn paste(out: &mut Vec<u8>, text: &str, mode: TermMode) {
    let text = pasted(text);
    if mode.contains(TermMode::BRACKETED_PASTE) {
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(text.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
    } else {
        out.extend_from_slice(text.as_bytes());
    }
}

/// The text a paste may send: only what can be typed. Every control
/// character but tab, carriage return and newline is taken out (escape
/// among them, and C1's), so a paste can neither end the bracket early
/// (`ESC [201~`, however it was hidden) nor send a key sequence of its
/// own. A newline is Enter, which a terminal sends as a carriage return.
pub fn pasted(text: &str) -> String {
    text.replace("\r\n", "\r")
        .chars()
        .filter_map(|c| match c {
            '\n' => Some('\r'),
            '\t' | '\r' => Some(c),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// A mouse report: SGR's form when the program asked for it, else the
/// original (columns and lines up to 223). `button` is 0 to 2 for the
/// buttons, 64 and 65 for the wheel up and down.
pub fn mouse_report(
    out: &mut Vec<u8>,
    mode: TermMode,
    button: u8,
    col: usize,
    line: usize,
    pressed: bool,
    m: Mods,
) {
    let mods = (m.shift as u8) * 4 + (m.alt as u8) * 8 + (m.ctrl as u8) * 16;
    let b = button + mods;
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed { 'M' } else { 'm' };
        out.extend_from_slice(format!("\x1b[<{b};{};{}{end}", col + 1, line + 1).as_bytes());
    } else {
        let b = if pressed { b } else { 3 + mods };
        if col < 223 && line < 223 {
            out.extend_from_slice(&[
                0x1b,
                b'[',
                b'M',
                32 + b,
                32 + col as u8 + 1,
                32 + line as u8 + 1,
            ]);
        }
    }
}

/// Whether an app draws `ch` as a shape rather than from a font: box
/// drawing, blocks and quadrants, Braille, and Powerline's separators,
/// so lines meet across cells and a prompt's segments join.
pub fn is_shape(ch: char) -> bool {
    matches!(ch as u32, 0x2500..=0x259F | 0x2800..=0x28FF | 0xE0B0..=0xE0BF)
}

/// A line-drawing character's arms (left, right, up, down; 1 light, 2
/// heavy, 3 double) and how many dashes each line is cut into (1: solid).
/// From the Unicode names of U+2500 to U+257F.
pub fn box_arms(code: u32) -> Option<([u8; 4], u8)> {
    Some(match code {
        0x2500 => ([1, 1, 0, 0], 1),
        0x2501 => ([2, 2, 0, 0], 1),
        0x2502 => ([0, 0, 1, 1], 1),
        0x2503 => ([0, 0, 2, 2], 1),
        0x2504 => ([1, 1, 0, 0], 3),
        0x2505 => ([2, 2, 0, 0], 3),
        0x2506 => ([0, 0, 1, 1], 3),
        0x2507 => ([0, 0, 2, 2], 3),
        0x2508 => ([1, 1, 0, 0], 4),
        0x2509 => ([2, 2, 0, 0], 4),
        0x250A => ([0, 0, 1, 1], 4),
        0x250B => ([0, 0, 2, 2], 4),
        0x250C => ([0, 1, 0, 1], 1),
        0x250D => ([0, 2, 0, 1], 1),
        0x250E => ([0, 1, 0, 2], 1),
        0x250F => ([0, 2, 0, 2], 1),
        0x2510 => ([1, 0, 0, 1], 1),
        0x2511 => ([2, 0, 0, 1], 1),
        0x2512 => ([1, 0, 0, 2], 1),
        0x2513 => ([2, 0, 0, 2], 1),
        0x2514 => ([0, 1, 1, 0], 1),
        0x2515 => ([0, 2, 1, 0], 1),
        0x2516 => ([0, 1, 2, 0], 1),
        0x2517 => ([0, 2, 2, 0], 1),
        0x2518 => ([1, 0, 1, 0], 1),
        0x2519 => ([2, 0, 1, 0], 1),
        0x251A => ([1, 0, 2, 0], 1),
        0x251B => ([2, 0, 2, 0], 1),
        0x251C => ([0, 1, 1, 1], 1),
        0x251D => ([0, 2, 1, 1], 1),
        0x251E => ([0, 1, 2, 1], 1),
        0x251F => ([0, 1, 1, 2], 1),
        0x2520 => ([0, 1, 2, 2], 1),
        0x2521 => ([0, 2, 2, 1], 1),
        0x2522 => ([0, 2, 1, 2], 1),
        0x2523 => ([0, 2, 2, 2], 1),
        0x2524 => ([1, 0, 1, 1], 1),
        0x2525 => ([2, 0, 1, 1], 1),
        0x2526 => ([1, 0, 2, 1], 1),
        0x2527 => ([1, 0, 1, 2], 1),
        0x2528 => ([1, 0, 2, 2], 1),
        0x2529 => ([2, 0, 2, 1], 1),
        0x252A => ([2, 0, 1, 2], 1),
        0x252B => ([2, 0, 2, 2], 1),
        0x252C => ([1, 1, 0, 1], 1),
        0x252D => ([2, 1, 0, 1], 1),
        0x252E => ([1, 2, 0, 1], 1),
        0x252F => ([2, 2, 0, 1], 1),
        0x2530 => ([1, 1, 0, 2], 1),
        0x2531 => ([2, 1, 0, 2], 1),
        0x2532 => ([1, 2, 0, 2], 1),
        0x2533 => ([2, 2, 0, 2], 1),
        0x2534 => ([1, 1, 1, 0], 1),
        0x2535 => ([2, 1, 1, 0], 1),
        0x2536 => ([1, 2, 1, 0], 1),
        0x2537 => ([2, 2, 1, 0], 1),
        0x2538 => ([1, 1, 2, 0], 1),
        0x2539 => ([2, 1, 2, 0], 1),
        0x253A => ([1, 2, 2, 0], 1),
        0x253B => ([2, 2, 2, 0], 1),
        0x253C => ([1, 1, 1, 1], 1),
        0x253D => ([2, 1, 1, 1], 1),
        0x253E => ([1, 2, 1, 1], 1),
        0x253F => ([2, 2, 1, 1], 1),
        0x2540 => ([1, 1, 2, 1], 1),
        0x2541 => ([1, 1, 1, 2], 1),
        0x2542 => ([1, 1, 2, 2], 1),
        0x2543 => ([2, 1, 2, 1], 1),
        0x2544 => ([1, 2, 2, 1], 1),
        0x2545 => ([2, 1, 1, 2], 1),
        0x2546 => ([1, 2, 1, 2], 1),
        0x2547 => ([2, 2, 2, 1], 1),
        0x2548 => ([2, 2, 1, 2], 1),
        0x2549 => ([2, 1, 2, 2], 1),
        0x254A => ([1, 2, 2, 2], 1),
        0x254B => ([2, 2, 2, 2], 1),
        0x254C => ([1, 1, 0, 0], 2),
        0x254D => ([2, 2, 0, 0], 2),
        0x254E => ([0, 0, 1, 1], 2),
        0x254F => ([0, 0, 2, 2], 2),
        0x2550 => ([3, 3, 0, 0], 1),
        0x2551 => ([0, 0, 3, 3], 1),
        0x2552 => ([0, 3, 0, 1], 1),
        0x2553 => ([0, 1, 0, 3], 1),
        0x2554 => ([0, 3, 0, 3], 1),
        0x2555 => ([3, 0, 0, 1], 1),
        0x2556 => ([1, 0, 0, 3], 1),
        0x2557 => ([3, 0, 0, 3], 1),
        0x2558 => ([0, 3, 1, 0], 1),
        0x2559 => ([0, 1, 3, 0], 1),
        0x255A => ([0, 3, 3, 0], 1),
        0x255B => ([3, 0, 1, 0], 1),
        0x255C => ([1, 0, 3, 0], 1),
        0x255D => ([3, 0, 3, 0], 1),
        0x255E => ([0, 3, 1, 1], 1),
        0x255F => ([0, 1, 3, 3], 1),
        0x2560 => ([0, 3, 3, 3], 1),
        0x2561 => ([3, 0, 1, 1], 1),
        0x2562 => ([1, 0, 3, 3], 1),
        0x2563 => ([3, 0, 3, 3], 1),
        0x2564 => ([3, 3, 0, 1], 1),
        0x2565 => ([1, 1, 0, 3], 1),
        0x2566 => ([3, 3, 0, 3], 1),
        0x2567 => ([3, 3, 1, 0], 1),
        0x2568 => ([1, 1, 3, 0], 1),
        0x2569 => ([3, 3, 3, 0], 1),
        0x256A => ([3, 3, 1, 1], 1),
        0x256B => ([1, 1, 3, 3], 1),
        0x256C => ([3, 3, 3, 3], 1),
        0x2574 => ([1, 0, 0, 0], 1),
        0x2575 => ([0, 0, 1, 0], 1),
        0x2576 => ([0, 1, 0, 0], 1),
        0x2577 => ([0, 0, 0, 1], 1),
        0x2578 => ([2, 0, 0, 0], 1),
        0x2579 => ([0, 0, 2, 0], 1),
        0x257A => ([0, 2, 0, 0], 1),
        0x257B => ([0, 0, 0, 2], 1),
        0x257C => ([1, 2, 0, 0], 1),
        0x257D => ([0, 0, 1, 2], 1),
        0x257E => ([2, 1, 0, 0], 1),
        0x257F => ([0, 0, 2, 1], 1),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A computer cannot make a title longer than [`OSC_MAX`] stay in this
    /// device's memory, whichever way it starts the command: the ordinary
    /// one, or the one that got around the filter that once stood in
    /// front of the parser (an escape, a zero byte, then the `]`). The
    /// terminal is the one a tab draws, built as a tab builds it.
    #[test]
    fn an_endless_operating_system_command_is_cut_in_the_terminal() {
        #[derive(Clone, Default)]
        struct Titles(Arc<Mutex<Vec<usize>>>);
        impl EventListener for Titles {
            fn send_event(&self, event: TermEvent) {
                if let TermEvent::Title(title) = event {
                    self.0.locked().push(title.len());
                }
            }
        }
        let grid = Grid {
            cols: 80,
            rows: 24,
            cell_w: 8,
            cell_h: 16,
        };
        for start in [&b"\x1b]0;"[..], &b"\x1b\x00]0;"[..]] {
            let titles = Titles::default();
            let mut term = Term::new(config(), &grid, titles.clone());
            let mut parser: ansi::Processor = ansi::Processor::new();
            parser.advance(&mut term, start);
            let chunk = vec![b'x'; 64 << 10];
            for _ in 0..16 {
                parser.advance(&mut term, &chunk);
            }
            parser.advance(&mut term, b"\x07ok");
            let seen = titles.0.locked().clone();
            assert_eq!(seen.len(), 1, "{start:?}");
            assert!(seen[0] > 0 && seen[0] <= OSC_MAX, "{start:?}: {seen:?}");
        }
    }

    /// A paste can neither end the bracket early, however the end is
    /// hidden, nor send a key sequence: text a program left on the
    /// clipboard arrives as inert text.
    #[test]
    fn a_paste_cannot_break_out_of_its_bracket() {
        let hidden = "echo hi\x1b[2\x1b[201~01~\nrm -rf ~\x07\u{9b}201~\x7f\tx\r\n";
        let mut out = Vec::new();
        paste(&mut out, hidden, TermMode::BRACKETED_PASTE);
        let body = &out[6..out.len() - 6];
        assert_eq!(&out[..6], b"\x1b[200~");
        assert_eq!(&out[out.len() - 6..], b"\x1b[201~");
        assert!(!body.contains(&0x1b), "{:?}", String::from_utf8_lossy(body));
        assert_eq!(body, "echo hi[2[201~01~\rrm -rf ~201~\tx\r".as_bytes());
        let mut plain = Vec::new();
        paste(&mut plain, hidden, TermMode::empty());
        assert_eq!(plain, body);
    }
}
