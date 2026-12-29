//! What a phone or tablet has open, and how it is laid out: several
//! computers' screens, terminals and files in one set, as the desktop app
//! has them in one strip of tabs.
//!
//! The app keeps the live things (a session, a terminal, a file list) by
//! the id this set gives each; the set keeps their order, which one is in
//! front, and the rules every phone and tablet app shares:
//!
//! - A computer's screen opens once: opening it again shows the one that
//!   is open. So do its files. A terminal is a new one each time.
//! - Keys, the clipboard, sound and game controllers follow the screen in
//!   front ([`OpenView::keys_to`]): the one shown alone, or the one last
//!   touched when they are side by side.
//! - Side by side shows every open screen at once, on a window with the
//!   room for it ([`OpenSet::set_room`]): a tablet, not a phone. Connect
//!   All opens a group that way.
//! - The side panel puts the terminal or the files of the computer in
//!   front beside its screen, on the same windows.
//! - The strip shows the computer in front alone ([`OpenSet::strip`]): its
//!   screen, its terminals, its files. Going to a computer brings back
//!   what was last in front there ([`OpenSet::show_computer`]). Next and
//!   previous go through everything open, one computer's after another's.
//! - Closing the one in front shows its neighbor in the strip; the last of
//!   a computer's, the one beside it on another.
//! - Full screen gives the screen in front the whole display, the strip,
//!   the side panel and the system's bars away ([`OpenSet::set_full_screen`]).
//!   On a phone a screen in front always has it; on a tablet it is a
//!   choice, and it lasts while a screen is in front.
//!
//! The folds' rules are here too. [`laptop_split`]: where a foldable
//! stood up like a laptop puts the thing in front and the keys
//! ([`crate::laptop_deck`] lays out the keys). [`workspace_room`]: which
//! windows have room for side by side and the side panel (a tablet or a
//! foldable opened out, never the laptop pose, whose screen in front takes
//! the half above the crease whole). [`clear_of_crease`]: where a control
//! floating over the window goes so a half-open crease never crosses it.
//!
//! No I/O and nothing of one platform: the iPhone and iPad app draws this
//! with SwiftUI, an Android app with Compose.

use pace_network::lock::Locked;
use std::sync::{Arc, Mutex};

/// What an open thing is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum OpenKind {
    /// A computer's screen: a session.
    Screen,
    /// A terminal on a computer: a kept shell.
    Terminal,
    /// A computer's files.
    Files,
}

/// What the side panel shows beside a screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PanelKind {
    /// The computer's terminal.
    Terminal,
    /// The computer's files.
    Files,
}

/// One open thing, as the strip and the switcher show it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OpenItem {
    /// Its number, for the calls that act on one open thing.
    pub id: u64,
    /// What it is: a screen, a terminal, files.
    pub kind: OpenKind,
    /// The computer, by its name in the fleet.
    pub computer: String,
    /// The computer as people named it ("Family PC"), for the words of its
    /// menus: "Files on Family PC".
    pub shown: String,
    /// What its tab says: "studio", and "studio 2" for a second terminal
    /// there.
    pub title: String,
    /// What it is, for a screen reader and the switcher's second line:
    /// "Screen", "Terminal", "Files".
    pub what: String,
    /// What its close button does, said whole: "Disconnect studio",
    /// "Close studio 2; its terminal keeps running".
    pub close: String,
    /// It is the one in front.
    pub front: bool,
}

/// The set as it stands: what to draw.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OpenView {
    /// In the strip's order.
    pub items: Vec<OpenItem>,
    /// The one in front; none when nothing is open.
    pub front: Option<u64>,
    /// Every screen is shown side by side now.
    pub grid: bool,
    /// The button that changes that is offered: two screens or more, on
    /// a window with room.
    pub can_grid: bool,
    /// What that button does: "Show All Side by Side" or "One at a Time".
    pub grid_label: String,
    /// The side panel beside the screen in front, when shown.
    pub panel: Option<PanelKind>,
    /// The side panel is offered: one screen is shown alone, on a window
    /// with room.
    pub can_panel: bool,
    /// What the side panel's button says.
    pub panel_label: String,
    /// The screen in front has the whole display, chosen on a window with
    /// room: no strip, no side panel, the system's bars away. A phone's
    /// screen in front has it without choosing, so this stays false there.
    pub full_screen: bool,
    /// Full Screen is offered: a screen is in front, on a window with room.
    pub can_full_screen: bool,
    /// What that button says: "Full Screen" or "Exit Full Screen".
    pub full_screen_label: String,
    /// The screen that keys, the clipboard, sound and controllers go to;
    /// none while a terminal or files are in front.
    pub keys_to: Option<u64>,
    /// How many screens are open.
    pub screens: u32,
    /// For the Fleet page while things are open behind it: "studio is
    /// open", "studio and 2 more are open".
    pub summary: String,
}

