//! A host's monitors and which of them the picture shows (protocol
//! section 5.6). The host lists its monitors in `Welcome` and again in a
//! `monitors` message whenever the list or the choice changes; the viewer
//! asks for another with `choose_monitor`.
//!
//! A viewer may also ask for a screen of its own size (`Shown::Fitted`):
//! the host makes a virtual screen as large as the viewer's display and
//! shows that, so a tablet gets a tablet-shaped desktop and a computer
//! with no monitor has a screen at all. And it may ask the host to blank
//! its own monitors while the session lasts (the privacy screen). The
//! list says whether the host can do each, and when it cannot, why.
//!
//! A made screen joins the host's desktop one of two ways (`Join`): as its
//! main screen, or as one more beside the monitors it has.

use serde::{Deserialize, Serialize};

/// One monitor of the host, in the host's desktop coordinates: physical
/// pixels, with the origin wherever the host's system puts it (a monitor
/// left of or above the primary one can have negative coordinates).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Monitor {
    /// What a viewer remembers it by: stable while it stays plugged in,
    /// and across sessions as far as the host's system allows (the RandR
    /// monitor's name on X11, the display's device name on Windows, the
    /// display's ID on macOS).
    pub id: String,
    /// Its name for a person: the host's system's own, a port's read as
    /// [`shown_name`] reads it, and a place added to tell monitors of one
    /// model apart.
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// Whether the system calls it the primary (main) monitor. Absent
    /// means false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub primary: bool,
    /// Where the host's own display settings put it, in their units, where
    /// those are not its pixels: logical pixels on a scaled Wayland
    /// desktop, points on a Mac. A viewer draws its map of the monitors
    /// from these, so that it looks as the person arranged them, and takes
    /// the picture and the pointer from the pixels above. Absent where the
    /// system lays its desktop out in pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arranged: Option<Area>,
}

/// A monitor's name as a person reads it: the system's own when it names
/// the monitor ("DELL U2720Q", "Built-in Retina Display"), else, for the
/// name of the port it is plugged into (X11's `HDMI-1`, `DP-2`, `VNC-0`),
/// "Built-in Display" for a laptop's own panel and "Monitor 2" by its
/// place (`index`) in the host's list. A host sends every name already
/// read so, with One Screen keeping the name a monitor had among them all,
/// and a viewer reads what it is sent the same way (a name read so reads
/// the same again), so an older host's port names still read well.
pub fn shown_name(name: &str, index: usize) -> String {
    let port = !name.contains(' ')
        && name.chars().any(|c| c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '\\'));
    if !port {
        return crate::text::shown(name).into_owned();
    }
    let lower = name.to_ascii_lowercase();
    if ["edp", "lvds", "dsi"].iter().any(|p| lower.starts_with(p)) {
        "Built-in Display".to_owned()
    } else {
        format!("Monitor {}", index + 1)
    }
}

/// What the picture shows: one monitor, by its `id`, every monitor as
/// one picture (the whole desktop), or a screen the host makes for this
/// viewer, at the size of the viewer's own display (`Hello::display`, and
/// `Display` when it changes).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shown {
    All,
    Monitor(String),
    Fitted,
}

/// Whether a host can do something a viewer may ask of its screens, and
/// when it cannot, why: a sentence for a person, without a full stop,
/// that a viewer shows beside the choice it turns off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Offer {
    Yes,
    No(String),
}

impl Offer {
    /// Whether the host can make one.
    pub fn is_yes(&self) -> bool {
        matches!(self, Offer::Yes)
    }

    /// Why not, when it cannot.
    pub fn why_not(&self) -> Option<&str> {
        match self {
            Offer::Yes => None,
            Offer::No(why) => Some(why),
        }
    }
}

/// The privacy screen: the host's own monitors blanked while a viewer has
/// its screen open, so nobody in the room reads along.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Privacy {
    /// Whether the host's monitors are blanked now.
    pub on: bool,
    /// Whether the host can blank them.
    pub can: Offer,
}

/// One Screen: while a viewer has it on, the host's desktop has just one
/// screen. Every other monitor is turned off (mirrored onto it on a Mac,
/// where no display is turned off by a program), so every window is on
/// the one kept: the monitor shown when it was turned on, the screen made
/// for the viewer, or with every monitor shown the primary one. `sized`
/// also switches the kept monitor to the mode nearest the viewer's shape.
/// Everything goes back as it was when the viewer that asked leaves, and if
/// the host stops, crashes or the computer loses power before it can.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OneScreen {
    /// Whether the desktop has just one screen now.
    pub on: bool,
    /// Whether the kept monitor was switched to the viewer's shape.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sized: bool,
    /// What came of being sized, for a person, without a full stop: the
    /// mode taken ("2560 × 1600"), or why none was. Absent when sizing was
    /// not asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sized_note: Option<String>,
    /// Whether the host can do it.
    pub can: Offer,
    /// Why the last ask to turn it on did not, for a person, without a
    /// full stop: the device that asked says so, and does not ask again
    /// by itself. Absent once it is on or asked off, and when the last ask
    /// worked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

