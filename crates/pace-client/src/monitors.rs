//! Which of a host's monitors a desktop shows, remembered per computer by
//! the host's key, so the next session opens on the same one. Kept in the
//! viewer's data directory as `monitors.json`: an object from host key to
//! choice, `"all"` or `{"monitor": "<id>"}`, as the wire has it. And the
//! words for a choice, in a menu and in a notice.
//!
//! Beside it, `screens.json` remembers for each computer whether this
//! device asked it for a screen of its own size and for the privacy
//! screen (`Screens`), so both are asked for again the next time.

use pace_network::Fingerprint;
use pace_protocol::monitor::{Area, Join, Monitors, Restored, Shown};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// A file of one thing remembered for each computer, by its host key,
/// held in memory while the program runs. A session asks and changes it
/// with its monitors' lock held, sometimes on the thread its connection
/// runs on, so neither waits for a disk: the file is read when a session
/// is about to open ([`Kept::open`], which also picks up what another
/// program of this device wrote since) and written behind each change,
/// on a thread of its own.
struct Kept<V> {
    path: PathBuf,
    all: Arc<Mutex<BTreeMap<String, V>>>,
}

impl<V> Clone for Kept<V> {
    fn clone(&self) -> Self {
        Self {
            path: self.path.clone(),
            all: self.all.clone(),
        }
    }
}

/// Every file of one kind this process has opened, each with the one
/// memory of it that all its sessions share.
type Opened<V> = Mutex<Vec<(PathBuf, Arc<Mutex<BTreeMap<String, V>>>)>>;

impl<V> Kept<V>
where
    V: Clone + serde::Serialize + serde::de::DeserializeOwned + Send + 'static,
{
    fn read(path: &Path) -> BTreeMap<String, V> {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Reads the file at `path` into the memory of it.
    fn open(path: PathBuf, opened: &Opened<V>) -> Self {
        let read = Self::read(&path);
        let mut opened = opened.lock().unwrap_or_else(|e| e.into_inner());
        let all = match opened.iter().find(|(at, _)| *at == path) {
            Some((_, all)) => {
                *all.lock().unwrap_or_else(|e| e.into_inner()) = read;
                all.clone()
            }
            None => {
                let all = Arc::new(Mutex::new(read));
                opened.push((path.clone(), all.clone()));
                all
            }
        };
        Self { path, all }
    }

    fn get(&self, host: Fingerprint) -> Option<V> {
        self.all
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&host.to_string())
            .cloned()
    }

    /// Remembers `value` for `host`, or nothing for it, and writes the
    /// file behind: what it holds for every other computer is kept as
    /// the file has it then, so two programs of this device do not undo
    /// each other. A file that cannot be written costs only the memory
    /// of it, so that is logged, not raised.
    fn set(&self, host: Fingerprint, value: Option<V>, what: &'static str) {
        let key = host.to_string();
        {
            let mut all = self.all.lock().unwrap_or_else(|e| e.into_inner());
            match &value {
                Some(value) => all.insert(key.clone(), value.clone()),
                None => all.remove(&key),
            };
        }
        let path = self.path.clone();
        pace_network::write_behind(move || {
            let mut all = Self::read(&path);
            match value {
                Some(value) => all.insert(key, value),
                None => all.remove(&key),
            };
            let written = serde_json::to_vec_pretty(&all)
                .map_err(std::io::Error::other)
                .and_then(|json| std::fs::write(&path, json));
            if let Err(e) = written {
                tracing::warn!("cannot remember {what}, in {}: {e}", path.display());
            }
        });
    }
}

/// The file of remembered choices.
#[derive(Clone)]
pub struct Remembered {
    kept: Kept<Shown>,
}

impl Remembered {
    /// The choices kept in the file at `path`, read now: call it where
    /// a read may wait, as a session is about to open.
    pub fn new(path: PathBuf) -> Self {
        static OPENED: Opened<Shown> = Mutex::new(Vec::new());
        Self {
            kept: Kept::open(path, &OPENED),
        }
    }

    /// What was last chosen for the host with this key.
    pub fn get(&self, host: Fingerprint) -> Option<Shown> {
        self.kept.get(host)
    }

    /// Remembers a choice for the host with this key.
    pub fn put(&self, host: Fingerprint, shown: &Shown) {
        self.kept
            .set(host, Some(shown.clone()), "the monitor chosen");
    }
}

/// What a device asked of each computer's screens beyond a monitor: a
/// screen of the device's own size, and the privacy screen. One file for
/// every client, in the device's data directory: an object from host key
/// to `{"fitted": bool, "privacy": bool}`.
#[derive(Clone)]
pub struct Screens {
    kept: Kept<Asked>,
}

