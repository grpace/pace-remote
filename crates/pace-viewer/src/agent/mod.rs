//! Computer use for AI agents: the screens of the fleet's computers seen
//! and driven from this device, as `pace look`, `click`, `move`, `drag`,
//! `scroll`, `type` and `key`, and as an MCP server (`pace mcp`, [`mcp`]).
//!
//! An agent is a program on one of the person's own devices, and uses
//! that device's access: it opens a computer with this device's key, as
//! the viewer does, so the computer admits it by the fleet's roster, writes
//! it in its audit log and shows it in its connected sign under this
//! device's name. Nothing here is agent-specific on the computer's side.
//!
//! Coordinates are a screenshot's pixels. A screenshot is sent at the size
//! a model reads without resizing it ([`shot::fit`]), so the point a model
//! names is a point of the picture it was given; each maps back to the
//! computer's pixel under it, through the monitor shown, as the viewer's
//! pointer does.

mod computer;
mod keys;
pub mod mcp;
mod shot;

use anyhow::{Context, bail};
use computer::{Act, Computer, Opening};
use pace_client::MouseButton;
use pace_network::fleet::Member;
use std::{
    collections::HashMap,
    io::Write as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

pub use shot::Format;

/// Where this device keeps its keys and fleet, and how screenshots are
/// sized: what every word here starts from.
#[derive(clap::Args, Clone, Debug)]
pub struct Common {
    /// Screenshots up to 2576 pixels a side instead of 1568: for a model
    /// that reads pictures that large without shrinking them (Claude Opus
    /// 4.7 and later). Small text then needs no closer look.
    #[arg(long)]
    pub large_pictures: bool,
    /// Connect even if the address is neither on a tailnet nor this
    /// machine.
    #[arg(long, hide = true)]
    pub allow_any_address: bool,
}

/// The computers of this device's fleet, and those open now.
pub struct Agent {
    paths: pace_cli::Paths,
    viewer_dir: PathBuf,
    common: Common,
    open: Mutex<HashMap<String, Arc<Computer>>>,
    /// The agent's name, as each computer shows it on its screen.
    name: Mutex<String>,
}

/// One of the fleet's computers, as the roster has it.
struct Named {
    name: String,
    address: String,
}

impl Agent {
    /// This device's places: its viewer folder (`--data-dir`), whose
    /// parent holds its fleet, or this user's own.
    pub fn new(viewer_dir: Option<PathBuf>, common: Common) -> anyhow::Result<Self> {
        let top = viewer_dir
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        let paths = pace_cli::Paths::new(top)?;
        let viewer_dir = match viewer_dir {
            Some(dir) => dir,
            None => paths
                .viewer_key
                .parent()
                .context("no viewer folder")?
                .to_path_buf(),
        };
        Ok(Self {
            paths,
            viewer_dir,
            common,
            open: Mutex::new(HashMap::new()),
            name: Mutex::new(name_from_env()),
        })
    }

    /// The agent's name from its MCP client's `clientInfo`, for sessions
    /// opened from now on.
    pub fn named_by(&self, info: &serde_json::Value) {
        if let Some(name) = client_name(info) {
            *self.name.lock().unwrap_or_else(PoisonError::into_inner) = name;
        }
    }

    fn limits(&self) -> shot::Limits {
        if self.common.large_pictures {
            shot::LARGE
        } else {
            shot::STANDARD
        }
    }

    fn fleet(&self) -> anyhow::Result<pace_network::fleet::Fleet> {
        let mut fleet = self.paths.fleet.load()?.context(
            "this device is in no fleet: create one (`pace create`) or join one (`pace join`)",
        )?;
        pace_cli::with_set_addresses(&self.paths, &mut fleet);
        Ok(fleet)
    }

    /// The fleet's computers this device can open, by name.
    fn computers(fleet: &pace_network::fleet::Fleet) -> Vec<&Member> {
        let mut all: Vec<&Member> = fleet
            .roster
            .members
            .iter()
            .filter(|m| m.host.is_some_and(|k| !fleet.roster.is_removed(&k)))
            .collect();
        all.sort_by_key(|m| m.name.to_ascii_lowercase());
        all
    }

    fn named(&self, asked: &str) -> anyhow::Result<Named> {
        let fleet = self.fleet()?;
        let names = || {
            Self::computers(&fleet)
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let Some(member) = fleet.roster.member(asked.trim()) else {
            bail!(
                "no computer called {asked:?} is in this device's fleet. Its computers: {}",
                names()
            );
        };
        if member.host.is_none_or(|k| fleet.roster.is_removed(&k)) {
            bail!(
                "{} is in the fleet as a device that opens computers, not one that is opened. \
                 Its computers: {}",
                member.name,
                names()
            );
        }
        let address = member.address.clone().with_context(|| {
            format!(
                "the fleet's list has no address for {}: share it again there (`pace share on`)",
                member.name
            )
        })?;
        Ok(Named {
            name: member.name.clone(),
            address,
        })
    }

    /// The computer called `name`, open: the session kept from an earlier
    /// call while it lasts, else a new one. `wake` wakes it first, unless a
    /// session has it already.
    fn computer(&self, name: &str, wake: bool, hidden: bool) -> anyhow::Result<Arc<Computer>> {
        self.paths.may_open_others()?;
        let named = self.named(name)?;
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(c) = open.get(&named.name) {
            if !c.ended() && (!wake || c.connected()) {
                return Ok(c.clone());
            }
            if let Some(gone) = open.remove(&named.name) {
                std::thread::spawn(move || gone.close());
            }
        }
        let c = Arc::new(Computer::open(Opening {
            name: named.name.clone(),
            address: named.address,
            paths: self.paths.clone(),
            viewer_dir: self.viewer_dir.clone(),
            limits: self.limits(),
            wake,
            any_address: self.common.allow_any_address,
            hidden,
            agent: self
                .name
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        })?);
        open.insert(named.name, c.clone());
        Ok(c)
    }

    /// Hides each open computer's stream once nothing asked for a moment,
    /// and closes those left alone for `idle`.
    pub fn tidy(&self, idle: Duration) {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let done: Vec<String> = open
            .iter()
            .filter(|(_, c)| c.tidy(idle) || c.ended())
            .map(|(name, _)| name.clone())
            .collect();
        for name in done {
            if let Some(c) = open.remove(&name) {
                tracing::info!("closing {name}: unused for {} s", idle.as_secs());
                std::thread::spawn(move || c.close());
            }
        }
    }

    /// Closes every computer open, and waits for them.
    pub fn close_all(&self) {
        let all: Vec<_> = self
            .open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, c)| c)
            .collect();
        let closing: Vec<_> = all
            .into_iter()
            .map(|c| std::thread::spawn(move || c.close()))
            .collect();
        for c in closing {
            let _ = c.join();
        }
    }

    /// The open computer `name`, if it is.
    fn open_now(&self, name: &str) -> Option<Arc<Computer>> {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .filter(|c| !c.ended())
            .cloned()
    }

    /// Every computer of the fleet: whether it answers, and its monitors
    /// where it is open here.
    pub fn list(&self) -> anyhow::Result<Vec<Listed>> {
        let fleet = self.fleet()?;
        let own_host = self.paths.host_fingerprint().ok().flatten();
        // This device's own name: its session is no other device's.
        let me = pace_network::Identity::fingerprint_at(&self.paths.viewer_key)
            .and_then(|k| fleet.roster.member_holding(&k))
            .map(|m| m.name.clone());
        let members: Vec<Member> = Self::computers(&fleet).into_iter().cloned().collect();
        // Asked all at once: one that is off takes five seconds.
        let checks: Vec<_> = members
            .iter()
            .map(|m| {
                let (paths, address) = (self.paths.clone(), m.address.clone());
                std::thread::spawn(move || {
                    address.map(|a| pace_client::native::answers(&paths, &a))
                })
            })
            .collect();
        let mut out = Vec::new();
        for (m, check) in members.iter().zip(checks) {
            // A check that broke is no answer.
            let reach = match check.join().unwrap_or(Some(pace_client::Reach::Offline)) {
                Some(pace_client::Reach::Ready { open_on, guests }) => {
                    Some(pace_client::Reach::Ready {
                        open_on: open_on
                            .into_iter()
                            .map(|n| match &me {
                                Some(me) if *me == n => "this device".to_owned(),
                                _ => n,
                            })
                            .collect(),
                        guests,
                    })
                }
                other => other,
            };
            let os = m
                .host
                .and_then(|k| pace_network::wake::known_for(&self.paths.fleet, &k))
                .map(|k| k.facts.os)
                .unwrap_or_default();
            let open = self.open_now(&m.name);
            out.push(Listed {
                name: m.name.clone(),
                label: (m.shown() != m.name).then(|| m.shown().to_owned()),
                os: open
                    .as_ref()
                    .map(|c| c.os())
                    .filter(|os| !os.is_empty())
                    .unwrap_or(os),
                here: own_host.is_some() && m.host == own_host,
                reach,
                monitors: open
                    .as_ref()
                    .filter(|c| c.connected())
                    .and_then(|c| c.monitors()),
            });
        }
        Ok(out)
    }
}