/// How a screen made for a viewer joins the host's desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Join {
    /// It becomes the main screen: the menu bar, Dock or taskbar come to
    /// it, and windows follow where the system moves them.
    Main,
    /// It is added beside the monitors, like a second monitor. Nothing
    /// moves; a person drags windows onto it.
    Beside,
}

/// What moves to a screen made the main one, in the words of the host's
/// system (`linux`, `windows`, `macos`), for a sentence that goes on "move
/// to it". A Mac moves its open windows too; the others leave them where
/// they are.
pub fn main_screen_moves(os: &str) -> &'static str {
    match os {
        "macos" => "menu bar and windows",
        "windows" => "taskbar and new windows",
        _ => "panel and new windows",
    }
}

/// What a person calls the thing a main screen takes from whoever is at
/// the computer, on the host's system: Title Case, for a dialog's title.
pub fn main_screen_bar(os: &str) -> &'static str {
    match os {
        "macos" => "Menu Bar",
        "windows" => "Taskbar",
        _ => "Panel",
    }
}

/// What a viewer's `Hello` says of what it asks to be shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Opens {
    /// `show`, `join` and `privacy` are only what this device remembers:
    /// what the computer remembers of its last session comes first.
    #[default]
    Remembered,
    /// The person chose them for this connection.
    Chosen,
    /// The device is opening the computer as a second screen for someone
    /// sitting at it: a made screen beside the monitors, nothing blanked,
    /// and nothing of it remembered as the computer's last choice.
    SecondScreen,
}

impl Opens {
    /// Whether this is the default, which the wire leaves out.
    pub fn is_remembered(&self) -> bool {
        *self == Opens::Remembered
    }
}

/// What the host opened from what it remembers of the last session on
/// this computer, for the viewer to say so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restored {
    /// What was remembered.
    pub wanted: Shown,
    /// Why it could not be shown, a sentence without a full stop. Absent
    /// when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why_not: Option<String>,
}

/// How the made screen joins the desktop, and which ways the host can.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Joining {
    /// How it joins now; with no made screen, how the viewer asked it to.
    /// Absent while there is neither: the host then decides when it makes
    /// one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<Join>,
    /// Whether it can be the main screen.
    pub main: Offer,
    /// Whether it can be added beside the host's monitors.
    pub beside: Offer,
    /// The viewer's remembered word was main, and someone is using the
    /// computer, so the screen was added beside its monitors instead. A
    /// viewer says so, with a way to make it main. Absent means no.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
}

impl Joining {
    /// The offer for one way of joining.
    pub fn offer(&self, how: Join) -> &Offer {
        match how {
            Join::Main => &self.main,
            Join::Beside => &self.beside,
        }
    }
}

/// The host's monitors and what the picture shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Monitors {
    /// Every monitor the host can show, in the system's order.
    pub monitors: Vec<Monitor>,
    /// What the picture shows now.
    pub shown: Shown,
    /// Whether the host can show every monitor as one picture. Absent
    /// means false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
    /// Whether what the picture shows was chosen on the host, in its
    /// system's own screen-sharing dialog (a Wayland desktop's portal),
    /// so a viewer cannot choose another. Absent means false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chosen_on_host: bool,
    /// The size, width then height, the host sends every monitor as one
    /// picture at when that is smaller than the desktop (`desktop`): scaled
    /// down to fit its encoder, the viewer's screen or the network. Absent
    /// means full size, or that the host cannot show them all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_size: Option<[u32; 2]>,
    /// Where the screen made for this viewer sits on the host's desktop,
    /// while there is one that is not among `monitors`. A viewer draws it
    /// at this place on its map, and every monitor as one picture holds it
    /// (`desktop`). Absent otherwise, and where the host cannot tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<Area>,
    /// Whether the host can make a screen the viewer's size
    /// (`Shown::Fitted`). Absent from a host that cannot say, which a
    /// viewer takes as no.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fitted: Option<Offer>,
    /// How a made screen joins the desktop. Absent from a host that makes
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<Joining>,
    /// The privacy screen: whether it is on, and whether the host can
    /// turn it on. Absent from a host that cannot say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy: Option<Privacy>,
    /// One Screen: whether the desktop has just one screen now, and
    /// whether the host can do that. Absent from a host that cannot say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub one_screen: Option<OneScreen>,
    /// Why the picture is black: what was chosen (`shown`) cannot be shown
    /// now, and the host sends nothing rather than a screen the viewer did
    /// not choose. A sentence without a full stop. A viewer says so over
    /// the picture, with a way to try again (asking for `shown` again).
    /// Absent while the picture shows what was chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withheld: Option<String>,
    /// The computer has no monitor of its own lit (a laptop with its lid
    /// closed and no monitor), so a screen made for a viewer is its main
    /// and only screen however it was asked to join: everything on the
    /// desktop moves to it. A host withholds a screen asked for beside
    /// its monitors until the viewer asks for it as the main one, which a
    /// viewer does once its person has agreed. Absent means no.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_screen: bool,
}

