//! The component gallery: every block a flow draws, in its states, on one
//! page, for side-by-side parity screenshots of the apps. Each app opens it
//! only from a debug switch (docs/development.md, "The Component
//! Gallery"), never from its own menus. Its buttons raise real notices
//! through the same effects every flow uses, so a notice's look, its
//! time, holding it and putting it away can be compared too.

use crate::{
    Device, DeviceKind, DeviceNow, FleetChoice, FleetDevice, FleetRole, FleetTable, HomeChoice,
    HomePage, HostCheck, Reach, SessionNow, SidebarList, TailnetSays, fleet_table,
    flow::{
        ActivityRow, Block, ButtonRole, CodeLook, DisclosureLine, Effect, Field, FieldKind, Flow,
        FlowButton, FlowKind, LampKind, Out, RadioOption, Screen, SegmentOption, StepState, Steps,
        TextStyle, Toggle, Tone,
    },
    home_page, sidebar_list,
};
use std::sync::Arc;

struct Gallery {
    name: String,
    code: String,
    address: String,
    secret: String,
    on: bool,
    radio: String,
    segment: String,
}

pub(super) fn start(device: Arc<Device>) -> Arc<Flow> {
    Flow::begin(
        device,
        Gallery {
            name: "Studio".into(),
            code: "BF4CQ".into(),
            address: "studio.local".into(),
            secret: String::new(),
            on: true,
            radio: "a".into(),
            segment: "s1".into(),
        },
        |_, _| {},
    )
}

/// One notice in the gallery's Notices section: drawn still, in place, so
/// its states can be put side by side on every platform (brand/README.md,
/// "Notice and Banner").
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NoticeSample {
    pub tone: Tone,
    pub title: String,
    /// The line under the title; empty for none.
    pub detail: String,
    /// Its one action's name; empty for none.
    pub action: String,
    /// Over a session's picture (the smaller notice that hugs its words)
    /// rather than over a page.
    pub over_picture: bool,
}

/// The notices the gallery shows still, in their states: over a page one
/// line, still going, two lines, with an action and a title that wraps;
/// over a picture the same without a mark. Every app draws these words.
#[uniffi::export]
pub fn gallery_notices() -> Vec<NoticeSample> {
    let n = |tone, title: &str, detail: &str, action: &str, over_picture| NoticeSample {
        tone,
        title: title.into(),
        detail: detail.into(),
        action: action.into(),
        over_picture,
    };
    vec![
        n(Tone::Good, "Copied", "", "", false),
        n(Tone::Working, "Waking studio…", "", "", false),
        n(
            Tone::Live,
            "studio is awake",
            "It's ready to open.",
            "",
            false,
        ),
        n(
            Tone::Warning,
            "studio is asleep",
            "Wake it to open its screen.",
            "Wake",
            false,
        ),
        n(
            Tone::Good,
            "Removed sams-pixel from your fleet, so it can no longer open your computers",
            "",
            "",
            false,
        ),
        n(Tone::Good, "Your microphone is off.", "", "", true),
        n(
            Tone::Good,
            "No sound",
            "Turned off on this device.",
            "",
            true,
        ),
        n(
            Tone::Good,
            "Showing Monitor 2",
            "Your other monitors are still there.",
            "Show All",
            true,
        ),
        n(
            Tone::Good,
            "Clipboard sharing is off: what you copy here stays on this device.",
            "",
            "",
            true,
        ),
    ]
}

/// The pages the gallery draws under its blocks: Home with its lead card,
/// its cards and chips, the sidebar's computers, and the Fleet table, each
/// made by the functions the app's own pages use, from a sample fleet whose
/// computers are each in another state.
#[derive(Debug, Clone, uniffi::Record)]
pub struct GalleryPages {
    pub home: HomePage,
    pub sidebar: SidebarList,
    pub fleet: FleetTable,
}

