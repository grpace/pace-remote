//! Keeps `docs/protocol.md` describing every JSON message and structure
//! this crate puts on the wire. Run with the rest (`cargo test`), and by
//! `scripts/ci.sh`'s Docs step. `pace-network`'s `tests/docs.rs` does the
//! same for the fleet's signed documents.
//!
//! What it checks, with the names taken from the code:
//!
//! - Every message `type` has a row in the document's table of them, and
//!   that row's Fields cell names every field the message has (or points
//!   to a section with a table that does).
//! - Every object inside a message (a monitor, a wake card, the `rate`
//!   object) has its keys named together in one place: a table of fields,
//!   one table cell, or one paragraph.
//! - Every value of an enumerated field (a purpose, a codec, a clipboard kind)
//!   appears in a code span.
//!
//! serde's error for an unknown name lists every name it knows, so a new
//! message or value is found without a list kept here; each sample is a
//! struct literal, which does not compile until a new field is given a
//! value.
//!
//! What it cannot catch: a field's type, optionality or meaning; a key
//! named in the right place but in a sentence about something else; an
//! optional field a sample leaves out (give each new optional field a
//! value here); and binary layouts (datagrams, input events), which the
//! vectors in `tests/vectors.rs` pin instead.

mod doc_model;

use pace_protocol::{
    audio::AudioState,
    control::{
        Asker, AuditLine, Chroma, Codec, Control, DoorBlocked, Elsewhere, FleetState, GuestScreens,
        GuestUnseen, HostServices, InviteState, JoinRefusal, NoPicture, Purpose, RateState, Seat,
        Stage, Viewer, ViewerKey,
    },
    gamepad::{GamepadAnswer, GamepadOffer},
    monitor::{Join, Joining, Monitor, Monitors, Offer, Privacy, Shown},
    share::{ClipItem, ClipKind, Share},
    wake::{Adapter, AdapterKind, WakeCard, WakeFacts, WakeOn, WakeSent},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Every name a serde enum knows, from the error it gives for one it does
/// not. `wrap` puts the unknown name where the enum's tag goes.
fn names_of<T: DeserializeOwned>(wrap: impl Fn(&str) -> Value) -> Vec<String> {
    let probe = "zz-not-a-name";
    let error = serde_json::from_value::<T>(wrap(probe))
        .err()
        .expect("an unknown name is refused")
        .to_string();
    let expected = error
        .split_once("expected")
        .unwrap_or_else(|| panic!("serde's error lists the names: {error}"))
        .1;
    expected
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

fn unit<T: DeserializeOwned>() -> Vec<String> {
    names_of::<T>(|n| json!(n))
}

fn tagged<T: DeserializeOwned>(tag: &str) -> Vec<String> {
    names_of::<T>(|n| json!({ tag: n }))
}

fn json_of(value: &impl Serialize) -> Value {
    serde_json::to_value(value).unwrap()
}

fn seat() -> Seat {
    Seat {
        controller: true,
        keyboard_mouse: true,
    }
}

fn monitors() -> Monitors {
    Monitors {
        monitors: vec![Monitor {
            id: "DP-1".into(),
            name: "DP-1".into(),
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            primary: true,
            arranged: None,
        }],
        shown: Shown::Monitor("DP-1".into()),
        all: true,
        chosen_on_host: true,
        all_size: Some([1, 1]),
        added: None,
        join: Some(Joining {
            now: Some(Join::Beside),
            main: Offer::Yes,
            beside: Offer::No("why".into()),
            held: true,
        }),
        fitted: Some(Offer::No("why".into())),
        privacy: Some(Privacy {
            on: true,
            can: Offer::Yes,
        }),
        one_screen: Some(pace_protocol::monitor::OneScreen {
            on: true,
            sized: true,
            sized_note: Some("2560 × 1600".into()),
            can: Offer::Yes,
            failed: Some("why".into()),
        }),
        withheld: Some("why".into()),
        only_screen: false,
    }
}

fn wake_card() -> WakeCard {
    WakeCard {
        card: String::new(),
        key: vec![0],
        signature: vec![0],
    }
}

fn fleet_state() -> Option<FleetState> {
    Some(FleetState {
        id: "f5800109e1a21ae5".into(),
        roster_version: 1,
        digest: "00112233445566778899aabbccddeeff".into(),
    })
}

/// One of each control message, every optional field present.
fn control_messages() -> Vec<Control> {
    vec![
        Control::Hello {
            version: 3,
            name: "laptop".into(),
            codecs: vec![Codec::H264],
            codecs_444: vec![Codec::Hevc],
            codecs_hw: vec![Codec::Hevc],
            codec_asked: Some(Codec::H264),
            max_fps: 60,
            bitrate_kbps: 0,
            display: Some([1, 1]),
            scale: 200,
            view: Some([1, 1]),
            audio: true,
            gamepads: Some(GamepadOffer { rumble: true }),
            scaled_hevc: true,
            h264_recovery: false,
            h264_baseline: true,
            join: Some(Join::Main),
            opens: pace_protocol::monitor::Opens::Chosen,
            upright: false,
            show: Some(Shown::All),
            privacy: true,
            metered: true,
            focus_hints: false,
            gives_up: pace_protocol::control::GivesUp::FrameRate,
            delay_first: false,
            agent: Some("Claude Code".into()),
            draw_pointer: false,
        },
        Control::Welcome {
            version: 3,
            name: "desk".into(),
            codec: Codec::H264,
            chroma: Chroma::Yuv444,
            width: 1,
            height: 1,
            fps: 60,
            bitrate_kbps: 1,
            encoder: "x".into(),
            audio: Some(AudioState::Off("why".into())),
            os: "linux".into(),
            gamepads: Some(GamepadAnswer::On {
                slots: 4,
                rumble: true,
            }),
            monitors: monitors(),
            takes: vec![
                pace_protocol::control::Takes::Preset,
                pace_protocol::control::Takes::View,
            ],
        },
        Control::RequestKeyframe,
        Control::Upcoming(pace_protocol::control::Upcoming {
            id: 1,
            codec: Codec::Hevc,
            chroma: Chroma::Yuv444,
            width: 1,
            height: 1,
            start: vec![0],
        }),
        Control::UpcomingReady { id: 1 },
        Control::Metered { metered: true },
        Control::Preset {
            max_fps: 120,
            bitrate_kbps: 1,
            gives_up: pace_protocol::control::GivesUp::Size,
            delay_first: true,
        },
        Control::StreamHidden { hidden: true },
        Control::Looking {
            part: Some([0, 0, 32768, 32768]),
        },
        Control::Display {
            width: 1,
            height: 1,
            scale: 200,
        },
        Control::View {
            width: 1,
            height: 1,
        },
        Control::Privacy { on: true },
        Control::OneScreen {
            on: true,
            sized: true,
        },
        Control::Join { how: Join::Main },
        Control::AskAtComputer,
        Control::AtComputer { someone: true },
        Control::ChooseMonitor { show: Shown::All },
        Control::Restored(pace_protocol::monitor::Restored {
            wanted: Shown::All,
            why_not: Some("why".into()),
        }),
        Control::Monitors(monitors()),
        Control::Showing {
            screen: pace_protocol::control::HostScreen::SignIn,
            shells: true,
            unreadable: Some("why".into()),
            untypeable: None,
        },
        Control::Ping { t_us: 1 },
        Control::Pong {
            t_us: 1,
            peer_us: 1,
        },
        Control::FocusHint {
            editable: true,
            password: false,
            field: 1,
            rect: Some([0; 4]),
        },
        Control::Cursor {
            width: 1,
            height: 1,
            hot_x: 0,
            hot_y: 0,
            rgba: vec![0; 4],
        },
        Control::HostStats {
            fps: 1.0,
            capture_ms: 1.0,
            encode_ms: 1.0,
            send_ms: 1.0,
            bitrate_kbps: 1,
            rate: RateState {
                target_kbps: 1,
                fps: 1,
                reduced: true,
                decoder: true,
                encoder: true,
                queue_ms: 1.0,
                loss_percent: 1.0,
                scale_percent: 50,
            },
            no_picture: Some(NoPicture {
                stage: Stage::Encoder,
                owed_ms: 1,
                reason: "why".into(),
            }),
            held_by: Some("tablet".into()),
            codec_note: Some("why".into()),
        },
        Control::Viewers {
            viewers: vec![Viewer {
                id: 1,
                name: "laptop".into(),
                you: true,
                guest: true,
                seat: Some(seat()),
                screens: Some(GuestScreens::Monitor("DP-1".into())),
                unseen: Some(GuestUnseen::Gone),
            }],
        },
        Control::RemoveViewer { id: 1 },
        Control::Seat(seat()),
        Control::GuestWaiting,
        Control::GuestCertificate {
            sha256: String::new(),
        },
        Control::GuestWelcome {
            name: "studio".into(),
            seat: seat(),
        },
        Control::GuestInvite {
            ask: true,
            elsewhere: true,
            screens: GuestScreens::Monitor("DP-1".into()),
        },
        Control::GuestAnswer {
            invite: 1,
            asker: 1,
            let_in: true,
        },
        Control::GuestGrant {
            invite: 1,
            controller: Some(true),
            keyboard_mouse: Some(true),
            screens: Some(GuestScreens::All),
        },
        Control::GuestEnd { invite: 1 },
        Control::Guests {
            invites: vec![InviteState {
                invite: 1,
                link: "a".into(),
                ends: Some(1),
                ask: true,
                guest: Some("Sam".into()),
                here: true,
                unseen: Some(GuestUnseen::Elsewhere),
                seat: seat(),
                screens: GuestScreens::Monitor("DP-1".into()),
                asking: vec![Asker {
                    id: 1,
                    name: "Sam".into(),
                    from: "192.168.1.30".into(),
                }],
                elsewhere: Some(Elsewhere::Blocked {
                    why: DoorBlocked::Refused,
                }),
            }],
            made: Some(1),
            refused: Some("why".into()),
            monitors: vec![Monitor {
                id: "DP-1".into(),
                name: "Dell U2720Q (Left)".into(),
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
                primary: true,
                arranged: None,
            }],
        },
        Control::Rumble {
            slot: 0,
            low: 1,
            high: 1,
            ms: 1,
        },
        Control::PadFeatures {
            slot: 0,
            motion: true,
            touchpad: true,
        },
        Control::PadLight {
            slot: 0,
            red: 1,
            green: 1,
            blue: 1,
        },
        Control::FollowPointer { on: true },
        Control::DrawPointer { on: true },
        Control::PointerDrawn { drawn: true },
        Control::Microphone { on: true },
        Control::MicrophoneState {
            on: false,
            why: Some("why".into()),
        },
        Control::AskingOwner {
            reason: "studio is waiting for its owner".into(),
        },
        Control::Bye {
            reason: "why".into(),
        },
        Control::JoinRefused {
            why: JoinRefusal::KeyNotKept,
            detail: "the person canceled".into(),
        },
        Control::FleetHello {
            version: 3,
            purpose: Purpose::View,
            fleet: fleet_state(),
            invite: Some(1),
        },
        Control::FleetWelcome {
            fleet: fleet_state(),
            roster: Some(String::new()),
            rivals: vec![String::new()],
            services: Some(HostServices {
                ssh: Some(47601),
                version: "0.1.0".into(),
                viewers: vec!["laptop".into(), "tablet".into()],
                guests: vec!["Sam (Phone)".into()],
                asking: vec![Asker {
                    id: 1,
                    name: "Sam".into(),
                    from: "192.168.1.30".into(),
                }],
                ssh_shared: false,
            }),
            wake: vec![wake_card()],
            key_change: Some(ViewerKey {
                key: vec![0],
                proof: vec![0],
            }),
        },
        Control::Roster {
            signed: String::new(),
        },
        Control::RootKey { pkcs8: vec![0] },
        Control::PairStart {
            name: "desk".into(),
            spake: vec![0],
            host: Some("desk:47600".into()),
            label: Some("Desk".into()),
            key: Some(vec![0]),
        },
        Control::PairConfirm {
            mac: vec![0],
            viewer: Some(ViewerKey {
                key: vec![0],
                proof: vec![0],
            }),
            vouch: Some(pace_protocol::control::HostVouch {
                key: vec![0],
                until: 1,
                proof: vec![0],
            }),
        },
        Control::FleetDone {
            roster_version: 1,
            fleet: Some("f5800109e1a21ae5".into()),
        },
        Control::Recover { proof: vec![0] },
        Control::Witness {
            lines: vec!["{}".into()],
        },
        Control::Witnessed {
            seq: 1,
            line: Some("{}".into()),
        },
        Control::Removed {
            signed: String::new(),
        },
        Control::WakeRequest { card: wake_card() },
        Control::WakeReport {
            sent: vec![WakeSent {
                mac: "00:11:22:33:44:55".into(),
                to: "192.168.1.255:9".into(),
                via: Some("enp5s0".into()),
            }],
            same_network: true,
        },
        Control::AuditRead {
            before: Some(1),
            limit: 1,
            proof: vec![0],
            of: Some("sha256:00".into()),
        },
        Control::AuditEntries {
            entries: vec![AuditLine {
                seq: 2,
                time: "2026-11-19T16:21:35Z".into(),
                device: "a".into(),
                node: "a".into(),
                action: "click".into(),
                summary: "a".into(),
                result: "a".into(),
                step: Some("after".into()),
                of: Some(1),
                prev: "a".into(),
                key: Some("sha256:00".into()),
                hash: Some("a".into()),
                signature: Some("a".into()),
                received: Some(1),
            }],
            total: 2,
            intact: true,
            problems: vec!["a".into()],
            signer: Some("a".into()),
            earlier: vec!["a".into()],
        },
    ]
}

fn share_messages() -> Vec<Share> {
    vec![
        Share::Hello { clipboard: true },
        Share::Allowed {
            clipboard: true,
            files: true,
        },
        Share::ClipboardOffer {
            serial: 1,
            items: vec![ClipItem {
                kind: ClipKind::Text,
                size: 1,
            }],
        },
        Share::ClipboardFetch {
            serial: 1,
            kinds: vec![ClipKind::Png],
        },
        Share::ClipboardData {
            kind: ClipKind::Text,
            size: 1,
        },
        Share::ClipboardGone,
        Share::ClipboardSet {
            serial: 7,
            in_place: true,
        },
        Share::ClipboardNotCarried {
            not_carried: pace_protocol::share::NotCarried::TooLarge {
                kind: ClipKind::Png,
                size: 1,
            },
            alone: true,
        },
        Share::File {
            name: "a".into(),
            size: 1,
            folder: vec!["a".into()],
        },
        Share::Folder {
            folder: vec!["a".into()],
        },
        Share::FileSaved { name: "a".into() },
        Share::FileRefused { reason: "a".into() },
        Share::DragAsk { serial: 1 },
        Share::DragOffer {
            serial: 1,
            items: vec![pace_protocol::share::DragItem {
                name: "a".into(),
                size: 1,
                folder: false,
            }],
            gap: Some(pace_protocol::share::DragGap::Wayland),
        },
        Share::DragFetch {
            serial: 1,
            index: 0,
        },
    ]
}

fn wake_facts() -> WakeFacts {
    WakeFacts {
        host: String::new(),
        made: 1,
        os: "linux".into(),
        chassis: Default::default(),
        adapters: vec![Adapter {
            name: "enp5s0".into(),
            mac: "00:11:22:33:44:55".into(),
            kind: AdapterKind::Wired,
            network: Some("192.168.1.0/24".into()),
            broadcast: Some("192.168.1.255".into()),
            gateway: Some("00:11:22:33:44:01".into()),
            wake: WakeOn::On,
        }],
    }
}

/// A family of messages told apart by `tag`: every name the code knows,
/// and a sample of each, as JSON.
struct Family {
    what: &'static str,
    tag: &'static str,
    names: Vec<String>,
    samples: Vec<Value>,
}

#[test]
fn docs_protocol_describes_every_message_and_field() {
    let doc = doc_model::read();
    let mut problems = Vec::new();

    let families = [
        Family {
            what: "control messages",
            tag: "type",
            names: tagged::<Control>("type"),
            samples: control_messages().iter().map(json_of).collect(),
        },
        Family {
            what: "sharing messages",
            tag: "type",
            names: tagged::<Share>("type"),
            samples: share_messages().iter().map(json_of).collect(),
        },
    ];

    let mut objects = Vec::new();
    let mut seen = BTreeSet::new();
    for family in &families {
        for sample in &family.samples {
            let name = sample[family.tag].as_str().unwrap().to_owned();
            let keys: BTreeSet<String> = sample
                .as_object()
                .unwrap()
                .keys()
                .filter(|k| *k != family.tag)
                .cloned()
                .collect();
            if seen.insert((family.tag, name.clone()))
                && let Err(problem) = doc.row_names(family.tag, &name, &keys)
            {
                problems.push(problem);
            }
            doc_model::nested_objects(sample, &[], &mut objects);
        }
        let sampled: BTreeSet<&str> = family
            .samples
            .iter()
            .filter_map(|s| s[family.tag].as_str())
            .collect();
        let unsampled: Vec<_> = family
            .names
            .iter()
            .filter(|n| !sampled.contains(n.as_str()))
            .collect();
        assert!(
            unsampled.is_empty(),
            "crates/pace-protocol/tests/docs.rs has no sample of these {}: {unsampled:?}. Add one, \
             with every optional field set, so its fields are checked against docs/protocol.md.",
            family.what
        );
    }

    // Objects inside messages, and a wake card's facts (its `card` is the
    // facts as JSON text).
    doc_model::nested_objects(&json!([json_of(&wake_facts())]), &[], &mut objects);
    for keys in objects {
        if !doc.names_together(&keys) {
            problems.push(format!(
                "no one table, cell or paragraph names all the keys of the object {keys:?}"
            ));
        }
    }

    // Enumerated values. Enums with a catch-all (`#[serde(other)]`) accept
    // any name, so theirs are listed by hand.
    let by_hand: Vec<String> = [
        json_of(&Stage::Capture),
        json_of(&Stage::Encoder),
        json_of(&Stage::Other),
    ]
    .into_iter()
    .chain(
        [
            AdapterKind::Wired,
            AdapterKind::Wireless,
            AdapterKind::Other,
        ]
        .iter()
        .map(json_of),
    )
    .chain(
        [
            WakeOn::On,
            WakeOn::Off,
            WakeOn::Unsupported,
            WakeOn::Unknown,
        ]
        .iter()
        .map(json_of),
    )
    .map(|v| v.as_str().unwrap().to_owned())
    .collect();
    let values: [(&str, Vec<String>); 10] = [
        ("fleet exchange purposes", unit::<Purpose>()),
        ("codecs", unit::<Codec>()),
        ("chroma values", unit::<Chroma>()),
        ("sound states", unit::<AudioState>()),
        ("controller answers", unit::<GamepadAnswer>()),
        ("what a picture shows", unit::<Shown>()),
        ("clipboard kinds", unit::<ClipKind>()),
        ("why a guest sees nothing", unit::<GuestUnseen>()),
        ("why a join was refused", unit::<JoinRefusal>()),
        (
            "no-picture stages, adapter kinds and wake settings",
            by_hand,
        ),
    ];
    let named: BTreeSet<&String> = doc.places.iter().flat_map(|p| &p.names).collect();
    for (what, names) in &values {
        assert!(!names.is_empty(), "no {what} were found");
        let gone: Vec<_> = names.iter().filter(|n| !named.contains(n)).collect();
        if !gone.is_empty() {
            problems.push(format!("{what} never named in a code span: {gone:?}"));
        }
    }

    assert!(
        problems.is_empty(),
        "docs/protocol.md no longer describes what the code sends (names count only in code \
         spans, outside examples):\n  {}",
        problems.join("\n  ")
    );
}
