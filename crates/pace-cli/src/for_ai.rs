//! Copy for AI: a short description of a problem, for a person to paste
//! into any AI assistant or a bug report. Every word of it is here, for the
//! apps, the viewer and `pace doctor --for-ai` alike.
//!
//! **What may be in it is decided by type.** A [`Report`] holds numbers and
//! words of this program's own (`&'static str`, or an enum that gives one),
//! and no `String`: there is nowhere to put a name, an address, a path, a
//! key or an error's own text. What comes from outside (another computer's
//! words, a check's details, the environment) is only *recognized*, by the
//! `of` functions here, and answered with a word from a list. What none of
//! them knows is left out.

use std::fmt::Write;

/// The button, on every platform.
pub const LABEL: &str = "Copy for AI";
/// What the button says for a moment once it has.
pub const COPIED: &str = "Copied";

/// Where an assistant reads how Pace Remote is set up and repaired:
/// `docs/agent-setup.md`, as plain Markdown.
pub const GUIDE: &str =
    "https://raw.githubusercontent.com/grpace/pace-remote/main/docs/agent-setup.md";

/// What the person was doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doing {
    /// Opening a computer of theirs, which has not answered yes.
    Opening,
    /// Using a computer of theirs.
    Using,
    /// Joining a computer they were invited to.
    Joining,
    /// Using a computer they were invited to.
    Visiting,
    /// Looking at how this computer is shared.
    Sharing,
    /// Looking at what the system allows Pace Remote.
    Permissions,
}

impl Doing {
    fn words(self) -> &'static str {
        match self {
            Self::Opening => "I was opening one of my computers from this device.",
            Self::Using => "I had one of my computers open on this device.",
            Self::Joining => "I was joining a computer someone invited me to as a guest.",
            Self::Visiting => "I had a computer open that someone invited me to as a guest.",
            Self::Sharing => "I was checking how this computer is shared with my other devices.",
            Self::Permissions => "I was checking what the system allows Pace Remote here.",
        }
    }
}

/// What went wrong, as far as this program knows: its own words for it,
/// never an error's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// Nothing went wrong: someone chose to end it.
    Chosen,
    NoAnswer,
    GuestNoAnswer,
    NotFound,
    NotInAFleet,
    NotAdmitted,
    Removed,
    ComputerRemoved,
    NotOfThisFleet,
    OtherKey,
    OtherBuild,
    Refused,
    NobodySignedIn,
    ScreenWentAway,
    GpuFull,
    StoppedSharing,
    Stopped,
    Lost,
    DidNotWake,
    CannotWake,
    StoppedHere,
    NoPicture,
    NoPictureCapture,
    NoPictureEncoder,
    CannotDecode,
    MissingScreen,
    Bug,
    CannotCheck,
    Unknown,
}

impl Trouble {
    /// What a computer's own reason for ending a session is about, where
    /// it is one this program writes. Only recognized: none of it is kept.
    pub fn of_reason(reason: &str) -> Option<Self> {
        let has = |words: &str| reason.contains(words);
        if has("nobody is signed in") {
            Some(Self::NobodySignedIn)
        } else if has("screen went away") {
            Some(Self::ScreenWentAway)
        } else if has("nearly out of memory") {
            Some(Self::GpuFull)
        } else if has("stopped sharing its screen") {
            Some(Self::StoppedSharing)
        } else {
            None
        }
    }

    /// Whether it is worth asking anyone about.
    pub fn is_one(self) -> bool {
        self != Self::Chosen
    }