/// The gallery's sample pages (no computer in them has a picture, which an
/// app adds from its own samples). `tries`: as `HomeChoice::tries`.
#[uniffi::export]
pub fn gallery_pages(tries: bool) -> GalleryPages {
    let (devices, now) = sample_fleet();
    let groups = vec!["Home".to_owned(), "Lab".to_owned()];
    let view = HomeChoice {
        manages: true,
        tries,
        ..Default::default()
    };
    GalleryPages {
        home: home_page(devices.clone(), now.clone(), groups.clone(), view),
        sidebar: sidebar_list(devices.clone(), now.clone(), groups.clone(), tries),
        fleet: fleet_table(
            devices,
            now,
            groups,
            FleetChoice {
                tries,
                ..Default::default()
            },
        ),
    }
}

/// One device in each state a card can show.
fn sample_fleet() -> (Vec<FleetDevice>, Vec<DeviceNow>) {
    let device = |name: &str, os: &str, kind, role, group: &str| FleetDevice {
        name: name.into(),
        label: name.into(),
        computer: !matches!(kind, DeviceKind::Phone | DeviceKind::Tablet),
        this_device: false,
        role,
        kind,
        os: os.into(),
        groups: if group.is_empty() {
            Vec::new()
        } else {
            vec![group.into()]
        },
        wakeable: false,
        seen: None,
        opened: None,
        picture: None,
    };
    let ready = |name: &str, open_on: &[&str]| DeviceNow {
        check: Some(HostCheck {
            address: String::new(),
            reach: Reach::Ready {
                open_on: open_on.iter().map(|n| (*n).to_owned()).collect(),
                guests: Vec::new(),
            },
            services_known: true,
            ssh_port: Some(22),
            way: String::new(),
        }),
        ..DeviceNow::of(name)
    };
    let silent = |name: &str| DeviceNow {
        check: Some(HostCheck {
            address: String::new(),
            reach: Reach::Offline,
            services_known: false,
            ssh_port: None,
            way: String::new(),
        }),
        ..DeviceNow::of(name)
    };
    use {DeviceKind as K, FleetRole as R};
    let devices = vec![
        FleetDevice {
            opened: Some(1),
            ..device("studio", "linux", K::Desktop, R::Standard, "Home")
        },
        device("media-pc", "windows", K::Desktop, R::HostOnly, "Home"),
        device("macbook", "macos", K::Laptop, R::Admin, ""),
        device("server", "linux", K::Server, R::HostOnly, "Lab"),
        FleetDevice {
            wakeable: true,
            ..device("workshop", "windows", K::Desktop, R::Standard, "Lab")
        },
        device("cabin", "linux", K::Desktop, R::Standard, ""),
        device("sams-pixel", "android", K::Phone, R::Standard, ""),
    ];
    let now = vec![
        DeviceNow {
            session: Some(SessionNow::Live),
            open: true,
            front: true,
            delay_ms: Some(4),
            ..ready("studio", &[])
        },
        ready("media-pc", &["laptop"]),
        ready("macbook", &[]),
        DeviceNow {
            session: Some(SessionNow::Reconnecting),
            open: true,
            ..ready("server", &[])
        },
        silent("workshop"),
        silent("cabin"),
        DeviceNow {
            tailnet: Some(TailnetSays::Online),
            ..DeviceNow::of("sams-pixel")
        },
    ];
    (devices, now)
}

/// A sample button.
fn b(id: &str, label: &str, role: ButtonRole) -> FlowButton {
    FlowButton::new(id, label, role)
}