/// What `Screens` remembers of one computer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Asked {
    /// A screen made at this device's size, instead of the computer's own.
    #[serde(default)]
    pub fitted: bool,
    /// The computer's own monitors blanked meanwhile.
    #[serde(default)]
    pub privacy: bool,
    /// One Screen: the computer keeps just the screen shown while this
    /// device is in (`monitor::OneScreen`), and with `one_screen_sized`
    /// gives it this device's shape.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub one_screen: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub one_screen_sized: bool,
    /// The picture preset chosen for this computer.
    #[serde(default)]
    pub preset: crate::preset::PicturePreset,
    /// It was chosen, `Balanced` included: until one is, the device's own
    /// default holds (`ConnectOptions::picture`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub preset_chosen: bool,
    /// Games was offered as play began here (`Session::take_games_offer`):
    /// it is offered once for each computer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub games_offered: bool,
    /// Statistics' line stays over the picture (Keep in View).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub statistics: bool,
    /// How a screen made for this device joins the computer's desktop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<Join>,
    /// A screen this device's size was offered as it went full screen
    /// (`fit_offer`): it is offered once for each computer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fit_offered: bool,
    /// Fit to Window or Actual Size, chosen in the Session Bar's More
    /// menu; unchosen, `fills` decides from the sizes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<PictureSize>,
}

/// How a desktop draws a picture smaller than the space it has: a choice
/// for each computer, in the Session Bar's More menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PictureSize {
    /// As large as the window or tab allows, keeping its shape.
    Fit,
    /// One of its pixels on one screen pixel.
    Actual,
}

impl PictureSize {
    /// Its row in the More menu.
    pub fn label(self) -> &'static str {
        match self {
            PictureSize::Fit => "Fit to Window",
            PictureSize::Actual => "Actual Size",
        }
    }
}

/// How much larger a picture would grow to fill a tab before it is drawn
/// larger with nothing chosen: it is then much smaller than the tab (a
/// 1280x720 screen in a 2200x1300 tab), and one stream pixel on one screen
/// pixel would leave a small picture in a large dark area.
pub const FILL_FROM: f64 = 1.4;

/// Whether a picture that stands for `picture` pixels (`stands_for`) is
/// drawn larger than that to fill `space`, in screen pixels: as chosen for
/// the computer (Fit to Window, Actual Size), else always in a space made
/// for it (`whole`: full screen, the viewer's own window), and in a tab
/// only when filling would make it at least [`FILL_FROM`] times as large.
/// A picture larger than its space is fitted into it either way. Every
/// desktop sizes its picture from this (docs/architecture.md, "Scaling and
/// Display Density").
pub fn fills(chosen: Option<PictureSize>, picture: [u32; 2], space: [u32; 2], whole: bool) -> bool {
    let [pw, ph] = picture.map(|v| f64::from(v.max(1)));
    let [sw, sh] = space.map(|v| f64::from(v.max(1)));
    let grows = (sw / pw).min(sh / ph);
    match chosen {
        Some(PictureSize::Fit) => grows > 1.0,
        Some(PictureSize::Actual) => false,
        None if whole => grows > 1.0,
        None => grows >= FILL_FROM,
    }
}

impl Screens {
    /// The choices kept in the file at `path`, read now: call it where
    /// a read may wait, as a session is about to open.
    pub fn new(path: PathBuf) -> Self {
        static OPENED: Opened<Asked> = Mutex::new(Vec::new());
        Self {
            kept: Kept::open(path, &OPENED),
        }
    }

    /// What this device asked of the computer with that host key; the
    /// defaults when it asked nothing.
    pub fn get(&self, host: Fingerprint) -> Asked {
        self.kept.get(host).unwrap_or_default()
    }

    /// Changes what is remembered for `host`.
    pub fn change(&self, host: Fingerprint, change: impl FnOnce(&mut Asked)) {
        let mut asked = self.get(host);
        change(&mut asked);
        self.kept.set(
            host,
            (asked != Asked::default()).then_some(asked),
            "what was asked of the computer's screens",
        );
    }
}

impl Remembered {
    /// The file beside this one that remembers the rest.
    pub fn screens(&self) -> Screens {
        Screens::new(self.kept.path.with_file_name("screens.json"))
    }
}

// Every word of the screen menu, in one place, for every app. The menu has
// two groups, by what a choice does to the computer: showing a monitor it
// has changes nothing; adding a screen changes its desktop until the last
// device leaves. "Monitor" is what the computer has, "added screen" what
// Pace Remote makes for a device.