    fn words(self) -> &'static str {
        match self {
            Self::Chosen => "The session was ended on purpose.",
            Self::NoAnswer => {
                "It didn't answer. It may be off, asleep, not sharing, or on no network this \
                 device shares with it; a firewall there can look the same."
            }
            Self::GuestNoAnswer => {
                "It didn't answer at any place the invite names. It may be off or asleep, or the \
                 invite may work only on its own network."
            }
            Self::NotFound => {
                "This device couldn't find it, on a tailnet (a private Tailscale network) or on \
                 the local network."
            }
            Self::NotInAFleet => {
                "This device isn't in a fleet yet (the signed list of a person's own devices), \
                 so it may open nothing."
            }
            Self::NotAdmitted => {
                "It doesn't have this device in its fleet's list yet. An admin device adds it, \
                 and `pace status --sync` there passes the list on."
            }
            Self::Removed => "It says this device was removed from the fleet.",
            Self::ComputerRemoved => "The fleet's list says that computer was removed from it.",
            Self::NotOfThisFleet => "It isn't in this device's fleet, so nothing was shown to it.",
            Self::OtherKey => {
                "What answered didn't prove the key the fleet lists for that computer, so this \
                 device stopped. Either the computer was set up again, or something else \
                 answered in its place. This check is not to be turned off."
            }
            Self::OtherBuild => {
                "The two run versions of Pace Remote that can't talk to each other. The older \
                 one needs an update."
            }
            Self::Refused => "It answered and turned this device away.",
            Self::NobodySignedIn => {
                "Nobody is signed in to a desktop on it, so there is no screen to share. The \
                 system service shares the sign-in screen."
            }
            Self::ScreenWentAway => {
                "Its screen went away: someone signed out there, or its display server stopped."
            }
            Self::GpuFull => {
                "Its graphics card is nearly out of memory, so its screen couldn't be read or \
                 encoded. Closing a game or another program that uses it frees some."
            }
            Self::StoppedSharing => "It stopped sharing its screen: capture or the encoder failed.",
            Self::Stopped => "Pace Remote stopped or restarted on it.",
            Self::Lost => "The connection was lost: nothing more arrived from it.",
            Self::DidNotWake => "It was asked to wake, and didn't answer in time.",
            Self::CannotWake => "This device couldn't ask it to wake.",
            Self::StoppedHere => {
                "The session stopped on this device: its video decoder or its window failed."
            }
            Self::NoPicture => "It is connected, and no picture has come from it.",
            Self::NoPictureCapture => {
                "It is connected, and says it can't capture its screen, so no picture comes."
            }
            Self::NoPictureEncoder => {
                "It is connected, and says its video encoder makes nothing, so no picture comes."
            }
            Self::CannotDecode => "It sends a picture, and this device can't decode it.",
            Self::MissingScreen => {
                "It is connected, and the screen this device asked to see isn't there."
            }
            Self::Bug => "A bug in Pace Remote stopped the session.",
            Self::CannotCheck => {
                "It couldn't check this computer: its host program is missing or didn't answer."
            }
            Self::Unknown => {
                "It failed for a reason this report has no words for. The message on the screen \
                 says more; it can hold names or addresses, so read it before sharing it."
            }
        }
    }
}

/// A version of Pace Remote, kept as numbers: a version from another
/// computer is its word, and could say anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version {
    number: [u32; 3],
    /// A nightly's date and count.
    nightly: Option<(u32, u32)>,
}

impl Version {
    /// `0.4.0` or `0.4.0-nightly.20261118.1`; anything else is `None`.
    pub fn of(text: &str) -> Option<Self> {
        let (number, rest) = match text.split_once('-') {
            Some((number, rest)) => (number, Some(rest)),
            None => (text, None),
        };
        // Few enough digits that a number can't be a phone number or a key.
        let small = |s: &str, most: usize| {
            (!s.is_empty() && s.len() <= most && s.bytes().all(|b| b.is_ascii_digit()))
                .then(|| s.parse().ok())
                .flatten()
        };
        let mut parts = number.split('.').map(|p| small(p, 4));
        let number = [parts.next()??, parts.next()??, parts.next()??];
        if parts.next().is_some() {
            return None;
        }
        let nightly = match rest {
            None => None,
            Some(rest) => {
                let (date, count) = rest.strip_prefix("nightly.")?.split_once('.')?;
                Some((small(date, 8)?, small(count, 4)?))
            }
        };
        Some(Self { number, nightly })
    }

    /// This program's own.
    pub fn here() -> Option<Self> {
        Self::of(pace_update::VERSION)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [a, b, c] = self.number;
        write!(f, "{a}.{b}.{c}")?;
        match self.nightly {
            Some((date, count)) => write!(f, "-nightly.{date}.{count}"),
            None => Ok(()),
        }
    }
}

