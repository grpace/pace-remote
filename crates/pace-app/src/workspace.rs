//! What is open: a computer's screen, a terminal on one, a computer's
//! files, each a tab. The strip in the title row shows those of the
//! computer in front; going to another (the sidebar, the palette) brings
//! back the tab last in front there (`App::show_computer`), and next and
//! previous tab go through every computer's. A tab shown takes the page's
//! place; the sidebar brings the pages back, and the tabs stay.
//!
//! **Screens** (`crate::screen`) are shown One at a Time, right under the
//! strip with a bar that floats over the picture on demand, or all Side
//! by Side, each tile under its lamp and name. The pointer acts on the
//! picture it is over; keys, the clipboard, sound and controllers follow
//! the screen last clicked, which the grid outlines. Pop Out moves a
//! screen to a window of its own (`pace-viewer`), which can hand it back.
//!
//! **Terminals** each hold a kept shell on their computer
//! (`pace_ssh::kept`): the shell keeps running there when the tab
//! closes, the app quits or the connection drops, and the tab attaches to
//! it again, getting its screen back. Terminal and Files tabs are
//! remembered across a restart of the app; screens are not, so the app
//! never opens a computer nobody asked for. Close and End Shell, on a
//! tab's menu, is what ends a shell; Running Terminals, under the strip's plus, lists
//! a computer's kept shells to attach to or end.
//!
//! The terminal's state machine is `alacritty_terminal`'s; the grid is
//! drawn here, in the kit's Mono and the kit's terminal colors. Keys go
//! to the terminal while it has the keyboard, except the few the app
//! keeps there ([`app_modifiers`]), so Ctrl+C, Ctrl+D, Esc, Tab, the
//! function keys and Alt (as Meta) reach the program.

use crate::{
    app::{App, Dialog},
    files::{Ask, Browse, Start},
    files_view::{self, Act, FilesTab, TransferPress},
    fleet::Status,
    input,
    screen::{self, Screen},
    shell::{self, Ending, Grid, Session, State},
    theme::{self, Motion, TerminalPalette, Type, radius, size, space},
    titlebar,
    transfers::{Transfers, Way},
    widgets::{self, Button, Icon, IconButton, Lamp, MenuRow},
};
use alacritty_terminal::{
    grid::{Dimensions, Scroll},
    index::{Column, Point, Side},
    selection::{Selection, SelectionType},
    term::{TermMode, cell::Flags, color::Colors, search::Match, viewport_to_point},
    vte::ansi::{Color as AnsiColor, CursorShape, NamedColor},
};
use eframe::egui::{
    self, Color32, CornerRadius, Event, EventFilter, Id, Key, Modifiers, Pos2, Rect, Sense, Stroke,
    StrokeKind, Ui, Vec2, pos2, vec2,
};
use pace_network::fleet::Member;
use pace_network::lock::Locked;
use pace_ssh::{kept::ListReply, terminal};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

mod body;
mod kept;
mod strip;
mod terminal_tab;

pub use terminal_tab::set_terminal_text;
use terminal_tab::*;
pub(crate) use terminal_tab::{Place, explain, status_banner};

/// The modifiers of the app's keys inside the terminal.
pub fn app_modifiers() -> Modifiers {
    if cfg!(target_os = "macos") {
        Modifiers::COMMAND
    } else {
        Modifiers::COMMAND | Modifiers::SHIFT
    }
}

/// Whether `m` holds the app's modifiers exactly (Ctrl+Shift, or Cmd).
pub fn is_app(m: Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        (m.mac_cmd || m.command) && !m.ctrl && !m.alt
    } else {
        m.ctrl && m.shift && !m.alt
    }
}

/// The app's key for `key`: Ctrl+Shift with it, or Cmd on a Mac (the
/// terminal's convention, so none of them is ever a shell's key).
pub fn app_key(key: &'static str) -> Vec<&'static str> {
    if cfg!(target_os = "macos") {
        vec!["Cmd", key]
    } else {
        vec!["Ctrl", "Shift", key]
    }
}

/// One tab: a screen, a terminal, or a computer's files.
pub struct Tab {
    pub id: u64,
    /// The computer's name, then "studio 2" for a second of its kind: what
    /// it is called away from its computer's strip.
    pub label: String,
    /// Which of its computer's of this kind it is, from 1.
    pub number: u32,
    pub body: Body,
}

pub enum Body {
    Screen(Box<Screen>),
    Shell(Session),
    Files(Box<FilesTab>),
}

/// What kind of tab it is, for its glyph and its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Screen,
    Shell,
    Files,
}

impl Kind {
    /// What a tab of this kind is, in a word.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Screen => "Screen",
            Kind::Shell => "Terminal",
            Kind::Files => "Files",
        }
    }
}

impl Tab {
    pub fn member(&self) -> &str {
        match &self.body {
            Body::Screen(s) => &s.member,
            Body::Shell(s) => &s.member,
            Body::Files(f) => &f.browse.member,
        }
    }

    /// Its SSH port: a terminal's or a Files tab's.
    pub fn port(&self) -> u16 {
        match &self.body {
            Body::Screen(_) => pace_ssh::DEFAULT_PORT,
            Body::Shell(s) => s.port,
            Body::Files(f) => f.browse.port,
        }
    }

    pub fn kind(&self) -> Kind {
        match &self.body {
            Body::Screen(_) => Kind::Screen,
            Body::Shell(_) => Kind::Shell,
            Body::Files(_) => Kind::Files,
        }
    }

    /// How it is doing: a lamp (the spinner while it works) and its word.
    fn status(&self) -> (Lamp, &'static str) {
        let of = |state: State| match state {
            State::Live => (Lamp::Live, "Open"),
            State::Connecting => (Lamp::Working, "Connecting"),
            State::Reconnecting(_) => (Lamp::Working, "Reconnecting"),
            State::Ended(e) if e.failed => (Lamp::Failed, "Ended"),
            State::Ended(_) => (Lamp::Idle, "Ended"),
        };
        match &self.body {
            Body::Screen(s) => s.status(),
            Body::Shell(s) => of(s.state()),
            Body::Files(f) => of(f.browse.state()),
        }
    }