impl Steps for Gallery {
    fn screen(&self, _device: &Arc<Device>) -> Screen {
        let mut blocks = vec![
            Block::heading("Text"),
            Block::text("Body: what a step says, in sentence case."),
            Block::small("Small: a quieter line under something."),
            Block::Text {
                text: "Warning: something to look at.".into(),
                style: TextStyle::Warning,
            },
            Block::Text {
                text: "Danger: what went wrong.".into(),
                style: TextStyle::Danger,
            },
            Block::heading("Choice Rows"),
            Block::choices([
                (
                    b("noop-1", "Start a New Fleet", ButtonRole::Primary),
                    "The main choice: the accent fill.".into(),
                ),
                (
                    b("noop-2", "Join a Fleet", ButtonRole::Secondary),
                    "Another way: the surface and its border.".into(),
                ),
                (
                    b("noop-3", "Use Recovery Code", ButtonRole::Quiet),
                    "A Quiet one looks the same as Secondary here.".into(),
                ),
                (
                    b("noop-4", "Leave the Fleet", ButtonRole::Destructive),
                    "One that removes something: danger words.".into(),
                ),
                (
                    b("noop-5", "Join a Fleet", ButtonRole::Secondary).busy(true, "Joining…"),
                    "Busy keeps its size.".into(),
                ),
                (
                    b("noop-6", "Add a Screen", ButtonRole::Secondary)
                        .enabled(false)
                        .why("Disabled, with the reason under it."),
                    "Not now.".into(),
                ),
            ]),
            Block::heading("Buttons"),
            Block::stack([
                b("noop-7", "Primary", ButtonRole::Primary),
                b("noop-8", "Secondary", ButtonRole::Secondary),
                b("noop-9", "Quiet, Standing Alone", ButtonRole::Quiet),
                b("noop-10", "Remove Guest…", ButtonRole::Destructive),
                b("noop-11", "Danger", ButtonRole::Danger),
                b("noop-12", "Busy", ButtonRole::Secondary).busy(true, "Checking…"),
                b("noop-13", "Disabled", ButtonRole::Secondary)
                    .enabled(false)
                    .why("Why it can't be pressed now."),
            ]),
            Block::button(
                b("noop-14", "One Button", ButtonRole::Secondary),
                "A lone button, with what it does under it.",
            ),
            Block::heading("Fields"),
            Block::beside(b("noop-18", "Clear", ButtonRole::Quiet)),
            Field::new("name", "Name")
                .value(&self.name)
                .placeholder("e.g. Workstation")
                .hint("A name: shown as typed, words starting with capitals.")
                .block(),
            Field::new("code", "Join Code")
                .value(&self.code)
                .placeholder("Code from the other device")
                .kind(FieldKind::Code)
                .hint("A code: the code face, kept in capitals.")
                .block(),
            Field::new("address", "Control Server")
                .value(&self.address)
                .placeholder("https://")
                .kind(FieldKind::Address)
                .error(Some("An address: this one is missing https://.".into()))
                .block(),
            Field::new("secret", "Recovery Code")
                .value(&self.secret)
                .placeholder("XXXX-XXXX-XXXX-…")
                .kind(FieldKind::Secret)
                .hint("A secret: shown as dots.")
                .block(),
            Block::heading("Switches"),
            Toggle::switch("on", "Share This Computer", self.on)
                .detail("A switch: something on or off now.")
                .block(),
            Toggle::switch("pending", "Keep Sharing at the Sign-In Screen", true)
                .detail("Its change is being made.")
                .pending(true)
                .block(),
            Toggle::check("check", "Make Admin", false)
                .detail("A check box, one of several.")
                .badge("Recommended")
                .block(),
            Block::RadioGroup {
                id: "radio".into(),
                selected: self.radio.clone(),
                options: vec![
                    RadioOption {
                        id: "a".into(),
                        label: "Sign In to Tailscale Here".into(),
                        detail: "One of several, chosen.".into(),
                        badge: String::new(),
                        enabled: true,
                    },
                    RadioOption {
                        id: "b".into(),
                        label: "Use the Tailscale App".into(),
                        detail: "Another.".into(),
                        badge: String::new(),
                        enabled: true,
                    },
                ],
            },
            Block::heading("Segmented"),
            Block::Segmented {
                id: "segment".into(),
                selected: self.segment.clone(),
                options: vec![
                    SegmentOption {
                        id: "s1".into(),
                        label: "Show Join Code".into(),
                        enabled: true,
                    },
                    SegmentOption {
                        id: "s2".into(),
                        label: "Enter Join Code".into(),
                        enabled: true,
                    },
                ],
            },
            Block::heading("Banners"),
            Block::banner_with(
                Tone::Warning,
                "Sam wants to come in",
                "An answer and its other way: a pair.",
                [
                    b("noop-15", "Let In", ButtonRole::Primary),
                    b("noop-16", "Turn Away", ButtonRole::Secondary),
                ],
            ),
            Block::banner_with(
                Tone::Danger,
                "Couldn't check this computer",
                "One button that fixes it.",
                [b("noop-17", "Check Again", ButtonRole::Secondary)],
            ),
            Block::banner(Tone::Live, "Sharing is on", "Live: the green lamp."),
            Block::banner(Tone::Good, "Up to date", "Good: the quiet mark."),
            Block::banner(Tone::Working, "Asking your router", "Working: the spinner."),
            Block::heading("Statuses"),
            Block::Status {
                name: "studio".into(),
                lamp: LampKind::Live,
                word: "Ready".into(),
                text: "Live.".into(),
                working: false,
            },
            Block::Status {
                name: "laptop".into(),
                lamp: LampKind::Warning,
                word: "Key Expiring".into(),
                text: "Needs attention.".into(),
                working: false,
            },
            Block::Status {
                name: "server".into(),
                lamp: LampKind::Failed,
                word: "Not Answering".into(),
                text: "Failed.".into(),
                working: false,
            },
            Block::Status {
                name: "Fleet Key".into(),
                lamp: LampKind::Good,
                word: "In Place".into(),
                text: "Passed: the quiet check.".into(),
                working: false,
            },
            Block::Status {
                name: "nas".into(),
                lamp: LampKind::Idle,
                word: "Checking".into(),
                text: "Being found out.".into(),
                working: true,
            },
            Block::heading("Permissions"),
        ];
        {
            use crate::permissions::{Found, Grant, Holder, Measured};
            let sample = |grant, holder, found, program: &str| Measured {
                grant,
                holder,
                found,
                program: program.into(),
                detail: String::new(),
            };
            let mut main_used = false;
            for (n, m) in [
                sample(
                    Grant::ScreenRecording,
                    Holder::Host,
                    Found::NotCounted,
                    "/Applications/Pace Remote.app",
                ),
                sample(
                    Grant::Accessibility,
                    Holder::SystemService,
                    Found::Missing,
                    "/Library/Application Support/Pace Remote/bin/pace-host",
                ),
                sample(Grant::Microphone, Holder::App, Found::NotAsked, ""),
                sample(Grant::Camera, Holder::App, Found::Allowed, ""),
                sample(Grant::LocalNetwork, Holder::App, Found::Unknown, ""),
            ]
            .iter()
            .enumerate()
            {
                if n > 0 {
                    blocks.push(Block::Divider);
                }
                blocks.push(crate::permissions::block(m, "this device", &mut main_used));
            }
        }
        blocks.extend([
            Block::Working {
                text: "Waiting for a device".into(),
                clock: Some("4:52".into()),
            },
            Block::heading("Codes"),
            Block::code("BF4CQ-CGYCZ", CodeLook::Join),
            Block::code("FXVN-81DS-YAR6-VW0Y-K2PQ-7TMB", CodeLook::Secret),
            Block::code("paceremote://guest/2A3SQMB7RTXK4WPN9DFHYC", CodeLook::Link),
            Block::code(
                "https://login.tailscale.com/a/1a2b3c4d5e6f",
                CodeLook::Command,
            ),
            Block::code(
                "7f3a 9c21 e4b0 5d88 a1f6 0c3e 92d7 4b15 6e08 f3a9 c27d 18e5 b4f0 6a93 d21c 85e7",
                CodeLook::Fingerprint,
            ),
            Block::QrPair {
                payload: "paceremote://pair/BF4CQ-CGYCZ".into(),
                code: "BF4CQ-CGYCZ".into(),
                status: "Waiting for a device \u{b7} Works once".into(),
                clock: Some("4:52".into()),
                note: "A tap on the QR code or the code shows it large.".into(),
                large: crate::kit::large_pairing(
                    "paceremote://pair/BF4CQ-CGYCZ",
                    "BF4CQ-CGYCZ",
                    "Works once, for 5 minutes from when it was made.",
                ),
            },
            Block::heading("And the Rest"),
            Block::Change {
                label: "Fleet ID".into(),
                was: "8585 4a2c".into(),
                now: "c0de 1f2e".into(),
            },
            Block::Activity {
                row: ActivityRow {
                    title: "laptop opened the screen".into(),
                    lamp: None,
                    word: "Done".into(),
                    from: "From laptop".into(),
                    when: 1_796_000_000,
                    time: String::new(),
                    code: String::new(),
                    why: String::new(),
                    kept: String::new(),
                    dispute: String::new(),
                },
            },
            Block::Disclosure {
                id: "gallery-details".into(),
                title: "Technical Details".into(),
                summary: "3 checks passed".into(),
                lines: vec![DisclosureLine {
                    label: "Screen Recording".into(),
                    value: "Allowed.".into(),
                    lamp: Some(LampKind::Good),
                    code: false,
                }],
                code: Some("[OK] Screen Recording: allowed".into()),
                button: None,
            },
            Block::Divider,
        ]);
        blocks.push(Block::heading("Notices"));
        blocks.push(Block::small(
            "Each raises a real notice, as a flow does: it stays as long as its words take to \
             read, a finger or the pointer on it holds it, a tap or a click puts it away. Work \
             under way stays until the live one takes its place.",
        ));
        blocks.push(Block::stack([
            b("notice-good", "Show a Notice", ButtonRole::Secondary),
            b(
                "notice-working",
                "Show Work Under Way",
                ButtonRole::Secondary,
            ),
            b("notice-live", "Show a Live Notice", ButtonRole::Secondary),
            b("notice-wait", "Show One That Waits", ButtonRole::Secondary),
            b("notice-withdraw", "Withdraw It", ButtonRole::Secondary),
        ]));
        // Steps last: a step's content runs to the next step or the end.
        blocks.extend([
            Block::heading("Steps"),
            Block::step(1, "Named Studio", StepState::Done),
            Block::beside(b("noop-19", "Edit Name", ButtonRole::Quiet)),
            Block::step(2, "Connect Your Devices", StepState::Current),
            Block::text("The current step holds its content and its one action."),
            Block::button(b("noop-20", "Continue", ButtonRole::Primary), ""),
            Block::step(3, "Start or Join a Fleet", StepState::Later),
        ]);
        Screen {
            title: "Component Gallery".into(),
            subtitle: "Every shared component, in its states.".into(),
            blocks,
            // A page has no Done: nothing to leave.
            buttons: Vec::new(),
            ..Default::default()
        }
    }