/// A Linux distribution, and its release: a major and maybe a minor number.
type Distribution = (&'static str, Option<(u32, Option<u32>)>);

/// One end: its system, and Pace Remote's version there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct End {
    system: Option<&'static str>,
    /// A Linux distribution and its release.
    distribution: Option<Distribution>,
    desktop: Option<&'static str>,
    display: Option<&'static str>,
    processor: Option<&'static str>,
    version: Option<Version>,
}

/// The word of `known` that `said` is, or holds.
fn one_of(said: &str, known: &[(&str, &'static str)]) -> Option<&'static str> {
    known
        .iter()
        .find(|(word, _)| said.eq_ignore_ascii_case(word))
        .map(|(_, shown)| *shown)
}

impl End {
    /// This device.
    pub fn here() -> Self {
        let linux = cfg!(target_os = "linux");
        let var = |name: &str| std::env::var(name).unwrap_or_default();
        Self {
            system: system(std::env::consts::OS),
            distribution: linux
                .then(|| std::fs::read_to_string("/etc/os-release").ok())
                .flatten()
                .and_then(|text| distribution(&text)),
            desktop: linux
                .then(|| desktop(&var("XDG_CURRENT_DESKTOP")))
                .flatten(),
            display: linux
                .then(|| {
                    one_of(
                        &var("XDG_SESSION_TYPE"),
                        &[("wayland", "Wayland"), ("x11", "X11")],
                    )
                })
                .flatten(),
            processor: match std::env::consts::ARCH {
                "x86_64" => Some("x86_64"),
                "aarch64" => Some("arm64"),
                _ => None,
            },
            version: Version::here(),
        }
    }

    /// The computer at the other end, as it described itself.
    pub fn there(os: &str, version: Option<&str>) -> Self {
        Self {
            system: system(os),
            version: version.and_then(Version::of),
            ..Self::default()
        }
    }

    fn line(&self) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        match (self.system, self.distribution) {
            (Some(system), Some((name, release))) => parts.push(match release {
                Some((major, Some(minor))) => format!("{system} ({name} {major}.{minor:02})"),
                Some((major, None)) => format!("{system} ({name} {major})"),
                None => format!("{system} ({name})"),
            }),
            (Some(system), None) => parts.push(system.to_owned()),
            _ => {}
        }
        parts.extend(
            [self.desktop, self.display, self.processor]
                .into_iter()
                .flatten()
                .map(str::to_owned),
        );
        if let Some(version) = self.version {
            parts.push(format!("Pace Remote {version}"));
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

fn system(os: &str) -> Option<&'static str> {
    one_of(
        os,
        &[
            ("linux", "Linux"),
            ("windows", "Windows"),
            ("macos", "macOS"),
            ("ios", "iOS or iPadOS"),
            ("android", "Android"),
        ],
    )
}

/// The distribution an `/etc/os-release` names.
fn distribution(text: &str) -> Option<Distribution> {
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
            .map(|value| value.trim_matches(['"', '\'']))
    };
    let name = one_of(
        field("ID")?,
        &[
            ("fedora", "Fedora"),
            ("debian", "Debian"),
            ("ubuntu", "Ubuntu"),
            ("arch", "Arch Linux"),
            ("cachyos", "CachyOS"),
            ("endeavouros", "EndeavourOS"),
            ("manjaro", "Manjaro"),
            ("nixos", "NixOS"),
            ("opensuse-tumbleweed", "openSUSE Tumbleweed"),
            ("opensuse-leap", "openSUSE Leap"),
            ("linuxmint", "Linux Mint"),
            ("pop", "Pop!_OS"),
            ("bazzite", "Bazzite"),
            ("steamos", "SteamOS"),
            ("raspbian", "Raspberry Pi OS"),
            ("rhel", "Red Hat Enterprise Linux"),
            ("rocky", "Rocky Linux"),
            ("almalinux", "AlmaLinux"),
        ],
    )?;
    let digits = |s: &str, most: usize| -> Option<u32> {
        (s.len() <= most).then(|| s.parse().ok()).flatten()
    };
    let release = field("VERSION_ID").and_then(|v| match v.split_once('.') {
        Some((major, minor)) => Some((digits(major, 3)?, Some(digits(minor, 2)?))),
        None => Some((digits(v, 3)?, None)),
    });
    Some((name, release))
}

/// The desktop `XDG_CURRENT_DESKTOP` names (a list, the first known one).
fn desktop(said: &str) -> Option<&'static str> {
    said.split(':').find_map(|word| {
        one_of(
            word,
            &[
                ("KDE", "KDE Plasma"),
                ("GNOME", "GNOME"),
                ("sway", "Sway"),
                ("Hyprland", "Hyprland"),
                ("XFCE", "Xfce"),
                ("X-Cinnamon", "Cinnamon"),
                ("MATE", "MATE"),
                ("LXQt", "LXQt"),
                ("COSMIC", "COSMIC"),
                ("Budgie", "Budgie"),
            ],
        )
    })
}

/// How the two reach each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Path(&'static str);

impl Path {
    /// From the words a session's statistics show ("Tailscale Relay
    /// (nyc)"): which relay is left out, since it says where someone is.
    pub fn of_label(label: &str) -> Option<Self> {
        let known = [
            ("LAN Direct", "the local network, directly"),
            ("Tailscale Direct", "Tailscale, directly"),
            (
                "Tailscale Relay",
                "Tailscale, through one of its relays (slower than a direct connection)",
            ),
            (
                "Tailscale",
                "Tailscale (directly or by relay isn't known yet)",
            ),
            ("Loopback", "the same computer"),
            ("Direct", "an address given by hand or open to the internet"),
        ];
        known
            .iter()
            .find(|(word, _)| label == *word || label.starts_with(&format!("{word} (")))
            .map(|(_, words)| Self(words))
    }
}

/// The video encoder a computer named, as one this program knows.
fn encoder(said: &str) -> Option<&'static str> {
    let said = said.to_ascii_lowercase();
    [
        ("openh264", "OpenH264, in software"),
        ("svt-av1", "SVT-AV1, in software"),
        ("nvenc", "NVIDIA NVENC"),
        ("videotoolbox", "Apple VideoToolbox"),
        ("va-api", "VA-API"),
        ("vaapi", "VA-API"),
        ("amf", "AMD AMF"),
        ("media foundation", "Media Foundation"),
    ]
    .iter()
    .find(|(word, _)| said.contains(word))
    .map(|(_, shown)| *shown)
}

/// The stream, and how it is going. Zero is not known.
#[derive(Debug, Clone, Default)]
pub struct Stream {
    /// "HEVC", as [`codec`] knows it.
    codec: Option<&'static str>,
    encoder: Option<&'static str>,
    /// Whether this device decodes it on its GPU.
    pub hardware: Option<bool>,
    pub size: (u32, u32),
    /// The frame rate agreed, and what arrived in the last second.
    pub fps: u32,
    pub fps_now: Option<f64>,
    pub round_trip_ms: f64,
    /// From the computer's screen to this one.
    pub delay_ms: f64,
    pub loss_percent: f64,
    pub queue_ms: f64,
    pub kbps: f64,
    /// The computer turned the picture down: for the network, for a
    /// decoder that couldn't keep up, or for its own encoder, which
    /// couldn't.
    pub reduced_for_network: bool,
    pub reduced_for_decoder: bool,
    pub reduced_for_encoder: bool,
    pub frames_lost: u64,
    /// Milliseconds since anything arrived.
    pub silent_ms: u64,
}

impl Stream {
    /// A stream of `codec_label`, made by `encoder`, as the computer named
    /// them.
    pub fn of(codec_label: &str, encoder_said: &str) -> Self {
        Self {
            codec: one_of(
                codec_label,
                &[("H.264", "H.264"), ("HEVC", "HEVC"), ("AV1", "AV1")],
            ),
            encoder: encoder(encoder_said),
            ..Self::default()
        }
    }

    fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut video: Vec<String> = Vec::new();
        if let Some(codec) = self.codec {
            video.push(codec.to_owned());
        }
        if self.size.0 > 1 && self.size.1 > 1 {
            video.push(format!("{} × {}", self.size.0, self.size.1));
        }
        if self.fps > 0 {
            video.push(format!("up to {} frames a second", self.fps));
        }
        if !video.is_empty() {
            out.push(format!("Picture: {}", video.join(", ")));
        }
        if let Some(encoder) = self.encoder {
            out.push(format!("Made there with: {encoder}"));
        }
        if let Some(hardware) = self.hardware {
            out.push(format!(
                "Decoded here: {}",
                if hardware {
                    "on the GPU"
                } else {
                    "in software, on the CPU"
                }
            ));
        }
        let mut link: Vec<String> = Vec::new();
        if self.round_trip_ms > 0.0 {
            link.push(format!("round trip {}", ms(self.round_trip_ms)));
        }
        if self.delay_ms > 0.0 {
            link.push(format!("screen to screen {}", ms(self.delay_ms)));
        }
        // Loss says something only where a round trip was measured.
        if self.round_trip_ms > 0.0 {
            link.push(format!("{:.1}% of packets lost", self.loss_percent));
        }
        if self.queue_ms >= 1.0 {
            link.push(format!(
                "{} waiting in the network's queue",
                ms(self.queue_ms)
            ));
        }
        if !link.is_empty() {
            out.push(format!("Connection: {}", link.join(", ")));
        }
        let mut now: Vec<String> = Vec::new();
        if let Some(fps) = self.fps_now {
            now.push(if fps < 0.5 {
                "no frames just now (a still screen sends none)".to_owned()
            } else {
                format!("{fps:.0} frames a second")
            });
        }
        if self.kbps >= 1.0 {
            now.push(format!("{:.1} Mb/s", self.kbps / 1000.0));
        }
        if self.frames_lost > 0 {
            now.push(format!(
                "{} frames lost for good since it began",
                self.frames_lost
            ));
        }
        if self.silent_ms >= 2000 {
            now.push(format!(
                "nothing has arrived for {} seconds",
                self.silent_ms / 1000
            ));
        }
        if !now.is_empty() {
            out.push(format!("Arriving: {}", now.join(", ")));
        }
        if self.reduced_for_network {
            out.push("The picture was turned down to fit a slow connection".to_owned());
        }
        if self.reduced_for_decoder {
            out.push("The picture was turned down so a device's decoder keeps up".to_owned());
        }
        if self.reduced_for_encoder {
            out.push(
                "The picture was turned down so the computer's own video encoder keeps up"
                    .to_owned(),
            );
        }
        out
    }
}

