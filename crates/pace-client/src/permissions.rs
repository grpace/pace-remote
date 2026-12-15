//! The Permissions check: what the system must allow Pace Remote on this
//! device right now, each as measured, and the one thing that fixes it.
//!
//! What each platform and role needs, what each is called, how its status
//! reads and what its button does are decided here, once, for every app.
//! The measuring is done where only the system can be asked: a phone's
//! app asks its own camera and microphone and hands the answers over
//! ([`Device::set_permissions`]); a computer's host program asks itself
//! (`pace-host doctor --permissions`), since macOS grants Screen Recording
//! and Accessibility to one program at a time and nothing else can ask for
//! it. Nothing here reads a setting that can say one thing while the
//! system does another (System Settings' switch for a build an update
//! replaced): each answer is the program's own.

use crate::{
    Device,
    flow::{Block, FlowButton, LampKind},
};
use pace_network::lock::Locked;
use serde::{Deserialize, Serialize};

/// A permission the system holds for Pace Remote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "kebab-case")]
pub enum Grant {
    /// macOS: Screen & System Audio Recording.
    ScreenRecording,
    /// macOS: Accessibility, for posting the mouse and keyboard.
    Accessibility,
    /// This device's microphone, for Use My Microphone.
    Microphone,
    /// A phone's camera, for reading a QR code.
    Camera,
    /// iPhone and iPad: Local Network.
    LocalNetwork,
    /// Android: notifications.
    Notifications,
    /// Linux on Wayland: the desktop's consent to share its screen.
    ScreenSharing,
    /// A virtual game controller: /dev/uinput on Linux, ViGEmBus on
    /// Windows.
    Controllers,
    /// Windows: the service that shares this computer.
    Service,
    /// The system's firewall letting devices in.
    Firewall,
}

/// Which program the system holds it for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "kebab-case")]
pub enum Holder {
    /// The app the person opened.
    App,
    /// This computer's host, which shares its screen.
    Host,
    /// The system service's copy of the host (Keep Sharing at the Sign-In
    /// and Lock Screen).
    SystemService,
}

/// How it stands, as the program that needs it found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "kebab-case")]
pub enum Found {
    /// In effect.
    Allowed,
    /// Not in effect.
    Missing,
    /// Not in effect, though the system's settings may show it on: the
    /// switch belongs to a build an update replaced (macOS ties each one to
    /// a build's signature, and an unsigned build changes with every
    /// update).
    NotCounted,
    /// Never asked for yet: the system asks the first time it is used.
    NotAsked,
    /// Not known yet (being measured, or the program that would say is not
    /// running).
    Unknown,
}

/// One permission as it was measured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Measured {
    /// Which permission.
    pub grant: Grant,
    /// Whose.
    pub holder: Holder,
    /// How it stands.
    pub found: Found,
    /// The program the system lists, where a person may have to add it by
    /// hand (macOS): its path. Empty otherwise.
    #[serde(default)]
    pub program: String,
    /// What the measuring said beside the answer, in a sentence; may be
    /// empty.
    #[serde(default)]
    pub detail: String,
}

/// macOS's panes, by the address System Settings opens at.
const MAC_SCREEN: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";
const MAC_ACCESSIBILITY: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
const MAC_MICROPHONE: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";
const WINDOWS_MICROPHONE: &str = "ms-settings:privacy-microphone";
const WINDOWS_SECURITY: &str = "windowsdefender://network/";
const VIGEMBUS: &str = "https://github.com/nefarius/ViGEmBus/releases";

/// What this platform calls the place its settings are changed.
fn settings_name() -> &'static str {
    if cfg!(any(target_os = "macos", target_os = "ios")) {
        "System Settings"
    } else {
        "Settings"
    }
}

/// The system's own name for a permission, in Title Case.
pub(crate) fn name(grant: Grant) -> &'static str {
    match grant {
        Grant::ScreenRecording => "Screen & System Audio Recording",
        Grant::Accessibility => "Accessibility",
        Grant::Microphone => "Microphone",
        Grant::Camera => "Camera",
        Grant::LocalNetwork => "Local Network",
        Grant::Notifications => "Notifications",
        Grant::ScreenSharing => "Screen-Sharing Consent",
        Grant::Controllers if cfg!(windows) => "Game Controllers (ViGEmBus)",
        Grant::Controllers => "Game Controllers",
        Grant::Service => "Pace Remote Service",
        Grant::Firewall if cfg!(windows) => "Windows Firewall",
        Grant::Firewall if cfg!(target_os = "macos") => "macOS Firewall",
        Grant::Firewall => "Firewall",
    }
}