/// The words of the strip and the switcher that are the same whatever is
/// open, so every app says them alike.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OpenWords {
    /// The switcher's title.
    pub open: String,
    /// Back to the open things, from the Fleet page.
    pub show: String,
    /// Back to the pages, the open things staying open.
    pub show_fleet: String,
    /// The switcher's list of the fleet's other computers.
    pub open_another: String,
    /// A screen in a window of its own (a tablet).
    pub new_window: String,
    /// A screen shown alone, from its tile.
    pub show_alone: String,
    /// The side panel's two choices.
    pub panel_terminal: String,
    /// The side panel's choice of files.
    pub panel_files: String,
    /// The switcher's hint on a phone.
    pub swipe_hint: String,
    /// The screen alone on the whole display, and back: a tab's menu and
    /// the Session Bar name them so.
    pub full_screen: String,
    /// Full screen, said once on a device the first time it is chosen
    /// there: how to come back. A title and one more line.
    pub full_screen_hint: Vec<String>,
    /// A screen on a display plugged into the tablet.
    pub external_on: String,
    /// Taking a screen off the plugged-in display.
    pub external_off: String,
    /// What that display says while no screen is shown on it.
    pub external_idle: String,
}

/// The fixed words of the strip and the switcher.
#[uniffi::export]
pub fn open_words() -> OpenWords {
    OpenWords {
        open: "Open".into(),
        show: "Show".into(),
        show_fleet: "Show Your Fleet".into(),
        open_another: "Open Another Computer".into(),
        new_window: "Open in New Window".into(),
        show_alone: "Show Alone".into(),
        panel_terminal: "Terminal".into(),
        panel_files: "Files".into(),
        swipe_hint: "Swipe in from the left or right edge to go to the next one.".into(),
        full_screen: "Full Screen".into(),
        full_screen_hint: vec![
            "Full Screen".into(),
            "Tap the Session Bar's pill, then Exit Full Screen, to see your tabs again.".into(),
        ],
        external_on: "Show on the External Display".into(),
        external_off: "Show Here".into(),
        external_idle: "Open a computer's screen and it shows here.".into(),
    }
}

/// What the device says while a screen is on a display plugged into it:
/// a title and one more line.
#[uniffi::export]
pub fn on_external_says(computer: String, device: String) -> Vec<String> {
    vec![
        format!("{computer} is on the external display"),
        format!(
            "This {device} is its trackpad and keyboard: one finger moves the pointer, a tap clicks, two fingers scroll."
        ),
    ]
}

struct Item {
    id: u64,
    kind: OpenKind,
    computer: String,
    /// A second terminal on a computer is its 2nd.
    number: u32,
    /// What a person named it (a kept shell's name), shown in place of
    /// the computer's.
    given: Option<String>,
}

#[derive(Default)]
struct State {
    items: Vec<Item>,
    /// What a person reads as each computer's name ("Family PC"), by its
    /// name in the fleet, as the app said ([`OpenSet::name`]).
    shown: std::collections::HashMap<String, String>,
    front: Option<u64>,
    next_id: u64,
    grid: bool,
    panel: Option<PanelKind>,
    room: bool,
    /// Full screen was chosen, and no terminal or files came in front
    /// since.
    full: bool,
    /// What was last in front of each computer's.
    last: std::collections::HashMap<String, u64>,
}

impl State {
    fn index(&self, id: u64) -> Option<usize> {
        self.items.iter().position(|i| i.id == id)
    }