    /// The kept shell a terminal tab holds.
    pub fn kept_name(&self) -> Option<String> {
        match &self.body {
            Body::Shell(s) => s.kept_name(),
            _ => None,
        }
    }

    /// What it says in its computer's strip: "Screen", "Terminal 2", a
    /// terminal's own name.
    pub fn strip_label(&self) -> String {
        let kind = match self.kind() {
            Kind::Screen => pace_client::OpenKind::Screen,
            Kind::Shell => pace_client::OpenKind::Terminal,
            Kind::Files => pace_client::OpenKind::Files,
        };
        let given = self
            .kept_name()
            .filter(|name| pace_ssh::kept::is_given_name(name));
        pace_client::strip_label(kind, given, self.number)
    }

    pub fn is_files(&self) -> bool {
        matches!(self.body, Body::Files(_))
    }

    pub fn screen(&self) -> Option<&Screen> {
        match &self.body {
            Body::Screen(s) => Some(s),
            _ => None,
        }
    }

    pub fn screen_mut(&mut self) -> Option<&mut Screen> {
        match &mut self.body {
            Body::Screen(s) => Some(s),
            _ => None,
        }
    }

    /// The terminal's session: only for a terminal tab.
    fn shell(&self) -> &Session {
        match &self.body {
            Body::Shell(s) => s,
            _ => unreachable!("a terminal tab"),
        }
    }

    fn shell_mut(&mut self) -> &mut Session {
        match &mut self.body {
            Body::Shell(s) => s,
            _ => unreachable!("a terminal tab"),
        }
    }
}

/// The terminal and Files tabs as they were left, kept in the app's
/// settings: each tab's computer and kept shell, so they come back when
/// the app starts again.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Remembered {
    pub tabs: Vec<RememberedTab>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RememberedTab {
    pub member: String,
    pub port: u16,
    /// The kept shell it holds, once the computer started it.
    pub kept: Option<String>,
    /// A Files tab, and the folder it showed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<String>,
}

/// A computer's kept shells, as the Running Terminals sheet last heard.
#[derive(Debug, Clone)]
pub enum KeptList {
    Asking,
    Got(ListReply),
    Failed(String),
}

/// Find in the scrollback: what is sought, and where it was found.
#[derive(Default)]
struct Find {
    query: String,
    /// The query the matches are for.
    searched: Option<String>,
    matches: Vec<Match>,
    /// The match shown, an index into `matches`.
    current: usize,
    /// More than [`FIND_MAX`] were found: the count says so.
    more: bool,
    focus: bool,
}

/// The most matches Find marks and counts.
const FIND_MAX: usize = 999;

/// How screens are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    /// One at a Time: the tab chosen, with its full bar.
    #[default]
    Tabs,
    /// Side by Side: every screen in a tile.
    Grid,
}

/// The display the app's window is on (`Workspace::display_facts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayFacts {
    pub display: Option<[u32; 2]>,
    pub scale: u32,
    pub fps: u32,
}

#[derive(Default)]
pub struct Workspace {
    /// A tab is in front, not a page.
    pub open: bool,
    /// The display the window is on, as every screen's host was last told
    /// (`DisplayFacts`), and when it was last read.
    display_told: Option<DisplayFacts>,
    display_read: Option<Instant>,
    /// When the open tab list was last checked against saved settings.
    tabs_checked: Option<Instant>,
    pub tabs: Vec<Tab>,
    pub selected: usize,
    pub layout: Layout,
    /// The tab last in front of each computer's, by the computer.
    last: std::collections::HashMap<String, u64>,
    /// The tab being dragged along the strip, and where in it the pointer
    /// took hold.
    dragged: Option<(u64, f32)>,
    next: u64,
    /// Give the tab chosen the keyboard on the next frame.
    pub focus_next: bool,
    /// The open strip's row this frame, for what is drawn on it after the
    /// page.
    pub strip_row: Option<eframe::egui::Rect>,
    /// The last grid laid out, so a new tab starts at the right size.
    grid: Option<Grid>,
    /// Wheel movement not yet a whole line.
    wheel: f32,
    /// The button a program was told is held, to tell it of the release.
    reported: Option<u8>,
    /// Whether the terminal had the keyboard last frame, to tell a
    /// program that asked when it gains or loses it.
    had_focus: bool,
    /// The tabs the app had open last time were opened again.
    restored: bool,
    find: Option<Find>,
    /// The Rename dialog has just opened: its field takes the keys.
    focus_rename: bool,
    /// The Running Terminals sheet's lists, by computer.
    pub kept: Arc<Mutex<BTreeMap<String, KeptList>>>,
    /// Closing a tab said once that its shell keeps running.
    told_kept: bool,
    /// The kept shell whose End the Running Terminals sheet is asking about:
    /// its computer, its name, and the question's title and sentence.
    confirm_end: Option<(String, String, String, String)>,
    /// Downloads and uploads, whichever tab started them.
    pub transfers: Transfers,
    /// A Files tab's list or one of its fields had the keyboard last
    /// frame.
    pub files_focused: bool,
    /// Where the screens were drawn this frame, for the event loop.
    target: input::Target,
    /// The pointer the window wears: whose picture, which shape, and at
    /// what size (in hundredths).
    worn: Option<(u64, u64, u32)>,
    /// The screen that had the controllers at the last look.
    pub pads_on: Option<u64>,
    /// Full Screen: the screen tab (its id) the app's window shows alone,
    /// full screen, with the sidebar and the strip away; and whether the
    /// window was seen full screen since, so a system's own way out of it
    /// (a key of its own, a Mac's green button) is followed.
    pub full: Option<u64>,
    pub full_seen: bool,
}

/// The terminal's widget id: the one that holds the keyboard.
fn grid_id() -> Id {
    Id::unique("terminal-grid")
}

fn find_id() -> Id {
    Id::unique("terminal-find")
}