/// What it is for, in a sentence.
fn purpose(grant: Grant, holder: Holder, this: &str) -> String {
    match grant {
        Grant::ScreenRecording if holder == Holder::SystemService => {
            "Your devices see the sign-in screen and this Mac's screen through the system service."
                .to_owned()
        }
        Grant::ScreenRecording => "Your devices see this Mac's screen and hear its sound.".into(),
        Grant::Accessibility if holder == Holder::SystemService => {
            "Your devices type and click through the system service. macOS 27 lists it under \
             Device Control and Data Access."
                .to_owned()
        }
        Grant::Accessibility => "Your devices' mouse and keyboard work here. macOS 27 lists it \
                                 under Device Control and Data Access."
            .to_owned(),
        Grant::Microphone => {
            format!("Use My Microphone carries {this}'s microphone to a computer you have open.")
        }
        Grant::Camera => {
            "Reads the QR code of a join code or a guest invite. Nothing is recorded.".to_owned()
        }
        Grant::LocalNetwork => {
            "Finds and opens your computers on your local network and your tailnet.".to_owned()
        }
        // An iPhone and iPad say no transfer in a notification.
        Grant::Notifications if cfg!(target_os = "ios") => {
            "Says when a guest asks to come in while Pace Remote is out of sight.".to_owned()
        }
        Grant::Notifications => {
            "Says when a guest asks to come in, and when a transfer finishes in the background."
                .to_owned()
        }
        Grant::ScreenSharing => {
            "Your devices open this computer without someone answering a dialog here.".to_owned()
        }
        Grant::Controllers => "Your devices' game controllers play games here.".to_owned(),
        Grant::Service => {
            "Shares this computer from the moment it starts, and keeps it shared.".to_owned()
        }
        Grant::Firewall => "Lets your devices reach this computer.".to_owned(),
    }
}

/// Whether Pace Remote works without it: it only adds something a person
/// may not want (being told of a guest at the door, their microphone, a
/// camera to scan a code that can be typed). One the
/// person declined is respected: it reads Off, never Needed, and nothing
/// asks for it again but the place it is used.
pub(crate) fn optional(grant: Grant) -> bool {
    matches!(
        grant,
        Grant::Microphone | Grant::Camera | Grant::Notifications
    )
}

/// Whether `m` keeps part of Pace Remote from working: a permission it
/// needs, off.
pub(crate) fn needed(m: &Measured) -> bool {
    matches!(m.found, Found::Missing | Found::NotCounted) && !optional(m.grant)
}

/// Whether the person adds this one by hand in System Settings, naming a
/// program (macOS).
fn by_program(grant: Grant) -> bool {
    matches!(grant, Grant::ScreenRecording | Grant::Accessibility)
}

/// The lamp and word a status reads as.
fn lamp_word(m: &Measured) -> (LampKind, &'static str) {
    match m.found {
        Found::Missing if optional(m.grant) => (LampKind::Idle, "Off"),
        Found::Allowed => (LampKind::Good, "Allowed"),
        Found::Missing => (LampKind::Warning, "Needed"),
        Found::NotCounted => (LampKind::Warning, "Not Counted"),
        Found::NotAsked => (LampKind::Idle, "Not Asked Yet"),
        Found::Unknown => (LampKind::Idle, "Checking"),
    }
}

