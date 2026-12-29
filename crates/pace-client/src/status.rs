//! What a device of the fleet is and how it stands now, decided once for
//! every place that shows it: Home's cards, the sidebar, the Fleet table,
//! menus and the palette, on every platform.
//!
//! An app gathers what it knows of each device: who it is ([`FleetDevice`],
//! from the fleet's list, read when that changes) and how it stands
//! ([`DeviceNow`]: the last check, the session it holds, what Tailscale
//! says where the app can ask). [`statuses`] says what that comes to, and
//! [`Shown`] what to write and do about it: the lamp and the word, the
//! line of what it is, what a press does, and why not. `crate::home`
//! arranges them into pages.

use crate::{
    CardAct, FleetRole, HostCheck, LastPicture, LastSeen, NamedKind, Reach, flow::LampKind,
    last_seen_words, named_kind, open_on_label,
};
use pace_protocol::text::sentence_start;

/// What kind of machine a device is drawn as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DeviceKind {
    Desktop,
    Laptop,
    Server,
    Phone,
    Tablet,
}

impl DeviceKind {
    /// Its name, in Title Case.
    pub fn word(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop",
            Self::Laptop => "Laptop",
            Self::Server => "Server",
            Self::Phone => "Phone",
            Self::Tablet => "Tablet",
        }
    }

    /// Something held in a hand, for the Fleet table's filter.
    pub fn handheld(self) -> bool {
        matches!(self, Self::Phone | Self::Tablet)
    }

    /// What to draw a device as. `chassis`: what it said of itself
    /// (`desktop`, `laptop`, `server`), or empty. `os`: its system, or
    /// empty. `named`: its names, which say it where it hasn't. A tower
    /// that serves is a desktop to its firmware, so a name that says server
    /// stays one; a name never makes a laptop of a desktop.
    pub fn of(chassis: &str, os: &str, named: &str, computer: bool) -> Self {
        let name = named_kind(named.to_owned());
        match chassis {
            "laptop" => return Self::Laptop,
            "server" => return Self::Server,
            "desktop" if name != NamedKind::Server => return Self::Desktop,
            _ => {}
        }
        match (os.to_lowercase().as_str(), name) {
            ("ios" | "ipados" | "android", NamedKind::Tablet) => Self::Tablet,
            ("android", _) if named.to_lowercase().contains("pad") => Self::Tablet,
            ("ios" | "ipados" | "android", _) => Self::Phone,
            (_, NamedKind::Server) => Self::Server,
            (_, NamedKind::Laptop) => Self::Laptop,
            (_, _) if computer => Self::Desktop,
            ("", NamedKind::Phone) => Self::Phone,
            ("", NamedKind::Tablet) => Self::Tablet,
            _ => Self::Laptop,
        }
    }
}

/// A device of the fleet: who it is, as the fleet's list has it, with what
/// this device remembers of it. `Device::fleet_devices` makes them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FleetDevice {
    /// Its name in the fleet: what opens it.
    pub name: String,
    /// What a person reads as its name.
    pub label: String,
    /// It shares a screen: the others open it.
    pub computer: bool,
    pub this_device: bool,
    pub role: FleetRole,
    pub kind: DeviceKind,
    /// Its system (`linux`, `windows`, `macos`, `ios`, `android`), or empty
    /// while it hasn't said.
    pub os: String,
    /// The groups it is in.
    pub groups: Vec<String>,
    /// It said it can be woken.
    pub wakeable: bool,
    /// What it last said when it answered here.
    pub seen: Option<LastSeen>,
    /// When something on it was last opened from here, in Unix seconds.
    pub opened: Option<u64>,
    /// Its last picture, when one is kept.
    pub picture: Option<LastPicture>,
}

/// What a session from here with a computer's screen is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SessionNow {
    /// No picture yet.
    Connecting,
    /// It shows its picture.
    Live,
    /// It dropped, or went quiet, and is coming back.
    Reconnecting,
    /// It is connected, and the computer sends no picture.
    NoPicture,
}

/// What Tailscale's list says of a device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum TailnetSays {
    /// This app can't read that list (a phone).
    #[default]
    NotRead,
    /// No device in it can honestly be matched to this one, or there is
    /// none to read now.
    Unmatched,
    /// The fleet knows its tailnet address, and the list has no device
    /// there.
    Unlisted,
    Online,
    Offline,
}

