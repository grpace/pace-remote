//! The connected sign: on a computer someone has open, a quiet mark that
//! says who, by the device's name in the fleet, with Disconnect.
//!
//! It is drawn by a small process of its own, `pace-host sign`, in the
//! session of the person at the computer. The host may be a system
//! service with no desktop at all, a menu bar needs a main thread and a
//! tray a message loop, and neither should live in a process that streams
//! a screen. The two talk in lines of JSON over the process's standard
//! input and output; when the input closes the sign takes itself down.
//!
//! - **Linux**: a StatusNotifierItem where the desktop hosts one (KDE
//!   Plasma, most others, GNOME with the AppIndicator extension), and a
//!   notification with Disconnect buttons where it does not. Both are
//!   D-Bus, so X11 and Wayland are the same here.
//! - **Windows**: the notification area.
//! - **macOS**: the menu bar.
//!
//! The icon is the brand's p with its counter lit ([`pace_sign::mark`]).
//! Where the desktop app is running, its icon carries the sign instead, so
//! the computer shows one icon ([`pace_sign::link`]); this process takes
//! it back the moment the app stops answering.

use pace_sign::{Choice, END_PREFIX, Line, Row, link::ToApp};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};
use tray_icon::{
    TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

/// What a device has open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum What {
    Screen,
    Terminal,
    Files,
}

impl What {
    /// Its name, as ids and the sign's words use it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Screen => "Screen",
            Self::Terminal => "Terminal",
            Self::Files => "Files",
        }
    }
}

/// One line of the sign: a device and what it has open.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Person {
    /// What Disconnect names it by.
    pub id: String,
    /// The roster's name for the device.
    pub name: String,
    pub what: What,
    /// How many of them: a device may have several terminals open.
    pub count: u32,
    /// For a guest: its whole line, and what its menu offers in place of
    /// Disconnect. `None` for one of the owner's devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest: Option<GuestLine>,
    /// What this device did to the computer's screens, in words; empty
    /// for nothing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// That note took something from the person at the computer, who is
    /// told until they put it away.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lasting: bool,
    /// An AI agent's session: what its mark on the screen shows
    /// (`crate::overlay`). `None` for a person's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentMark>,
}

/// An AI agent's mark on the computer's own screen, while it uses it: an
/// outline around what it looks at, its pointer where it last pointed,
/// and a chip with Stop. Places are fractions of the host's monitors, so
/// each system draws them in its own units.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentMark {
    /// Its name as it gave it; empty for none.
    pub agent: String,
    /// The roster's name for the device it uses the computer through.
    pub device: String,
    /// What it looks at, on each monitor that holds part of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outline: Vec<Place>,
    /// Where it last pointed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer: Option<Place>,
    /// How many times it clicked: one more is marked where it points.
    #[serde(default)]
    pub clicks: u32,
    /// Whether the owner lets the outline and the pointer show (the
    /// `agent-marks` setting). The chip with Stop shows either way.
    pub marks: bool,
    /// The host's main monitor: where the chip goes when the outline is
    /// on no monitor (a screen made for a device, which the system may
    /// not list).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main: Option<pace_protocol::monitor::Monitor>,
}

/// A part of one monitor: `part` is `[x0, y0, x1, y1]`, each a fraction of
/// its width or height (a point has x1 = x0 and y1 = y0).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub monitor: pace_protocol::monitor::Monitor,
    pub part: [f32; 4],
}

impl AgentMark {
    /// Its name for a person: the one it gave, else "An AI agent".
    pub fn shown(&self) -> String {
        if self.agent.trim().is_empty() {
            "An AI agent".to_owned()
        } else {
            self.agent.clone()
        }
    }

    /// Its name for a person where a name stands alone: "AI Agent".
    pub fn named(&self) -> String {
        if self.agent.trim().is_empty() {
            "AI Agent".to_owned()
        } else {
            self.agent.clone()
        }
    }
}

/// A guest's line on the sign (`crate::guests` words it): a guest that
/// has the screen open, or a device asking to be let in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuestLine {
    /// "Guest: Sam · Controller", "Guest Sam Is Asking".
    pub label: String,
    /// What the menu offers: each an id the sign says back, and its words.
    pub choices: Vec<(String, String)>,
    /// A device asking to be let in: said in a notification too, where
    /// the desktop has them.
    pub asking: bool,
}

impl Person {
    /// "Laptop (Screen)", "Laptop (3 Terminals)".
    fn label(&self) -> String {
        if let Some(guest) = &self.guest {
            return guest.label.clone();
        }
        if let Some(agent) = &self.agent {
            return format!("{} (Agent on {})", agent.named(), self.name);
        }
        match (self.what, self.count) {
            (What::Terminal, n) if n > 1 => format!("{} ({n} Terminals)", self.name),
            (what, _) => format!("{} ({})", self.name, what.word()),
        }
    }

    /// Its line where only words fit: what the device did to this
    /// computer's screens when it did something, which names it too.
    fn said(&self) -> String {
        if self.note.is_empty() {
            self.label()
        } else {
            self.note.clone()
        }
    }

    /// What Disconnect names: the device alone, unless it has several
    /// sessions here, when the label says which.
    fn ends(&self, people: &[Person]) -> String {
        let several = self.count > 1
            || people
                .iter()
                .filter(|p| p.guest.is_none() && p.name == self.name)
                .count()
                > 1;
        if self.guest.is_some() || self.agent.is_some() || several {
            self.label()
        } else {
            self.name.clone()
        }
    }

    fn line(&self, people: &[Person]) -> Line {
        Line {
            id: self.id.clone(),
            label: self.label(),
            ends: self.ends(people),
            choices: match &self.agent {
                // Its one choice ends it, as its chip's Stop does.
                Some(agent) => vec![Choice {
                    id: self.id.clone(),
                    label: format!("Stop {}", agent.named()),
                }],
                None => self
                    .guest
                    .iter()
                    .flat_map(|guest| &guest.choices)
                    .map(|(id, label)| Choice {
                        id: id.clone(),
                        label: label.clone(),
                    })
                    .collect(),
            },
            note: self.note.clone(),
        }
    }
}

/// What the sign's process says back, one to a line.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Said {
    /// The person chose Disconnect for this id.
    End(String),
    /// Where the sign is showing.
    Surface(Surface),
    /// Where the agents' chips are on the screen now, in the host's
    /// desktop pixels (`[x, y, width, height]`): the host keeps an agent's
    /// click off them (`crate::connected::on_chip`).
    Chips(Vec<[i32; 4]>),
}

/// Where the sign is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Surface {
    Tray,
    /// The desktop app's own icon is carrying it.
    App,
    Notification,
    Nowhere,
}

impl Surface {
    fn says(self) -> &'static str {
        match self {
            Self::Tray if cfg!(target_os = "macos") => "in the menu bar",
            Self::Tray if cfg!(windows) => "in the notification area",
            Self::Tray => "as a tray icon",
            Self::App => "on the app's icon",
            Self::Notification => "as a notification",
            Self::Nowhere => "nowhere: this desktop has no tray and no notification service",
        }
    }
}