    fn find(&self, kind: OpenKind, computer: &str) -> Option<u64> {
        self.items
            .iter()
            .rev()
            .find(|i| i.kind == kind && i.computer == computer)
            .map(|i| i.id)
    }

    fn screens(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.kind == OpenKind::Screen)
            .count()
    }

    fn front_kind(&self) -> Option<OpenKind> {
        let front = self.front?;
        self.items.iter().find(|i| i.id == front).map(|i| i.kind)
    }

    fn add(&mut self, kind: OpenKind, computer: &str) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        // A second terminal on a computer is "studio 2"; the lowest
        // number not in use, so a closed tab's number comes back.
        let taken: Vec<u32> = self
            .items
            .iter()
            .filter(|i| i.kind == kind && i.computer == computer)
            .map(|i| i.number)
            .collect();
        let number = (1u32..).find(|n| !taken.contains(n)).unwrap_or(1);
        // Beside the others of its computer, so what is next to it in the
        // strip is next to it for a swipe too.
        let at = self
            .items
            .iter()
            .rposition(|i| i.computer == computer)
            .map_or(self.items.len(), |last| last + 1);
        self.items.insert(
            at,
            Item {
                id,
                kind,
                computer: computer.to_owned(),
                number,
                given: None,
            },
        );
        id
    }

    /// What a person reads as `computer`'s name.
    fn shown(&self, computer: &str) -> String {
        self.shown
            .get(computer)
            .cloned()
            .unwrap_or_else(|| computer.to_owned())
    }

    /// An item's own title, before tabs that share one are told apart.
    fn base_title(&self, item: &Item) -> String {
        let shown = self.shown(&item.computer);
        if let Some(given) = &item.given {
            return format!("{shown} \u{b7} {given}");
        }
        if item.number > 1 {
            format!("{shown} {}", item.number)
        } else {
            shown
        }
    }

    /// Every item's title: its own, or, where tabs of different kinds would
    /// read the same ("studio" for its screen, its terminal and its
    /// files), with what each is after it ("studio · Terminal"), as the
    /// desktop's tabs are told apart.
    fn titles(&self) -> Vec<String> {
        let base: Vec<String> = self.items.iter().map(|i| self.base_title(i)).collect();
        self.items
            .iter()
            .zip(&base)
            .map(|(item, title)| {
                if base.iter().filter(|t| *t == title).count() > 1 {
                    format!("{title} \u{b7} {}", what(item.kind))
                } else {
                    title.clone()
                }
            })
            .collect()
    }

    /// Something came to the front. Full screen lasts while a screen is
    /// there: a terminal or the files coming forward, or nothing being
    /// open, ends it.
    fn came_forward(&mut self) {
        if self.front_kind() != Some(OpenKind::Screen) {
            self.full = false;
        }
        if let Some(item) = self.items.iter().find(|i| Some(i.id) == self.front) {
            self.last.insert(item.computer.clone(), item.id);
        }
    }

    /// The strip of the computer in front.
    fn strip(&self) -> Option<Strip> {
        let front = self.items.iter().find(|i| Some(i.id) == self.front)?;
        Some(Strip {
            computer: front.computer.clone(),
            shown: self.shown(&front.computer),
            tabs: self
                .items
                .iter()
                .filter(|i| i.computer == front.computer)
                .map(|i| StripTab {
                    id: i.id,
                    kind: i.kind,
                    label: strip_label(i.kind, i.given.clone(), i.number),
                    front: i.id == front.id,
                })
                .collect(),
        })
    }

    fn grid_shown(&self) -> bool {
        self.grid && self.room && self.screens() >= 2 && self.front_kind() == Some(OpenKind::Screen)
    }

    fn view(&self) -> OpenView {
        let front_kind = self.front_kind();
        let full = self.full && self.room && front_kind == Some(OpenKind::Screen);
        let grid = !full && self.grid_shown();
        let can_panel = self.room && !grid && !full && front_kind == Some(OpenKind::Screen);
        let names: Vec<String> = {
            let mut seen: Vec<&str> = Vec::new();
            for item in &self.items {
                if !seen.contains(&item.computer.as_str()) {
                    seen.push(&item.computer);
                }
            }
            seen.into_iter().map(|c| self.shown(c)).collect()
        };
        let summary = match names.as_slice() {
            [] => String::new(),
            [one] => format!("{one} is open"),
            [one, two] => format!("{one} and {two} are open"),
            [one, rest @ ..] => format!("{one} and {} more are open", rest.len()),
        };
        let titles = self.titles();
        OpenView {
            items: self
                .items
                .iter()
                .zip(titles)
                .map(|(i, title)| {
                    let own = self.base_title(i);
                    OpenItem {
                        id: i.id,
                        kind: i.kind,
                        computer: i.computer.clone(),
                        shown: self.shown(&i.computer),
                        title,
                        what: what(i.kind).into(),
                        close: match i.kind {
                            OpenKind::Screen => format!("Disconnect {own}"),
                            OpenKind::Terminal => {
                                format!("Close {own}; its terminal keeps running")
                            }
                            OpenKind::Files => format!("Close {own}'s files"),
                        },
                        front: self.front == Some(i.id),
                    }
                })
                .collect(),
            front: self.front,
            grid,
            can_grid: self.room && !full && self.screens() >= 2,
            grid_label: if self.grid {
                "One at a Time"
            } else {
                "Show All Side by Side"
            }
            .into(),
            panel: self.panel.filter(|_| can_panel),
            can_panel,
            panel_label: "Terminal and Files Beside the Screen".into(),
            full_screen: full,
            can_full_screen: self.room && front_kind == Some(OpenKind::Screen),
            full_screen_label: if full {
                "Exit Full Screen"
            } else {
                "Full Screen"
            }
            .into(),
            keys_to: self.front.filter(|_| front_kind == Some(OpenKind::Screen)),
            screens: self.screens() as u32,
            summary,
        }
    }
}