/// Opening a computer as a second screen for someone sitting at it.
pub const SECOND_SCREEN: &str = "Use as a Second Screen";
/// What choosing it does.
pub const SECOND_SCREEN_HINT: &str = "This device becomes a screen beside the computer's own.";
/// The way back from an added screen, in a notice.
pub const SHOW_OWN: &str = "Show Its Own Monitor";
/// The way back from something else remembered, in a notice.
pub const SHOW_MAIN: &str = "Show Its Main Monitor";
/// The status beside the computer's name while the picture is an added
/// screen.
pub const ADDED_STATUS: &str = "Added Screen";
/// The way from an added screen held beside the monitors to the main one.
pub const MAKE_MAIN: &str = "Make It the Main Screen";
/// An added screen beside the computer's monitors.
const JOIN_BESIDE: &str = "Extra Screen Beside Monitors";
/// An added screen as the computer's main one.
const JOIN_MAIN: &str = "Extra Screen as Main";
/// A choice's name for the added screen, in a notice.
const ADDED: &str = "Added Screen";

/// The two ways an added screen joins the computer's desktop, as an app
/// names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum JoinWay {
    /// Beside the computer's own screens, which stay as they are.
    Beside,
    /// As the computer's main screen, where its windows open.
    Main,
}

impl From<JoinWay> for Join {
    fn from(way: JoinWay) -> Self {
        match way {
            JoinWay::Beside => Join::Beside,
            JoinWay::Main => Join::Main,
        }
    }
}

/// One way to add a screen, as a row of the menu.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct JoinRow {
    /// The way of joining this row chooses.
    pub way: JoinWay,
    /// The row's label.
    pub label: String,
    /// The sentence under it.
    pub hint: String,
    /// Whether the picture shows an added screen joined this way now. With
    /// the monitor rows, exactly one row of the menu is chosen.
    pub chosen: bool,
    /// Whether the computer can, and when it cannot, why, as a sentence.
    pub can: bool,
    /// Why the computer cannot, as a sentence; empty when it can.
    pub why_not: String,
    /// Whether pressing it does something. A row already chosen does
    /// nothing, except Beside while the computer holds a remembered Main
    /// there: pressing it settles on Beside for next time too.
    pub acts: bool,
}

/// One tile of the map of the computer's screens: a monitor, or the added
/// screen at its real place. Places are shares (0 to 1) of the map.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MapTile {
    /// The monitor's id; `None` for the added screen.
    pub monitor: Option<String>,
    /// Whether the picture shows it now.
    pub chosen: bool,
    /// Its left edge.
    pub x: f32,
    /// Its top edge.
    pub y: f32,
    /// Its width.
    pub width: f32,
    /// Its height.
    pub height: f32,
    /// What it says inside: the monitor's number ("1", "2"), as its rows
    /// name it ("Monitor 2"); empty for the added screen.
    pub label: String,
}

/// The screen menu for one computer: its words, the ways to add a screen
/// and the map.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ScreenMenu {
    /// The heading over the computer's own screens.
    pub own_heading: String,
    /// The sentence under that heading.
    pub own_hint: String,
    /// The heading over the ways to add a screen.
    pub add_heading: String,
    /// What an added screen is, or why this computer cannot make one.
    pub add_hint: String,
    /// Beside first, as it moves nothing. Empty from a computer that says
    /// nothing of added screens.
    pub add_rows: Vec<JoinRow>,
    /// The switch that blanks the computer's own monitors, checked while
    /// on, and what it does.
    pub privacy: String,
    /// What that switch does, as a sentence.
    pub privacy_hint: String,
    /// One Screen's switch, and what it does.
    pub one_screen: String,
    pub one_screen_hint: String,
    /// Its second switch, the shape of this device, and what that does.
    pub one_screen_sized: String,
    pub one_screen_sized_hint: String,
    /// The status to show beside the computer's name: "Added Screen" while
    /// the picture is one, otherwise empty.
    pub status: String,
    /// All Monitors' size as the menu shows it, an added screen counted.
    pub all_size: String,
    /// The tiles of the map, and its shape: the computer's monitors as its
    /// own display settings arrange them (in logical pixels on a scaled
    /// desktop, in points on a Mac), else in its pixels.
    pub tiles: Vec<MapTile>,
    /// The map's width, in those units.
    pub map_width: u32,
    /// The map's height, in those units.
    pub map_height: u32,
    /// Where each monitor is in the picture of every monitor, which is laid
    /// out in pixels, as shares of it, in the list's order: what a point of
    /// that picture is on. Only `monitor` and the places are set.
    pub places: Vec<MapTile>,
}