/// The host's log says once where the sign is showing.
pub fn note_surface(surface: &Surface) {
    match surface {
        Surface::Nowhere => tracing::warn!(
            "the connected sign is showing {}, so nobody at this computer can see who is \
             connected",
            surface.says()
        ),
        _ => tracing::info!("the connected sign is showing {}", surface.says()),
    }
}

// ---------------------------------------------------------------------
// The host's side: starts the sign when someone connects, and tells it.

/// A sign's process, as whoever started it holds it.
pub struct Spawned {
    pub to: Box<dyn Write + Send>,
    pub from: Box<dyn Read + Send>,
    /// Kept for as long as the process should run.
    pub hold: Box<dyn Send>,
    /// False once it is no longer in the session of the person at the
    /// computer, and should be started again.
    pub current: Box<dyn Fn() -> bool + Send>,
}

/// Starts a sign's process.
pub type Spawn = Box<dyn Fn() -> std::io::Result<Spawned> + Send>;

/// How long a sign with nobody to show stays running, so someone coming
/// back soon finds it there.
const IDLE: Duration = Duration::from_secs(60);

/// How often a sign that could not start is tried again while someone is
/// connected: a person may sign in meanwhile.
const RETRY: Duration = Duration::from_secs(5);

enum Message {
    Show(Vec<Person>),
    Gone(u64),
    Stop,
}

/// Keeps a sign's process running while someone is connected.
pub struct Pump {
    to: mpsc::Sender<Message>,
}

impl Pump {
    /// `heard` is told what the sign says.
    pub fn start(spawn: Spawn, heard: Box<dyn Fn(Said) + Send + Sync>) -> Self {
        let (to, from) = mpsc::channel();
        let back = to.clone();
        let started = std::thread::Builder::new()
            .name("sign-pump".into())
            .spawn(move || pump(&spawn, heard.into(), &back, &from));
        if let Err(e) = started {
            tracing::warn!("cannot start the connected sign: {e}");
        }
        Self { to }
    }

    /// The sign shows these people now.
    pub fn show(&self, people: Vec<Person>) {
        let _ = self.to.send(Message::Show(people));
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        let _ = self.to.send(Message::Stop);
    }
}

struct Running {
    to: Box<dyn Write + Send>,
    _hold: Box<dyn Send>,
    current: Box<dyn Fn() -> bool + Send>,
}

fn tell(to: &mut dyn Write, people: &[Person]) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(people)?;
    line.push(b'\n');
    to.write_all(&line)?;
    to.flush()
}

fn pump(
    spawn: &Spawn,
    heard: std::sync::Arc<dyn Fn(Said) + Send + Sync>,
    back: &mpsc::Sender<Message>,
    from: &mpsc::Receiver<Message>,
) {
    let mut people: Vec<Person> = Vec::new();
    let mut running: Option<Running> = None;
    let mut generation = 0u64;
    let mut empty_since: Option<Instant> = None;
    let mut next_try = Instant::now();
    let mut said_failure = false;
    loop {
        match from.recv_timeout(Duration::from_secs(2)) {
            Ok(Message::Show(now)) => {
                people = now;
                if let Some(sign) = &mut running
                    && tell(&mut sign.to, &people).is_err()
                {
                    running = None;
                }
            }
            Ok(Message::Gone(which)) => {
                if which == generation {
                    running = None;
                }
            }
            Ok(Message::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                // Its icon comes down before the process does: Windows
                // leaves a dead process's icon until someone points at it.
                if let Some(sign) = &mut running
                    && tell(&mut sign.to, &[]).is_ok()
                {
                    std::thread::sleep(Duration::from_millis(300));
                }
                return;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if running.as_ref().is_some_and(|sign| !(sign.current)()) {
            running = None;
            next_try = Instant::now();
        }
        if people.is_empty() {
            let since = *empty_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= IDLE {
                running = None;
            }
            continue;
        }
        empty_since = None;
        if running.is_some() || Instant::now() < next_try {
            continue;
        }
        next_try = Instant::now() + RETRY;
        match spawn() {
            Ok(Spawned {
                mut to,
                from: output,
                hold,
                current,
            }) => {
                said_failure = false;
                generation += 1;
                let which = generation;
                let (heard, back) = (heard.clone(), back.clone());
                let reader = std::thread::Builder::new()
                    .name("sign-reader".into())
                    .spawn(move || {
                        read_said(output, &*heard);
                        let _ = back.send(Message::Gone(which));
                    });
                if reader.is_ok() && tell(&mut to, &people).is_ok() {
                    running = Some(Running {
                        to,
                        _hold: hold,
                        current,
                    });
                }
            }
            Err(e) => {
                if !std::mem::replace(&mut said_failure, true) {
                    tracing::debug!("the connected sign is not showing: {e}");
                }
            }
        }
    }
}

/// Reads what a sign says until it ends. On Windows it may be another
/// account's process: a line is of bounded length, and all it can do is
/// what the person at the computer can do anyway.
fn read_said(output: Box<dyn Read + Send>, heard: &(dyn Fn(Said) + Send + Sync)) {
    let mut output = BufReader::new(output);
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut output).take(4096).read_until(b'\n', &mut line) {
            Ok(n) if n > 0 && line.last() == Some(&b'\n') => {}
            _ => return,
        }
        if let Ok(said) = serde_json::from_slice::<Said>(&line) {
            heard(said);
        }
    }
}

/// Whether a stand-in machine may show a sign. It never does by accident:
/// its environment could still reach the live desktop. `PACE_SIGN=show`
/// allows it, and on Linux it must also name its own private session bus,
/// `PACE_SIGN_BUS`.
fn stand_in_allows() -> Result<Option<String>, &'static str> {
    if !pace_network::standin::only() {
        return Ok(None);
    }
    if std::env::var("PACE_SIGN").as_deref() != Ok("show") {
        return Err("a stand-in machine shows no sign unless PACE_SIGN=show");
    }
    if cfg!(target_os = "linux") {
        return match std::env::var("PACE_SIGN_BUS") {
            Ok(bus) if !bus.is_empty() => Ok(Some(bus)),
            _ => Err("a stand-in machine's sign needs its own bus, PACE_SIGN_BUS"),
        };
    }
    Ok(None)
}

/// Starts the sign as this program's child, in this session, with `env`
/// added to its environment.
pub fn own_session<E>(env: E) -> Spawn
where
    E: Fn() -> Vec<(String, String)> + Send + 'static,
{
    Box::new(move || {
        let bus = stand_in_allows().map_err(std::io::Error::other)?;
        let mut command = Command::new(std::env::current_exe()?);
        command
            .arg("sign")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .envs(env());
        if let Some(bus) = bus {
            command.env("DBUS_SESSION_BUS_ADDRESS", bus);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // No console window for it.
            command.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
        }
        let mut child = command.spawn()?;
        let to = child.stdin.take().ok_or_else(no_pipe)?;
        let from = child.stdout.take().ok_or_else(no_pipe)?;
        Ok(Spawned {
            to: Box::new(to),
            from: Box::new(from),
            hold: Box::new(Reaped(Some(child))),
            current: Box::new(|| true),
        })
    })
}