/// What an open thing is, in a word.
fn what(kind: OpenKind) -> &'static str {
    match kind {
        OpenKind::Screen => "Screen",
        OpenKind::Terminal => "Terminal",
        OpenKind::Files => "Files",
    }
}

/// The set of open things of one window.
#[derive(uniffi::Object, Default)]
pub struct OpenSet {
    state: Mutex<State>,
}

#[uniffi::export]
impl OpenSet {
    /// A set with nothing open.
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Whether the window has room for screens side by side and for the
    /// side panel ([`workspace_room`] decides): a tablet's window at its
    /// regular width, not a phone, a tablet's narrow one or a foldable
    /// stood up like a laptop. Without room the choices stay as they were
    /// made and are not shown.
    pub fn set_room(&self, room: bool) {
        self.state.locked().room = room;
    }

    /// Opens a computer's screen, terminal or files and brings it to the
    /// front. A screen or the files already open are shown, not opened
    /// twice; `opened` in the answer says which it was, so the app starts
    /// a session only for a new one.
    pub fn open(&self, kind: OpenKind, computer: String) -> Opened {
        let mut s = self.state.locked();
        if kind != OpenKind::Terminal
            && let Some(id) = s.find(kind, &computer)
        {
            s.front = Some(id);
            s.came_forward();
            return Opened { id, opened: false };
        }
        let id = s.add(kind, &computer);
        s.front = Some(id);
        s.came_forward();
        Opened { id, opened: true }
    }

    /// The same without bringing it to the front, for tabs that come
    /// back when the app starts: the first one still goes in front when
    /// nothing else is.
    pub fn open_behind(&self, kind: OpenKind, computer: String) -> Opened {
        let mut s = self.state.locked();
        if kind != OpenKind::Terminal
            && let Some(id) = s.find(kind, &computer)
        {
            return Opened { id, opened: false };
        }
        let id = s.add(kind, &computer);
        if s.front.is_none() {
            s.front = Some(id);
            s.came_forward();
        }
        Opened { id, opened: true }
    }

    /// Connect All: opens these computers' screens, each once, and shows
    /// them: side by side where there is room and more than one, else the
    /// first with the others behind it. The answers are in the order
    /// given.
    pub fn open_all(&self, computers: Vec<String>) -> Vec<Opened> {
        let mut s = self.state.locked();
        let mut out = Vec::with_capacity(computers.len());
        for computer in &computers {
            match s.find(OpenKind::Screen, computer) {
                Some(id) => out.push(Opened { id, opened: false }),
                None => {
                    let id = s.add(OpenKind::Screen, computer);
                    out.push(Opened { id, opened: true });
                }
            }
        }
        if let Some(first) = out.first() {
            s.front = Some(first.id);
            s.came_forward();
            if computers.len() > 1 && s.screens() > 1 {
                s.grid = true;
                s.full = false;
            }
        }
        out
    }