/// The menu for `host` (its name) on `os` (`linux`, `windows`, `macos`).
/// `second`: this device is the computer's second screen, whose added
/// screen is its own and goes when it disconnects; any other device's is
/// shared by every device that has the computer open.
pub fn screen_menu(host: &str, os: &str, list: &Monitors, second: bool) -> ScreenMenu {
    let cannot = why_not(list.fitted.as_ref());
    let (tiles, map_width, map_height) = map(list);
    let places = places(list);
    ScreenMenu {
        own_heading: format!("{host}'s Own Monitors"),
        own_hint: format!("Exactly as {host} is set up. Nothing changes on {host}."),
        add_heading: format!("Add a Screen to {host}"),
        add_hint: if !cannot.is_empty() {
            cannot
        } else if second {
            "Sized for this device. Removed when this device disconnects, and windows go back."
                .to_owned()
        } else {
            "Sized for this device. Removed when the last device disconnects, and windows go back."
                .to_owned()
        },
        add_rows: add_rows(host, os, list),
        privacy: format!("Blank {host}'s Monitors"),
        privacy_hint: "Nobody in the room can read along. Their keyboard and mouse still work."
            .to_owned(),
        one_screen: "One Screen While Connected".to_owned(),
        one_screen_hint: if os == "macos" {
            format!(
                "{host}'s other displays mirror the one you see while you're in, so every window \
                 is on one screen. They go back when you leave."
            )
        } else {
            format!(
                "{host} turns its other monitors off while you're in, so every window is on one \
                 screen. They come back when you leave."
            )
        },
        one_screen_sized: "Sized to This Device".to_owned(),
        one_screen_sized_hint: "That screen also takes this device's shape, where it has a mode \
                                for it."
            .to_owned(),
        status: if list.shown == Shown::Fitted && list.withheld.is_none() {
            ADDED_STATUS.to_owned()
        } else {
            String::new()
        },
        all_size: size(list, &Shown::All),
        tiles,
        map_width,
        map_height,
        places,
    }
}

fn add_rows(host: &str, os: &str, list: &Monitors) -> Vec<JoinRow> {
    if list.fitted.is_none() {
        return Vec::new();
    }
    let join = list.join.as_ref();
    // What is shown is one of the two: a host that does not say how it
    // joined has it beside the monitors.
    let chosen =
        (list.shown == Shown::Fitted).then(|| join.and_then(|j| j.now).unwrap_or(Join::Beside));
    let main_hint = format!(
        "The {} move to it, for anyone at {host}. Best when nobody's there.",
        pace_protocol::monitor::main_screen_moves(os)
    );
    [
        (
            JoinWay::Beside,
            JOIN_BESIDE,
            format!("Starts empty. Nothing on {host} moves."),
        ),
        (JoinWay::Main, JOIN_MAIN, main_hint),
    ]
    .into_iter()
    .map(|(way, label, hint)| {
        let offer = join.map(|j| j.offer(way.into()));
        let is_chosen = chosen == Some(way.into());
        let can = list.can_fit() && offer.is_none_or(|o| o.is_yes());
        let held = join.is_some_and(|j| j.held);
        JoinRow {
            way,
            label: label.to_owned(),
            hint,
            chosen: is_chosen,
            can,
            acts: can && (!is_chosen || held),
            // A computer that makes no screen says why once, under the
            // heading.
            why_not: if list.can_fit() {
                why_not(offer)
            } else {
                String::new()
            },
        }
    })
    .collect()
}

/// The map's tiles, and the size of the area they share: the monitors as
/// the computer's display settings arrange them where it says so, so the
/// map looks as the person set the desk up (a 4K monitor at 150% is no
/// larger there than its 2560 logical pixels), and in pixels otherwise. An
/// added screen's place is known in pixels only, so with one the map is in
/// pixels too.
fn map(list: &Monitors) -> (Vec<MapTile>, u32, u32) {
    let arranged: Option<Vec<Area>> = if list.added.is_none() {
        list.monitors.iter().map(|m| m.arranged).collect()
    } else {
        None
    };
    let areas = arranged.unwrap_or_else(|| list.monitors.iter().map(|m| m.area()).collect());
    tiles(list, &areas, list.added)
}

/// Where each monitor is in the picture of every monitor, in pixels.
fn places(list: &Monitors) -> Vec<MapTile> {
    let areas: Vec<Area> = list.monitors.iter().map(|m| m.area()).collect();
    let (mut places, ..) = tiles(list, &areas, list.added);
    places.retain(|p| p.monitor.is_some());
    for p in &mut places {
        (p.chosen, p.label) = (false, String::new());
    }
    places
}

/// Tiles for the monitors at `areas` (in the list's order) and an added
/// screen at `added`, as shares of the area they share, and its size.
fn tiles(list: &Monitors, areas: &[Area], added: Option<Area>) -> (Vec<MapTile>, u32, u32) {
    let d = Area::bounding(areas.iter().copied().chain(added));
    if d.width == 0 || d.height == 0 {
        return (Vec::new(), 0, 0);
    }
    let tile = |a: Area, monitor: Option<String>, chosen: bool, label: String| MapTile {
        monitor,
        chosen,
        x: (a.x - d.x) as f32 / d.width as f32,
        y: (a.y - d.y) as f32 / d.height as f32,
        width: a.width as f32 / d.width as f32,
        height: a.height as f32 / d.height as f32,
        label,
    };
    // A computer whose one screen was resized for this device has no
    // added tile: that monitor is what the picture shows.
    let only = list.shown == Shown::Fitted && list.added.is_none() && list.monitors.len() == 1;
    let mut tiles: Vec<MapTile> = list
        .monitors
        .iter()
        .zip(areas)
        .enumerate()
        .map(|(i, (m, &a))| {
            let chosen =
                only || list.shown == Shown::All || list.shown == Shown::Monitor(m.id.clone());
            tile(a, Some(m.id.clone()), chosen, (i + 1).to_string())
        })
        .collect();
    if let Some(added) = added {
        tiles.push(tile(
            added,
            None,
            list.shown == Shown::Fitted,
            String::new(),
        ));
    }
    (tiles, d.width, d.height)
}