/// What the person does about it, in a sentence: empty when nothing.
fn what_to_do(m: &Measured, shown_program: &str) -> String {
    let pane = |list: &str| format!("Privacy & Security, then {list}");
    let mac_list = match m.grant {
        Grant::ScreenRecording => "Screen & System Audio Recording",
        _ => "Accessibility",
    };
    match (m.found, m.grant) {
        (Found::Allowed, _) | (Found::Unknown, _) => String::new(),
        (Found::NotCounted, _) => format!(
            "System Settings may show {shown_program} switched on in {}, but that switch \
             belongs to the copy before an update, and macOS no longer counts it. Select it, \
             remove it with −, then add the program below with + and switch it on.",
            pane(mac_list)
        ),
        (_, g) if by_program(g) => format!(
            "In {}, switch on {shown_program}. If it isn't listed, add the program below with +.",
            pane(mac_list)
        ),
        (Found::NotAsked, Grant::Microphone) if cfg!(target_os = "macos") => {
            "macOS asks the first time you turn on Use My Microphone.".to_owned()
        }
        (Found::NotAsked, Grant::Firewall) => {
            "macOS asks the first time a device connects: click Allow.".to_owned()
        }
        (Found::NotAsked, Grant::Camera) => {
            "The system asks the first time you scan a code.".to_owned()
        }
        (Found::NotAsked, Grant::Microphone) => {
            "The system asks the first time you turn on Use My Microphone.".to_owned()
        }
        (Found::NotAsked, _) => "The system asks the first time it's needed.".to_owned(),
        // Declined, and respected: what it would add, and where it's
        // turned on, for whenever the person wants it.
        (Found::Missing, Grant::Notifications) => format!(
            "It's off, so you aren't told. Turn it on for Pace Remote in {} whenever you want \
             to be.",
            if cfg!(any(target_os = "ios", target_os = "android")) {
                "the system's Settings"
            } else {
                settings_name()
            }
        ),
        (Found::Missing, Grant::Camera) => format!(
            "It's off, so type a code instead of scanning it, or turn it on for Pace Remote in {}.",
            if cfg!(any(target_os = "ios", target_os = "android")) {
                "the system's Settings"
            } else {
                settings_name()
            }
        ),
        (Found::Missing, Grant::Microphone) => format!(
            "It's off, so Use My Microphone can't work. Turn it on for Pace Remote in {} whenever \
             you want it.",
            if cfg!(any(target_os = "ios", target_os = "android")) {
                "the system's Settings"
            } else {
                settings_name()
            }
        ),
        (Found::Missing, Grant::ScreenSharing) => {
            "Answer the desktop's dialog once at this computer, and Pace Remote keeps the answer."
                .to_owned()
        }
        (Found::Missing, Grant::Controllers) if cfg!(windows) => {
            "Install the ViGEmBus driver, then turn sharing off and on.".to_owned()
        }
        (Found::Missing, Grant::Controllers) => {
            "This account can't open /dev/uinput. Run the command below once, as an administrator."
                .to_owned()
        }
        (Found::Missing, Grant::Service) => {
            "Turn on Share on This Computer to install and start it.".to_owned()
        }
        (Found::Missing, Grant::Firewall) if cfg!(windows) => {
            "Allow Pace Remote through the firewall: run the command below in a command prompt \
             run as administrator."
                .to_owned()
        }
        (Found::Missing, Grant::Firewall) => {
            "In System Settings, open Network, then Firewall, then Options, and set pace-host to \
             Allow incoming connections."
                .to_owned()
        }
        (Found::Missing, _) => format!(
            "Turn it on for Pace Remote in {}.",
            if cfg!(any(target_os = "ios", target_os = "android")) {
                "the system's Settings"
            } else {
                settings_name()
            }
        ),
    }
}

/// The command that fixes it, where a command does.
fn command(m: &Measured) -> String {
    if m.found != Found::Missing {
        return String::new();
    }
    match m.grant {
        Grant::Controllers if cfg!(target_os = "linux") => "sudo pace share controllers on".into(),
        Grant::Firewall if cfg!(windows) => "pace share firewall --add".into(),
        Grant::ScreenSharing => "pace share consent".into(),
        _ => String::new(),
    }
}

/// The program as macOS lists it: an app by its name, a program by its
/// file's.
fn shown_program(program: &str) -> String {
    let path = std::path::Path::new(program);
    let named = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    named
        .strip_suffix(".app")
        .map(str::to_owned)
        .unwrap_or(named)
}