    fn set_text(&mut self, id: &str, text: String) {
        match id {
            "name" => self.name = text,
            "code" => self.code = text,
            "address" => self.address = text,
            "secret" => self.secret = text,
            _ => {}
        }
    }

    fn set_on(&mut self, id: &str, on: bool, _out: &mut Out<Self>) {
        if id == "on" {
            self.on = on;
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        match id {
            "a" | "b" => self.radio = id.into(),
            "s1" | "s2" => self.segment = id.into(),
            "notice-good" => out.notice(Tone::Good, "Copied", "The join code is on the clipboard."),
            "notice-working" => out.notice_as(
                Tone::Working,
                "Waking studio…",
                "Work under way: the spinner, until the next with its key.",
                "gallery-wake",
            ),
            "notice-live" => out.notice_as(
                Tone::Live,
                "studio is awake",
                "It answered after 4 seconds, and opens now.",
                "gallery-wake",
            ),
            "notice-wait" => out.effect(Effect::Notify {
                notice: crate::kit::needs_you(
                    "Sam wants to come in".into(),
                    "This one stays until it is answered, put away or withdrawn.".into(),
                    "gallery-asking".into(),
                    crate::flows::FlowEntry {
                        flow: FlowKind::Gallery,
                        label: "Let In or Turn Away…".into(),
                        enabled: true,
                        why: String::new(),
                        danger: false,
                        checked: None,
                    },
                ),
            }),
            "notice-withdraw" => out.effect(Effect::Withdraw {
                key: "gallery-asking".into(),
            }),
            _ => {}
        }
    }
}