/// How a device stands now, as far as the app knows. One the app says
/// nothing of stands as one not checked yet.
#[derive(Debug, Clone, uniffi::Record)]
pub struct DeviceNow {
    /// Whose this is, by its name in the fleet.
    pub name: String,
    /// The session with its screen open here; `None` without one, and once
    /// it ended.
    #[uniffi(default = None)]
    pub session: Option<SessionNow>,
    /// Something on it is open here: its screen, a terminal, its files.
    #[uniffi(default = false)]
    pub open: bool,
    /// What is in front here is on it.
    #[uniffi(default = false)]
    pub front: bool,
    /// What the last check heard (`Device::check_hosts`); `None` before one
    /// was made.
    #[uniffi(default = None)]
    pub check: Option<HostCheck>,
    /// What went wrong in that check, in words for the person, where the
    /// app knows more than the check says.
    #[uniffi(default = "")]
    pub why: String,
    /// The first check of it is under way.
    #[uniffi(default = false)]
    pub checking: bool,
    /// It was asked to wake, and has not answered yet.
    #[uniffi(default = false)]
    pub waking: bool,
    /// What Tailscale's list says, where the app reads it.
    #[uniffi(default = None)]
    pub tailnet: Option<TailnetSays>,
    /// Whole days until its Tailscale key expires, where that is known.
    #[uniffi(default = None)]
    pub key_days: Option<i64>,
    /// A device that has this computer's own screen open now.
    #[uniffi(default = false)]
    pub viewing_here: bool,
    /// The person chose that a press opens a terminal on it.
    #[uniffi(default = false)]
    pub terminal_first: bool,
    /// The delay to it, in milliseconds, where the app knows one.
    #[uniffi(default = None)]
    pub delay_ms: Option<u32>,
}

impl DeviceNow {
    /// Nothing known of `name` yet.
    pub fn of(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            session: None,
            open: false,
            front: false,
            check: None,
            why: String::new(),
            checking: false,
            waking: false,
            tailnet: None,
            key_days: None,
            viewing_here: false,
            terminal_first: false,
            delay_ms: None,
        }
    }

    fn answers(&self) -> bool {
        matches!(&self.check, Some(c) if matches!(c.reach, Reach::Ready { .. }))
    }
}

/// How a device stands: its one status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DeviceStatus {
    ThisDevice,
    /// A session from here shows its picture.
    Open,
    /// A session from here is starting: no picture yet.
    Connecting,
    /// A session from here dropped, or went quiet, and is coming back.
    Reconnecting,
    /// A session from here is connected, and gets no picture.
    NoPicture,
    Ready,
    /// It answers, and other devices have its screen open. Opening it joins
    /// them.
    OpenElsewhere,
    /// Tailscale has it online, but it does not answer.
    NotSharing,
    /// It answered, and would not let this device in.
    NotAdmitted,
    /// It does not answer, it can be woken, and something else in the fleet
    /// does answer, so it is not this device that is cut off.
    Asleep,
    /// It does not answer.
    Offline,
    /// It does not answer, and Tailscale can't say whether it is on.
    NotAnswering,
    Checking,
    NotChecked,
    /// Asked to wake; waiting for it to answer.
    Waking,
    /// A device that only opens the others, on the tailnet now.
    Online,
    /// The fleet knows the device's tailnet address, and Tailscale's list
    /// has no device there.
    NotOnTailnet,
    /// Whether the device is online can't be told: it says nothing.
    Unsaid,
    /// A device with this computer's screen open now.
    Viewing,
}

impl DeviceStatus {
    /// It can be opened, beside whichever devices have it open already.
    pub fn answers(self) -> bool {
        matches!(self, Self::Ready | Self::OpenElsewhere)
    }

    /// A session from here is open on it, whatever it is doing.
    pub fn in_session(self) -> bool {
        matches!(
            self,
            Self::Open | Self::Connecting | Self::Reconnecting | Self::NoPicture
        )
    }

    /// It doesn't answer, as far as this device can tell.
    pub fn out_of_reach(self) -> bool {
        matches!(self, Self::Asleep | Self::Offline | Self::NotAnswering)
    }

    /// Something is under way: the spinner goes in the lamp's place.
    pub fn working(self) -> bool {
        matches!(self, Self::Connecting | Self::Reconnecting | Self::Waking)
    }