/// A rectangle of the host's desktop, in its physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Area {
    /// The first column past its right edge.
    pub fn right(&self) -> i32 {
        self.x + self.width as i32
    }

    /// The first row below its bottom edge.
    pub fn bottom(&self) -> i32 {
        self.y + self.height as i32
    }

    /// Whether the pixel at `x`, `y` lies in it.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// The pixel of this area nearest to (`x`, `y`), and how far away it
    /// is (squared, in pixels): 0 inside.
    pub fn nearest(&self, x: i32, y: i32) -> ((i32, i32), u64) {
        let nx = x.clamp(self.x, (self.right() - 1).max(self.x));
        let ny = y.clamp(self.y, (self.bottom() - 1).max(self.y));
        let (dx, dy) = ((x - nx) as i64, (y - ny) as i64);
        ((nx, ny), (dx * dx + dy * dy) as u64)
    }

    /// The smallest area holding every one of `areas` (empty for none).
    pub fn bounding(areas: impl IntoIterator<Item = Area>) -> Area {
        let mut it = areas.into_iter();
        let Some(first) = it.next() else {
            return Area::default();
        };
        let (mut l, mut t, mut r, mut b) = (first.x, first.y, first.right(), first.bottom());
        for a in it {
            (l, t) = (l.min(a.x), t.min(a.y));
            (r, b) = (r.max(a.right()), b.max(a.bottom()));
        }
        Area {
            x: l,
            y: t,
            width: (r - l).max(0) as u32,
            height: (b - t).max(0) as u32,
        }
    }
}

impl Monitor {
    /// Where it sits on the desktop.
    pub fn area(&self) -> Area {
        Area {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }
}

impl Monitors {
    /// The rectangle every monitor as one picture shows: the smallest one
    /// holding them all and an added screen, gaps between them included
    /// (black in the picture).
    pub fn desktop(&self) -> Area {
        Area::bounding(self.monitors.iter().map(Monitor::area).chain(self.added))
    }

    /// The monitor under a point of the all-monitors picture, given as a
    /// fraction (0 to 1) of its width and height: the one there, or none
    /// in a gap. Used by a viewer to go from the whole desktop to one
    /// monitor.
    pub fn at_fraction(&self, fx: f32, fy: f32) -> Option<usize> {
        let d = self.desktop();
        let x = d.x + (fx.clamp(0.0, 1.0) * d.width as f32) as i32;
        let y = d.y + (fy.clamp(0.0, 1.0) * d.height as f32) as i32;
        self.monitors.iter().position(|m| m.area().contains(x, y))
    }

    /// How much smaller than the desktop the all-monitors picture is sent,
    /// as a fraction of its width (1 at full size).
    pub fn all_scale(&self) -> f32 {
        match self.all_size {
            Some([w, _]) if self.desktop().width > 0 => {
                (w as f32 / self.desktop().width as f32).min(1.0)
            }
            _ => 1.0,
        }
    }

    /// This list with how a made screen joins the desktop.
    pub fn with_join(mut self, join: Option<Joining>) -> Self {
        self.join = join;
        self
    }

    /// The monitors' names with nothing that could break a line or move
    /// a cursor ([`crate::text::shown`]): they are the host's words. Ids
    /// stay as sent, since a choice names one.
    pub fn names_made_safe(mut self) -> Self {
        for m in &mut self.monitors {
            m.name = crate::text::shown(&m.name).into_owned();
        }
        // Why it cannot make a screen or blank its own is the host's
        // sentence, shown as it is.
        let safe = |offer: &mut Offer| {
            if let Offer::No(why) = offer {
                *why = crate::text::shown(why).into_owned();
            }
        };
        if let Some(fitted) = &mut self.fitted {
            safe(fitted);
        }
        if let Some(privacy) = &mut self.privacy {
            safe(&mut privacy.can);
        }
        if let Some(one) = &mut self.one_screen {
            safe(&mut one.can);
            if let Some(note) = &mut one.sized_note {
                *note = crate::text::shown(note).into_owned();
            }
        }
        if let Some(join) = &mut self.join {
            safe(&mut join.main);
            safe(&mut join.beside);
        }
        if let Some(why) = &mut self.withheld {
            *why = crate::text::shown(why).into_owned();
        }
        self
    }