/// The agent's name where its environment says it: `PACE_AGENT_NAME`, or
/// the marks an agent's shell carries. Empty when nothing does: the
/// computer then says "An AI agent".
fn name_from_env() -> String {
    if let Ok(name) = std::env::var("PACE_AGENT_NAME") {
        return pace_protocol::text::shown_within(name.trim(), 48).into_owned();
    }
    let set = |var: &str| std::env::var_os(var).is_some_and(|v| !v.is_empty());
    if set("CLAUDECODE") {
        "Claude Code".to_owned()
    } else if set("GEMINI_CLI") {
        "Gemini CLI".to_owned()
    } else if set("CODEX_SANDBOX") || set("CODEX_MANAGED_BY_NPM") {
        "Codex".to_owned()
    } else {
        String::new()
    }
}

/// An MCP client's name for a person, from its `clientInfo`: its `title`
/// where it gives one, else its `name`, with the well-known ones spelled
/// as their makers do.
fn client_name(info: &serde_json::Value) -> Option<String> {
    let text = |key: &str| {
        info.get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let name = match (text("title"), text("name")) {
        (Some(title), _) => title.to_owned(),
        (None, Some(name)) => match name.to_ascii_lowercase().as_str() {
            "claude-code" | "claude code" => "Claude Code".to_owned(),
            "claude-ai" | "claude" => "Claude".to_owned(),
            n if n.starts_with("codex") => "Codex".to_owned(),
            n if n.starts_with("gemini-cli") => "Gemini CLI".to_owned(),
            n if n.starts_with("cursor") => "Cursor".to_owned(),
            n if n.starts_with("antigravity") => "Antigravity".to_owned(),
            "opencode" => "OpenCode".to_owned(),
            "t3code" | "t3-code" => "T3 Code".to_owned(),
            _ => name.to_owned(),
        },
        (None, None) => return None,
    };
    Some(pace_protocol::text::shown_within(&name, 48).into_owned())
}

/// One computer, as `computers` lists it.
pub struct Listed {
    pub name: String,
    pub label: Option<String>,
    pub os: String,
    /// It is this device.
    pub here: bool,
    pub reach: Option<pace_client::Reach>,
    pub monitors: Option<pace_protocol::monitor::Monitors>,
}

impl Listed {
    /// As `computer_list`'s structured result has it (its output schema in
    /// [`mcp`]).
    pub fn json(&self) -> serde_json::Value {
        use pace_client::Reach;
        use pace_protocol::monitor::{Shown, shown_name};
        let mut out = serde_json::json!({
            "name": self.name,
            "system": match self.os.as_str() {
                os @ ("linux" | "windows" | "macos") => os,
                _ => "unknown",
            },
            "isThisDevice": self.here,
        });
        if let Some(label) = &self.label {
            out["label"] = pace_protocol::text::shown_within(label, 64).into();
        }
        match &self.reach {
            Some(Reach::Ready { open_on, guests }) => {
                out["state"] = "answers".into();
                let mut on = open_on.clone();
                on.extend(guests.iter().map(|g| format!("guest {g}")));
                out["openOn"] = on.into();
            }
            Some(Reach::Offline) => out["state"] = "no_answer".into(),
            Some(Reach::Refused { why }) => {
                out["state"] = "refused".into();
                out["why"] = pace_protocol::text::shown_within(why, 300).into();
            }
            None => out["state"] = "no_address".into(),
        }
        if let Some(list) = &self.monitors {
            out["monitors"] = list
                .monitors
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    serde_json::json!({
                        "number": i + 1,
                        "name": shown_name(&m.name, i),
                        "width": m.width,
                        "height": m.height,
                        "main": m.primary,
                        "shown": list.shown == Shown::Monitor(m.id.clone()),
                    })
                })
                .collect();
            out["allShown"] = (list.shown == Shown::All).into();
        }
        out
    }

    /// One line for a model or a terminal.
    pub fn line(&self) -> String {
        use pace_client::Reach;
        let mut line = self.name.clone();
        if let Some(label) = &self.label {
            line.push_str(&format!(
                " (\"{}\")",
                pace_protocol::text::shown_within(label, 64)
            ));
        }
        let os = match self.os.as_str() {
            "linux" => "Linux",
            "windows" => "Windows",
            "macos" => "macOS",
            _ => "",
        };
        if !os.is_empty() {
            line.push_str(&format!(", {os}"));
        }
        if self.here {
            line.push_str(", this device");
        }
        line.push_str(&match &self.reach {
            Some(Reach::Ready { open_on, guests }) => {
                let mut on: Vec<String> = open_on.clone();
                on.extend(guests.iter().map(|g| format!("guest {g}")));
                if on.is_empty() {
                    ": answers".to_owned()
                } else {
                    format!(": answers, open on {}", on.join(", "))
                }
            }
            Some(Reach::Offline) => {
                ": no answer (off, asleep, or on no network this device shares with it)".to_owned()
            }
            Some(Reach::Refused { why }) => format!(
                ": answers but won't let this device in: {}",
                pace_protocol::text::shown_within(why, 300)
            ),
            None => ": the fleet's list has no address for it".to_owned(),
        });
        if let Some(list) = &self.monitors {
            line.push_str(&format!(". Monitors: {}", monitor_words(list)));
        }
        line
    }
}