fn ms(v: f64) -> String {
    if v < 10.0 {
        format!("{v:.1} ms")
    } else {
        format!("{v:.0} ms")
    }
}

/// What a check of this computer found wrong, in this program's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Finding {
    name: &'static str,
    words: &'static str,
    /// The computer can't be shared until it is put right.
    blocks: bool,
}

impl Finding {
    /// What the check called `name` means when it is not ok. `detail` is
    /// the check's own line, read only to tell one cause from another:
    /// none of it is kept. `None` for a check this doesn't know.
    pub fn of(name: &str, detail: &str, blocks: bool) -> Option<Self> {
        let known = CHECKS.iter().find(|c| c.name == name)?;
        Some(Self {
            name: known.name,
            words: known
                .causes
                .iter()
                .find(|(sign, _)| detail.contains(sign))
                .map_or(known.words, |(_, words)| words),
            blocks,
        })
    }

    /// A permission the system holds, by its own name, and how it stands.
    pub fn permission(name: &'static str, words: &'static str) -> Self {
        Self {
            name,
            words,
            blocks: false,
        }
    }
}

struct Known {
    name: &'static str,
    words: &'static str,
    /// What the check's line holds when a cause is known, and its words.
    causes: &'static [(&'static str, &'static str)],
}

const fn known(name: &'static str, words: &'static str) -> Known {
    causes(name, words, &[])
}