/// What a press on a permission's button does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Press {
    /// Open the system's settings at `url` (empty: this app's own page).
    Open { grant: Grant, url: String },
    /// Ask the system now, with its own prompt.
    Ask(Grant),
    /// Show the program in the file manager.
    Reveal(String),
    /// Open this page in the browser.
    Link(String),
    /// Ask the desktop for screen-sharing consent (Linux).
    Consent,
    /// Open This Computer.
    ThisComputer,
}

/// The id of a permission's row, and what its buttons start with.
fn row_id(m: &Measured) -> String {
    format!("{}:{}", slug(m.grant), holder_slug(m.holder))
}

fn slug(grant: Grant) -> &'static str {
    match grant {
        Grant::ScreenRecording => "screen-recording",
        Grant::Accessibility => "accessibility",
        Grant::Microphone => "microphone",
        Grant::Camera => "camera",
        Grant::LocalNetwork => "local-network",
        Grant::Notifications => "notifications",
        Grant::ScreenSharing => "screen-sharing",
        Grant::Controllers => "controllers",
        Grant::Service => "service",
        Grant::Firewall => "firewall",
    }
}

fn holder_slug(holder: Holder) -> &'static str {
    match holder {
        Holder::App => "app",
        Holder::Host => "host",
        Holder::SystemService => "service",
    }
}

/// The buttons that fix `m`, each with what its press does.
fn fixes(m: &Measured) -> Vec<(FlowButton, Press)> {
    let id = row_id(m);
    let phone = cfg!(any(target_os = "ios", target_os = "android"));
    let mut out = Vec::new();
    if m.found == Found::Allowed || m.found == Found::Unknown {
        return out;
    }
    // A computer's system asks by itself the first time: no row to switch
    // on yet.
    if !phone && m.found == Found::NotAsked {
        return out;
    }
    let open = |label: &str, url: &str| {
        (
            FlowButton::primary(&format!("open:{id}"), label),
            Press::Open {
                grant: m.grant,
                url: url.to_owned(),
            },
        )
    };
    match m.grant {
        _ if phone && m.found == Found::NotAsked => out.push((
            FlowButton::primary(&format!("ask:{id}"), "Allow…"),
            Press::Ask(m.grant),
        )),
        _ if phone => out.push(open("Open Settings", "")),
        Grant::ScreenRecording => out.push(open("Open Screen Recording Settings", MAC_SCREEN)),
        Grant::Accessibility => out.push(open("Open Accessibility Settings", MAC_ACCESSIBILITY)),
        Grant::Microphone if cfg!(target_os = "macos") => {
            out.push(open("Open Microphone Settings", MAC_MICROPHONE))
        }
        Grant::Microphone if cfg!(windows) => {
            out.push(open("Open Microphone Settings", WINDOWS_MICROPHONE))
        }
        Grant::Firewall if cfg!(windows) => {
            out.push(open("Open Windows Security", WINDOWS_SECURITY))
        }
        Grant::Controllers if cfg!(windows) => out.push((
            FlowButton::primary(&format!("link:{id}"), "Get ViGEmBus"),
            Press::Link(VIGEMBUS.to_owned()),
        )),
        Grant::ScreenSharing => out.push((
            FlowButton::primary(&format!("consent:{id}"), "Ask for Consent Now"),
            Press::Consent,
        )),
        Grant::Service => out.push((
            FlowButton::primary(&format!("this:{id}"), "Open This Computer"),
            Press::ThisComputer,
        )),
        _ => {}
    }
    // One that only adds something is never the page's main action: the
    // person turns it on when they want what it adds.
    if optional(m.grant) {
        for (button, _) in &mut out {
            button.role = crate::flow::ButtonRole::Secondary;
        }
    }
    if by_program(m.grant) && !m.program.is_empty() && cfg!(target_os = "macos") {
        out.push((
            FlowButton::secondary(&format!("reveal:{id}"), "Show in Finder"),
            Press::Reveal(m.program.clone()),
        ));
    }
    out
}