    /// The open thing of this kind on this computer, the last opened
    /// when there are several.
    pub fn find(&self, kind: OpenKind, computer: String) -> Option<u64> {
        self.state.locked().find(kind, &computer)
    }

    /// Brings one to the front. Among screens side by side, this is the
    /// touch that says where keys go.
    pub fn show(&self, id: u64) {
        let mut s = self.state.locked();
        if s.index(id).is_some() {
            s.front = Some(id);
            s.came_forward();
        }
    }

    /// Goes to a computer: brings back what was last in front there, and
    /// answers which it was; `None` when nothing on it is open.
    pub fn show_computer(&self, computer: String) -> Option<u64> {
        let mut s = self.state.locked();
        let last = s.last.get(&computer).copied();
        let id = last.filter(|id| s.index(*id).is_some()).or_else(|| {
            let mut its = s.items.iter().filter(|i| i.computer == computer);
            its.next().map(|i| i.id)
        })?;
        s.front = Some(id);
        s.came_forward();
        Some(id)
    }

    /// The strip: the computer in front and what is open on it; `None`
    /// while nothing is open.
    pub fn strip(&self) -> Option<Strip> {
        self.state.locked().strip()
    }

    /// A screen shown alone, from its tile.
    pub fn show_alone(&self, id: u64) {
        let mut s = self.state.locked();
        if s.index(id).is_some() {
            s.front = Some(id);
            s.grid = false;
            s.came_forward();
        }
    }

    /// The next one (`by` 1) or the one before (-1), around the ends: a
    /// swipe on a phone. Returns the one now in front.
    pub fn step(&self, by: i32) -> Option<u64> {
        let mut s = self.state.locked();
        let count = s.items.len() as i64;
        if count == 0 {
            return None;
        }
        let at = s.front.and_then(|f| s.index(f)).unwrap_or(0) as i64;
        let next = (at + by as i64).rem_euclid(count) as usize;
        s.front = Some(s.items[next].id);
        s.came_forward();
        s.front
    }

    /// Closes one. When it was in front, its neighbor comes forward: the
    /// one after it, or the one before when it was last.
    /// Calls an open thing by `title` from now on, after its computer's
    /// name ("studio · build"): a terminal whose kept shell a person
    /// named. Calling it again with the same name changes nothing.
    pub fn retitle(&self, id: u64, title: String) {
        let mut s = self.state.locked();
        if let Some(item) = s.items.iter_mut().find(|i| i.id == id) {
            item.given = Some(title);
        }
    }

    /// What a person reads as `computer`'s name ("Family PC"), for its
    /// tabs' titles: call it when opening one, with the name the fleet
    /// shows.
    pub fn name(&self, computer: String, shown: String) {
        self.state.locked().shown.insert(computer, shown);
    }

    /// Closes one open thing. The one beside it is in front next.
    pub fn close(&self, id: u64) {
        let mut s = self.state.locked();
        let Some(at) = s.index(id) else { return };
        let gone = s.items.remove(at);
        if s.last.get(&gone.computer) == Some(&id) {
            s.last.remove(&gone.computer);
        }
        if s.front == Some(id) {
            // `at` is the next one now.
            let before = at.checked_sub(1).and_then(|before| s.items.get(before));
            let beside: Vec<&Item> = s.items.get(at).into_iter().chain(before).collect();
            let next = beside
                .iter()
                .find(|i| i.computer == gone.computer)
                .or_else(|| beside.first());
            s.front = next.map(|i| i.id);
        }
        s.came_forward();
    }

    /// Side by side, or one at a time. Side by side ends full screen.
    pub fn set_grid(&self, on: bool) {
        let mut s = self.state.locked();
        s.grid = on;
        if on {
            s.full = false;
        }
    }