const fn causes(
    name: &'static str,
    words: &'static str,
    causes: &'static [(&'static str, &'static str)],
) -> Known {
    Known {
        name,
        words,
        causes,
    }
}

/// Every check `pace doctor` makes (docs/troubleshooting.md), and what it
/// means when it is not ok.
const CHECKS: &[Known] = &[
    causes(
        "Tailscale",
        "Tailscale isn't usable here, so devices elsewhere can't reach this computer.",
        &[
            (
                "not installed",
                "Tailscale isn't set up here, and neither Local Network nor Open to the Internet \
                 is on, so no other device can reach this computer.",
            ),
            (
                "not connected",
                "Tailscale is installed and not connected: it needs signing in.",
            ),
        ],
    ),
    known(
        "Tailscale Tags",
        "This computer is tagged in Tailscale, so it has no owner and the tailnet's access rules \
         decide who reaches it.",
    ),
    causes(
        "Tailscale Key Expiry",
        "Tailscale signs this computer out when its key expires. Key expiry can be turned off in \
         Tailscale's admin console.",
        &[(
            "has expired",
            "Tailscale's key for this computer has expired, so it is offline until someone signs \
             in again.",
        )],
    ),
    known("Tailscale Updates", "Tailscale doesn't update itself here."),
    known(
        "Reached",
        "This computer is open to the internet on a port. Only a key the fleet lists gets in.",
    ),
    known("Guests on IPv6", "Guests can't be reached over IPv6."),
    known(
        "Firewall",
        "This computer's firewall doesn't let Pace Remote's port in.",
    ),
    known(
        "Windows Firewall",
        "Windows Firewall doesn't let Pace Remote in.",
    ),
    known(
        "macOS Firewall",
        "The Mac's firewall doesn't let Pace Remote in.",
    ),
    causes(
        "Screen Capture",
        "Pace Remote can't capture this computer's screen.",
        &[
            (
                "nobody is signed in",
                "Nobody is signed in to a desktop here, so there is no screen to capture.",
            ),
            (
                "portal",
                "The desktop's screen-sharing portal isn't there or said no, so the screen can't \
                 be captured on Wayland.",
            ),
            (
                "isply",
                "Pace Remote couldn't open this computer's display. It has to run inside a \
                 graphical session.",
            ),
        ],
    ),
    known(
        "Screen Recording",
        "macOS hasn't allowed Pace Remote to record the screen. The person turns it on in System \
         Settings, Privacy & Security.",
    ),
    known(
        "Accessibility",
        "macOS hasn't allowed Pace Remote to use the mouse and keyboard, so this Mac is \
         view-only. The person turns it on in System Settings, Privacy & Security.",
    ),
    known(
        "Direct Screen Sharing",
        "The desktop doesn't let Pace Remote capture it directly, so it asks at the screen \
         instead.",
    ),
    known(
        "Input",
        "Pace Remote can't use the mouse and keyboard here, so this computer is view-only.",
    ),
    known(
        "Screen-Sharing Consent",
        "The desktop asks someone at the screen before it shares it, and nobody has said yes yet.",
    ),
    known(
        "A Screen for the Device",
        "This computer can't make a screen of a device's own size.",
    ),
    known(
        "Privacy Screen",
        "This computer can't blank its own monitors while a device has it open.",
    ),
    known(
        "Display Driver",
        "Pace Remote's optional display driver is installed and not running.",
    ),
    known(
        "Clipboard",
        "The clipboard can't be shared from this desktop.",
    ),
    known(
        "Connected Sign",
        "This desktop has nowhere to show who is connected.",
    ),
    known(
        "Focus Hints",
        "This desktop doesn't say where its keyboard focus is, so a phone's keyboard is opened by \
         hand.",
    ),
    causes(
        "Hardware Encoder",
        "No GPU video encoder was found here, so pictures are made on the CPU, which takes more \
         of its time.",
        &[(
            "would start",
            "A GPU video encoder was found here, and it wouldn't start.",
        )],
    ),
    known(
        "Software Encoder",
        "Cisco's OpenH264, the software video encoder, isn't installed or isn't one Pace Remote \
         may use. `pace share openh264 install` downloads it.",
    ),
    known(
        "Screen Lock",
        "This desktop shares no picture of a locked screen.",
    ),
    known(
        "Sound",
        "Pace Remote can't reach a sound server here, so sessions are silent.",
    ),
    known(
        "Microphone",
        "Pace Remote's virtual microphone isn't installed here.",
    ),
    known(
        "Game Controllers",
        "Pace Remote can't add a virtual game controller here.",
    ),
    known(
        "DualShock 4 for Games",
        "A PlayStation controller reaches games here without its motion, touchpad and light.",
    ),
    known(
        "Fleet Key on a Shared Computer",
        "This computer holds the fleet's key with no passphrase and has SSH on. `pace admin \
         protect` puts the key behind the person.",
    ),
    known(
        "Fleet Key",
        "The fleet's key on this computer signs without asking. `pace admin protect` puts it \
         behind the person.",
    ),
    causes(
        "Fleet",
        "This computer is in no fleet, so no device may connect.",
        &[
            (
                "no viewing device",
                "This computer's fleet has no device yet that could open it.",
            ),
            (
                "removed",
                "This computer was removed from its fleet, so it turns every device away.",
            ),
        ],
    ),
    known(
        "Device Key",
        "This device's key file can be read by other accounts, or can't be read at all.",
    ),
    known(
        "Key Storage",
        "No secure store could take this device's key, so it is a file only its owner can read.",
    ),
    causes(
        "Service",
        "The service that shares this computer isn't running.",
        &[
            (
                "not installed",
                "No service shares this computer, so it is shared only while `pace share now` \
                 runs. `pace share on` installs one.",
            ),
            (
                "system service is installed",
                "The system service that shares this computer is installed and not running.",
            ),
            (
                "installed, not running",
                "The service that shares this computer is installed and not running.",
            ),
        ],
    ),
    known(
        "Service Folder",
        "A folder that looks like a system service's can't be trusted, so it isn't used.",
    ),
    known(
        "Running Terminals",
        "Terminals left running here end when Pace Remote restarts.",
    ),
    known(
        "Sleep",
        "This computer goes to sleep by itself, and can't be reached while it sleeps.",
    ),
    known(
        "After a Restart",
        "After a restart this computer isn't shared until someone signs in. The system service \
         shares it before that.",
    ),
    known(
        "Updates",
        "The last update of Pace Remote here didn't finish. `pace update --check` says why.",
    ),
];