impl Workspace {
    /// Whether a terminal or a Files tab has the keyboard.
    pub fn focused(&self, ctx: &egui::Context) -> bool {
        self.open
            && !self.tabs.is_empty()
            && (self.files_focused
                || ctx.memory(|m| m.has_focus(grid_id()) || m.has_focus(find_id())))
    }

    /// Whether the tab in front is a computer's files.
    pub fn files_in_front(&self) -> bool {
        self.tabs.get(self.selected).is_some_and(|t| t.is_files())
    }

    /// A tab's name: the computer's, then "studio 2" for a second of the
    /// same kind (the kinds are told apart by their icons).
    fn label_for(&self, member: &str, kind: Kind) -> String {
        let taken = |l: &str| self.tabs.iter().any(|t| t.label == l && t.kind() == kind);
        if !taken(member) {
            return member.to_owned();
        }
        (2..)
            .map(|n| format!("{member} {n}"))
            .find(|l| !taken(l))
            .expect("some number is free")
    }

    /// What Settings changed that an open terminal follows.
    pub fn apply_terminal_settings(&self) {
        for tab in &self.tabs {
            if let Body::Shell(s) = &tab.body {
                s.apply_settings();
            }
        }
    }

    /// A terminal whose shell a person named is called by that name.
    fn name_shells(&mut self) {
        for tab in &mut self.tabs {
            if let Body::Shell(s) = &tab.body
                && let Some(name) = s.kept_name()
                && pace_ssh::kept::is_given_name(&name)
            {
                let label = format!("{} · {name}", s.member);
                if tab.label != label {
                    tab.label = label;
                }
            }
        }
    }

    fn remembered(&self) -> Remembered {
        Remembered {
            tabs: self
                .tabs
                .iter()
                .filter(|t| t.kind() != Kind::Screen)
                .map(|t| RememberedTab {
                    member: t.member().to_owned(),
                    port: t.port(),
                    kept: t.kept_name(),
                    files: match &t.body {
                        Body::Files(f) => Some(f.browse.path()),
                        _ => None,
                    },
                })
                .collect(),
        }
    }

    /// Each tab's title as the strip shows it: the computer's name, and
    /// when another tab has that name too, what it is (`server · Files`),
    /// then a number for a second of the same kind.
    pub fn titles(&self) -> Vec<String> {
        let mut titles: Vec<String> = self
            .tabs
            .iter()
            .map(|t| {
                let same = self.tabs.iter().filter(|o| o.label == t.label).count();
                if same > 1 {
                    format!("{} · {}", t.label, t.kind().word())
                } else {
                    t.label.clone()
                }
            })
            .collect();
        let mut seen: std::collections::HashMap<String, usize> = Default::default();
        for title in &mut titles {
            let n = seen.entry(title.clone()).or_insert(0);
            *n += 1;
            if *n > 1 {
                title.push_str(&format!(" {n}"));
            }
        }
        titles
    }

    /// Adds a tab beside the others of its computer, so what is next to it
    /// in the strip is next to it for Next Tab too. Returns where it is.
    fn add(&mut self, id: u64, label: String, body: Body) -> usize {
        let mut tab = Tab {
            id,
            label,
            number: 1,
            body,
        };
        let same = |t: &Tab| t.member() == tab.member() && t.kind() == tab.kind();
        tab.number = (1..)
            .find(|n| !self.tabs.iter().any(|t| same(t) && t.number == *n))
            .unwrap_or(1);
        let at = self
            .tabs
            .iter()
            .rposition(|t| t.member() == tab.member())
            .map_or(self.tabs.len(), |last| last + 1);
        // The one chosen stays the one chosen.
        if at <= self.selected && !self.tabs.is_empty() {
            self.selected += 1;
        }
        self.tabs.insert(at, tab);
        at
    }

    fn next_id(&mut self) -> u64 {
        self.next += 1;
        self.next - 1
    }

    /// The tab in front, when it is one and not a page.
    pub fn in_front(&self) -> Option<&Tab> {
        self.tabs.get(self.selected).filter(|_| self.open)
    }

    /// Whether the screen in the tab at `index` is drawn now: in front, or
    /// a tile of the grid.
    pub fn seen(&self, index: usize) -> bool {
        self.open && (index == self.selected || self.grid_shown())
    }

    /// The tabs of the computer in front, by their places in `tabs`.
    pub fn strip(&self) -> Vec<usize> {
        let Some(member) = self.in_front().map(Tab::member) else {
            return Vec::new();
        };
        (0..self.tabs.len())
            .filter(|i| self.tabs[*i].member() == member)
            .collect()
    }

    /// Remembers what is in front for its computer. Once a frame.
    pub fn note_front(&mut self) {
        if let Some((member, id)) = self.in_front().map(|t| (t.member().to_owned(), t.id))
            && self.last.get(&member) != Some(&id)
        {
            self.last.insert(member, id);
        }
    }

    /// The tab last in front on `member`, else its first.
    fn last_on(&self, member: &str) -> Option<usize> {
        let last = self.last.get(member);
        self.tabs
            .iter()
            .position(|t| Some(&t.id) == last && t.member() == member)
            .or_else(|| self.tabs.iter().position(|t| t.member() == member))
    }

    /// Shows the tab at `index`, with the keyboard.
    pub fn show(&mut self, index: usize) {
        self.selected = index.min(self.tabs.len().saturating_sub(1));
        self.open = !self.tabs.is_empty();
        self.focus_next = true;
    }

    /// The screen tabs, in the strip's order.
    fn screens(&self) -> impl Iterator<Item = (usize, &Screen)> {
        self.tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| t.screen().map(|s| (i, s)))
    }

    /// The tab that shows `member`'s screen, if one does.
    pub fn screen_of(&self, member: &str) -> Option<usize> {
        self.screens()
            .find(|(_, s)| s.member == member)
            .map(|(i, _)| i)
    }

    /// Where the screens were drawn in the frame just made, for the event
    /// loop: nothing, when none was.
    pub fn take_target(&mut self) -> input::Target {
        std::mem::take(&mut self.target)
    }

    /// Whether the grid is what shows: Side by Side was chosen, two
    /// screens or more are open, and one of them is the tab chosen.
    pub fn grid_shown(&self) -> bool {
        self.full.is_none()
            && self.layout == Layout::Grid
            && self.screens().count() >= 2
            && self
                .tabs
                .get(self.selected)
                .is_some_and(|t| t.kind() == Kind::Screen)
    }
}