/// A host's monitors in a line: "1 DELL U2720Q 3840×2160 (main, shown), 2
/// HP 1080×1920".
pub fn monitor_words(list: &pace_protocol::monitor::Monitors) -> String {
    use pace_protocol::monitor::{Shown, shown_name};
    let mut words: Vec<String> = list
        .monitors
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let notes: Vec<&str> = [
                m.primary.then_some("main"),
                (list.shown == Shown::Monitor(m.id.clone())).then_some("shown"),
            ]
            .into_iter()
            .flatten()
            .collect();
            format!(
                "{} {} {}×{}{}",
                i + 1,
                shown_name(&m.name, i),
                m.width,
                m.height,
                if notes.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", notes.join(", "))
                }
            )
        })
        .collect();
    if list.shown == Shown::All {
        words.push("all as one picture (shown)".to_owned());
    } else if list.all {
        words.push("or all as one picture".to_owned());
    }
    words.join(", ")
}

/// What a screenshot shows, in a line, before the picture.
fn look_line(c: &Computer, look: &computer::Look, zoomed: bool) -> String {
    let v = &look.view;
    let mut line = if zoomed {
        format!(
            "{}: a closer look, {} × {} pixels. x, y stay in the full screenshot's {} × {} \
             pixels.",
            c.name, look.width, look.height, v.width, v.height
        )
    } else {
        let shown = c.shown_words();
        format!(
            "{}{}: {} × {} pixels, {}. x, y are its pixels.",
            c.name,
            if shown == "its screen" {
                String::new()
            } else {
                format!(", {shown}")
            },
            v.width,
            v.height,
            if v.width == v.area.width {
                "the screen's own size".to_owned()
            } else {
                format!(
                    "of a {} × {} screen (one pixel here is {:.2} there)",
                    v.area.width,
                    v.area.height,
                    v.scale()
                )
            }
        )
    };
    if let Some((_, showing)) = c.showing() {
        line.push(' ');
        line.push_str(&showing);
    }
    if look.black {
        line.push(' ');
        line.push_str(&black_words(c));
    }
    if !look.settled {
        line.push_str(&format!(
            " The screen was still changing after {:.0} s.",
            look.waited.as_secs_f32()
        ));
    }
    line
}