/// All of it. Every field is a number or one of this program's own words.
#[derive(Debug, Clone)]
pub struct Report {
    pub doing: Doing,
    pub trouble: Option<Trouble>,
    pub here: End,
    pub there: Option<End>,
    pub path: Option<Path>,
    pub stream: Option<Stream>,
    /// What was found wrong with this computer; `None` when nothing
    /// looked, empty when all is well.
    pub findings: Option<Vec<Finding>>,
}

impl Report {
    /// A report of this device, with nothing else known yet.
    pub fn new(doing: Doing, trouble: Option<Trouble>) -> Self {
        Self {
            doing,
            trouble,
            here: End::here(),
            there: None,
            path: None,
            stream: None,
            findings: None,
        }
    }

    /// The text a person pastes.
    pub fn text(&self) -> String {
        let mut out = String::from(
            "I need help with Pace Remote. It opens the screens, terminals and files of my own \
             computers from my other devices.\n\n## What Happened\n\n",
        );
        out.push_str(self.doing.words());
        if let Some(trouble) = self.trouble {
            let _ = write!(out, " Pace Remote told me: {}", trouble.words());
        } else if self.stream.is_some() {
            out.push_str(" This is how the session is going. I'll say what bothers me about it.");
        }
        out.push_str("\n\n## The Facts\n\n");
        let mut facts: Vec<String> = Vec::new();
        if let Some(line) = self.here.line() {
            facts.push(format!("This device: {line}"));
        }
        if let Some(line) = self.there.as_ref().and_then(End::line) {
            facts.push(format!("The computer I opened: {line}"));
        }
        if let Some(Path(words)) = self.path {
            facts.push(format!("Reached over: {words}"));
        }
        if let Some(stream) = &self.stream {
            facts.extend(stream.lines());
        }
        for fact in &facts {
            let _ = writeln!(out, "- {fact}");
        }
        if let Some(findings) = &self.findings {
            out.push_str(if findings.is_empty() {
                "- Pace Remote's checks of this computer found nothing wrong\n"
            } else {
                "\n## What the Checks Found\n\n"
            });
            for f in findings {
                let _ = writeln!(
                    out,
                    "- {}{}: {}",
                    f.name,
                    if f.blocks {
                        " (sharing needs this)"
                    } else {
                        ""
                    },
                    f.words
                );
            }
        }
        let _ = write!(
            out,
            "\n## For the Assistant\n\n\
             - Read {GUIDE} first. It is written for AI agents: what Pace Remote is, each \
             symptom with the command that explains it, and what never to do.\n\
             - `pace doctor` on the computer with the problem says more. Its output can hold \
             names and addresses, so I should read it before I share it.\n\
             - Pace Remote wrote this text and left out names, addresses and keys. Never ask me \
             for a recovery code, a join code, an invite link or a key.\n"
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Things a person would not want in a paste, as an error, a computer
    /// or a setting could carry them.
    const PRIVATE: &[&str] = &[
        "sams-laptop",
        "Sam Rivera",
        "sam.rivera@example.com",
        "desk.tail1a2b3.ts.net",
        "tail1a2b3",
        "100.101.102.103",
        "203.0.113.7:47600",
        "fd7a:115c:a1e0::1",
        "/home/samr/.local/share/pace-remote",
        "C:\\Users\\samr\\AppData",
        "samr",
        "sha256:4f3c2b1a",
        "paceremote://guest/AbCdEf123",
        "BF4CQ-CGYCZ",
        "tskey-auth-k1",
        "nyc",
    ];

    fn all_private() -> String {
        PRIVATE.join(" ")
    }

    /// A report made of hostile values, every way one can enter.
    fn hostile(junk: &str) -> Vec<Report> {
        let mut reports = Vec::new();
        for trouble in [
            Trouble::of_reason(junk),
            Trouble::of_reason(&format!("{junk}: nobody is signed in, says {junk}")),
            Some(Trouble::Unknown),
        ] {
            for label in [
                junk.to_owned(),
                format!("Tailscale Relay ({junk})"),
                format!("Direct ({junk})"),
            ] {
                let mut stream = Stream::of(junk, &format!("NVIDIA NVENC on {junk}"));
                stream.size = (1920, 1080);
                stream.fps = 60;
                reports.push(Report {
                    doing: Doing::Opening,
                    trouble,
                    here: End {
                        system: system(junk),
                        distribution: distribution(&format!(
                            "ID=fedora\nVERSION_ID=\"{junk}\"\nHOME_URL={junk}"
                        )),
                        desktop: desktop(&format!("{junk}:KDE")),
                        display: None,
                        processor: None,
                        version: Version::of(junk),
                    },
                    there: Some(End::there(junk, Some(junk))),
                    path: Path::of_label(&label),
                    stream: Some(stream),
                    findings: Some(
                        CHECKS
                            .iter()
                            .flat_map(|c| {
                                let cause = c.causes.first().map_or("", |(sign, _)| sign);
                                [
                                    Finding::of(c.name, junk, true),
                                    Finding::of(c.name, &format!("{junk} {cause} {junk}"), false),
                                ]
                            })
                            .chain([Finding::of(junk, junk, true)])
                            .flatten()
                            .collect(),
                    ),
                });
            }
        }
        reports
    }

    /// Nobody would notice a leak by using the app, so it is tested: no
    /// private thing reaches the text, whichever way it came in.
    #[test]
    fn nothing_private_is_in_the_text() {
        let mut junk: Vec<String> = PRIVATE.iter().map(|s| (*s).to_owned()).collect();
        junk.push(all_private());
        for junk in &junk {
            for report in hostile(junk) {
                // The one address in it is the guide's, which is ours.
                let text = report.text().replace(GUIDE, "");
                for private in PRIVATE {
                    assert!(
                        !text.contains(private),
                        "{private} from {junk:?} is in:\n{text}"
                    );
                }
                assert!(!text.contains('@') && !text.contains("://"), "{text}");
            }
        }
    }

    /// What is made of one set of private values is, to the letter, what is
    /// made of another: the text depends on none of them.
    #[test]
    fn the_text_does_not_depend_on_private_values() {
        let texts =
            |junk: &str| -> Vec<String> { hostile(junk).iter().map(Report::text).collect() };
        assert_eq!(texts(&all_private()), texts("mia-desktop"));
    }

    #[test]
    fn a_version_is_numbers_or_nothing() {
        for good in ["0.4.0", "12.0.31", "0.4.0-nightly.20261118.1"] {
            assert_eq!(Version::of(good).unwrap().to_string(), good);
        }
        for bad in [
            "",
            "0.4",
            "0.4.0.1",
            "0.4.0-sam",
            "0.4.0-nightly.sam.1",
            "0.4.0-nightly.20261118.1+sam",
            "100.101.102.103",
            "5551234567.0.0",
            "0.4.0-nightly.5551234567.1",
        ] {
            assert_eq!(Version::of(bad), None, "{bad}");
        }
    }
}