impl App {
    /// Opens these computers' screens, each in a tab of its own, and
    /// shows them: one alone, several side by side. Connect All calls it
    /// with a group's computers. A computer already open keeps its tab.
    pub fn open_computers(&mut self, members: &[Member]) {
        if self.not_from_here() {
            return;
        }
        for member in members {
            self.open_screen(member, false);
        }
        // Where the first of them is, once every tab has its place.
        if let Some(index) = members.iter().find_map(|m| self.work.screen_of(&m.name)) {
            if members.len() > 1 && self.work.screens().count() > 1 {
                self.work.layout = Layout::Grid;
            }
            self.work.show(index);
        }
    }

    /// Opens `member`'s screen in a tab, or shows the tab it is in; an
    /// ended session's tab starts again. Returns the tab, or `None` when
    /// the computer has no address, or is in a window of its own (which
    /// comes to the front).
    pub(crate) fn open_screen(&mut self, member: &Member, take_over: bool) -> Option<usize> {
        self.open_screen_as(member, take_over, false, false)
    }

    /// As `open_screen`, with `second_screen` using this device as a
    /// second screen of the computer for someone sitting at it, and `wake`
    /// waking it first.
    pub(crate) fn open_screen_as(
        &mut self,
        member: &Member,
        take_over: bool,
        second_screen: bool,
        wake: bool,
    ) -> Option<usize> {
        let address = member.address.clone()?;
        if self.not_from_here() {
            return None;
        }
        match self.sessions.get(&member.name) {
            // Its window says why it ended until it is closed: that one
            // goes, and the computer opens in a tab.
            Some(s) if s.state.over() => {
                s.stop.notify_one();
                self.sessions.remove(&member.name);
            }
            Some(_) => {
                self.focus_session(&member.name);
                return None;
            }
            None => {}
        }
        let existing = self.work.screen_of(&member.name);
        if let Some(index) = existing
            && !self.work.tabs[index].screen().is_some_and(|s| s.over())
        {
            return Some(index);
        }
        self.settings
            .opened
            .insert(member.name.clone(), pace_cli::now_secs());
        self.save_settings();
        let ctx = self.env.ctx.clone();
        // This screen in physical pixels: the most it shows at one stream
        // pixel per screen pixel.
        let DisplayFacts {
            display,
            scale,
            fps: screen_fps,
        } = self.display_facts(&ctx);
        let id = self.work.next_id();
        let mut screen = Screen::open(
            &self.env,
            self.rt.handle(),
            id,
            screen::Open {
                member: member.name.clone(),
                address,
                take_over,
                wake,
                second_screen,
                clipboard: self.settings.share_clipboard,
                display,
                codec: self.settings.video_codec,
                scale,
                screen_fps,
                guest: None,
            },
        );
        screen.shown = member.shown().to_owned();
        self.start_controllers();
        let body = Body::Screen(Box::new(screen));
        Some(match existing {
            // The same tab, which showed why the last session ended.
            Some(index) => {
                let old = std::mem::replace(&mut self.work.tabs[index].body, body);
                self.work.tabs[index].id = id;
                self.let_go(old);
                index
            }
            None => {
                let label = self.work.label_for(member.shown(), Kind::Screen);
                self.work.add(id, label, body)
            }
        })
    }

    /// The fastest the window's monitor shows, in frames a second; 0 when
    /// the system does not say.
    /// The display the window is on now: its size in physical pixels (the
    /// most a picture shows at one stream pixel per screen pixel), its
    /// scale, and the most frames a second it shows.
    fn display_facts(&self, ctx: &egui::Context) -> DisplayFacts {
        let (display, scale) = ctx.input(|i| {
            let v = i.viewport();
            let ppp = v.native_pixels_per_point.unwrap_or(1.0);
            (
                v.monitor_size
                    .map(|s| [(s.x * ppp).round() as u32, (s.y * ppp).round() as u32])
                    .filter(|d| d[0] >= 64 && d[1] >= 64),
                (ppp * 100.0).round().clamp(100.0, 400.0) as u32,
            )
        });
        let fps = self
            .taps
            .window()
            .and_then(|w| w.current_monitor())
            .and_then(|m| m.refresh_rate_millihertz())
            .map_or(0, |mhz| (mhz + 500) / 1000);
        DisplayFacts {
            display,
            scale,
            fps,
        }
    }

    /// Opens a computer this device was let in to as a guest (Join as a
    /// Guest's last step): a tab like any screen's, of a computer that is
    /// in no fleet of this device's. `link` and `name` are the invite's
    /// link and the name this device gave.
    pub fn open_guest(&mut self, computer: String, link: String, name: String) {
        // A new visit: the last one's end is no longer the news.
        self.visit_ended = None;
        // Not to be taken for a computer of the fleet with the same name.
        let member = format!("{computer} (Guest)");
        let existing = self.work.screen_of(&member);
        let ctx = self.env.ctx.clone();
        let DisplayFacts {
            display,
            scale,
            fps: screen_fps,
        } = self.display_facts(&ctx);
        let id = self.work.next_id();
        let screen = Screen::open(
            &self.env,
            self.rt.handle(),
            id,
            screen::Open {
                member: member.clone(),
                address: String::new(),
                take_over: false,
                wake: false,
                second_screen: false,
                // A guest shares nothing with the computer.
                clipboard: false,
                display,
                codec: self.settings.video_codec,
                scale,
                screen_fps,
                guest: Some((link, name)),
            },
        );
        self.start_controllers();
        let body = Body::Screen(Box::new(screen));
        let index = match existing {
            Some(index) => {
                let old = std::mem::replace(&mut self.work.tabs[index].body, body);
                self.work.tabs[index].id = id;
                self.let_go(old);
                index
            }
            None => {
                let label = self.work.label_for(&computer, Kind::Screen);
                self.work.add(id, label, body)
            }
        };
        self.work.selected = index;
        self.work.open = true;
        self.work.focus_next = true;
    }