/// What a wholly black screen may be, and what to do about it.
fn black_words(c: &Computer) -> String {
    let withheld = c.monitors().and_then(|list| list.withheld);
    match withheld {
        Some(why) => format!(
            "The picture is black: {}. Choose a monitor.",
            pace_protocol::text::shown_within(&why, 300)
        ),
        None => format!(
            "The whole picture is black: {name}'s monitor may be off or still waking, a screen \
             saver may be running, or a program may be showing black. Wait a few seconds and look \
             again; if it is still black, press Shift, which types nothing, and look once more. \
             After that someone has to look at {name} itself.",
            name = c.name
        ),
    }
}

/// The `pace` words for computer use, each one run.
#[derive(clap::Subcommand)]
pub enum Word {
    /// Save a picture of a computer's screen, sized for an AI model.
    ///
    /// Waits for the screen to settle. The picture's pixels are what
    /// `pace click` and the other words take. `--monitors` lists the
    /// computer's monitors instead.
    Look {
        /// The computer, as `pace status` names it.
        computer: String,
        /// Where to save it; `-` writes it to standard output. By default
        /// COMPUTER.png here.
        file: Option<PathBuf>,
        #[command(flatten)]
        at: On,
        /// List the computer's monitors and what it shows, and save
        /// nothing.
        #[arg(long)]
        monitors: bool,
        /// A closer look at part of the picture: X0,Y0,X1,Y1 in its pixels.
        #[arg(long, value_name = "X0,Y0,X1,Y1", value_parser = parse_region, allow_hyphen_values = true)]
        zoom: Option<[f64; 4]>,
        /// The picture's format.
        #[arg(long, value_enum, default_value = "png")]
        format: Format,
    },
    /// Click on a computer's screen, at X Y in `pace look`'s pixels.
    Click {
        /// The computer, as `pace status` names it.
        computer: String,
        /// Pixels from the left edge of `pace look`'s picture.
        x: f64,
        /// Pixels from its top edge.
        y: f64,
        /// Which mouse button.
        #[arg(long, value_enum, default_value = "left")]
        button: Button,
        /// Two clicks: a double click.
        #[arg(long, conflicts_with = "triple")]
        double: bool,
        /// Three clicks: a line or a paragraph.
        #[arg(long)]
        triple: bool,
        /// Keys held while clicking: shift, ctrl, alt, super, or several
        /// joined by +.
        #[arg(long, value_name = "KEYS")]
        hold: Option<String>,
        #[command(flatten)]
        at: On,
    },
    /// Move the pointer to X Y, in `pace look`'s pixels.
    Move {
        /// The computer, as `pace status` names it.
        computer: String,
        /// Pixels from the left edge of `pace look`'s picture.
        x: f64,
        /// Pixels from its top edge.
        y: f64,
        #[command(flatten)]
        at: On,
    },
    /// Press at X Y, drag to TO_X TO_Y and let go.
    Drag {
        /// The computer, as `pace status` names it.
        computer: String,
        /// Pixels from the left edge of `pace look`'s picture.
        x: f64,
        /// Pixels from its top edge.
        y: f64,
        /// Where to let go, across.
        to_x: f64,
        /// Where to let go, down.
        to_y: f64,
        /// Which mouse button.
        #[arg(long, value_enum, default_value = "left")]
        button: Button,
        #[command(flatten)]
        at: On,
    },
    /// Scroll at X Y: up, down, left or right, by AMOUNT notches (3 by
    /// default).
    Scroll {
        /// The computer, as `pace status` names it.
        computer: String,
        /// Pixels from the left edge of `pace look`'s picture.
        x: f64,
        /// Pixels from its top edge.
        y: f64,
        /// up, down, left or right.
        #[arg(value_enum)]
        direction: Direction,
        /// Wheel notches.
        #[arg(default_value_t = 3)]
        amount: u32,
        #[command(flatten)]
        at: On,
    },
    /// Type text where the computer's keyboard focus is. A new line
    /// presses Return.
    Type {
        /// The computer, as `pace status` names it.
        computer: String,
        /// What to type.
        text: String,
        #[command(flatten)]
        at: On,
    },
    /// Press keys: Return, ctrl+l, cmd+space, alt+F4. Several, separated by
    /// spaces, are pressed one after another.
    Key {
        /// The computer, as `pace status` names it.
        computer: String,
        /// Each a key or a combination joined by +.
        #[arg(required = true, allow_hyphen_values = true)]
        keys: Vec<String>,
        /// Press them this many times.
        #[arg(long, default_value_t = 1)]
        repeat: u32,
        #[command(flatten)]
        at: On,
    },
}