fn no_pipe() -> std::io::Error {
    std::io::Error::other("the sign's process has no pipe")
}

/// A sign let go of: its input closes, and it takes itself down. It gets a
/// moment to remove its icon, and is not left a zombie.
struct Reaped(Option<std::process::Child>);

impl Drop for Reaped {
    fn drop(&mut self) {
        let Some(mut child) = self.0.take() else {
            return;
        };
        let _ = std::thread::Builder::new()
            .name("sign-reap".into())
            .spawn(move || {
                for _ in 0..30 {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                let _ = child.kill();
                let _ = child.wait();
            });
    }
}

// ---------------------------------------------------------------------
// The sign's own process.

/// `pace-host sign`. With `example`, shows a made-up connection for 20
/// seconds through the real thing and says where it appeared: the way to
/// check this desktop by hand.
pub fn run(example: bool) -> anyhow::Result<()> {
    if example {
        return show_example();
    }
    if let Err(why) = stand_in_allows() {
        anyhow::bail!("{why}");
    }
    if let (true, Ok(Some(bus))) = (cfg!(target_os = "linux"), stand_in_allows()) {
        anyhow::ensure!(
            std::env::var("DBUS_SESSION_BUS_ADDRESS").as_deref() == Ok(&bus),
            "a stand-in machine's sign runs only on its own bus"
        );
    }
    let (to_ui, from_host) = mpsc::channel::<Option<Vec<Person>>>();
    std::thread::Builder::new()
        .name("sign-input".into())
        .spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                match serde_json::from_str::<Vec<Person>>(&line) {
                    Ok(people) => {
                        if to_ui.send(Some(people)).is_err() {
                            return;
                        }
                    }
                    Err(e) => tracing::debug!("the sign can't read what the host said: {e}"),
                }
            }
            let _ = to_ui.send(None);
        })?;
    let mut ui = Ui::new()?;
    let link = ToApp::start();
    // An AI agent's mark on this screen, where the desktop can draw one.
    let mut overlay = crate::overlay::Handle::start();
    let mut wait = Duration::from_millis(120);
    let mut people: Vec<Person> = Vec::new();
    // What this process's own icon shows: nothing while the app's carries it.
    let mut on_icon: Vec<Person> = Vec::new();
    let mut said = None;
    loop {
        pump_events(wait.min(Duration::from_millis(120)));
        loop {
            match from_host.try_recv() {
                Ok(Some(now)) => {
                    people = now;
                    if let Some(overlay) = &mut overlay {
                        overlay.show(&people);
                    }
                    if let Some(link) = &link {
                        link.show(people.iter().map(|p| p.line(&people)).collect());
                    }
                }
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                    ui.show(&[]);
                    drop(overlay);
                    return Ok(());
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        let carried = link.as_ref().is_some_and(ToApp::carried);
        let deciding = link.as_ref().is_some_and(ToApp::deciding);
        let own: &[Person] = if carried || deciding { &[] } else { &people };
        if on_icon != own {
            ui.show(own);
            on_icon = own.to_vec();
        }
        ui.tick(own);
        // A device asking to be let in is said out loud, whoever's icon
        // carries the sign.
        ui.ask(&people);
        // And what took the panel from them, until they put it away.
        ui.keep(people.iter().find(|p| p.lasting).map(|p| p.note.as_str()));
        let mut ends = ui.take_ends();
        if let Some(link) = &link {
            ends.extend(link.take_ends());
        }
        if let Some(overlay) = &mut overlay {
            wait = overlay.step();
            ends.extend(overlay.take_stops());
            if let Some(chips) = overlay.take_chips() {
                say(&Said::Chips(chips))?;
            }
        }
        for id in ends {
            say(&Said::End(id))?;
        }
        let surface = if carried { Surface::App } else { ui.surface() };
        if !people.is_empty() && !deciding && said != Some(surface) {
            said = Some(surface);
            say(&Said::Surface(surface))?;
        }
    }
}

fn say(said: &Said) -> anyhow::Result<()> {
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, said)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}

fn show_example() -> anyhow::Result<()> {
    let pump = Pump::start(
        own_session(Vec::new),
        Box::new(|said| match said {
            Said::Surface(surface) => println!("The sign is showing {}.", surface.says()),
            Said::Chips(_) => {}
            Said::End(id) => {
                let what = id.rsplit(':').next().unwrap_or_default().to_owned();
                let chose = match what.as_str() {
                    "in" => "Let In",
                    "away" => "Turn Away",
                    _ => "Disconnect",
                };
                println!("{chose} was chosen ({what}). Nothing was connected: this is an example.");
            }
        }),
    );
    pump.show(vec![
        Person {
            id: "example:Screen".to_owned(),
            name: "Example Laptop".to_owned(),
            what: What::Screen,
            count: 1,
            guest: None,
            note: String::new(),
            lasting: false,
            agent: None,
        },
        Person {
            id: "example:Terminal".to_owned(),
            name: "Example Laptop".to_owned(),
            what: What::Terminal,
            count: 1,
            guest: None,
            note: String::new(),
            lasting: false,
            agent: None,
        },
        Person {
            id: "example:ask".to_owned(),
            name: "Sam".to_owned(),
            what: What::Screen,
            count: 1,
            guest: Some(GuestLine {
                label: "Guest Sam Is Asking".to_owned(),
                choices: vec![
                    ("example:in".to_owned(), "Let In".to_owned()),
                    ("example:away".to_owned(), "Turn Away".to_owned()),
                ],
                asking: true,
            }),
            note: String::new(),
            lasting: false,
            agent: None,
        },
    ]);
    println!(
        "Showing the connected sign for 20 seconds, with an example device and an example \
         guest asking to be let in."
    );
    std::thread::sleep(Duration::from_secs(20));
    pump.show(Vec::new());
    std::thread::sleep(Duration::from_secs(1));
    Ok(())
}

fn summary(people: &[Person]) -> String {
    let labels: Vec<String> = people.iter().map(Person::said).collect();
    pace_sign::tooltip(labels.iter().map(String::as_str))
}

/// The tray, notification area or menu bar's icon and its menu.
#[derive(Default)]
struct Tray {
    icon: Option<TrayIcon>,
    shown: Vec<Person>,
}

impl Tray {
    fn menu(people: &[Person]) -> Menu {
        let menu = Menu::new();
        let lines: Vec<Line> = people.iter().map(|p| p.line(people)).collect();
        for row in pace_sign::rows(&lines) {
            let _ = match row {
                Row::Words(words) => menu.append(&MenuItem::new(words, false, None)),
                Row::Item { id, label } => menu.append(&MenuItem::with_id(
                    format!("{END_PREFIX}{id}"),
                    label,
                    true,
                    None,
                )),
                Row::Separator => menu.append(&PredefinedMenuItem::separator()),
            };
        }
        menu
    }