    /// Ends what a tab held as it goes: a screen's session says goodbye.
    fn let_go(&mut self, body: Body) {
        if let Body::Screen(mut screen) = body {
            self.taps.forget(screen.id);
            if let Some(pads) = &mut self.pads
                && self.work.pads_on == Some(screen.id)
            {
                pads.play(None, Vec::new());
                self.work.pads_on = None;
            }
            screen.close();
        }
    }

    /// Ends every screen's session, as the app quits.
    pub fn close_screens(&mut self) {
        self.keep_last_look(self.work.selected, true);
        for tab in &mut self.work.tabs {
            if let Some(screen) = tab.screen_mut() {
                screen.close();
            }
        }
        // The goodbyes go out together, then each decoder closes.
        std::thread::sleep(std::time::Duration::from_millis(120));
        for tab in &self.work.tabs {
            if let Some(screen) = tab.screen() {
                screen.wait_closed();
            }
        }
        if let Some(device) = &self.device {
            device.finish_last_pictures();
        }
    }

    /// The state of the screen this app shows of `member`, in a tab or a
    /// window of its own.
    pub fn session_state(&self, member: &str) -> Option<crate::ops::SessionState> {
        match self.work.screen_of(member) {
            Some(index) => self.work.tabs[index].screen().map(|s| s.state()),
            None => self.sessions.get(member).map(|s| s.state.clone()),
        }
    }

    /// Opens a terminal on `member`, in a tab of its own: a new kept shell
    /// there.
    pub fn open_terminal_tab(&mut self, member: &str, port: Option<u16>) {
        self.open_tab(member, port.unwrap_or(pace_ssh::DEFAULT_PORT), None);
    }

    /// Opens a tab on `member`: a new kept shell, or the one called
    /// `attach`. A tab that already holds that one is shown instead.
    pub fn open_tab(&mut self, member: &str, port: u16, attach: Option<String>) {
        self.open_tab_in(member, port, attach, None);
    }

    /// Opens a terminal on `member` that starts in the folder `dir`: Open
    /// in Terminal, from a Files tab.
    pub fn open_terminal_in(&mut self, member: &str, port: u16, dir: String) {
        self.open_tab_in(member, port, None, Some(dir));
    }

    fn open_tab_in(
        &mut self,
        member: &str,
        port: u16,
        attach: Option<String>,
        dir: Option<String>,
    ) {
        if self.not_from_here() {
            return;
        }
        let held = attach.as_ref().and_then(|name| {
            self.work
                .tabs
                .iter()
                .position(|t| t.member() == member && t.kept_name().as_ref() == Some(name))
        });
        let index = match held {
            Some(index) => index,
            None => {
                let grid = self.work.grid.unwrap_or(Grid {
                    cols: 100,
                    rows: 30,
                    cell_w: 8,
                    cell_h: 16,
                });
                let session = Session::start(&self.env, &self.rt, member, port, grid, attach, dir);
                let label = self.work.label_for(&self.shown_of(member), Kind::Shell);
                let id = self.work.next_id();
                self.work.add(id, label, Body::Shell(session))
            }
        };
        self.work.show(index);
    }

    /// Opens `member`'s files in a tab of its own, starting `at` a folder.
    pub fn open_files_tab(&mut self, member: &str, port: u16, at: Start) {
        if self.not_from_here() {
            return;
        }
        let mut browse = Browse::start(&self.env, &self.rt, member, port, at);
        browse.shown = self.shown_of(member);
        let label = self.work.label_for(&browse.shown, Kind::Files);
        let id = self.work.next_id();
        let index = self
            .work
            .add(id, label, Body::Files(Box::new(FilesTab::new(browse))));
        self.work.show(index);
    }

    /// Files Here: the files of a terminal tab's computer, at the folder
    /// its shell is in when the computer says, else at home.
    fn files_here(&mut self, index: usize) {
        let Some(tab) = self.work.tabs.get(index) else {
            return;
        };
        let (member, port) = (tab.member().to_owned(), tab.port());
        let at = match tab.kept_name() {
            Some(name) => Start::KeptShell(name),
            None => Start::Home,
        };
        self.open_files_tab(&member, port, at);
    }

