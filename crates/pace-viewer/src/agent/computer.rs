//! One computer an agent has open: a session kept between calls, as any
//! viewer's, with the picture asked for only while a screenshot wants it.
//! Between screenshots the stream is hidden (`Session::set_stream_hidden`),
//! so the computer encodes and sends nothing for this device; shown again,
//! it starts from a keyframe.

use super::{
    keys::Chord,
    shot::{Encoded, Format, Limits, Pictures, View, fit, shown_area},
};
use anyhow::{Context, bail};
use pace_client::{
    ConnectOptions, CursorImage, DraggedItem, EndKind, FilesOutcome, FilesProgress, FocusHint,
    HostScreen, MouseButton, Native, NotCarried, SessionAct, SessionListener, SessionState,
    VideoFrame,
};
use pace_protocol::{
    input::InputEvent,
    monitor::{Monitors, Shown, shown_name},
};
use pace_viewer::{
    decode::{Backend, CodecWanted},
    pipeline::{self, Control, Decoding},
};
use std::{
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// After input, the least time before a picture counts: the input's way
/// there, the screen's answer and a frame's way back.
const LEAST: Duration = Duration::from_millis(150);
/// After input the screen did not answer at all, how long it is given.
const REACTION: Duration = Duration::from_millis(700);
/// Once the screen changed, how long nothing much may change before it
/// counts as settled.
const QUIET: Duration = Duration::from_millis(250);
/// And how long no frame at all may come: the host sharpens a still
/// picture with a few frames after a change, which the screenshot waits for.
const GAP: Duration = Duration::from_millis(100);
/// The longest a screenshot waits for the screen to settle.
const MOST: Duration = Duration::from_secs(4);
/// How long a wholly black picture that a look started the stream for is
/// given to become something else: the computer wakes its display before it
/// sends one, and a desktop may draw itself a moment later. Short, since a
/// screen may be black for good.
const LIGHTS_UP: Duration = Duration::from_millis(700);
/// How long a computer has to answer.
const ANSWER: Duration = Duration::from_secs(20);
/// While the computer is being woken, or its owner asked to allow sharing.
const WAKING: Duration = Duration::from_secs(130);
/// How long a call waits for a session that dropped to come back.
const RECONNECTING: Duration = Duration::from_secs(8);
/// How long the stream stays shown after the last call, for one that
/// follows at once.
pub const LINGER: Duration = Duration::from_millis(1500);

/// Decoders a closed session still held: kept open for the life of the
/// program, which exits cleanly with a device open and idle.
static KEPT_OPEN: Mutex<Vec<Arc<Control>>> = Mutex::new(Vec::new());

/// What a session is opened with.
pub struct Opening {
    /// The fleet's name for the computer.
    pub name: String,
    /// Where it is reached.
    pub address: String,
    pub paths: pace_cli::Paths,
    /// This device's viewer folder, where what decodes here is kept.
    pub viewer_dir: PathBuf,
    pub limits: Limits,
    /// Wake the computer first.
    pub wake: bool,
    /// Connect even off the tailnet and this machine.
    pub any_address: bool,
    /// Start with the stream hidden: for input alone.
    pub hidden: bool,
    /// The agent's name, as the computer shows it on its screen; empty
    /// for none given.
    pub agent: String,
}

/// Where the session stands, as it said.
enum Phase {
    Connecting(String),
    Connected,
    Reconnecting(String),
    Ended { line: String, wake: bool },
}

struct Said {
    phase: Phase,
    /// What the computer shows when it is not its desktop: its sign-in
    /// screen, its lock screen, a permission prompt; and its own words for
    /// it.
    showing: Option<(HostScreen, String)>,
}

/// The session's listener: what it says, for the calls that wait on it.
struct Heard {
    said: Mutex<Said>,
    news: Condvar,
    name: String,
}

impl Heard {
    fn said(&self) -> MutexGuard<'_, Said> {
        self.said.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl SessionListener for Heard {
    fn state_changed(&self, state: SessionState) {
        let phase = match state {
            SessionState::Connecting { title, message } => {
                Phase::Connecting(format!("{title} {message}"))
            }
            SessionState::Connected { .. } => Phase::Connected,
            SessionState::Reconnecting { reason, .. } => Phase::Reconnecting(reason),
            SessionState::Ended { kind, panel, .. } => {
                let wake = panel.buttons.iter().any(|b| b.act == SessionAct::Wake);
                let mut line = format!("{}: {}", panel.title, panel.body);
                if let EndKind::Full { .. } = kind {
                    line.push_str(" Close it on one of them, then try again.");
                }
                Phase::Ended { line, wake }
            }
        };
        self.said().phase = phase;
        self.news.notify_all();
    }

    fn frame(&self, _frame: VideoFrame) -> bool {
        false
    }

    fn upcoming(&self, _id: u32, _start: VideoFrame) {}

    fn cursor(&self, _cursor: CursorImage) {}

    fn focus(&self, _hint: FocusHint) {}

    fn showing(&self, screen: HostScreen, title: String, detail: String) {
        self.said().showing = (!matches!(screen, HostScreen::Desktop)).then(|| {
            (
                screen,
                pace_protocol::text::shown_within(&format!("{title} {detail}"), 400).into_owned(),
            )
        });
        tracing::info!("{}: {title} {detail}", self.name);
        self.news.notify_all();
    }

    fn sharing(&self, _clipboard: bool, _files: bool) {}

    fn host_clipboard(&self, _text: Option<String>, _png: Option<Vec<u8>>) {}

    fn host_clipboard_not_carried(&self, _why: NotCarried, _alone: bool) {}

    fn paste_failed(&self, _on_host: bool, _why: String) {}

    fn dragged(&self, _serial: u64, _items: Vec<DraggedItem>, _why_not: Option<String>) {}

    fn files_progress(&self, _progress: FilesProgress) {}

    fn files_sent(&self, _outcome: FilesOutcome) {}
}

/// What changes between calls.
struct Kept {
    last_input: Option<Instant>,
    used: Instant,
    hidden: bool,
    /// The last screenshot's view: input is in its pixels.
    looked: Option<View>,
}

/// One computer, open.
pub struct Computer {
    pub name: String,
    session: Arc<pace_client::Session>,
    /// What the session's decoder shares with this side: let go of here,
    /// once the session has, so the decoder's GPU device closes on this
    /// thread and never beside the program's exit (`close`).
    control: Mutex<Option<Arc<Control>>>,
    pictures: Arc<Pictures>,
    heard: Arc<Heard>,
    limits: Limits,
    kept: Mutex<Kept>,
    /// When the session was opened, for the log.
    opened: Instant,
    /// Held through each call: one at a time on a computer.
    pub turn: Mutex<()>,
}

/// One input an agent sends, in a screenshot's pixels.
pub enum Act {
    Click {
        x: f64,
        y: f64,
        button: MouseButton,
        clicks: u8,
        held: Vec<u16>,
    },
    Move {
        x: f64,
        y: f64,
    },
    Drag {
        from: (f64, f64),
        to: (f64, f64),
        button: MouseButton,
        held: Vec<u16>,
    },
    /// Wheel notches across and down: positive is right and down.
    Scroll {
        at: Option<(f64, f64)>,
        across: i32,
        down: i32,
        held: Vec<u16>,
    },
    Type(String),
    Keys {
        chords: Vec<Chord>,
        repeat: u32,
    },
}

/// A screenshot, and what it shows.
pub struct Look {
    pub encoded: Encoded,
    pub width: u32,
    pub height: u32,
    /// The full screenshot's place, which coordinates are in.
    pub view: View,
    /// How long the screen took to settle, and whether it did.
    pub waited: Duration,
    pub settled: bool,
    /// The whole screen is black, every pixel of it.
    pub black: bool,
}

impl Computer {
    /// Opens a session with the computer. Returns at once; the calls wait
    /// for it to answer.
    pub fn open(o: Opening) -> anyhow::Result<Self> {
        let pipeline::Ahead {
            offer:
                pipeline::Offer {
                    codecs,
                    codecs_444,
                    codecs_hw,
                    codec_asked,
                    scaled_hevc,
                    h264_recovery,
                    h264_baseline,
                },
            probed,
            device: _,
        } = pipeline::probe_ahead(
            Backend::Auto,
            4,
            CodecWanted::Auto,
            Some(o.viewer_dir.join("decoders.json")),
        )
        .context("Couldn't start the video decoder")?;
        let identity = o
            .paths
            .viewer()
            .context("Couldn't read this device's key")?;
        let control = Arc::new(Control::default());
        let pictures = Arc::new(Pictures::default());
        let sink = Decoding::new(control.clone(), probed, Backend::Auto, 4, {
            let pictures = pictures.clone();
            move |fresh: pipeline::Fresh<'_, '_>| pictures.take(fresh)
        });
        let heard = Arc::new(Heard {
            said: Mutex::new(Said {
                phase: Phase::Connecting(format!("Connecting to {}", o.name)),
                showing: None,
            }),
            news: Condvar::new(),
            name: o.name.clone(),
        });
        // The screen it says it has: twice the screenshot's longest side
        // each way, so a closer look has detail to give, and a computer it
        // shares with a phone or a laptop sends that device no larger a
        // picture than it asked for. A device that takes any size would
        // make the computer send its full size to everyone.
        let side = o.limits.edge * 2;
        let session = pace_client::native::connect(
            o.name.clone(),
            o.address,
            ConnectOptions {
                device_name: pace_network::hostname().unwrap_or_else(|| "agent".to_owned()),
                codecs: Vec::new(),
                hardware_codecs: Vec::new(),
                codecs_444: Vec::new(),
                h264_recovery: false,
                max_fps: 30,
                bitrate_kbps: 0,
                screen_fps: 0,
                sound: false,
                display_width: side,
                display_height: side,
                display_scale: 100,
                take_over: false,
                wake: o.wake,
                second_screen: false,
                picture: None,
                asked_codec: codec_asked.map(Into::into),
            },
            Native {
                identity: Arc::new(identity),
                fleet: o.paths.fleet.clone(),
                codecs,
                codecs_444,
                codecs_hw,
                scaled_hevc,
                h264_recovery,
                h264_baseline,
                gamepads: false,
                // What the computer shows is its own last choice: an agent
                // remembers none and asks for nothing until told to.
                remembered: None,
                show: None,
                privacy: None,
                any_address: o.any_address,
                loss: (0.0, 0.0),
                guest: None,
                waker: Some(pace_client::native::Waker {
                    resolver: pace_cli::fleet_resolver(&o.paths),
                    paths: o.paths,
                }),
                agent: Some(o.agent),
            },
            heard.clone(),
            Box::new(sink),
        );
        control.set_session(&session);
        // Nothing of this device's clipboard goes, and nothing comes.
        session.set_clipboard_shared(false);
        if o.hidden {
            session.set_stream_hidden(true);
        }
        Ok(Self {
            name: o.name,
            session,
            control: Mutex::new(Some(control)),
            pictures,
            heard,
            limits: o.limits,
            kept: Mutex::new(Kept {
                last_input: None,
                used: Instant::now(),
                hidden: o.hidden,
                looked: None,
            }),
            turn: Mutex::new(()),
            opened: Instant::now(),
        })
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the session is over: a new one is opened in its place.
    pub fn ended(&self) -> bool {
        matches!(self.heard.said().phase, Phase::Ended { .. })
    }

    /// Whether the session has the computer now.
    pub fn connected(&self) -> bool {
        matches!(self.heard.said().phase, Phase::Connected)
    }

    /// Waits until the session has the computer, and says why it can't.
    /// `waiting` hears, about once a second while it waits, what the
    /// session is doing ("Waking studio…").
    pub fn ready(&self, wake_word: &str, waiting: &mut dyn FnMut(&str)) -> anyhow::Result<()> {
        let started = Instant::now();
        let mut patience = ANSWER;
        let mut first: Option<String> = None;
        let mut said = self.heard.said();
        let mut reported = 0;
        loop {
            match &said.phase {
                Phase::Connected => {
                    if first.is_some() {
                        tracing::debug!(
                            "{}: answered {} ms after opening",
                            self.name,
                            self.opened.elapsed().as_millis()
                        );
                    }
                    return Ok(());
                }
                Phase::Ended { line, wake } => {
                    let mut line = line.clone();
                    if *wake && !wake_word.is_empty() {
                        line.push(' ');
                        line.push_str(wake_word);
                    }
                    bail!("{line}");
                }
                Phase::Connecting(words) => {
                    // Asking its owner, or waking it: each gives up itself.
                    if first.get_or_insert_with(|| words.clone()) != words {
                        patience = WAKING;
                    }
                }
                Phase::Reconnecting(_) => patience = patience.min(RECONNECTING),
            }
            let waited = started.elapsed();
            if waited >= patience {
                match &said.phase {
                    Phase::Reconnecting(reason) => bail!(
                        "{reason} The session is reconnecting by itself: try again in a few \
                         seconds."
                    ),
                    Phase::Connecting(words) => bail!(
                        "{} didn't answer in {} s ({words}). It may be off, asleep or on no \
                         network this device shares with it.",
                        self.name,
                        waited.as_secs()
                    ),
                    _ => bail!("{} didn't answer in {} s.", self.name, waited.as_secs()),
                }
            }
            // Woken at least once a second, to say how the wait goes.
            let slice = (patience - waited).min(Duration::from_secs(1));
            said = self
                .heard
                .news
                .wait_timeout(said, slice)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            let seconds = started.elapsed().as_secs();
            if seconds > reported {
                reported = seconds;
                let words = match &said.phase {
                    Phase::Connecting(words) => words.trim().to_owned(),
                    Phase::Reconnecting(reason) => format!("Reconnecting: {reason}"),
                    _ => continue,
                };
                drop(said);
                waiting(&words);
                said = self.heard.said();
            }
        }
    }

    /// What the computer shows besides its desktop, when it does: which
    /// screen, and its words for it.
    pub fn showing(&self) -> Option<(HostScreen, String)> {
        self.heard.said().showing.clone()
    }

    /// The host's monitors and what the picture shows, waiting a moment
    /// for the first word of them.
    pub fn monitors(&self) -> Option<Monitors> {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(list) = self.session.monitor_list() {
                return Some(list.names_made_safe());
            }
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The host's operating system, as it said.
    pub fn os(&self) -> String {
        self.session.host_os()
    }

    /// The view now: what the picture shows, at the size a screenshot is
    /// sent.
    fn view(&self) -> anyhow::Result<View> {
        let area = match self.monitors().as_ref().and_then(shown_area) {
            Some(area) => area,
            None => {
                // A host that gives no place: the picture's own size.
                let (width, height) = match self.pictures.size() {
                    Some(size) => size,
                    None => {
                        self.show();
                        let n = self.pictures.standing().number;
                        self.pictures.wait_after(n, Duration::from_secs(5));
                        self.pictures
                            .size()
                            .with_context(|| self.no_picture("comes"))?
                    }
                };
                pace_protocol::monitor::Area {
                    x: 0,
                    y: 0,
                    width,
                    height,
                }
            }
        };
        Ok(View::of(area, self.limits))
    }

    /// Why no picture came.
    fn no_picture(&self, verb: &str) -> String {
        match self.session.no_picture(self.name.clone()) {
            Some(panel) => format!("{}: {}", panel.title, panel.body),
            None => format!("No picture {verb} from {}.", self.name),
        }
    }

    /// Shows the stream, when it was hidden. Returns whether it was.
    fn show(&self) -> bool {
        let mut kept = self.kept();
        kept.used = Instant::now();
        if kept.hidden {
            kept.hidden = false;
            self.session.set_stream_hidden(false);
            return true;
        }
        false
    }

    /// Hides the stream once no call has come for a moment, and says
    /// whether the computer has been left alone for `idle`.
    pub fn tidy(&self, idle: Duration) -> bool {
        let Ok(_turn) = self.turn.try_lock() else {
            return false;
        };
        let mut kept = self.kept();
        let quiet = kept.used.elapsed();
        if !kept.hidden && quiet >= LINGER {
            kept.hidden = true;
            self.session.set_stream_hidden(true);
        }
        quiet >= idle
    }

    /// Shows `monitor` from now on: a name, an ID or a number of the host's
    /// list, `main`, or `all`. Waits for its picture. Says whether it
    /// switched: false when it showed that already.
    pub fn choose(&self, monitor: &str) -> anyhow::Result<bool> {
        let list = self
            .monitors()
            .with_context(|| format!("{} hasn't said what monitors it has", self.name))?;
        let wanted = pick(&list, monitor).map_err(|e| anyhow::anyhow!("{}: {e}", self.name))?;
        if list.shown == wanted {
            return Ok(false);
        }
        if list.chosen_on_host {
            bail!(
                "what {} shows was chosen in its own screen-sharing dialog, so another monitor \
                 can't be chosen from here",
                self.name
            );
        }
        let before = self.pictures.standing().number;
        self.show();
        self.session.choose_monitor(wanted.clone());
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(list) = self.session.monitor_list() {
                if let Some(why) = list.withheld.as_deref() {
                    bail!(
                        "{} can't show that now: {}",
                        self.name,
                        pace_protocol::text::shown_within(why, 300)
                    );
                }
                if list.shown == wanted {
                    break;
                }
            }
            if Instant::now() >= until {
                bail!("{} didn't switch monitors in 5 s", self.name);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // The first picture of the monitor now shown.
        self.pictures.wait_after(before, Duration::from_secs(5));
        Ok(true)
    }

    /// A screenshot once the screen has settled: the whole view, or the
    /// part `region` of it ([x0, y0, x1, y1] in the screenshot's pixels).
    pub fn look(&self, region: Option<[f64; 4]>, format: Format) -> anyhow::Result<Look> {
        let before = self.pictures.standing().number;
        let hidden = self.show();
        // A picture of the screen as it is now: after being hidden, the
        // keyframe the host sends on showing it again.
        if (hidden || before == 0) && !self.pictures.wait_after(before, Duration::from_secs(6)) {
            if let Some(control) = &*self.control.lock().unwrap_or_else(PoisonError::into_inner) {
                control.want_keyframe();
            }
            if !self.pictures.wait_after(before, Duration::from_secs(6)) {
                bail!("{}", self.no_picture("came"));
            }
        }
        if before == 0 {
            tracing::debug!(
                "{}: first picture {} ms after opening",
                self.name,
                self.opened.elapsed().as_millis()
            );
        }
        let (mut waited, mut settled) = self.settle();
        let mut black = self.pictures.black();
        if black && (hidden || before == 0) {
            let started = Instant::now();
            while black && started.elapsed() < LIGHTS_UP {
                let n = self.pictures.standing().number;
                self.pictures
                    .wait_after(n, LIGHTS_UP.saturating_sub(started.elapsed()));
                black = self.pictures.black();
            }
            if !black {
                (_, settled) = self.settle();
                black = self.pictures.black();
            }
            waited += started.elapsed();
        }
        let view = self.view()?;
        let (part, (width, height)) = match region {
            None => {
                self.session.looking(None);
                ([0.0, 0.0, 1.0, 1.0], (view.width, view.height))
            }
            Some(region) => {
                let part = view.fractions(region).with_context(|| {
                    format!(
                        "the region {region:?} is not inside the screenshot, which is {} × {} \
                         pixels",
                        view.width, view.height
                    )
                })?;
                // The computer outlines the part on its own screen.
                self.session.looking(Some(part));
                let w = ((part[2] - part[0]) * view.area.width as f64).round() as u32;
                let h = ((part[3] - part[1]) * view.area.height as f64).round() as u32;
                (part, fit(w.max(1), h.max(1), self.limits))
            }
        };
        let picture = self
            .pictures
            .render(part, width, height)
            .with_context(|| self.no_picture("came"))?;
        let encoded = format.encode(&picture)?;
        let mut kept = self.kept();
        kept.used = Instant::now();
        if region.is_none() {
            kept.looked = Some(view);
        }
        Ok(Look {
            encoded,
            width,
            height,
            view,
            waited,
            settled,
            black,
        })
    }

    /// Waits for the screen to settle after the last input, or as it is.
    fn settle(&self) -> (Duration, bool) {
        let started = Instant::now();
        let input = self.kept().last_input;
        loop {
            let now = Instant::now();
            let s = self.pictures.standing();
            let since = |t: Option<Instant>| t.map_or(Duration::MAX, |t| now - t);
            let calm = since(s.changed) >= QUIET && since(s.touched) >= GAP;
            let ok = match input {
                None => calm,
                Some(at) => {
                    let after = now - at;
                    let answered = s.touched.is_some_and(|t| t > at);
                    after >= LEAST && (if answered { calm } else { after >= REACTION })
                }
            };
            if ok || now - started >= MOST {
                let ago =
                    |t: Option<Instant>| t.map(|t| now.saturating_duration_since(t).as_millis());
                tracing::debug!(
                    "{}: settled {ok} after {} ms; pictures {}, touched {:?} ms ago, changed {:?} \
                     ms ago, input {:?} ms ago",
                    self.name,
                    (now - started).as_millis(),
                    s.number,
                    ago(s.touched),
                    ago(s.changed),
                    ago(input),
                );
                return (now - started, ok);
            }
            self.pictures
                .wait_after(s.number, Duration::from_millis(30));
        }
    }

    /// The view input is in: the last screenshot's, while the computer
    /// still shows what it showed.
    fn input_view(&self) -> anyhow::Result<View> {
        let now = self.view()?;
        let looked = self.kept().looked;
        match looked {
            Some(then) if then != now => bail!(
                "Nothing was sent: {} shows something else than your last screenshot did \
                 (another monitor, or a screen of another size), so its points would land \
                 elsewhere. Take a screenshot, and use its pixels.",
                self.name
            ),
            _ => Ok(now),
        }
    }

    /// Sends one input. Coordinates are in the view's pixels.
    pub fn act(&self, act: &Act) -> anyhow::Result<()> {
        let needs_view = !matches!(
            act,
            Act::Type(_) | Act::Keys { .. } | Act::Scroll { at: None, .. }
        );
        let view = if needs_view {
            Some(self.input_view()?)
        } else {
            None
        };
        let at = |(x, y): (f64, f64)| -> anyhow::Result<InputEvent> {
            let view = view.as_ref().context("no view")?;
            let (wx, wy) = view.wire(x, y).with_context(|| {
                format!(
                    "Nothing was sent: {x}, {y} is outside the screenshot, which is {} × {} \
                     pixels (x from 0 to {}, y from 0 to {})",
                    view.width,
                    view.height,
                    view.width.saturating_sub(1),
                    view.height.saturating_sub(1)
                )
            })?;
            Ok(InputEvent::PointerAbs { x: wx, y: wy })
        };
        // The screen's answer is watched as it comes.
        self.show();
        let s = &self.session;
        let hold = |held: &[u16], down: bool| {
            if down {
                held.iter().for_each(|&k| s.key(k, true));
            } else {
                held.iter().rev().for_each(|&k| s.key(k, false));
            }
        };
        let pause = |ms| std::thread::sleep(Duration::from_millis(ms));
        match act {
            Act::Click {
                x,
                y,
                button,
                clicks,
                held,
            } => {
                s.input(at((*x, *y))?);
                hold(held, true);
                for i in 0..*clicks {
                    if i > 0 {
                        pause(40);
                    }
                    s.button(*button, true);
                    s.button(*button, false);
                }
                hold(held, false);
            }
            Act::Move { x, y } => s.input(at((*x, *y))?),
            Act::Drag {
                from,
                to,
                button,
                held,
            } => {
                let (start, end) = (at(*from)?, at(*to)?);
                s.input(start);
                hold(held, true);
                pause(30);
                s.button(*button, true);
                pause(60);
                // On its way, as a hand moves: some programs start a drag
                // only once the pointer has moved a few pixels.
                const STEPS: u32 = 12;
                for i in 1..STEPS {
                    let f = i as f64 / STEPS as f64;
                    s.input(at((
                        from.0 + (to.0 - from.0) * f,
                        from.1 + (to.1 - from.1) * f,
                    ))?);
                    pause(16);
                }
                s.input(end);
                pause(60);
                s.button(*button, false);
                hold(held, false);
            }
            Act::Scroll {
                at: place,
                across,
                down,
                held,
            } => {
                if let Some(place) = place {
                    s.input(at(*place)?);
                }
                hold(held, true);
                // One notch at a time, as a wheel turns.
                let steps = across.unsigned_abs().max(down.unsigned_abs());
                for i in 0..steps {
                    let dx = if i < across.unsigned_abs() {
                        across.signum() * 120
                    } else {
                        0
                    };
                    let dy = if i < down.unsigned_abs() {
                        -down.signum() * 120
                    } else {
                        0
                    };
                    s.wheel(dx, dy);
                    pause(15);
                }
                hold(held, false);
            }
            Act::Type(text) => {
                // New lines are the Return key, as a phone's typing sends
                // them; text goes as text, in pieces the wire takes.
                for (i, line) in text.split('\n').enumerate() {
                    if i > 0 {
                        s.tap_key(0x28);
                    }
                    let line = line.trim_end_matches('\r');
                    let mut rest = line;
                    while !rest.is_empty() {
                        let mut cut = rest.len().min(1024);
                        while !rest.is_char_boundary(cut) {
                            cut -= 1;
                        }
                        s.text(rest[..cut].to_owned());
                        rest = &rest[cut..];
                    }
                }
            }
            Act::Keys { chords, repeat } => {
                for _ in 0..(*repeat).max(1) {
                    for chord in chords {
                        hold(&chord.held, true);
                        if let Some(key) = chord.key {
                            s.key(key, true);
                            s.key(key, false);
                        }
                        hold(&chord.held, false);
                        pause(10);
                    }
                }
            }
        }
        let mut kept = self.kept();
        kept.last_input = Some(Instant::now());
        kept.used = Instant::now();
        Ok(())
    }

    /// What the picture shows, in words: "DELL U2720Q (main monitor, 2 of
    /// 3)", "all 3 monitors as one picture".
    pub fn shown_words(&self) -> String {
        let Some(list) = self.monitors() else {
            return "its screen".to_owned();
        };
        let n = list.monitors.len();
        match &list.shown {
            Shown::All if n == 1 => "its screen".to_owned(),
            Shown::All => format!("all {n} monitors as one picture"),
            Shown::Fitted => "a screen it made for a device".to_owned(),
            Shown::Monitor(_) if n == 1 => "its screen".to_owned(),
            Shown::Monitor(id) => match list.monitors.iter().position(|m| m.id == *id) {
                Some(i) => {
                    let m = &list.monitors[i];
                    let name = shown_name(&m.name, i);
                    let notes: Vec<String> = [
                        (name != format!("Monitor {}", i + 1)).then_some(name),
                        m.primary.then(|| "main".to_owned()),
                    ]
                    .into_iter()
                    .flatten()
                    .collect();
                    format!(
                        "monitor {} of {n}{}",
                        i + 1,
                        if notes.is_empty() {
                            String::new()
                        } else {
                            format!(" ({})", notes.join(", "))
                        }
                    )
                }
                None => "a monitor".to_owned(),
            },
        }
    }

    /// Ends the session, and waits a moment for the host to be told and
    /// the decoder to close.
    pub fn close(&self) {
        self.session.close();
        let until = Instant::now() + Duration::from_secs(1);
        let mut said = self.heard.said();
        while !matches!(said.phase, Phase::Ended { .. }) && Instant::now() < until {
            said = self
                .heard
                .news
                .wait_timeout(said, Duration::from_millis(50))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        drop(said);
        let Some(control) = self
            .control
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return;
        };
        control.wait_ended(Duration::from_secs(2));
        // The session's thread lets go of its share as it ends. Closing a
        // GPU device on that thread while the program exits crashes in the
        // driver; closed here, it is done before this returns.
        let until = Instant::now() + Duration::from_secs(3);
        while Arc::strong_count(&control) > 1 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        if Arc::strong_count(&control) > 1 {
            tracing::warn!("{}: the decoder is still held; it stays open", self.name);
            KEPT_OPEN
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(control);
        }
    }
}

/// A monitor as an agent names it: `all`, `main`, its number in the list
/// (from 1), its ID or its name.
pub fn pick(list: &Monitors, monitor: &str) -> Result<Shown, String> {
    let asked = monitor.trim();
    let lower = asked.to_lowercase();
    if matches!(
        lower.as_str(),
        "all" | "all monitors" | "every" | "everything"
    ) {
        return if list.all {
            Ok(Shown::All)
        } else {
            Err("it can't show every monitor as one picture".to_owned())
        };
    }
    let by_number = asked
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|i| list.monitors.get(i));
    let found = by_number
        .or_else(|| {
            // A computer with one monitor calls none main.
            matches!(lower.as_str(), "main" | "primary")
                .then(|| {
                    list.monitors
                        .iter()
                        .find(|m| m.primary)
                        .or(list.monitors.first().filter(|_| list.monitors.len() == 1))
                })
                .flatten()
        })
        .or_else(|| list.monitors.iter().find(|m| m.id == asked))
        .or_else(|| {
            list.monitors
                .iter()
                .enumerate()
                .find(|(i, m)| shown_name(&m.name, *i).to_lowercase() == lower)
                .map(|(_, m)| m)
        });
    match found {
        Some(m) => Ok(Shown::Monitor(m.id.clone())),
        None => Err(format!(
            "no monitor called {asked:?}; it has {}",
            list.monitors
                .iter()
                .enumerate()
                .map(|(i, m)| format!("{} {}", i + 1, shown_name(&m.name, i)))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}