    /// Its lamp and its word. A word that names the devices it is open on,
    /// and one about its key, are [`Shown::word`]'s.
    pub fn said(self) -> (LampKind, &'static str) {
        use LampKind::{Idle, Live, Warning};
        match self {
            Self::ThisDevice => (Idle, "You're Here"),
            Self::Open => (Live, "Open Now"),
            Self::Connecting => (Warning, "Connecting"),
            Self::Reconnecting => (Warning, "Reconnecting"),
            Self::NoPicture => (Warning, "No Picture"),
            Self::Ready => (Live, "Ready"),
            Self::OpenElsewhere => (Live, "Open Elsewhere"),
            Self::NotSharing => (Warning, "Not Sharing"),
            Self::NotAdmitted => (Warning, "Not Admitted"),
            Self::Asleep => (Idle, "Asleep"),
            Self::Offline => (Idle, "Offline"),
            Self::NotAnswering => (Warning, "Not Answering"),
            Self::Checking => (Idle, "Checking"),
            Self::NotChecked => (Idle, "Not Checked"),
            Self::Waking => (Warning, "Waking"),
            Self::Online => (Live, "Online"),
            Self::NotOnTailnet => (Idle, "Not on Your Tailnet"),
            Self::Unsaid => (Idle, ""),
            Self::Viewing => (Live, "Viewing This Computer"),
        }
    }
}

/// How each of `devices` stands, in their order, from what `now` says of
/// each by name.
pub fn statuses(devices: &[FleetDevice], now: &[DeviceNow]) -> Vec<DeviceStatus> {
    // Something else in the fleet is heard, so silence is the computer's.
    let heard = |but: &str| {
        now.iter().any(|n| {
            n.name != but
                && (n.answers()
                    || n.session == Some(SessionNow::Live)
                    || n.tailnet == Some(TailnetSays::Online))
        })
    };
    devices
        .iter()
        .map(|d| match find(now, &d.name) {
            Some(n) => decide(d, n, heard(&d.name)),
            None => decide(d, &DeviceNow::of(""), false),
        })
        .collect()
}

pub(crate) fn find<'a>(now: &'a [DeviceNow], name: &str) -> Option<&'a DeviceNow> {
    now.iter().find(|n| n.name == name)
}

fn decide(d: &FleetDevice, n: &DeviceNow, heard: bool) -> DeviceStatus {
    use DeviceStatus as S;
    if d.this_device {
        return S::ThisDevice;
    }
    let tailnet = n.tailnet.unwrap_or_default();
    if !d.computer {
        return match tailnet {
            // Told on this computer's own pages, as on its sign.
            _ if n.viewing_here => S::Viewing,
            TailnetSays::Online => S::Online,
            TailnetSays::Offline => S::Offline,
            TailnetSays::Unlisted => S::NotOnTailnet,
            TailnetSays::NotRead | TailnetSays::Unmatched => S::Unsaid,
        };
    }
    if n.waking && !n.answers() {
        return S::Waking;
    }
    match n.session {
        Some(SessionNow::Live) => return S::Open,
        Some(SessionNow::Connecting) => return S::Connecting,
        Some(SessionNow::Reconnecting) => return S::Reconnecting,
        Some(SessionNow::NoPicture) => return S::NoPicture,
        None => {}
    }
    let silent = |otherwise| {
        if d.wakeable && heard {
            S::Asleep
        } else {
            otherwise
        }
    };
    match (n.check.as_ref().map(|c| &c.reach), tailnet) {
        (Some(Reach::Ready { open_on, guests }), _) if open_on.len() + guests.len() > 0 => {
            S::OpenElsewhere
        }
        (Some(Reach::Ready { .. }), _) => S::Ready,
        (_, TailnetSays::Offline) => silent(S::Offline),
        (Some(Reach::Refused { .. }), _) => S::NotAdmitted,
        (Some(Reach::Offline), TailnetSays::Online) => S::NotSharing,
        (Some(Reach::Offline), TailnetSays::NotRead) => silent(S::Offline),
        (Some(Reach::Offline), _) => silent(S::NotAnswering),
        (None, _) if n.checking => S::Checking,
        (None, _) => S::NotChecked,
    }
}

/// A device with how it stands, ready to say what a page writes and does.
#[derive(Clone, Copy)]
pub struct Shown<'a> {
    pub device: &'a FleetDevice,
    pub now: &'a DeviceNow,
    pub status: DeviceStatus,
    /// This computer is host only: it opens none of the others.
    pub barred: bool,
    /// A press still tries a computer the last check found silent: a
    /// phone's, whose check can be minutes old.
    pub tries: bool,
}

/// The days before a Tailscale key expires in which that is said.
const KEY_SOON: i64 = 30;