    /// Full screen for the screen in front, or back to the strip: shown
    /// alone, so side by side ends. Only a screen in front takes it.
    pub fn set_full_screen(&self, on: bool) {
        let mut s = self.state.locked();
        s.full = on && s.front_kind() == Some(OpenKind::Screen);
        if s.full {
            s.grid = false;
        }
    }

    /// The side panel: the terminal or the files of the computer in
    /// front, or none.
    pub fn set_panel(&self, panel: Option<PanelKind>) {
        self.state.locked().panel = panel;
    }

    /// What is open now, as the strip and the switcher show it.
    pub fn view(&self) -> OpenView {
        self.state.locked().view()
    }
}

/// The title row's strip: the name of the computer in front, then a tab
/// for each thing open on it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Strip {
    /// The computer, by its name in the fleet, and as people named it.
    pub computer: String,
    pub shown: String,
    pub tabs: Vec<StripTab>,
}

/// One tab of the strip.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StripTab {
    pub id: u64,
    pub kind: OpenKind,
    /// What it is; the computer's name stands before them all.
    pub label: String,
    pub front: bool,
}

/// What a tab of the strip says, beside its computer's name: "Screen",
/// "Files", a terminal's own name (`given`) where a person gave it one, else
/// "Terminal", and "Terminal 2" for the second.
#[uniffi::export]
pub fn strip_label(kind: OpenKind, given: Option<String>, number: u32) -> String {
    match given {
        Some(given) if kind == OpenKind::Terminal => given,
        _ if number > 1 => format!("{} {number}", what(kind)),
        _ => what(kind).into(),
    }
}

/// What [`OpenSet::open`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct Opened {
    /// The number of what was opened, or of what was already open.
    pub id: u64,
    /// It is new: the app starts its session, terminal or file list. Not
    /// set, the one already open was shown.
    pub opened: bool,
}

/// Where a fold crosses the app's window, in the window's points.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct Fold {
    /// The device is half open, not flat.
    pub half_open: bool,
    /// The crease, as the system reports it; its height is 0 for a
    /// hinge that hides nothing.
    pub x: f64,
    /// The crease's top edge.
    pub y: f64,
    /// The crease's width.
    pub width: f64,
    /// The crease's height; 0 for a hinge that hides nothing.
    pub height: f64,
}

/// The laptop pose: the screen above the crease, the keys and a trackpad
/// below it.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct LaptopSplit {
    /// The height of the room for the computer's screen, from the top of
    /// the container.
    pub top: f64,
    /// The gap kept clear over the crease.
    pub crease: f64,
    /// The height of the room below it, for the keys and the trackpad.
    pub bottom: f64,
}

/// The smallest half, in points, a laptop pose is worth splitting for:
/// below it the deck's keys would be too small to use.
const MIN_LAPTOP_HALF: f64 = 200.0;

/// Whether a session is laid out as a laptop: the device is half open
/// and its crease runs across the container, wider than it is tall, with
/// a useful half on each side. `container_y` and `container_height` are
/// where the session's own room sits in the window. None means the usual
/// layout: flat, folded the other way, or a half too small to use.
#[uniffi::export]
pub fn laptop_split(
    fold: Option<Fold>,
    container_y: f64,
    container_height: f64,
) -> Option<LaptopSplit> {
    let fold = fold?;
    if !fold.half_open || fold.width < fold.height {
        return None;
    }
    let top = fold.y - container_y;
    let crease = fold.height.max(0.0);
    let bottom = container_height - top - crease;
    if top < MIN_LAPTOP_HALF || bottom < MIN_LAPTOP_HALF {
        return None;
    }
    Some(LaptopSplit {
        top,
        crease,
        bottom,
    })
}

/// The least a window needs, in points, for screens side by side and for
/// the side panel: a tablet, a foldable opened out, not a phone held
/// either way (a large phone held sideways is wide but short).
const ROOM_WIDTH: f64 = 700.0;
const ROOM_HEIGHT: f64 = 480.0;

/// Whether a window `width` by `height` points has room for screens side
/// by side and for the side panel ([`OpenSet::set_room`]). A foldable
/// stood up like a laptop has none: the half above the crease is too
/// short for two pictures, the deck below serves the one in front, and
/// that one takes the half whole, as on a phone.
#[uniffi::export]
pub fn workspace_room(width: f64, height: f64, fold: Option<Fold>) -> bool {
    width >= ROOM_WIDTH && height >= ROOM_HEIGHT && laptop_split(fold, 0.0, height).is_none()
}