    /// Where downloads go: the folder chosen in the Transfers strip, else
    /// the system's Downloads folder.
    pub fn download_dir(&self) -> PathBuf {
        self.settings
            .download_dir
            .clone()
            .or_else(dirs::download_dir)
            .or_else(|| {
                // No XDG user folders configured: ~/Downloads when there is one.
                dirs::home_dir()
                    .map(|h| h.join("Downloads"))
                    .filter(|d| d.is_dir())
            })
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// Starts a download of `paths` (on `member`) into `to`.
    pub fn download(&mut self, member: &str, port: u16, paths: Vec<String>, to: PathBuf) {
        if paths.is_empty() {
            return;
        }
        self.work.transfers.add(
            shell::Reach::new(&self.env, member, port),
            self.rt.handle(),
            Way::Down(to),
            paths,
        );
    }

    /// Starts an upload of `paths` (on this device) to the folder `to` on
    /// `member`.
    pub fn upload(&mut self, member: &str, port: u16, paths: Vec<PathBuf>, to: String) {
        if paths.is_empty() {
            return;
        }
        let paths = paths
            .into_iter()
            .map(|p| pace_ssh::names::from_os(p.as_os_str()))
            .collect();
        self.work.transfers.add(
            shell::Reach::new(&self.env, member, port),
            self.rt.handle(),
            Way::Up(to),
            paths,
        );
    }

    /// Brings the tabs to the front, or the page back.
    pub fn toggle_tabs(&mut self) {
        self.work.open = !self.work.open && !self.work.tabs.is_empty();
        self.work.focus_next = self.work.open;
    }

    /// Closes a tab. A screen's session ends. A terminal's kept shell
    /// keeps running on the computer unless `end` says to end it too
    /// (Close and End Shell).
    pub fn close_tab(&mut self, index: usize, end: bool) {
        if index >= self.work.tabs.len() {
            return;
        }
        self.keep_last_look(index, false);
        // Dropping a terminal's session ends its connection.
        let tab = self.work.tabs.remove(index);
        let member = tab.member().to_owned();
        let kept = tab.kept_name();
        if let Some(name) = &kept {
            if end {
                let (env, member, port, name) = (
                    self.env.clone(),
                    tab.member().to_owned(),
                    tab.port(),
                    name.clone(),
                );
                self.spawn(async move {
                    if let Err(e) =
                        shell::kept_request(&env, &member, port, &format!("end {name}")).await
                    {
                        tracing::warn!("could not end the kept shell {name} on {member}: {e}");
                    }
                });
            } else if !self.work.told_kept && matches!(tab.status().0, Lamp::Live | Lamp::Working) {
                self.work.told_kept = true;
                self.notify_live(
                    format!("The shell keeps running on {}", tab.member()),
                    "Open it again from Running Terminals, in the plus menu beside the tabs.",
                );
            }
        }
        if tab.kind() == Kind::Screen {
            self.refresh_soon(&[crate::clock::Check::Probe]);
        }
        // A guest's visit is over: say so, with the way back in while the
        // invite lasts, never the setup of a fleet it never asked for.
        if let Some(screen) = tab.screen()
            && let Some((link, _)) = &screen.guest
        {
            let computer = screen.shown.clone();
            let (ended, said) = screen
                .guest_over
                .clone()
                .map_or((None, String::new()), |(kind, said)| (Some(kind), said));
            if self.snap.as_ref().is_some_and(|s| s.fleet_id.is_some()) {
                // A device with a fleet of its own goes on with its pages:
                // the same words as a notice, with Join Again on it.
                let notice = pace_client::guest_visit_notice(link.clone(), computer, ended, said);
                self.push_notice(crate::app::Notice::shared(notice));
            } else {
                self.visit_ended = Some((
                    pace_client::guest_visit_ended(link.clone(), computer, ended, said),
                    link.clone(),
                ));
            }
        }
        self.let_go(tab.body);
        // The one in front closed: the next in its computer's strip takes
        // its place, or the one before; after the last of a computer's, the
        // one beside it on another.
        if self.work.selected == index {
            let on = |i: usize| self.work.tabs.get(i).is_some_and(|t| t.member() == member);
            let before = index.checked_sub(1);
            if !on(index)
                && let Some(before) = before
                && (on(before) || index >= self.work.tabs.len())
            {
                self.work.selected = before;
            }
        } else if self.work.selected > index {
            self.work.selected -= 1;
        }
        self.work.open &= !self.work.tabs.is_empty();
        self.work.focus_next = self.work.open;
    }

    /// Brings what is open on `member` to the front: the tab last in front
    /// there, or its screen's own window.
    pub fn show_computer(&mut self, member: &str) {
        let Some(index) = self.work.last_on(member) else {
            return self.focus_session(member);
        };
        // One computer was asked for, not all of them.
        self.work.layout = Layout::Tabs;
        self.work.show(index);
    }

    fn reconnect_tab(&mut self, index: usize) {
        if let Some(tab) = self.work.tabs.get_mut(index) {
            match &mut tab.body {
                Body::Shell(s) => s.reconnect(&self.env, &self.rt),
                Body::Files(f) => f.browse.ask(Ask::Retry),
                Body::Screen(_) => {}
            }
            self.work.focus_next = true;
        }
    }

    /// Moves a screen to a window of its own: its tab closes, and the
    /// viewer opens the computer again there, with what the tab had on
    /// (sound, the clipboard, Capture Keys, a second screen). With `full`,
    /// Full Screen instead: the app's own window, the same session.
    pub fn pop_out(&mut self, index: usize, full: bool) {
        if full {
            return self.toggle_full_screen(index);
        }
        let Some((name, carried)) = self.work.tabs.get(index).and_then(|t| t.screen()).map(|s| {
            (
                s.member.clone(),
                crate::ops::Carried {
                    muted: s.is_muted(),
                    capture: s.capture,
                    second_screen: s.second_screen,
                    clipboard: s.shares,
                },
            )
        }) else {
            return;
        };
        self.leave_full_screen();
        self.close_tab(index, false);
        if let Some(member) = self.member(&name) {
            self.open_window_carrying(&member, false, Some(carried));
        }
    }

    /// Full Screen from a screen's tab, or back: the app's window goes
    /// full screen with that screen alone in it, the sidebar and the strip
    /// away, and its session goes on untouched (no new connection, no
    /// other window). Leaving comes back to the tab as it was.
    pub fn toggle_full_screen(&mut self, index: usize) {
        if self.work.full.is_some() {
            return self.leave_full_screen();
        }
        let Some(tab) = self.work.tabs.get_mut(index) else {
            return;
        };
        let id = tab.id;
        let Some(screen) = tab.screen_mut() else {
            return;
        };
        screen.set_full_screen(true);
        self.work.full = Some(id);
        self.work.full_seen = false;
        self.work.show(index);
        self.env
            .ctx
            .send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
    }

    /// Leaves Full Screen, if the window is in it for a screen.
    pub fn leave_full_screen(&mut self) {
        let Some(id) = self.work.full.take() else {
            return;
        };
        if let Some(screen) = self
            .work
            .tabs
            .iter_mut()
            .find(|t| t.id == id)
            .and_then(|t| t.screen_mut())
        {
            screen.set_full_screen(false);
        }
        self.work.focus_next = self.work.open;
        self.env
            .ctx
            .send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
    }

    /// Full Screen ends with what it shows: its tab closed or put behind
    /// another tab or a page, or the system's own way out taken.
    pub fn follow_full_screen(&mut self, ctx: &egui::Context) {
        let Some(id) = self.work.full else {
            return;
        };
        let in_front = self.work.open
            && self
                .work
                .tabs
                .get(self.work.selected)
                .is_some_and(|t| t.id == id);
        let window = ctx.input(|i| i.viewport().fullscreen);
        if window == Some(true) {
            self.work.full_seen = true;
        }
        let left_by_system = self.work.full_seen && window == Some(false);
        if !in_front || left_by_system {
            self.leave_full_screen();
        }
    }

    /// Opens the terminal and Files tabs the app had open when it last
    /// closed, attached to their kept shells, once a fleet is loaded;
    /// then keeps the settings up to date with the tabs.
    fn remember_tabs(&mut self) {
        // An upload changed a folder a Files tab shows: list it again.
        let touched: Vec<(String, String)> =
            std::mem::take(&mut *self.work.transfers.touched.locked());
        for (member, dir) in touched {
            for t in &mut self.work.tabs {
                if let Body::Files(f) = &mut t.body
                    && f.browse.member == member
                    && f.browse.path() == dir
                {
                    f.refresh();
                }
            }
        }
        // A transfer waits on a name that is already there: ask.
        if self.dialog.is_none()
            && let Some(job) = self.work.transfers.asking()
        {
            self.dialog = Some(Dialog::Clash { job, all: false });
        }
        // A device in no fleet has only a guest's screens: the tabs it
        // kept from a fleet wait for one, and are not written over.
        if self.snap.as_ref().is_none_or(|s| s.fleet_id.is_none()) {
            return;
        }
        // Nor do a host-only computer's come back, until it may open them.
        if self.snap.as_ref().is_some_and(|s| s.host_only) {
            return;
        }
        if !self.work.restored {
            self.work.restored = true;
            let r = self.settings.tabs.clone();
            for t in &r.tabs {
                match &t.files {
                    Some(path) => self.open_files_tab(&t.member, t.port, Start::Path(path.clone())),
                    None => self.open_tab(&t.member, t.port, t.kept.clone()),
                }
            }
            // They wait beside their computers: the app starts on Home.
            self.work.selected = 0;
            self.work.open = false;
            self.work.focus_next = false;
            return;
        }
        // Check for tab changes at 2 Hz instead of cloning tab lists on
        // every incoming video frame.
        const EVERY: Duration = Duration::from_millis(500);
        if let Some(at) = self.work.tabs_checked
            && at.elapsed() < EVERY
        {
            // Looked at once more after the last change.
            self.env.ctx.request_repaint_after(EVERY - at.elapsed());
            return;
        }
        self.work.tabs_checked = Some(Instant::now());
        let now = self.work.remembered();
        if now != self.settings.tabs {
            self.settings.tabs = now;
            self.save_settings();
        }
    }

    /// What every screen said since the last frame, whether it shows or
    /// not, and what the event loop asks. Called before anything is drawn.
    pub fn poll_screens(&mut self, ctx: &egui::Context) {
        // The window moved to another display, or its display changed size,
        // scale or refresh rate: every screen's computer hears of it, so the
        // most it sends, a screen it made for this device and a preset that
        // asks for all the display shows follow, as the viewer's window
        // does. Polled at 2 Hz instead of every video frame.
        if self
            .work
            .display_read
            .is_none_or(|at| at.elapsed() >= Duration::from_millis(500))
        {
            self.work.display_read = Some(Instant::now());
            let facts = self.display_facts(ctx);
            if self.work.display_told != Some(facts) {
                if self.work.display_told.is_some() {
                    tracing::info!(
                        "the window is on a display of {:?} at {}% and {} Hz; telling the computers",
                        facts.display,
                        facts.scale,
                        facts.fps
                    );
                    for tab in &mut self.work.tabs {
                        if let Body::Screen(screen) = &mut tab.body {
                            screen.follow_display(facts);
                        }
                    }
                }
                self.work.display_told = Some(facts);
            }
        }
        // A picture nobody can see is sent nothing (`Screen::poll`): the
        // whole window is minimized.
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let keyboard = self
            .taps
            .keys_taken()
            .then(|| self.work.tabs.get(self.work.selected).map(|t| t.id))
            .flatten()
            .filter(|_| focused && self.work.open);
        // The screen in front of a window that shows is heard, with the
        // keyboard or not; one behind another tab or a page, or in a
        // window hidden or minimized, is not.
        let shown = ctx.input(|i| i.viewport().minimized != Some(true));
        let heard = self
            .work
            .tabs
            .get(self.work.selected)
            .map(|t| t.id)
            .filter(|_| self.work.open && shown && !self.hidden);
        let mut rumbles = Vec::new();
        for tab in &mut self.work.tabs {
            let id = tab.id;
            if let Body::Screen(screen) = &mut tab.body {
                let said = screen.poll(
                    ctx,
                    &mut self.clipboard,
                    keyboard == Some(id),
                    heard == Some(id),
                    minimized,
                );
                if keyboard == Some(id) {
                    rumbles.extend(said);
                }
                if let Some((session, host, serial, items, why_not)) = screen.take_dragged() {
                    self.taps.dragged(&session, &host, serial, items, why_not);
                }
            }
        }
        self.controllers(keyboard, rumbles);
        // A guest's visit that ended closes its tab onto the words for why.
        if let Some(index) = self
            .work
            .tabs
            .iter()
            .position(|t| t.screen().is_some_and(|s| s.guest_over.is_some()))
        {
            self.close_tab(index, false);
        }
        // How a drag out of a picture ended.
        if let Some(screen) = self
            .work
            .tabs
            .get_mut(self.work.selected)
            .and_then(|t| t.screen_mut())
        {
            let host = screen.host_name().to_owned();
            if let Some(lines) = self.taps.drag_ended(&host) {
                screen.say(lines);
            }
        }
        for ask in self.taps.asks() {
            let index = self.work.selected;
            match ask {
                // The last picture pressed has the keyboard.
                input::Ask::Pressed(id) => {
                    if let Some(i) = self.work.tabs.iter().position(|t| t.id == id) {
                        self.work.selected = i;
                        self.work.focus_next = true;
                    }
                }
                input::Ask::Zoom(id, step) => {
                    let ppp = self.env.ctx.pixels_per_point();
                    if let Some(screen) = self
                        .work
                        .tabs
                        .iter_mut()
                        .find(|t| t.id == id)
                        .and_then(|t| t.screen_mut())
                    {
                        screen.zoom(step, ppp);
                    }
                }
                input::Ask::Chord(chord) => self.chord(index, chord),
                input::Ask::Said(lines) => {
                    if let Some(screen) = self.work.tabs.get_mut(index).and_then(|t| t.screen_mut())
                    {
                        screen.say(lines);
                    }
                }
            }
        }
    }

    /// One of the app's own shortcuts, pressed while the screen in the
    /// tab at `index` had the keyboard.
    pub(crate) fn chord(&mut self, index: usize, chord: input::Chord) {
        use input::Chord;
        let n = self.work.tabs.len().max(1);
        match chord {
            Chord::Disconnect => return self.close_tab(index, false),
            Chord::PopOut => return self.pop_out(index, false),
            Chord::FullScreen => return self.pop_out(index, true),
            Chord::PreviousTab => return self.work.show((index + n - 1) % n),
            Chord::NextTab => return self.work.show((index + 1) % n),
            Chord::Layout => {
                self.work.layout = match self.work.layout {
                    Layout::Tabs => Layout::Grid,
                    Layout::Grid => Layout::Tabs,
                };
                return self.work.focus_next = true;
            }
            Chord::Palette => return self.open_palette(),
            _ => {}
        }
        let Some(screen) = self.work.tabs.get_mut(index).and_then(|t| t.screen_mut()) else {
            return;
        };
        match chord {
            Chord::NextMonitor => screen.next_monitor(),
            Chord::Sound => screen.toggle_mute(),
            Chord::Capture => screen.toggle_capture(),
            Chord::LockMouse => screen.toggle_mouse_lock(),
            Chord::CtrlAltDel => screen.ctrl_alt_del(),
            Chord::Bar => screen.toggle_bar_keys(),
            _ => {}
        }
    }

    /// The app's own keys while a terminal or a Files tab has the
    /// keyboard. Called before anything else reads the keys.
    pub fn tab_keys(&mut self, ctx: &egui::Context) {
        self.remember_tabs();
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Backtick)) {
            self.toggle_tabs();
            return;
        }
        if !self.work.focused(ctx) {
            return;
        }
        let app = app_modifiers();
        let pressed = |ctx: &egui::Context, m: Modifiers, key: Key| {
            ctx.input_mut(|i| {
                let hit = i.events.iter().position(|e| {
                    matches!(e, Event::Key { key: k, physical_key, pressed: true, modifiers, .. }
                        if (*k == key || *physical_key == Some(key))
                            && (m == app && is_app(*modifiers)
                                || m != app && modifiers.matches_exact(m)))
                });
                if let Some(at) = hit {
                    i.events.remove(at);
                }
                hit.is_some()
            })
        };
        let files_tab = self
            .work
            .tabs
            .get(self.work.selected)
            .is_some_and(|t| t.is_files());
        if self.dialog.is_none()
            && ((files_tab && pressed(ctx, Modifiers::COMMAND, Key::K))
                || pressed(ctx, app, Key::K))
        {
            self.open_palette();
            return;
        }
        // In a Files tab, T and F are the list's own (Open in Terminal,
        // Filter).
        if !files_tab
            && pressed(ctx, app, Key::T)
            && let Some(tab) = self.work.tabs.get(self.work.selected)
        {
            let (member, port) = (tab.member().to_owned(), tab.port());
            self.open_terminal_tab(&member, Some(port));
        }
        if pressed(ctx, app, Key::W) {
            self.close_tab(self.work.selected, false);
        }
        if !files_tab && pressed(ctx, app, Key::F) {
            let find = self.work.find.get_or_insert_with(Find::default);
            find.focus = true;
        }
        let n = self.work.tabs.len().max(1);
        let digits = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ];
        // The tabs in the strip, by their places in it.
        for (i, key) in digits.into_iter().enumerate() {
            if pressed(ctx, app, key)
                && let Some(at) = self.work.strip().get(i)
            {
                self.work.show(*at);
            }
        }
        // Ctrl+Tab and Ctrl+Shift+Tab, as browsers and editors have them;
        // no shell reads either.
        if pressed(ctx, Modifiers::CTRL, Key::PageDown) || pressed(ctx, Modifiers::CTRL, Key::Tab) {
            self.work.show((self.work.selected + 1) % n);
        }
        if pressed(ctx, Modifiers::CTRL, Key::PageUp)
            || pressed(ctx, Modifiers::CTRL | Modifiers::SHIFT, Key::Tab)
        {
            self.work.show((self.work.selected + n - 1) % n);
        }
    }
}