/// The question before a screen becomes the main one of a computer
/// someone is using.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MainConfirm {
    /// The question.
    pub title: String,
    /// What saying yes does to the person at the computer.
    pub detail: String,
    /// The button that leaves things as they are.
    pub cancel: String,
    /// The button that goes ahead.
    pub confirm: String,
}

/// Its words for `host` on `os`.
pub fn main_confirm(host: &str, os: &str) -> MainConfirm {
    let bar = pace_protocol::monitor::main_screen_bar(os);
    MainConfirm {
        title: format!("Move {host}'s {bar} to This Device?"),
        detail: format!(
            "Anyone at {host} loses the {} until you disconnect.",
            pace_protocol::monitor::main_screen_moves(os)
        ),
        cancel: "Cancel".to_owned(),
        confirm: format!("Move the {bar}"),
    }
}

/// The question before an added screen becomes the only screen of a
/// computer with no monitor of its own lit (`Monitors::only_screen`): a
/// MacBook with its lid closed and no monitor.
pub fn only_confirm(host: &str, os: &str) -> MainConfirm {
    let what = match os {
        "macos" => "menu bar, Dock and windows",
        other => pace_protocol::monitor::main_screen_moves(other),
    };
    MainConfirm {
        title: format!("Use This Device as {host}'s Only Screen?"),
        detail: format!(
            "{host} has no screen of its own lit, so the added screen becomes its main and \
             only screen. Its {what} move here until you disconnect."
        ),
        cancel: "Cancel".to_owned(),
        confirm: "Use as the Only Screen".to_owned(),
    }
}

/// What a notice offers to do about what was restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RestoredAction {
    /// Go back to the computer's own monitor.
    ShowOwn,
    /// Make the added screen the main one.
    MakeMain,
}

/// What to say of a session opened on what the computer remembers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RestoredWords {
    /// What to say.
    pub text: String,
    /// A second line, or empty.
    pub detail: String,
    /// What the person can do about it, when there is something.
    pub action: Option<RestoredAction>,
    /// The action's button, or empty.
    pub action_label: String,
}

/// What to tell the person once a device used as a second screen is
/// connected: where the screen went and how to move it, or why there is
/// none.
pub fn second_screen_words(host: &str, list: &Monitors) -> RestoredWords {
    let (text, detail) = if let Some(why) = &list.withheld {
        (format!("{host} can't add a second screen"), sentence(why))
    } else if list.shown == Shown::Fitted && list.only_screen {
        (
            format!("This device is {host}'s only screen"),
            "Its desktop is here until you disconnect.".to_owned(),
        )
    } else if list.shown == Shown::Fitted {
        (
            format!("Added to the right of {host}'s monitors"),
            format!("Drag windows over. To move it, use {host}'s display settings."),
        )
    } else {
        (
            format!("{host} can't add a second screen"),
            why_not(list.fitted.as_ref()),
        )
    };
    RestoredWords {
        text,
        detail,
        action: None,
        action_label: String::new(),
    }
}