/// A rectangle in a window's points.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct PlaceRect {
    /// Its left edge.
    pub x: f64,
    /// Its top edge.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
}

/// How far a control moved off the crease keeps from it.
const CREASE_MARGIN: f64 = 8.0;

/// Where a control floating over the window (the Session Bar's pill or
/// its panel, the page dock, a dialog) goes so that a half-open fold's
/// crease never crosses it: `rect` as it is, when the device is flat or
/// the crease misses it; otherwise wholly on the side of the crease its
/// middle is on (the second, below or right, when it sits on it), 8
/// points from the crease, inside `bounds`, and narrowed (or made
/// shorter) to that side when it is larger. Scrolling content (a list, a
/// picture) may cross the crease; a control a finger aims at may not.
#[uniffi::export]
pub fn clear_of_crease(fold: Option<Fold>, rect: PlaceRect, bounds: PlaceRect) -> PlaceRect {
    let Some(fold) = fold.filter(|f| f.half_open) else {
        return rect;
    };
    let across = fold.width >= fold.height;
    // Along the axis the crease divides: (start, length) of the control,
    // of the crease, and of the bounds.
    let (start, length, crease_start, crease_length, lo, hi) = if across {
        (
            rect.y,
            rect.height,
            fold.y,
            fold.height,
            bounds.y,
            bounds.y + bounds.height,
        )
    } else {
        (
            rect.x,
            rect.width,
            fold.x,
            fold.width,
            bounds.x,
            bounds.x + bounds.width,
        )
    };
    let crease_end = crease_start + crease_length.max(0.0);
    let reach = (crease_start - CREASE_MARGIN, crease_end + CREASE_MARGIN);
    if start + length <= reach.0 || start >= reach.1 {
        return rect;
    }
    let middle = start + length / 2.0;
    let before = middle < (crease_start + crease_end) / 2.0;
    let (side_lo, side_hi) = if before { (lo, reach.0) } else { (reach.1, hi) };
    let room = (side_hi - side_lo).max(0.0);
    let length = length.min(room);
    let start = if before {
        (side_hi - length).min(start).max(side_lo)
    } else {
        start.max(side_lo).min(side_hi - length)
    };
    if across {
        PlaceRect {
            y: start,
            height: length,
            ..rect
        }
    } else {
        // A control narrowed to its side stays centered where it can.
        let x = if length < rect.width {
            side_lo + (room - length) / 2.0
        } else {
            start
        };
        PlaceRect {
            x,
            width: length,
            ..rect
        }
    }
}

/// The room a dialog or sheet is laid out in, inside `bounds`: all of it
/// on a flat device; right of the crease of one held as a book; and on
/// one stood up like a laptop, as iOS lays out its own: one that takes
/// typing (`typing`) above the crease, so the keyboard comes up below it
/// and the field and the keys face the person as a laptop's do; one that
/// only asks below it, under the fingers, where iOS puts an alert.
/// Android's dialogs use it; iOS keeps its sheets and alerts off the fold
/// itself.
#[uniffi::export]
pub fn dialog_room(fold: Option<Fold>, bounds: PlaceRect, typing: bool) -> PlaceRect {
    let Some(fold) = fold.filter(|f| f.half_open) else {
        return bounds;
    };
    let (top, bottom) = (bounds.y, bounds.y + bounds.height);
    if fold.width >= fold.height {
        let above = (fold.y - CREASE_MARGIN).clamp(top, bottom);
        let below = (fold.y + fold.height + CREASE_MARGIN).clamp(top, bottom);
        if typing {
            PlaceRect {
                height: above - top,
                ..bounds
            }
        } else {
            PlaceRect {
                y: below,
                height: bottom - below,
                ..bounds
            }
        }
    } else {
        let left = (fold.x + fold.width + CREASE_MARGIN).clamp(bounds.x, bounds.x + bounds.width);
        PlaceRect {
            x: left,
            width: bounds.x + bounds.width - left,
            ..bounds
        }
    }
}