/// A path here with the home folder as `~`, as a person reads it.
pub fn home_short(path: &std::path::Path) -> String {
    match dirs::home_dir().and_then(|h| path.strip_prefix(h).ok().map(|r| r.to_path_buf())) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => path.display().to_string(),
    }
}

/// Show in Folder: the system's file manager, at what was saved. Nothing
/// downloaded is opened or run: only the folder is shown.
pub fn show_in_folder(path: &std::path::Path) {
    let spawned = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
    } else if cfg!(windows) {
        explorer_select(path)
    } else {
        let dir = path.parent().unwrap_or(path);
        std::process::Command::new("xdg-open").arg(dir).spawn()
    };
    if let Err(e) = spawned {
        tracing::warn!("could not show {} in its folder: {e}", path.display());
    }
}

/// `explorer /select,"<path>"`. Explorer reads its own command line: given
/// the usual quoting of the whole argument, which a path with a space gets
/// (`"/select,C:\...\a b.txt"`), it opens Documents instead. A Windows path
/// cannot hold a `"`, so quoting the path alone is safe.
fn explorer_select(path: &std::path::Path) -> std::io::Result<std::process::Child> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut select = std::ffi::OsString::from("/select,\"");
        select.push(path);
        select.push("\"");
        std::process::Command::new("explorer")
            .raw_arg(select)
            .spawn()
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

/// What the strip's plus opens on the computer in front.
enum Picked {
    Screen,
    Terminal,
    Files,
    Kept,
}

fn corner(r: f32) -> CornerRadius {
    CornerRadius::same(r.round().clamp(0.0, 255.0) as u8)
}