/// What to tell the person of how this session opened, once; `None` when
/// it opened the way any session would, which needs no words.
pub fn restored_words(host: &str, restored: &Restored, list: &Monitors) -> Option<RestoredWords> {
    // A picture that is black for want of the screen chosen says why in
    // its own panel.
    if list.withheld.is_some() {
        return None;
    }
    let plain = |text: String, detail: String| RestoredWords {
        text,
        detail,
        action: None,
        action_label: String::new(),
    };
    if let Some(why) = &restored.why_not {
        // One line: where it opened, and why not where it was last.
        return Some(plain(
            format!(
                "Opened on {}: {}",
                label(list, &list.shown),
                why.trim().trim_end_matches('.')
            ),
            String::new(),
        ));
    }
    let on_added = format!("Showing an added screen, not {host}'s own monitors");
    // The monitor a session opens on, named as it is: "main" only where
    // the computer calls one so (a desk with none primary opens on its
    // first, which is no main monitor).
    let back_label = match list.fallback() {
        Some(m) if !m.primary => format!("Show {}", m.name),
        _ => SHOW_MAIN.to_owned(),
    };
    let back = |text: String| RestoredWords {
        text,
        detail: String::new(),
        action: Some(RestoredAction::ShowOwn),
        action_label: back_label.clone(),
    };
    match &restored.wanted {
        Shown::Fitted if list.join.as_ref().is_some_and(|j| j.held) => Some(RestoredWords {
            text: on_added,
            detail: format!("Someone is using {host}, so it stayed beside their monitors."),
            action: Some(RestoredAction::MakeMain),
            action_label: MAKE_MAIN.to_owned(),
        }),
        Shown::Fitted => Some(RestoredWords {
            text: on_added,
            detail: "Removed when the last device disconnects.".to_owned(),
            action: Some(RestoredAction::ShowOwn),
            action_label: SHOW_OWN.to_owned(),
        }),
        Shown::All => Some(back("Opened on All Monitors, as last time".to_owned())),
        // The monitor any session opens on needs no words.
        Shown::Monitor(id) if list.fallback().is_some_and(|m| m.id == *id) => None,
        shown => Some(back(format!(
            "Opened on {}, as last time",
            label(list, shown)
        ))),
    }
}

/// What the panel over a black picture says when the screen this device
/// chose is not there (`Monitors::withheld`), from the host's reason.
pub fn withheld_words(why: &str) -> String {
    format!(
        "The computer couldn't make this device's screen, so it shows nothing in its place: {}.",
        why.trim().trim_end_matches('.')
    )
}

/// What the panel over a guest's black picture says when the computer
/// shows a screen the guest was not invited to see (`Monitors::withheld`,
/// in the list a guest of one monitor is sent), from the host's reason.
pub fn unseen_words(why: &str) -> String {
    pace_protocol::guest::words::unseen(why).detail
}

/// The title of that panel, on every platform.
pub fn unseen_title() -> String {
    pace_protocol::guest::words::unseen("").title
}

/// A host's reason as a sentence: its own words with a capital and a full
/// stop.
pub fn sentence(why: &str) -> String {
    pace_protocol::text::sentence(why)
}

/// Why the host cannot do what `offer` is about, as a sentence; empty
/// when it can, or does not say.
pub fn why_not(offer: Option<&pace_protocol::monitor::Offer>) -> String {
    offer
        .and_then(|o| o.why_not())
        .map(sentence)
        .unwrap_or_default()
}

/// What came of asking for an added screen joined `how`, in a notice's
/// lines; `None` while the host has not answered.
pub fn add_answered(how: Join, host: &str, os: &str, list: &Monitors) -> Option<Vec<String>> {
    if let Some(why) = &list.withheld {
        return Some(vec![
            format!("{host} can't add a screen right now"),
            sentence(why),
        ]);
    }
    let now = list.join.as_ref().and_then(|j| j.now);
    if list.shown == Shown::Fitted && now.is_none_or(|now| now == how) {
        return Some(match how {
            Join::Beside => vec![
                format!("Added a screen beside {host}'s monitors"),
                format!("It starts empty. Your windows stay on {host}'s monitors."),
            ],
            Join::Main => vec![
                format!("Added a main screen to {host}"),
                format!(
                    "The {} moved to it.",
                    pace_protocol::monitor::main_screen_moves(os)
                ),
            ],
        });
    }
    let why = list
        .fitted
        .as_ref()
        .and_then(|o| o.why_not())
        .or_else(|| list.join.as_ref().and_then(|j| j.offer(how).why_not()))?;
    Some(vec![
        format!("{host} can't add a screen that way"),
        sentence(why),
    ])
}

/// What to tell the person whose ask to turn on One Screen did not go
/// through: a notice's lines, the first saying what failed.
pub fn one_screen_failed(host: &str, why: &str) -> Vec<String> {
    vec![
        format!("Couldn't turn on One Screen on {host}"),
        sentence(why),
    ]
}

/// The privacy screen as the person asked for it, not yet heard back
/// about (`Session::take_privacy_answer`).
#[derive(Debug, Default)]
pub(crate) struct Pending {
    /// What was asked, on or off; `None` when nothing waits for an answer.
    pub(crate) privacy: Option<bool>,
}

impl Pending {
    /// What the host answered, in a notice's lines, when `list` answers
    /// what was asked; each answer is said once.
    pub(crate) fn answered(&mut self, host: &str, list: &Monitors) -> Option<Vec<String>> {
        match self.privacy {
            Some(true) if list.privacy_on() => {
                self.privacy = None;
                Some(vec![
                    format!("{host}'s monitors are blank"),
                    "They show again when the last device disconnects.".to_owned(),
                ])
            }
            Some(true) => {
                let why = list.privacy.as_ref().and_then(|p| p.can.why_not())?;
                self.privacy = None;
                Some(vec![
                    format!("{host} can't blank its monitors"),
                    sentence(why),
                ])
            }
            Some(false) if !list.privacy_on() => {
                self.privacy = None;
                Some(vec![
                    format!("{host}'s monitors show again"),
                    "Anyone in the room can see them.".to_owned(),
                ])
            }
            _ => None,
        }
    }
}