    /// The monitor shown, when the picture shows one.
    pub fn current(&self) -> Option<&Monitor> {
        match &self.shown {
            Shown::All | Shown::Fitted => None,
            Shown::Monitor(id) => self.monitors.iter().find(|m| &m.id == id),
        }
    }

    /// Whether a viewer can choose among the host's own screens: more
    /// than one monitor, or one monitor and the whole desktop, and the
    /// choice is not the host's own. (A screen of the viewer's own size is
    /// another matter: a host that offers one makes it whoever chose its
    /// monitors, `can_fit`.)
    pub fn choosable(&self) -> bool {
        !self.chosen_on_host && self.choices().len() > 1
    }

    /// Whether a viewer has anything to show of the host's screens: a
    /// choice, or a screen of its own or the privacy screen, even one the
    /// host cannot do (the viewer then shows its reason).
    pub fn has_menu(&self) -> bool {
        self.choosable()
            || self.fitted.is_some()
            || self.privacy.is_some()
            || self.one_screen.is_some()
    }

    /// Whether the host's desktop has just one screen now (One Screen).
    pub fn one_screen_on(&self) -> bool {
        self.one_screen.as_ref().is_some_and(|o| o.on)
    }

    /// Whether the host makes a screen the viewer's size when asked.
    pub fn can_fit(&self) -> bool {
        self.fitted.as_ref().is_some_and(Offer::is_yes)
    }

    /// Whether the host's own monitors are blanked now.
    pub fn privacy_on(&self) -> bool {
        self.privacy.as_ref().is_some_and(|p| p.on)
    }

    /// What a viewer can choose among the host's own screens, in order:
    /// each monitor, then all of them where the host can. A screen of the
    /// viewer's size is not among them: it is made on asking, so "Next
    /// Monitor" does not step through it.
    pub fn choices(&self) -> Vec<Shown> {
        let mut out: Vec<Shown> = self
            .monitors
            .iter()
            .map(|m| Shown::Monitor(m.id.clone()))
            .collect();
        if self.all && self.monitors.len() + usize::from(self.added.is_some()) > 1 {
            out.push(Shown::All);
        }
        out
    }

    /// The choice after the one shown, wrapping round: what "Next
    /// Monitor" goes to.
    pub fn next(&self) -> Option<Shown> {
        self.next_from(&self.shown)
    }

    /// The choice after `from`, wrapping round: what "Next Monitor" goes
    /// to after `from` was asked for and before the host shows it.
    pub fn next_from(&self, from: &Shown) -> Option<Shown> {
        let choices = self.choices();
        if choices.len() < 2 {
            return None;
        }
        let at = choices.iter().position(|c| c == from);
        Some(choices[at.map_or(0, |i| (i + 1) % choices.len())].clone())
    }

    /// The monitor a host falls back to when what was asked for is not
    /// there: the primary one, else the first.
    pub fn fallback(&self) -> Option<&Monitor> {
        self.monitors
            .iter()
            .find(|m| m.primary)
            .or(self.monitors.first())
    }

    /// What plain remote desktop opens on, when nothing else was chosen:
    /// the computer's own monitors as they are set up. Every monitor as
    /// one picture where the viewer's screen (`viewer`, width and height
    /// in pixels, at `scale` percent) shows them at three quarters of their
    /// size or better, and otherwise the primary monitor, whose text stays
    /// readable. The scale counts: a phone has a laptop's pixels in a
    /// hand's width.
    pub fn standard(&self, viewer: Option<[u32; 2]>, scale: u32) -> Option<Shown> {
        let d = self.desktop();
        if let Some([w, h]) = viewer
            && self.all
            && self.monitors.len() > 1
            && d.width > 0
            && d.height > 0
        {
            let density = scale.max(100) as f32 / 100.0;
            let (long, short) = (w.max(h) as f32 / density, w.min(h) as f32 / density);
            if (long / d.width as f32).min(short / d.height as f32) >= 0.75 {
                return Some(Shown::All);
            }
        }
        self.fallback().map(|m| Shown::Monitor(m.id.clone()))
    }

    /// What a host reads when a viewer asks for `wanted`: that, when the
    /// host has it, else the primary monitor (or the whole desktop when
    /// there is no monitor to name). A screen made for the viewer that is
    /// not there resolves to a monitor too, which the host reads but never
    /// sends: a viewer that chose a made screen is sent that screen or a
    /// black picture (`withheld`).
    pub fn resolve(&self, wanted: &Shown) -> Shown {
        match wanted {
            Shown::All if self.all => Shown::All,
            Shown::Fitted if self.can_fit() => Shown::Fitted,
            Shown::Monitor(id) if self.monitors.iter().any(|m| &m.id == id) => wanted.clone(),
            _ => match self.fallback() {
                Some(m) => Shown::Monitor(m.id.clone()),
                None => Shown::All,
            },
        }
    }
}