impl Shown<'_> {
    /// Another computer of the fleet: what Home and the sidebar list.
    pub fn openable(&self) -> bool {
        self.device.computer && !self.device.this_device
    }

    /// It answers, and may be opened from here.
    pub fn opens(&self) -> bool {
        self.openable() && !self.barred && self.status.answers()
    }

    /// Wake is what it needs now: silent, and it said it can be woken.
    pub fn can_wake(&self) -> bool {
        self.openable() && !self.barred && self.device.wakeable && self.status.out_of_reach()
    }

    fn key_days(&self) -> Option<i64> {
        self.now.key_days.filter(|days| *days <= KEY_SOON)
    }

    /// Its lamp and its word. A Tailscale key that expires within 30 days
    /// turns a live status amber and says so, because the computer drops
    /// off the tailnet then; `long` says when, where there is room.
    pub fn word(&self, long: bool) -> (LampKind, String) {
        let (lamp, word) = self.status.said();
        if let Some(days) = self.key_days()
            && lamp == LampKind::Live
        {
            let word = match days {
                d if d < 0 => "Key Expired".to_owned(),
                0 => "Key Expires Today".to_owned(),
                _ if !long => "Key Expiring".to_owned(),
                1 => "Key Expires in 1 Day".to_owned(),
                d => format!("Key Expires in {d} Days"),
            };
            let lamp = if days < 0 {
                LampKind::Failed
            } else {
                LampKind::Warning
            };
            return (lamp, word);
        }
        let word = match (self.status, &self.now.check) {
            (
                DeviceStatus::OpenElsewhere,
                Some(HostCheck {
                    reach: Reach::Ready { open_on, guests },
                    ..
                }),
            ) => open_on_label(open_on.clone(), guests.clone()),
            _ => word.to_owned(),
        };
        (lamp, word)
    }

    /// The delay beside a live status: "2 ms", or empty.
    pub fn delay(&self) -> String {
        let live = self.status.answers() || self.status == DeviceStatus::Open;
        self.now
            .delay_ms
            .filter(|_| live)
            .map_or_else(String::new, |ms| format!("{} ms", ms.max(1)))
    }

    /// What it is: "Linux desktop", "Mac laptop", "iPhone", or its kind
    /// alone until it said its system.
    pub fn about(&self) -> String {
        let (os, kind) = (self.device.os.to_lowercase(), self.device.kind);
        let system = match (os.as_str(), kind) {
            ("ios" | "ipados", DeviceKind::Tablet) => return "iPad".into(),
            ("ios" | "ipados", _) => return "iPhone".into(),
            ("", _) => return kind.word().into(),
            ("linux", _) => "Linux",
            ("windows", _) => "Windows",
            ("macos", _) => "Mac",
            ("android", _) => "Android",
            ("freebsd", _) => "FreeBSD",
            _ => self.device.os.as_str(),
        };
        format!("{system} {}", kind.word().to_lowercase())
    }

    /// What it last said, while that is what is shown of it: from when it
    /// stopped answering, and until the first check after a start.
    fn stale(&self) -> Option<&LastSeen> {
        use DeviceStatus as S;
        self.device.seen.as_ref().filter(|_| {
            self.openable()
                && (self.status.out_of_reach()
                    || matches!(self.status, S::NotSharing | S::Checking | S::NotChecked))
        })
    }

    /// Whether it said what it serves, and its SSH port when SSH is on: at
    /// the last check, else when it was last seen.
    fn ssh(&self) -> Option<Option<u16>> {
        let checked = self.now.check.as_ref().filter(|c| c.services_known);
        checked.map(|c| c.ssh_port).or_else(|| {
            let seen = self.device.seen.as_ref().filter(|s| s.ssh_known)?;
            (!self.status.answers()).then_some(seen.ssh_port)
        })
    }

    /// SSH is off there, so no terminal and no files open on it.
    pub fn ssh_off(&self) -> bool {
        self.ssh() == Some(None)
    }

    /// Whether its host runs an older version than this app.
    pub fn older(&self) -> bool {
        let version = |v: &str| semver::Version::parse(v).ok();
        let said = self.now.check.as_ref().is_some_and(|c| c.services_known);
        self.openable()
            && said
            && self
                .device
                .seen
                .as_ref()
                .and_then(|s| version(s.version.as_deref()?))
                .zip(version(pace_update::VERSION))
                .is_some_and(|(theirs, ours)| theirs < ours)
    }

    /// The line under its name, in parts, the ones that matter first, so a
    /// narrow card drops whole parts from the end: how old what is shown
    /// is, what it is, what will need attention. `whole` adds how it is
    /// reached and its version.
    pub fn line(&self, whole: bool) -> Vec<String> {
        let mut parts = Vec::new();
        if let Some(seen) = self.stale() {
            parts.push(last_seen_words(seen.at));
        }
        parts.push(self.about());
        let way = self.now.check.as_ref().map_or("", |c| c.way.as_str());
        if whole && !way.is_empty() {
            parts.push(way.to_owned());
        }
        if let Some(days) = self.key_days() {
            parts.push(match days {
                d if d < 0 => "Tailscale key expired".to_owned(),
                0 => "Tailscale key expires today".to_owned(),
                1 => "Tailscale key expires in 1 day".to_owned(),
                d => format!("Tailscale key expires in {d} days"),
            });
        } else {
            if self.ssh_off() && self.openable() {
                parts.push("SSH off".to_owned());
            }
            if self.older() {
                parts.push("update available".to_owned());
            } else if whole
                && self.openable()
                && let Some(version) = self.device.seen.as_ref().and_then(|s| s.version.clone())
            {
                parts.push(version);
            }
        }
        if let Some(first) = parts.first_mut() {
            *first = sentence_start(first);
        }
        parts
    }

    /// Whether a press opens a terminal on it rather than its screen: the
    /// person chose so, and one can be opened.
    pub fn terminal_first(&self) -> bool {
        self.openable()
            && !self.barred
            && self.now.terminal_first
            && !self.ssh_off()
            && (self.tries || !self.status.out_of_reach())
    }

    /// The port its terminal and files are at; 0 for the usual one.
    pub fn port(&self) -> u16 {
        self.ssh().flatten().unwrap_or(0)
    }

    /// What a press on it does.
    pub fn press(&self) -> CardAct {
        use DeviceStatus as S;
        if !self.openable() {
            return CardAct::Nothing;
        }
        if self.barred {
            let (title, text) = host_only_here();
            return CardAct::Explain { title, text };
        }
        if self.terminal_first() {
            return CardAct::OpenTerminal { port: self.port() };
        }
        match self.status {
            s if s.answers() => CardAct::OpenScreen,
            s if s.in_session() => CardAct::Show,
            S::Waking => CardAct::Nothing,
            _ if self.can_wake() => CardAct::Wake,
            _ if self.tries => CardAct::OpenScreen,
            _ => CardAct::Explain {
                title: format!("{} isn't ready", self.device.label),
                text: self.why_not(),
            },
        }
    }

    /// Why it can't be opened now, and what to do, as sentences.
    pub fn why_not(&self) -> String {
        use DeviceStatus as S;
        let name = &self.device.label;
        if self.barred {
            return crate::HOST_ONLY_HERE.to_owned();
        }
        let refused = match &self.now.check {
            Some(HostCheck {
                reach: Reach::Refused { why },
                ..
            }) => why.as_str(),
            _ => "",
        };
        match self.status {
            S::Checking | S::NotChecked => format!("Still checking whether {name} answers."),
            S::NotAdmitted if !refused.is_empty() => {
                pace_protocol::text::sentence(&pace_protocol::text::shown(refused))
            }
            S::Offline | S::Asleep if self.now.tailnet == Some(TailnetSays::Offline) => {
                format!("Tailscale says {name} is offline. Turn it on, or check its Tailscale.")
            }
            S::NotSharing => {
                let said = match self.now.why.trim() {
                    "" => String::new(),
                    why => format!(" It says: {}", pace_protocol::text::sentence(why)),
                };
                format!(
                    "{name} is on your tailnet but isn't sharing its screen. On it, open Pace \
                     Remote and turn on Share This Computer.{said}"
                )
            }
            _ => format!("{name} isn't answering. Check that it's on."),
        }
    }

    /// Why no terminal and no files open on it now; empty when they do.
    pub fn why_no_shell(&self) -> String {
        let name = &self.device.label;
        if self.barred {
            crate::HOST_ONLY_HERE.to_owned()
        } else if self.ssh_off() {
            format!("{name} has SSH turned off. Turn it on there, in This Computer.")
        } else if self.status.out_of_reach() && !self.tries {
            format!("{name} isn't answering.")
        } else {
            String::new()
        }
    }

    /// Whether `query`, trimmed and in lowercase, finds it: by its names,
    /// its kind or its role.
    pub fn found_by(&self, query: &str) -> bool {
        let d = self.device;
        [
            d.label.as_str(),
            d.name.as_str(),
            &self.about(),
            d.role.label(),
        ]
        .iter()
        .any(|text| text.to_lowercase().contains(query))
    }
}

/// What a host-only computer says when one of the others is opened from
/// it: a title and a sentence.
pub fn host_only_here() -> (String, String) {
    (
        "This computer is host only".into(),
        "Your other devices can open it, and it can't open them. An admin device can change that \
         in this computer's Device Access."
            .into(),
    )
}