/// What a device offers as it goes full screen when the computer's
/// screen is not this display's shape or size, so the picture would be
/// scaled or framed by bars: a screen added at this display's size. The
/// apps show it as a notice with one button.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FitOffer {
    /// What is so: the two sizes.
    pub text: String,
    /// What the button would do.
    pub detail: String,
    /// The button's words.
    pub button: String,
}

/// Whether a screen of `own` pixels fills a display of `display` pixels
/// well enough to offer nothing: the same shape within 2% (no bars worth
/// a word) and a size within a quarter (scaled little).
pub fn fills_well(own: [u32; 2], display: [u32; 2]) -> bool {
    let [ow, oh, dw, dh] = [own[0], own[1], display[0], display[1]].map(|v| v.max(1) as f64);
    let shape = (ow / oh) / (dw / dh);
    let scale = ow / dw;
    (0.98..=1.02).contains(&shape) && (0.8..=1.25).contains(&scale)
}

/// The size in pixels of what the computer shows now, before it is made
/// smaller to send: a monitor's, or all of them as one picture. `None` for
/// a screen added at this device's size.
pub(crate) fn shown_size(list: &Monitors) -> Option<(u32, u32)> {
    match &list.shown {
        Shown::All => {
            let d = list.desktop();
            Some((d.width, d.height))
        }
        Shown::Monitor(id) => list
            .monitors
            .iter()
            .find(|m| &m.id == id)
            .map(|m| (m.width, m.height)),
        Shown::Fitted => None,
    }
    .filter(|&(w, h)| w > 0 && h > 0)
}

/// The offer for a computer whose picture is `list.shown`, going full
/// screen on a display of `display` pixels, if there is one to make: the
/// computer can add a screen, the picture is not one already, and the
/// screen shown does not fill this display well.
pub fn fit_offer(host: &str, list: &Monitors, display: [u32; 2]) -> Option<FitOffer> {
    if list.shown == Shown::Fitted || !list.can_fit() || display.contains(&0) {
        return None;
    }
    let own = <[u32; 2]>::from(shown_size(list)?);
    if fills_well(own, display) {
        return None;
    }
    Some(FitOffer {
        text: format!(
            "{host}'s screen is {} × {}, and this one is {} × {}.",
            own[0], own[1], display[0], display[1]
        ),
        detail: "A screen added at this size fills it, pixel for pixel.".to_owned(),
        button: "Add a Screen This Size".to_owned(),
    })
}

/// A choice's name in the menu and in notices: the monitor's name as the
/// host gives it, or All Monitors.
pub fn label(list: &Monitors, shown: &Shown) -> String {
    match shown {
        Shown::Fitted => ADDED.to_owned(),
        Shown::All => "All Monitors".to_owned(),
        // As a person reads it: "Monitor 2" for a port's name ("DP-2").
        Shown::Monitor(id) => list.monitors.iter().position(|m| &m.id == id).map_or_else(
            || pace_protocol::text::shown(id).into_owned(),
            |i| shown_name(&list.monitors[i].name, i),
        ),
    }
}

/// A choice's size in pixels, as the menu shows it beside the name: the
/// monitor's own, or the whole desktop's for All Monitors, with the share
/// of it the host sends when it sends it smaller ("5760 × 1080 at 50%").
pub fn size(list: &Monitors, shown: &Shown) -> String {
    let (w, h) = match shown {
        // Its size is this device's own, which the menu need not say.
        Shown::Fitted => return String::new(),
        Shown::All => {
            let d = list.desktop();
            (d.width, d.height)
        }
        Shown::Monitor(id) => list
            .monitors
            .iter()
            .find(|m| &m.id == id)
            .map_or((0, 0), |m| (m.width, m.height)),
    };
    match reduced(list, shown) {
        Some(percent) => format!("{w} × {h} at {percent}%"),
        None => format!("{w} × {h}"),
    }
}