impl Word {
    fn on(&self) -> &On {
        match self {
            Word::Look { at, .. }
            | Word::Click { at, .. }
            | Word::Move { at, .. }
            | Word::Drag { at, .. }
            | Word::Scroll { at, .. }
            | Word::Type { at, .. }
            | Word::Key { at, .. } => at,
        }
    }
}

/// Which monitor a word acts on, and how pictures are sized.
#[derive(clap::Args, Clone, Debug)]
pub struct On {
    /// Show this monitor from now on first: its name or number from
    /// `pace look COMPUTER --monitors`, `main`, or `all` for every monitor
    /// as one picture.
    #[arg(long)]
    pub monitor: Option<String>,
    #[command(flatten)]
    pub common: Common,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum Button {
    Left,
    Right,
    Middle,
}

impl Button {
    fn mouse(self) -> MouseButton {
        match self {
            Button::Left => MouseButton::Left,
            Button::Right => MouseButton::Right,
            Button::Middle => MouseButton::Middle,
        }
    }

    fn named(name: Option<&str>) -> Result<MouseButton, String> {
        match name.unwrap_or("left") {
            "left" => Ok(MouseButton::Left),
            "right" => Ok(MouseButton::Right),
            "middle" => Ok(MouseButton::Middle),
            other => Err(format!("no button called {other:?}: left, right or middle")),
        }
    }
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    /// Notches across and down.
    fn notches(self, amount: i32) -> (i32, i32) {
        match self {
            Direction::Up => (0, -amount),
            Direction::Down => (0, amount),
            Direction::Left => (-amount, 0),
            Direction::Right => (amount, 0),
        }
    }