/// One measured permission, as the block every app draws.
pub(crate) fn block(m: &Measured, this: &str, main_used: &mut bool) -> Block {
    let program = shown_program(&m.program);
    let (lamp, word) = lamp_word(m);
    let mut text = purpose(m.grant, m.holder, this);
    let todo = what_to_do(m, &program);
    if !todo.is_empty() {
        text.push(' ');
        text.push_str(&todo);
    }
    // What the host found, where it says more than the fix: Linux's
    // /dev/uinput check only says the fix again.
    let repeats = m.grant == Grant::Controllers && cfg!(target_os = "linux");
    if !m.detail.is_empty() && !repeats && matches!(m.found, Found::Missing | Found::NotCounted) {
        text.push(' ');
        text.push_str(&pace_protocol::text::sentence(&m.detail));
    }
    let buttons = fixes(m)
        .into_iter()
        .map(|(mut b, _)| {
            // One main action a screen: the first needed fix's.
            if b.role == crate::flow::ButtonRole::Primary {
                if *main_used {
                    b.role = crate::flow::ButtonRole::Secondary;
                } else {
                    *main_used = true;
                }
            }
            b
        })
        .collect();
    Block::Permission {
        id: row_id(m),
        name: name(m.grant).to_owned(),
        holder: match m.holder {
            Holder::SystemService => "System Service".to_owned(),
            _ => String::new(),
        },
        lamp,
        word: word.to_owned(),
        text,
        working: m.found == Found::Unknown,
        path: if by_program(m.grant) && m.found != Found::Allowed {
            m.program.clone()
        } else {
            String::new()
        },
        command: command(m),
        buttons,
    }
}

/// The press of Reset Permissions.
pub(crate) const RESET: &str = "reset-permissions";

/// Reset Permissions, where it can help: a Mac's host lacks Screen
/// Recording or Accessibility. A switch left from an earlier copy counts
/// for nothing, and a build that already asked doesn't ask again; this
/// clears Pace Remote's own entries and has the host ask afresh.
pub(crate) fn reset_block(measured: &[Measured]) -> Option<Block> {
    let wanted = cfg!(target_os = "macos")
        && measured.iter().any(|m| {
            m.holder == Holder::Host
                && by_program(m.grant)
                && matches!(m.found, Found::Missing | Found::NotCounted)
        });
    wanted.then(|| {
        Block::fix([(
            FlowButton::secondary(RESET, "Reset Permissions"),
            "Turned on and still not working? This clears Pace Remote's own entries in \
             Screen Recording and Accessibility (switches an earlier copy left count for \
             nothing) and restarts sharing, so macOS asks again."
                .to_owned(),
        )])
    })
}

/// What a press on one of [`block`]'s buttons does, if it is one.
pub(crate) fn press(measured: &[Measured], id: &str) -> Option<Press> {
    measured.iter().find_map(|m| {
        fixes(m)
            .into_iter()
            .find(|(b, _)| b.id == id)
            .map(|(_, p)| p)
    })
}

/// Whether one of these wants the person's attention: a permission Pace
/// Remote needs is off ([`needed`]).
pub(crate) fn wanting(measured: &[Measured]) -> bool {
    measured.iter().any(needed)
}

/// The grants a phone's app measures and hands over, in the order shown.
pub(crate) fn app_grants() -> &'static [Grant] {
    if cfg!(target_os = "ios") {
        &[
            Grant::Camera,
            Grant::Microphone,
            Grant::LocalNetwork,
            Grant::Notifications,
        ]
    } else if cfg!(target_os = "android") {
        &[Grant::Camera, Grant::Microphone, Grant::Notifications]
    } else if cfg!(any(target_os = "macos", windows)) {
        &[Grant::Microphone]
    } else {
        &[]
    }
}

/// How the whole list stands, for a Settings row: its lamp and word.
#[derive(Debug, Clone, uniffi::Record)]
pub struct PermissionsSummary {
    /// The Settings group's heading, in Title Case.
    pub group: String,
    /// The row's title, in Title Case.
    pub title: String,
    /// What the row says under its title.
    pub text: String,
    /// The lamp beside the word.
    pub lamp: LampKind,
    /// The status, in a word or two.
    pub word: String,
    /// The button that opens the list.
    pub button: String,
}