/// The size a picture of `stream` pixels stands for: the host's own
/// size of what it shows, when the host sends that smaller (a preset that
/// favors motion holds the picture to about 1080p, a slow link or a busy
/// decoder takes a smaller rung, all monitors at once are fitted to the
/// encoder), so a viewer draws it as large as that screen and does not
/// shrink it to its pixels. The stream's own size when it is already the
/// screen's, when the list does not say (a screen made for this device is
/// its size already), or when the shapes differ, so a picture is never
/// stretched into another shape. Every viewer sizes its picture from this
/// (docs/architecture.md, "Scaling and Display Density").
pub fn stands_for(list: &Monitors, stream: [u32; 2]) -> [u32; 2] {
    let own = match &list.shown {
        Shown::Fitted => return stream,
        Shown::All => {
            let d = list.desktop();
            [d.width, d.height]
        }
        Shown::Monitor(id) => match list.monitors.iter().find(|m| &m.id == id) {
            Some(m) => [m.width, m.height],
            None => return stream,
        },
    };
    let [sw, sh] = stream;
    let [ow, oh] = own;
    if sw == 0 || sh == 0 || ow < sw || oh < sh || [ow, oh] == stream {
        return stream;
    }
    // A host fits its picture to sizes its encoder takes (a multiple of
    // 16 wide and 8 high), which bends the shape a little; more than that
    // is a picture of something else.
    let shape = (ow as f64 / oh as f64) / (sw as f64 / sh as f64);
    if (shape - 1.0).abs() > 0.03 {
        return stream;
    }
    own
}

/// How large the host sends every monitor as one picture, in percent of
/// the desktop, when it sends it smaller (to fit its encoder, this screen
/// or the network).
pub fn reduced(list: &Monitors, shown: &Shown) -> Option<u32> {
    let scale = list.all_scale();
    (*shown == Shown::All && scale < 0.995).then(|| (scale * 100.0).round().max(1.0) as u32)
}

/// A choice in a notice: its name and size, and for every monitor sent
/// smaller, by how much ("All Monitors, 5760 × 1080, sent at 50% to fit").
pub fn describe(list: &Monitors, shown: &Shown) -> String {
    match reduced(list, shown) {
        Some(percent) => {
            let d = list.desktop();
            format!(
                "{}, {} × {}, sent at {percent}% to fit",
                label(list, shown),
                d.width,
                d.height
            )
        }
        None if *shown == Shown::Fitted => label(list, shown),
        None => format!("{}, {}", label(list, shown), size(list, shown)),
    }
}

/// A monitor's name as a person reads it
/// ([`pace_protocol::monitor::shown_name`]).
pub(crate) use pace_protocol::monitor::shown_name;

#[cfg(test)]
mod tests {
    use super::*;
    use pace_protocol::monitor::Monitor;

    /// The picker draws a desk as its person arranged it: a portrait monitor
    /// each side of a 4K one at 150%, at their heights, the main one first
    /// and checked when shown. A point of the picture of every monitor is
    /// still read in pixels.
    #[test]
    fn the_map_is_drawn_as_the_desk_is_arranged() {
        let monitor = |id: &str, x, y, w, h, at: (i32, i32, u32, u32), primary| Monitor {
            id: id.into(),
            name: id.into(),
            x,
            y,
            width: w,
            height: h,
            primary,
            arranged: Some(Area {
                x: at.0,
                y: at.1,
                width: at.2,
                height: at.3,
            }),
        };
        let list = Monitors {
            monitors: vec![
                monitor("DP-3", 1080, 494, 3840, 2160, (1080, 329, 2560, 1440), true),
                monitor("DP-1", 0, 137, 1080, 1920, (0, 91, 1080, 1920), false),
                monitor("DP-2", 4920, 0, 1080, 1920, (3640, 0, 1080, 1920), false),
            ],
            shown: Shown::Monitor("DP-3".into()),
            all: false,
            chosen_on_host: false,
            all_size: None,
            added: None,
            fitted: None,
            join: None,
            privacy: None,
            one_screen: None,
            withheld: None,
            only_screen: false,
        };
        let menu = screen_menu("Desk", "linux", &list, false);
        assert_eq!((menu.map_width, menu.map_height), (4720, 2011));
        let [main, left, right] = &menu.tiles[..] else {
            panic!("{:?}", menu.tiles)
        };
        // Portraits are portrait, the 4K no taller than they are.
        assert!(left.height * 2011.0 > left.width * 4720.0);
        assert!(right.height * 2011.0 > right.width * 4720.0);
        assert!(main.height < left.height);
        // Where they are on the desk, and numbered as listed.
        assert!(left.x < main.x && main.x < right.x);
        assert!((left.y * 2011.0 - 91.0).abs() < 0.5 && (main.y * 2011.0 - 329.0).abs() < 0.5);
        assert_eq!(
            (main.label.as_str(), main.chosen, left.chosen),
            ("1", true, false)
        );
        // The picture of every monitor is in pixels: 6000 by 2654.
        assert!((menu.places[0].x * 6000.0 - 1080.0).abs() < 0.5);
        assert!((menu.places[0].height * 2654.0 - 2160.0).abs() < 0.5);
        // A host that says nothing of its arrangement is drawn in pixels.
        let mut plain = list.clone();
        for m in &mut plain.monitors {
            m.arranged = None;
        }
        assert_eq!(screen_menu("Desk", "linux", &plain, false).map_width, 6000);
    }
}