    fn named(name: &str) -> Result<Self, String> {
        Ok(match name {
            "up" => Direction::Up,
            "down" => Direction::Down,
            "left" => Direction::Left,
            "right" => Direction::Right,
            other => return Err(format!("no direction {other:?}: up, down, left or right")),
        })
    }
}

fn parse_region(text: &str) -> Result<[f64; 4], String> {
    let parts: Vec<f64> = text
        .split(',')
        .map(|p| p.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .map_err(|_| "expected X0,Y0,X1,Y1 in pixels, such as 100,200,500,400".to_owned())?;
    <[f64; 4]>::try_from(parts).map_err(|_| "expected four numbers: X0,Y0,X1,Y1".to_owned())
}

/// Held keys by name: `ctrl+shift`.
fn held(keys: Option<&str>) -> anyhow::Result<Vec<u16>> {
    let Some(keys) = keys.filter(|k| !k.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    keys.split('+')
        .map(|k| {
            keys::modifier(k.trim()).with_context(|| {
                format!("{k:?} isn't a key to hold: shift, ctrl, alt (option) or super (cmd)")
            })
        })
        .collect()
}

/// Runs one word, then closes the session.
pub fn run(word: Word, viewer_dir: Option<PathBuf>) -> anyhow::Result<()> {
    let agent = Agent::new(viewer_dir, word.on().common.clone())?;
    let result = run_on(&agent, word);
    agent.close_all();
    result
}

fn run_on(agent: &Agent, word: Word) -> anyhow::Result<()> {
    let wake = |name: &str| format!("To wake it: pace wake {name}");
    // Opens the computer, waits for it, and shows the monitor asked for.
    let open = |name: &str, on: Option<&On>, hidden: bool| -> anyhow::Result<Arc<Computer>> {
        let c = agent.computer(name, false, hidden)?;
        c.ready(&wake(&c.name), &mut |_| {})?;
        if let Some(monitor) = on.and_then(|o| o.monitor.as_deref()) {
            c.choose(monitor)?;
        }
        Ok(c)
    };
    let act = |name: &str, on: Option<&On>, act: Act| -> anyhow::Result<()> {
        let c = open(name, on, true)?;
        c.act(&act)?;
        // Long enough for the input to be taken before the session ends,
        // and for text to be typed: the host types it at a pace, and the
        // next command's session must not click or type in the middle.
        let typing = match &act {
            Act::Type(text) => {
                pace_protocol::input::TEXT_TIME_PER_CHAR * text.chars().count() as u32
            }
            _ => Duration::ZERO,
        };
        std::thread::sleep(Duration::from_millis(150) + typing);
        Ok(())
    };
    match word {
        Word::Look {
            computer,
            file,
            at,
            monitors,
            zoom,
            format,
        } => {
            let c = open(&computer, Some(&at), monitors)?;
            if monitors {
                let list = c
                    .monitors()
                    .with_context(|| format!("{} hasn't said what monitors it has", c.name))?;
                println!("{}: {}", c.name, monitor_words(&list));
                return Ok(());
            }
            let look = c.look(zoom, format)?;
            let line = look_line(&c, &look, zoom.is_some());
            match file.as_deref() {
                Some(p) if p == Path::new("-") => {
                    std::io::stdout().write_all(&look.encoded.bytes)?;
                    std::io::stdout().flush()?;
                    eprintln!("{line}");
                }
                path => {
                    let path = path.map(Path::to_path_buf).unwrap_or_else(|| {
                        PathBuf::from(format!(
                            "{}.{}",
                            c.name,
                            if format == Format::Jpeg { "jpg" } else { "png" }
                        ))
                    });
                    std::fs::write(&path, &look.encoded.bytes)
                        .with_context(|| format!("couldn't write {}", path.display()))?;
                    println!("{}: {line}", path.display());
                }
            }
            Ok(())
        }
        Word::Click {
            computer,
            x,
            y,
            button,
            double,
            triple,
            hold,
            at,
        } => act(
            &computer,
            Some(&at),
            Act::Click {
                x,
                y,
                button: button.mouse(),
                clicks: if triple {
                    3
                } else if double {
                    2
                } else {
                    1
                },
                held: held(hold.as_deref())?,
            },
        ),
        Word::Move { computer, x, y, at } => act(&computer, Some(&at), Act::Move { x, y }),
        Word::Drag {
            computer,
            x,
            y,
            to_x,
            to_y,
            button,
            at,
        } => act(
            &computer,
            Some(&at),
            Act::Drag {
                from: (x, y),
                to: (to_x, to_y),
                button: button.mouse(),
                held: Vec::new(),
            },
        ),
        Word::Scroll {
            computer,
            x,
            y,
            direction,
            amount,
            at,
        } => {
            let (across, down) = direction.notches(amount.min(100) as i32);
            act(
                &computer,
                Some(&at),
                Act::Scroll {
                    at: Some((x, y)),
                    across,
                    down,
                    held: Vec::new(),
                },
            )
        }
        Word::Type { computer, text, at } => act(&computer, Some(&at), Act::Type(text)),
        Word::Key {
            computer,
            keys,
            repeat,
            at,
        } => {
            let chords = keys::chords(&keys.join(" ")).map_err(|e| anyhow::anyhow!("{e}"))?;
            act(
                &computer,
                Some(&at),
                Act::Keys {
                    chords,
                    repeat: repeat.clamp(1, 100),
                },
            )
        }
    }
}