impl Device {
    /// Every measured permission: what the app handed over, then what this
    /// computer's host found, in the order shown.
    pub(crate) fn measured_permissions(&self) -> Vec<Measured> {
        let mut all: Vec<Measured> = Vec::new();
        if let Some(desk) = &self.desk
            && let Some(host) = desk.host().facts().permissions
        {
            all.extend(host);
        }
        all.extend(self.permissions.locked().1.iter().cloned());
        let order = |m: &Measured| {
            let holder = match m.holder {
                Holder::Host => 0,
                Holder::SystemService => 1,
                Holder::App => 2,
            };
            (holder, m.grant as u8)
        };
        all.sort_by_key(order);
        all
    }

    /// How this app's own notifications stand, as it last measured them;
    /// `None` where the app measures none (a computer, whose system asks
    /// nothing first).
    pub(crate) fn notifications(&self) -> Option<Found> {
        self.permissions
            .locked()
            .1
            .iter()
            .find(|m| m.grant == Grant::Notifications && m.holder == Holder::App)
            .map(|m| m.found)
    }

    /// A change count for what the app handed over, so a flow can tell it
    /// changed.
    pub(crate) fn permissions_seen(&self) -> u64 {
        self.permissions.locked().0
    }

    /// `grant`'s system prompt, asked where it is first wanted (a phone's
    /// notifications, as an invite is made, so a guest at the door is
    /// heard): `None` once it was asked, or where this app doesn't ask it.
    pub(crate) fn ask_in_context(&self, grant: Grant) -> Option<crate::flow::Effect> {
        self.permissions
            .locked()
            .1
            .iter()
            .any(|m| m.grant == grant && m.found == Found::NotAsked)
            .then_some(crate::flow::Effect::AskPermission { grant })
    }
}

#[uniffi::export]
impl Device {
    /// What this app measured of the permissions it uses itself (a phone's
    /// camera and microphone; a computer's microphone): each by asking the
    /// system for this app's own status, never from a setting. Call it as
    /// the app starts and each time it comes back to the front; the
    /// Permissions page and its Settings row read it.
    pub fn set_permissions(&self, measured: Vec<Measured>) {
        let mut held = self.permissions.locked();
        if held.1 != measured {
            held.0 += 1;
            held.1 = measured;
        }
    }

    /// The permissions this app measures itself, for [`Self::set_permissions`].
    pub fn app_permissions(&self) -> Vec<Grant> {
        app_grants().to_vec()
    }

    /// The Settings row for the Permissions page: how they stand, at a
    /// glance.
    pub fn permissions_summary(&self) -> PermissionsSummary {
        let measured = self.measured_permissions();
        let wanted = measured.iter().filter(|m| needed(m)).count();
        let checking = measured.iter().any(|m| m.found == Found::Unknown)
            || (self.desk.is_some()
                && self
                    .desk
                    .as_ref()
                    .is_some_and(|d| d.host().facts().permissions.is_none()));
        let (lamp, word) = match wanted {
            0 if checking => (LampKind::Idle, "Checking".to_owned()),
            // Not asked yet is not a problem: the system asks then.
            0 => (LampKind::Good, "Nothing Needed".to_owned()),
            1 => (LampKind::Warning, "1 Needed".to_owned()),
            n => (LampKind::Warning, format!("{n} Needed")),
        };
        PermissionsSummary {
            group: "Permissions".into(),
            title: "Allowed by the System".into(),
            text: "What Pace Remote may use here, checked just now.".into(),
            lamp,
            word,
            button: "Check…".into(),
        }
    }

    /// What to say when the system refused `grant` as it was used (the
    /// person turned on Use My Microphone, or scanned a code): a notice
    /// whose action opens the Permissions page.
    pub fn permission_refused(&self, grant: Grant) -> crate::flow::KitNotice {
        let mut notice = crate::kit::notice(
            crate::flow::Tone::Warning,
            format!("{} is off for Pace Remote", name(grant)),
            format!(
                "Turn it on for Pace Remote in {}. Permissions, in Pace Remote's Settings, \
                 shows each one it uses.",
                if cfg!(any(target_os = "ios", target_os = "android")) {
                    "the system's Settings"
                } else {
                    settings_name()
                }
            ),
        );
        notice.action = Some(crate::flows::FlowEntry {
            flow: crate::flow::FlowKind::SystemPermissions { first_run: false },
            label: "Open Permissions".into(),
            enabled: true,
            why: String::new(),
            danger: false,
            checked: None,
        });
        notice
    }
}