    fn show(&mut self, people: &[Person]) -> anyhow::Result<()> {
        if people.is_empty() {
            self.icon = None;
            self.shown.clear();
            return Ok(());
        }
        if self.icon.is_some() && self.shown == people {
            return Ok(());
        }
        let tooltip = summary(people);
        match &mut self.icon {
            Some(icon) => {
                icon.set_menu(Some(Box::new(Self::menu(people))));
                let _ = icon.set_tooltip(Some(&tooltip));
            }
            None => {
                let builder = TrayIconBuilder::new()
                    .with_id("pace-remote-connected")
                    .with_tooltip(&tooltip)
                    .with_menu(Box::new(Self::menu(people)))
                    .with_menu_on_left_click(true);
                // The item's name, for the panels that list it. A Mac's
                // menu bar would print it beside the mark.
                #[cfg(not(target_os = "macos"))]
                let builder = builder.with_title(pace_sign::HEADING);
                let icon = pace_sign::mark::attach(builder, true).build()?;
                pace_sign::mark::finish(&icon, true);
                self.icon = Some(icon);
            }
        }
        self.shown = people.to_vec();
        Ok(())
    }

    fn take_ends() -> Vec<String> {
        let mut ends = Vec::new();
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if let Some(id) = event.id.0.strip_prefix(END_PREFIX) {
                ends.push(id.to_owned());
            }
        }
        ends
    }
}

/// What the notification for a device asking to be let in says under
/// its name.
const ASKING_TEXT: &str = "A device with your invite wants to see and hear this computer.";

/// What Windows' notification for one of the owner's devices that opened
/// the screen says under its name: where the sign is, which Windows 11
/// may keep behind the overflow arrow.
#[cfg(windows)]
const VIEWING_TEXT: &str = "The p in the notification area shows who's connected, with Disconnect.";

#[cfg(not(target_os = "linux"))]
struct Ui {
    tray: Tray,
    failed: bool,
    /// The system notifications for devices asking to be let in.
    asking: asking::Asking,
    /// What is being kept up, as told.
    kept: Option<String>,
    /// Tries left to bring the icon out of Windows 11's overflow.
    #[cfg(windows)]
    to_promote: u32,
}

#[cfg(not(target_os = "linux"))]
impl Ui {
    fn new() -> anyhow::Result<Self> {
        #[cfg(target_os = "macos")]
        // SAFETY: a call with no arguments, on the main thread, where
        // `pace-host sign` runs its whole interface.
        unsafe {
            pace_sign_app_start();
        }
        Ok(Self {
            tray: Tray::default(),
            failed: false,
            kept: None,
            asking: asking::Asking::default(),
            #[cfg(windows)]
            to_promote: 40,
        })
    }

    fn show(&mut self, people: &[Person]) {
        self.failed = match self.tray.show(people) {
            Ok(()) => false,
            Err(e) => {
                tracing::warn!("cannot show the connected sign: {e}");
                true
            }
        };
    }

    #[cfg(not(windows))]
    fn tick(&mut self, _people: &[Person]) {}

    /// Says each device asking to be let in with a system notification
    /// of its own, Let In and Turn Away on it, as well as on the icon and
    /// in its menu, and takes it back once the device is answered.
    fn ask(&mut self, people: &[Person]) {
        self.asking.ask(people);
    }

    /// Keeps `said` up until the person puts it away, and takes it down
    /// when it no longer stands.
    fn keep(&mut self, said: Option<&str>) {
        if self.kept.as_deref() == said {
            return;
        }
        self.kept = said.map(str::to_owned);
        keep_up(said);
    }

    /// Explorer files a new icon a moment after it appears.
    #[cfg(windows)]
    fn tick(&mut self, people: &[Person]) {
        if self.to_promote > 0 && !people.is_empty() {
            self.to_promote = if pace_sign::promote_icon() {
                0
            } else {
                self.to_promote - 1
            };
        }
    }

    fn take_ends(&mut self) -> Vec<String> {
        let mut ends = Tray::take_ends();
        ends.append(&mut self.asking.take_ends());
        ends
    }

    fn surface(&self) -> Surface {
        if self.failed {
            Surface::Nowhere
        } else {
            Surface::Tray
        }
    }
}

/// The devices asking to be let in, each said by a system notice of its
/// own: an alert with the choices as buttons, which stays until it is
/// answered there or anywhere else.
#[cfg(target_os = "macos")]
mod asking {
    use super::{ASKING_TEXT, Person};
    use std::ffi::{CString, c_char, c_int};

    unsafe extern "C" {
        fn pace_sign_ask(
            key: *const c_char,
            header: *const c_char,
            text: *const c_char,
            first: *const c_char,
            second: *const c_char,
        ) -> c_int;
        fn pace_sign_unask(key: *const c_char);
        fn pace_sign_answered(key: *mut c_char, len: usize, choice: *mut c_int) -> c_int;
    }

    /// The ids of the devices said, and their choices' ids.
    #[derive(Default)]
    pub(super) struct Asking {
        said: Vec<(String, Vec<String>)>,
    }

    fn text(words: &str) -> CString {
        CString::new(words.replace('\0', "")).unwrap_or_default()
    }

    impl Asking {
        pub(super) fn ask(&mut self, people: &[Person]) {
            let asking: Vec<&Person> = people
                .iter()
                .filter(|p| p.guest.as_ref().is_some_and(|g| g.asking))
                .collect();
            self.said.retain(|(id, _)| {
                let still = asking.iter().any(|p| p.id == *id);
                if !still {
                    let key = text(id);
                    // SAFETY: NUL-terminated and live through the call.
                    unsafe { pace_sign_unask(key.as_ptr()) };
                }
                still
            });
            for person in asking {
                if self.said.iter().any(|(id, _)| *id == person.id) {
                    continue;
                }
                let Some(guest) = &person.guest else { continue };
                let label = |i: usize| guest.choices.get(i).map(|(_, words)| text(words));
                let (key, header, body) = (text(&person.id), text(&guest.label), text(ASKING_TEXT));
                let (first, second) = (label(0), label(1));
                // SAFETY: every string is NUL-terminated and lives through
                // the call, which copies them; a null button is left off.
                let shown = unsafe {
                    pace_sign_ask(
                        key.as_ptr(),
                        header.as_ptr(),
                        body.as_ptr(),
                        first.as_ref().map_or(std::ptr::null(), |t| t.as_ptr()),
                        second.as_ref().map_or(std::ptr::null(), |t| t.as_ptr()),
                    )
                };
                if shown == 0 {
                    tracing::debug!("cannot say that a guest is asking");
                }
                let choices = guest.choices.iter().map(|(id, _)| id.clone()).collect();
                self.said.push((person.id.clone(), choices));
            }
        }

        /// The choices made on the alerts.
        pub(super) fn take_ends(&mut self) -> Vec<String> {
            let mut ends = Vec::new();
            let mut key = [0 as c_char; 512];
            let mut choice: c_int = -1;
            // SAFETY: the shim writes at most `key.len()` bytes, NUL
            // included, and one int.
            while unsafe { pace_sign_answered(key.as_mut_ptr(), key.len(), &mut choice) } != 0 {
                // SAFETY: NUL-terminated within the buffer by the shim.
                let id = unsafe { std::ffi::CStr::from_ptr(key.as_ptr()) }.to_string_lossy();
                if let Some((_, choices)) = self.said.iter().find(|(said, _)| *said == id)
                    && let Some(end) = usize::try_from(choice).ok().and_then(|i| choices.get(i))
                {
                    ends.push(end.clone());
                }
            }
            ends
        }
    }
}

/// The devices asking to be let in, each said by a notification of its
/// own (a toast, with the choices as buttons), which stays on the screen
/// until it is answered there or anywhere else.
///
/// A program that is not a Store app needs a name for its notifications:
/// it is registered for this user under `HKCU\Software\Classes\
/// AppUserModelId`, which is where Windows looks it up. When any step
/// fails the device is still said on the icon and in its menu.
#[cfg(windows)]
mod asking {
    use super::{ASKING_TEXT, Person, VIEWING_TEXT, What};
    use std::sync::{Arc, Mutex};
    use windows::{
        Data::Xml::Dom::XmlDocument,
        Foundation::TypedEventHandler,
        UI::Notifications::{
            ToastActivatedEventArgs, ToastNotification, ToastNotificationManager, ToastNotifier,
        },
        core::{HSTRING, IInspectable, Interface},
    };

    /// The name Windows files these notifications under.
    const APP_ID: &str = "PaceRemote.Host";

    #[derive(Default)]
    pub(super) struct Asking {
        notifier: Option<ToastNotifier>,
        /// False once making the notifier failed: not tried again.
        tried: bool,
        said: Vec<(String, Option<ToastNotification>)>,
        chosen: Arc<Mutex<Vec<String>>>,
    }

    /// Text as XML holds it.
    fn escaped(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }

    /// Names this program's notifications "Pace Remote", with its mark.
    fn register() -> anyhow::Result<()> {
        use windows::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
            RegCreateKeyExW, RegSetValueExW,
        };
        let mut values = vec![("DisplayName", "Pace Remote".to_owned())];
        // The mark beside the name: written where this user's programs
        // keep what they can make again.
        if let (Some(dir), Some(png)) = (dirs::cache_dir(), pace_brand::tray::png(48, false)) {
            let path = dir.join("pace-remote").join("notification-mark.png");
            let written = path
                .parent()
                .map(std::fs::create_dir_all)
                .transpose()
                .and_then(|_| std::fs::write(&path, png));
            if written.is_ok() {
                values.push(("IconUri", path.to_string_lossy().into_owned()));
            }
        }
        let key_path = HSTRING::from(format!("Software\\Classes\\AppUserModelId\\{APP_ID}"));
        let mut key = HKEY::default();
        // SAFETY: the key is this user's, opened here and closed below; the
        // strings live through each call.
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &key_path,
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
            .ok()?;
            for (name, value) in values {
                let wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
                let _ = RegSetValueExW(
                    key,
                    &HSTRING::from(name),
                    None,
                    REG_SZ,
                    Some(std::slice::from_raw_parts(
                        wide.as_ptr().cast::<u8>(),
                        wide.len() * 2,
                    )),
                );
            }
            let _ = RegCloseKey(key);
        }
        Ok(())
    }

    impl Asking {
        fn notifier(&mut self) -> Option<&ToastNotifier> {
            if !self.tried {
                self.tried = true;
                let made = register().and_then(|()| {
                    Ok(ToastNotificationManager::CreateToastNotifierWithId(
                        &HSTRING::from(APP_ID),
                    )?)
                });
                match made {
                    Ok(notifier) => self.notifier = Some(notifier),
                    Err(e) => tracing::debug!("cannot make Windows notifications: {e}"),
                }
            }
            self.notifier.as_ref()
        }

        fn toast(&mut self, person: &Person) -> anyhow::Result<ToastNotification> {
            // One of the owner's devices that opened the screen: said once
            // as it starts, with Disconnect, since Windows 11 may keep the
            // sign's own icon behind the overflow arrow.
            let viewing = [(person.id.clone(), "Disconnect".to_owned())];
            let (title, text, choices, scenario) = match &person.guest {
                Some(guest) => (
                    guest.label.clone(),
                    ASKING_TEXT,
                    guest.choices.as_slice(),
                    r#" scenario="reminder""#,
                ),
                None => (
                    format!("{} is viewing this computer", person.name),
                    VIEWING_TEXT,
                    viewing.as_slice(),
                    "",
                ),
            };
            let actions: String = choices
                .iter()
                .map(|(id, words)| {
                    format!(
                        r#"<action content="{}" arguments="{}" activationType="foreground"/>"#,
                        escaped(words),
                        escaped(id)
                    )
                })
                .collect();
            // A guest's reminder stays on the screen until it is answered:
            // nobody is let in by a notification that went away unseen.
            let xml = format!(
                r#"<toast{scenario} launch=""><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual><actions>{actions}</actions></toast>"#,
                escaped(&title),
                escaped(text)
            );
            let doc = XmlDocument::new()?;
            doc.LoadXml(&HSTRING::from(xml))?;
            let toast = ToastNotification::CreateToastNotification(&doc)?;
            let chosen = self.chosen.clone();
            let choices: Vec<String> = choices.iter().map(|(id, _)| id.clone()).collect();
            toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
                move |_, args| {
                    let picked = args
                        .as_ref()
                        .and_then(|args| args.cast::<ToastActivatedEventArgs>().ok())
                        .and_then(|args| args.Arguments().ok())
                        .map(|a| a.to_string_lossy());
                    // Only the buttons choose: a click on the rest does nothing.
                    if let Some(picked) = picked.filter(|p| choices.contains(p)) {
                        chosen
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(picked);
                    }
                    Ok(())
                },
            ))?;
            let notifier = self
                .notifier()
                .ok_or_else(|| anyhow::anyhow!("no notifier"))?;
            notifier.Show(&toast)?;
            Ok(toast)
        }

        pub(super) fn ask(&mut self, people: &[Person]) {
            // A guest asking in, and each of the owner's devices with the
            // screen open, which Windows 11 may otherwise not show.
            let asking: Vec<&Person> = people
                .iter()
                .filter(|p| match &p.guest {
                    Some(guest) => guest.asking,
                    None => p.what == What::Screen,
                })
                .collect();
            let notifier = self.notifier.clone();
            self.said.retain(|(id, toast)| {
                let still = asking.iter().any(|p| p.id == *id);
                if !still && let (Some(notifier), Some(toast)) = (&notifier, toast) {
                    let _ = notifier.Hide(toast);
                }
                still
            });
            for person in asking {
                if self.said.iter().any(|(id, _)| *id == person.id) {
                    continue;
                }
                let toast = match self.toast(person) {
                    Ok(toast) => Some(toast),
                    Err(e) => {
                        tracing::debug!("cannot say that a guest is asking: {e}");
                        None
                    }
                };
                self.said.push((person.id.clone(), toast));
            }
        }

        /// The choices made on the notifications.
        pub(super) fn take_ends(&mut self) -> Vec<String> {
            std::mem::take(&mut *self.chosen.lock().unwrap_or_else(|e| e.into_inner()))
        }
    }
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn pace_sign_app_start();
    fn pace_sign_app_pump(seconds: f64);
    fn pace_sign_keep(header: *const std::ffi::c_char, text: *const std::ffi::c_char);
}

/// A system notice that stays until the person answers it, or none.
#[cfg(target_os = "macos")]
fn keep_up(said: Option<&str>) {
    let header = std::ffi::CString::new(pace_sign::HEADING).unwrap_or_default();
    let text = said.and_then(|said| std::ffi::CString::new(said).ok());
    // SAFETY: both are NUL-terminated and live through the call, which
    // copies them; a null text takes the notice down.
    unsafe {
        pace_sign_keep(
            header.as_ptr(),
            text.as_ref().map_or(std::ptr::null(), |t| t.as_ptr()),
        );
    }
}

/// A message box of its own that stays until the person closes it, or
/// none. It waits on a thread, so the sign keeps running. It belongs on a
/// monitor they can see, and the main one is the screen just added, so it
/// is owned by a window on another monitor where there is one.
#[cfg(windows)]
fn keep_up(said: Option<&str>) {
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, RECT, TRUE, WPARAM},
            Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO},
            UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, FindWindowW, MB_ICONINFORMATION, MB_OK, MB_TOPMOST,
                MONITORINFOF_PRIMARY, MessageBoxW, PostMessageW, WM_CLOSE, WS_EX_TOOLWINDOW,
                WS_POPUP,
            },
        },
        core::{BOOL, HSTRING, PCWSTR, w},
    };
    /// Notes the middle of a monitor that is not the main one.
    unsafe extern "system" fn other(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        found: LPARAM,
    ) -> BOOL {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a local with its size set, and `found` is the
        // pointer `keep_up` passed, live for the enumeration.
        unsafe {
            if GetMonitorInfoW(monitor, &mut info).as_bool()
                && info.dwFlags & MONITORINFOF_PRIMARY == 0
            {
                let r = info.rcWork;
                *(found.0 as *mut Option<(i32, i32)>) =
                    Some(((r.left + r.right) / 2, (r.top + r.bottom) / 2));
            }
        }
        TRUE
    }
    let title = HSTRING::from(pace_sign::HEADING);
    // SAFETY: the strings live through the calls, and the window found
    // is only asked to close.
    unsafe {
        if let Ok(old) = FindWindowW(w!("#32770"), PCWSTR(title.as_ptr())) {
            let _ = PostMessageW(Some(old), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    let Some(said) = said else { return };
    let text = HSTRING::from(said);
    let _ = std::thread::Builder::new()
        .name("sign-kept".into())
        .spawn(move || {
            let mut at: Option<(i32, i32)> = None;
            // SAFETY: the callback writes only through the pointer to `at`,
            // which outlives the call; the window is this thread's, made
            // and destroyed here; both strings are owned by this closure.
            unsafe {
                let _ = EnumDisplayMonitors(
                    None,
                    None,
                    Some(other),
                    LPARAM(&mut at as *mut _ as isize),
                );
                let owner: Option<HWND> = at.and_then(|(x, y)| {
                    CreateWindowExW(
                        WS_EX_TOOLWINDOW,
                        w!("STATIC"),
                        None,
                        WS_POPUP,
                        x,
                        y,
                        1,
                        1,
                        None,
                        None,
                        None,
                        None,
                    )
                    .ok()
                });
                MessageBoxW(
                    owner,
                    PCWSTR(text.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    MB_OK | MB_ICONINFORMATION | MB_TOPMOST,
                );
                if let Some(owner) = owner {
                    let _ = DestroyWindow(owner);
                }
            }
        });
}

/// Runs the system's events for about `wait`.
#[cfg(target_os = "macos")]
fn pump_events(wait: Duration) {
    // SAFETY: plain value argument; called on the main thread only.
    unsafe { pace_sign_app_pump(wait.as_secs_f64()) };
}

#[cfg(windows)]
fn pump_events(wait: Duration) {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
        TranslateMessage,
    };
    // SAFETY: `message` is a local the calls fill in, and this thread's
    // own queue is the only one read.
    unsafe {
        let _ = MsgWaitForMultipleObjects(None, false, wait.as_millis() as u32, QS_ALLINPUT);
        let mut message = MSG::default();
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

#[cfg(target_os = "linux")]
fn pump_events(wait: Duration) {
    // The tray's D-Bus service runs on a thread of its own.
    std::thread::sleep(wait);
}

#[cfg(target_os = "linux")]
use linux::Ui;

#[cfg(target_os = "linux")]
mod linux {
    use super::{Person, Surface, Tray};
    use pace_sign::{END_PREFIX, EVERYONE_ITEM, HEADING, disconnect_item};
    use std::{
        collections::HashMap,
        sync::mpsc,
        time::{Duration, Instant},
    };
    use zbus::{MatchRule, blocking::Connection, message::Type, zvariant::Value};

    const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
    const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
    const WATCHER: &str = "org.kde.StatusNotifierWatcher";

    /// How often the sign looks again at what the desktop offers: a panel
    /// may start, restart or go away while it runs.
    const LOOK_AGAIN: Duration = Duration::from_secs(3);

    /// Most buttons a notification is given: GNOME shows three.
    const MOST_ACTIONS: usize = 3;

    pub(super) struct Ui {
        bus: Connection,
        tray: Tray,
        note: Note,
        /// The dialog keeping something up, and what it says.
        dialog: Option<std::process::Child>,
        kept_said: Option<String>,
        surface: Surface,
        looked: Option<Instant>,
    }

    impl Ui {
        pub(super) fn new() -> anyhow::Result<Self> {
            let bus = Connection::session()
                .map_err(|e| anyhow::anyhow!("this session has no D-Bus to show a sign on: {e}"))?;
            let note = Note::new(&bus);
            let mut ui = Self {
                bus,
                tray: Tray::default(),
                note,
                dialog: None,
                kept_said: None,
                surface: Surface::Nowhere,
                looked: None,
            };
            ui.surface = ui.look();
            Ok(ui)
        }

        fn has_owner(&self, name: &str) -> bool {
            self.bus
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "NameHasOwner",
                    &(name,),
                )
                .and_then(|reply| reply.body().deserialize::<bool>())
                .unwrap_or(false)
        }

        /// Whether a panel is hosting status items: a watcher alone can
        /// be running with no panel to draw them.
        fn tray_hosted(&self) -> bool {
            if !self.has_owner(WATCHER) {
                return false;
            }
            self.bus
                .call_method(
                    Some(WATCHER),
                    "/StatusNotifierWatcher",
                    Some("org.freedesktop.DBus.Properties"),
                    "Get",
                    &(WATCHER, "IsStatusNotifierHostRegistered"),
                )
                .ok()
                .and_then(|reply| {
                    let value: zbus::zvariant::OwnedValue = reply.body().deserialize().ok()?;
                    bool::try_from(&*value).ok()
                })
                .unwrap_or(false)
        }

        fn notifications_offered(&self) -> bool {
            if self.has_owner(NOTIFICATIONS) {
                return true;
            }
            self.bus
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "ListActivatableNames",
                    &(),
                )
                .and_then(|reply| reply.body().deserialize::<Vec<String>>())
                .is_ok_and(|names| names.iter().any(|name| name == NOTIFICATIONS))
        }

        fn look(&self) -> Surface {
            if self.tray_hosted() {
                Surface::Tray
            } else if self.notifications_offered() {
                Surface::Notification
            } else {
                Surface::Nowhere
            }
        }

        pub(super) fn show(&mut self, people: &[Person]) {
            if self.surface == Surface::Tray
                && let Err(e) = self.tray.show(people)
            {
                tracing::warn!("cannot show the tray icon: {e}");
                let _ = self.tray.show(&[]);
                self.surface = if self.notifications_offered() {
                    Surface::Notification
                } else {
                    Surface::Nowhere
                };
            }
            if self.surface == Surface::Notification {
                self.note.show(&self.bus, people);
            }
        }

        pub(super) fn tick(&mut self, people: &[Person]) {
            self.note.read(&self.bus, people);
            if self.looked.is_some_and(|at| at.elapsed() < LOOK_AGAIN) {
                return;
            }
            self.looked = Some(Instant::now());
            let now = self.look();
            if now != self.surface {
                match self.surface {
                    Surface::Tray => {
                        let _ = self.tray.show(&[]);
                    }
                    Surface::Notification => self.note.show(&self.bus, &[]),
                    Surface::Nowhere | Surface::App => {}
                }
                self.surface = now;
                self.show(people);
            }
        }

        /// Says each device asking to be let in with a notification of
        /// its own, Let In and Turn Away on it, and takes it back once
        /// the device is answered. Where the notification is the whole
        /// sign, that one already says it.
        pub(super) fn ask(&mut self, people: &[Person]) {
            if self.surface == Surface::Notification {
                return;
            }
            self.note.ask(&self.bus, people);
        }

        /// Keeps `said` up until the person puts it away. A desktop puts
        /// its notifications on the main screen, which is the very screen
        /// they cannot see now, so this is a dialog of its own, which opens
        /// where they are working. A notification only where there is no
        /// dialog program.
        pub(super) fn keep(&mut self, said: Option<&str>) {
            if let Some(child) = &mut self.dialog
                && matches!(child.try_wait(), Ok(Some(_)))
            {
                self.dialog = None;
            }
            if self.kept_said.as_deref() == said {
                return;
            }
            self.kept_said = said.map(str::to_owned);
            if let Some(mut child) = self.dialog.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            self.dialog = said.and_then(open_dialog);
            let by_note =
                said.filter(|_| self.dialog.is_none() && self.surface != Surface::Notification);
            self.note.keep(&self.bus, by_note);
        }

        pub(super) fn take_ends(&mut self) -> Vec<String> {
            let mut ends = Tray::take_ends();
            ends.append(&mut self.note.ends);
            ends
        }

        pub(super) fn surface(&self) -> Surface {
            self.surface
        }
    }

    enum Heard {
        Action(u32, String),
        Closed(u32, u32),
    }

    /// The notification, for a desktop with no tray. It stays until it is
    /// dismissed; a dismissed one comes back when who is connected changes.
    struct Note {
        id: u32,
        shown: Vec<Person>,
        heard: mpsc::Receiver<Heard>,
        ends: Vec<String>,
        /// The devices asking to be let in that were said, each with its
        /// notification's number (0 once the person put it away).
        asking: Vec<(String, u32)>,
        /// What is kept up apart from the sign, with its notification's
        /// number (0 once the person put it away).
        kept: Option<(String, u32)>,
    }

    impl Note {
        fn new(bus: &Connection) -> Self {
            let (to, heard) = mpsc::channel();
            let bus = bus.clone();
            let _ = std::thread::Builder::new()
                .name("sign-notes".into())
                .spawn(move || listen(&bus, &to));
            Self {
                id: 0,
                shown: Vec::new(),
                heard,
                ends: Vec::new(),
                asking: Vec::new(),
                kept: None,
            }
        }

        /// One notification that stays until it is put away.
        fn keep(&mut self, bus: &Connection, said: Option<&str>) {
            if self.kept.as_ref().map(|(words, _)| words.as_str()) == said {
                return;
            }
            let was = self.kept.take().map_or(0, |(_, id)| id);
            let Some(said) = said else {
                if was != 0 {
                    let _ = bus.call_method(
                        Some(NOTIFICATIONS),
                        NOTIFICATIONS_PATH,
                        Some(NOTIFICATIONS),
                        "CloseNotification",
                        &(was,),
                    );
                }
                return;
            };
            let hints: HashMap<&str, Value<'_>> = HashMap::from([
                ("urgency", Value::U8(2)),
                ("resident", Value::Bool(false)),
                ("desktop-entry", Value::Str("pace-remote".into())),
            ]);
            let no_actions: Vec<String> = Vec::new();
            let id = bus
                .call_method(
                    Some(NOTIFICATIONS),
                    NOTIFICATIONS_PATH,
                    Some(NOTIFICATIONS),
                    "Notify",
                    &(
                        "Pace Remote",
                        was,
                        "pace-remote",
                        HEADING,
                        escaped(said).as_str(),
                        &no_actions,
                        &hints,
                        0i32,
                    ),
                )
                .and_then(|reply| reply.body().deserialize::<u32>())
                .unwrap_or(0);
            self.kept = Some((said.to_owned(), id));
        }

        /// One notification for each device asking, until it is answered.
        fn ask(&mut self, bus: &Connection, people: &[Person]) {
            let asking: Vec<&Person> = people
                .iter()
                .filter(|person| person.guest.as_ref().is_some_and(|guest| guest.asking))
                .collect();
            // Answered, or gone: its notification goes too.
            self.asking.retain(|(id, note)| {
                let still = asking.iter().any(|person| person.id == *id);
                if !still && *note != 0 {
                    let _ = bus.call_method(
                        Some(NOTIFICATIONS),
                        NOTIFICATIONS_PATH,
                        Some(NOTIFICATIONS),
                        "CloseNotification",
                        &(*note,),
                    );
                }
                still
            });
            for person in asking {
                if self.asking.iter().any(|(id, _)| *id == person.id) {
                    continue;
                }
                let Some(guest) = &person.guest else { continue };
                let actions: Vec<String> = guest
                    .choices
                    .iter()
                    .flat_map(|(id, label)| [format!("{END_PREFIX}{id}"), label.clone()])
                    .collect();
                let hints: HashMap<&str, Value<'_>> = HashMap::from([
                    // Stays until answered: nobody is let in by a
                    // notification that went away.
                    ("urgency", Value::U8(2)),
                    ("resident", Value::Bool(false)),
                    ("desktop-entry", Value::Str("pace-remote".into())),
                ]);
                let asked = bus
                    .call_method(
                        Some(NOTIFICATIONS),
                        NOTIFICATIONS_PATH,
                        Some(NOTIFICATIONS),
                        "Notify",
                        &(
                            "Pace Remote",
                            0u32,
                            "pace-remote",
                            escaped(&guest.label).as_str(),
                            super::ASKING_TEXT,
                            &actions,
                            &hints,
                            0i32,
                        ),
                    )
                    .and_then(|reply| reply.body().deserialize::<u32>());
                match asked {
                    Ok(note) => self.asking.push((person.id.clone(), note)),
                    Err(e) => {
                        tracing::debug!("cannot say that a guest is asking: {e}");
                        self.asking.push((person.id.clone(), 0));
                    }
                }
            }
        }

        fn read(&mut self, bus: &Connection, people: &[Person]) {
            while let Ok(heard) = self.heard.try_recv() {
                match heard {
                    Heard::Action(id, action)
                        if id == self.id
                            || (id != 0 && self.asking.iter().any(|(_, note)| *note == id)) =>
                    {
                        if let Some(end) = action.strip_prefix(END_PREFIX) {
                            self.ends.push(end.to_owned());
                        }
                    }
                    Heard::Closed(id, _)
                        if id != 0 && self.kept.as_ref().is_some_and(|(_, kept)| *kept == id) =>
                    {
                        if let Some((_, kept)) = &mut self.kept {
                            *kept = 0;
                        }
                    }
                    // Put away by the person: not said again for the same
                    // device, whose line stays in the sign's menu.
                    Heard::Closed(id, _)
                        if id != 0 && self.asking.iter().any(|(_, note)| *note == id) =>
                    {
                        for (_, note) in &mut self.asking {
                            if *note == id {
                                *note = 0;
                            }
                        }
                    }
                    // 2 is the person dismissing it, and it stays gone
                    // until who is connected changes. Any other close,
                    // while someone is still connected, shows it again.
                    Heard::Closed(id, reason) if id == self.id => {
                        self.id = 0;
                        if reason != 2 && !people.is_empty() {
                            self.shown.clear();
                            self.show(bus, people);
                        }
                    }
                    _ => {}
                }
            }
        }

        fn show(&mut self, bus: &Connection, people: &[Person]) {
            if people.is_empty() {
                if self.id != 0 {
                    let _ = bus.call_method(
                        Some(NOTIFICATIONS),
                        NOTIFICATIONS_PATH,
                        Some(NOTIFICATIONS),
                        "CloseNotification",
                        &(self.id,),
                    );
                }
                self.id = 0;
                self.shown.clear();
                return;
            }
            if self.shown == people {
                return;
            }
            // Device names reach a server that may read markup.
            let body = people
                .iter()
                .map(|person| escaped(&person.said()))
                .collect::<Vec<_>>()
                .join("\n");
            let mut actions: Vec<String> = Vec::new();
            // A guest's own choices come first: someone asking to be let
            // in is what a person has to answer.
            let choices: Vec<&(String, String)> = people
                .iter()
                .filter_map(|person| person.guest.as_ref())
                .flat_map(|guest| &guest.choices)
                .collect();
            if !choices.is_empty() && choices.len() <= MOST_ACTIONS {
                for (id, label) in choices {
                    actions.push(format!("{END_PREFIX}{id}"));
                    actions.push(label.clone());
                }
            } else if people.len() <= MOST_ACTIONS {
                for person in people {
                    actions.push(format!("{END_PREFIX}{}", person.id));
                    actions.push(disconnect_item(&person.ends(people)));
                }
            } else {
                actions.push(format!("{END_PREFIX}{}", pace_sign::EVERYONE));
                actions.push(EVERYONE_ITEM.to_owned());
            }
            let mut hints: HashMap<&str, Value<'_>> = HashMap::from([
                // What took the panel from them stays until put away.
                (
                    "urgency",
                    Value::U8(if people.iter().any(|p| p.lasting) {
                        2
                    } else {
                        1
                    }),
                ),
                ("resident", Value::Bool(true)),
                ("category", Value::Str("network.connected".into())),
                ("desktop-entry", Value::Str("pace-remote".into())),
            ]);
            // The lit p itself, whether or not the app's icon is installed
            // where the notification service looks for it.
            if let Some(picture) = pace_sign::mark::tile(48, true) {
                let (w, h) = (picture.width as i32, picture.height as i32);
                hints.insert(
                    "image-data",
                    Value::from((w, h, w * 4, true, 8i32, 4i32, picture.rgba)),
                );
            }
            let asked = bus
                .call_method(
                    Some(NOTIFICATIONS),
                    NOTIFICATIONS_PATH,
                    Some(NOTIFICATIONS),
                    "Notify",
                    &(
                        "Pace Remote",
                        self.id,
                        "pace-remote",
                        HEADING,
                        body.as_str(),
                        &actions,
                        &hints,
                        0i32,
                    ),
                )
                .and_then(|reply| reply.body().deserialize::<u32>());
            match asked {
                Ok(id) => {
                    self.id = id;
                    self.shown = people.to_vec();
                }
                Err(e) => tracing::warn!("cannot show the connected notification: {e}"),
            }
        }
    }

    /// A dialog that stays until it is closed, from the desktop's own
    /// program for it. A stand-in machine opens one only when told to, as
    /// its environment could still reach the live desktop.
    fn open_dialog(said: &str) -> Option<std::process::Child> {
        if pace_network::standin::only() && std::env::var_os("PACE_SIGN_DIALOG").is_none() {
            return None;
        }
        let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("KDE"));
        let kdialog = ("kdialog", vec!["--title", HEADING, "--msgbox", said]);
        let zenity = (
            "zenity",
            vec!["--info", "--no-markup", "--title", HEADING, "--text", said],
        );
        let tries = if kde {
            [kdialog, zenity]
        } else {
            [zenity, kdialog]
        };
        tries.into_iter().find_map(|(program, args)| {
            std::process::Command::new(program)
                .args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .ok()
        })
    }

    fn escaped(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    /// Hears the notification service's buttons and closes.
    fn listen(bus: &Connection, to: &mpsc::Sender<Heard>) -> zbus::Result<()> {
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(NOTIFICATIONS)?
            .path(NOTIFICATIONS_PATH)?
            .build();
        let messages = zbus::blocking::MessageIterator::for_match_rule(rule, bus, Some(32))?;
        for message in messages {
            let message = message?;
            let header = message.header();
            let heard = match header.member().map(|member| member.as_str()) {
                Some("ActionInvoked") => message
                    .body()
                    .deserialize::<(u32, String)>()
                    .ok()
                    .map(|(id, action)| Heard::Action(id, action)),
                Some("NotificationClosed") => message
                    .body()
                    .deserialize::<(u32, u32)>()
                    .ok()
                    .map(|(id, reason)| Heard::Closed(id, reason)),
                _ => None,
            };
            if let Some(heard) = heard
                && to.send(heard).is_err()
            {
                break;
            }
        }
        Ok(())
    }
}
