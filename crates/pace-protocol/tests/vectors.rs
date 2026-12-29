//! Test vectors for the wire format, as printed in `docs/protocol.md`.
//! Each vector is checked both ways: encoding the values gives exactly
//! these bytes, and decoding the bytes gives back the values. A change
//! that breaks one of these changes the protocol: update the document
//! and `VERSION` with it, never only the hex here.

use bytes::{Bytes, BytesMut};
use pace_protocol::{
    audio::{AudioPacket, AudioState},
    control::{
        Asker, Chroma, Codec, Control, FleetState, Format, GuestUnseen, HostServices, NoPicture,
        Purpose, RateState, Stage, Takes, Viewer, ViewerKey,
    },
    input::{InputDecoder, InputEvent},
    monitor::{Area, Join, Joining, Monitor, Monitors, Offer, Opens, Privacy, Restored, Shown},
    pointer::PointerAt,
    report::ReceiverReport,
    share::{ClipItem, ClipKind, Share},
    video::{
        Assembled, Frame, FrameMeta, Packetizer, Reassembler, RecoveryRequest, ResendRequest,
        Timing,
    },
};
use std::time::{Duration, Instant};

fn unhex(text: &str) -> Vec<u8> {
    let text: String = text.split_whitespace().collect();
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn reassemble(packets: &[Bytes]) -> Vec<Assembled> {
    let mut r = Reassembler::new(Timing {
        rtt: Duration::from_millis(40),
        frame_interval: Duration::from_millis(16),
    });
    let now = Instant::now();
    let mut out = Vec::new();
    for p in packets {
        r.push(p, now);
        out.extend(std::iter::from_fn(|| r.poll(now)));
    }
    out
}

/// Section 7.1 to 7.3: a keyframe cut into three data fragments and one
/// parity fragment, which is the XOR of the data shards when there is one.
#[test]
fn video_keyframe_with_one_parity_fragment() {
    let meta = FrameMeta {
        stream: 0,
        frame: 7,
        keyframe: true,
        reduced: false,
        format: Format::H264_420,
        capture_us: 1_763_456_789_000_000,
        host_us: 2500,
        recovers_from: None,
    };
    let wire = [
        "0101 0000 07000000 0000 0300 0b000000 402f7cc7da430600 c4090000 0400 0100 00000000 50616365",
        "0101 0000 07000000 0100 0300 0b000000 402f7cc7da430600 c4090000 0400 0100 00000000 2052656d",
        "0101 0000 07000000 0200 0300 0b000000 402f7cc7da430600 c4090000 0400 0100 00000000 6f7465",
        "0101 0000 07000000 0300 0300 0b000000 402f7cc7da430600 c4090000 0400 0100 00000000 1f476308",
    ]
    .map(|h| Bytes::from(unhex(h)));
    let mut out = Vec::new();
    let count = Packetizer::new(15).packetize(meta, b"Pace Remote", 40, &mut out);
    assert_eq!((count, &out[..]), (3, &wire[..]));

    let whole = || {
        Assembled::Frame(Frame {
            meta,
            data: b"Pace Remote".to_vec(),
        })
    };
    assert_eq!(reassemble(&wire), [whole()]);
    // Any one fragment lost, the frame comes back from the other three.
    for lost in 0..wire.len() {
        let kept: Vec<Bytes> = (0..wire.len())
            .filter(|&i| i != lost)
            .map(|i| wire[i].clone())
            .collect();
        assert_eq!(reassemble(&kept), [whole()], "lost {lost}");
    }
}

/// Section 7.3: seven 2-byte data shards and two parity shards, which only
/// a Reed-Solomon decoder rebuilds.
#[test]
fn video_frame_with_two_parity_fragments() {
    let meta = FrameMeta {
        stream: 0,
        frame: 8,
        keyframe: false,
        reduced: false,
        format: Format::H264_420,
        capture_us: 1_763_456_789_016_667,
        host_us: 2500,
        recovers_from: None,
    };
    let payloads = [
        "5061", "6365", "2052", "656d", "6f74", "6520", "3236", "2a57", "640e",
    ];
    let wire: Vec<Bytes> = payloads
        .iter()
        .enumerate()
        .map(|(i, p)| {
            Bytes::from(unhex(&format!(
                "0100 0000 08000000 {i:02x}00 0700 0e000000 5b707cc7da430600 c4090000 0200 0200 00000000 {p}"
            )))
        })
        .collect();
    let mut out = Vec::new();
    let count = Packetizer::new(15).packetize(meta, b"Pace Remote 26", 38, &mut out);
    assert_eq!((count, &out[..]), (7, &wire[..]));

    // A keyframe first, so the reassembler starts a chain at all; then
    // frame 8 with data fragments 0 and 5 lost.
    let key = FrameMeta {
        frame: 7,
        keyframe: true,
        ..meta
    };
    let mut first = Vec::new();
    Packetizer::new(0).packetize(key, b"k", 1200, &mut first);
    let kept: Vec<Bytes> = first
        .into_iter()
        .chain(
            (0..wire.len())
                .filter(|i| ![0, 5].contains(i))
                .map(|i| wire[i].clone()),
        )
        .collect();
    let frames: Vec<Vec<u8>> = reassemble(&kept)
        .into_iter()
        .filter_map(|a| match a {
            Assembled::Frame(f) => Some(f.data),
            _ => None,
        })
        .collect();
    assert_eq!(frames, [b"k".to_vec(), b"Pace Remote 26".to_vec()]);
}

/// Section 7.1: a keyframe the host made smaller for the network carries
/// flag bit 1 beside bit 0, and the viewer reads both back.
#[test]
fn video_reduced_keyframe() {
    let meta = FrameMeta {
        stream: 0,
        frame: 9,
        keyframe: true,
        reduced: true,
        format: Format::H264_420,
        capture_us: 1_763_456_789_000_000,
        host_us: 2500,
        recovers_from: None,
    };
    let wire = Bytes::from(unhex(
        "0103 0000 09000000 0000 0100 02000000 402f7cc7da430600 c4090000 0200 0000 00000000 6b31",
    ));
    let mut out = Vec::new();
    Packetizer::new(0).packetize(meta, b"k1", 1200, &mut out);
    assert_eq!(out, std::slice::from_ref(&wire));
    assert_eq!(
        reassemble(&[wire]),
        [Assembled::Frame(Frame {
            meta,
            data: b"k1".to_vec(),
        })]
    );
}

/// Section 7.1: a host that encodes the screen twice moves a viewer to
/// its second stream at a keyframe captured later than anything it sent
/// the viewer before. The viewer follows, and what arrives late of the
/// stream it left is no longer its own.
#[test]
fn video_second_stream() {
    let first = FrameMeta {
        stream: 0,
        frame: 900,
        keyframe: true,
        reduced: false,
        format: Format::H264_420,
        capture_us: 1_763_456_789_000_000,
        host_us: 2500,
        recovers_from: None,
    };
    let moved = FrameMeta {
        stream: pace_protocol::video::STREAM_LOW,
        frame: 7,
        reduced: true,
        capture_us: first.capture_us + 16_667,
        ..first
    };
    let late = FrameMeta {
        frame: 901,
        keyframe: false,
        capture_us: first.capture_us + 1,
        ..first
    };
    let wire = [
        "0101 0000 84030000 0000 0100 02000000 402f7cc7da430600 c4090000 0200 0000 00000000 6b30",
        "0103 0100 07000000 0000 0100 02000000 5b707cc7da430600 c4090000 0200 0000 00000000 6b31",
        "0100 0000 85030000 0000 0100 02000000 412f7cc7da430600 c4090000 0200 0000 00000000 6430",
    ]
    .map(|hex| Bytes::from(unhex(hex)));
    for ((meta, data), wire) in [(first, b"k0"), (moved, b"k1"), (late, b"d0")]
        .into_iter()
        .zip(&wire)
    {
        let mut out = Vec::new();
        Packetizer::new(0).packetize(meta, data, 1200, &mut out);
        assert_eq!(out, std::slice::from_ref(wire), "frame {}", meta.frame);
    }
    assert_eq!(
        reassemble(&wire),
        [
            Assembled::Frame(Frame {
                meta: first,
                data: b"k0".to_vec(),
            }),
            Assembled::Frame(Frame {
                meta: moved,
                data: b"k1".to_vec(),
            }),
        ]
    );
}

/// Section 7.1: each frame says its own codec and chroma in `flags`, so a
/// host can change format at a keyframe with no message to race it.
#[test]
fn video_frame_formats() {
    for (format, keyframe, hex) in [
        (
            Format::new(Codec::H264, Chroma::Yuv420),
            true,
            "0101 0000 09000000 0000 0100 02000000 402f7cc7da430600 c4090000 0200 0000 00000000 6b31",
        ),
        (
            Format::new(Codec::Hevc, Chroma::Yuv420),
            true,
            "0105 0000 09000000 0000 0100 02000000 402f7cc7da430600 c4090000 0200 0000 00000000 6b31",
        ),
        (
            Format::new(Codec::Hevc, Chroma::Yuv444),
            true,
            "0115 0000 09000000 0000 0100 02000000 402f7cc7da430600 c4090000 0200 0000 00000000 6b31",
        ),
        (
            Format::new(Codec::Av1, Chroma::Yuv420),
            true,
            "0109 0000 09000000 0000 0100 02000000 402f7cc7da430600 c4090000 0200 0000 00000000 6b31",
        ),
    ] {
        let meta = FrameMeta {
            stream: 0,
            frame: 9,
            keyframe,
            reduced: false,
            format,
            capture_us: 1_763_456_789_000_000,
            host_us: 2500,
            recovers_from: None,
        };
        let wire = Bytes::from(unhex(hex));
        let mut out = Vec::new();
        Packetizer::new(0).packetize(meta, b"k1", 1200, &mut out);
        assert_eq!(out, std::slice::from_ref(&wire), "{format}");
        assert_eq!(
            reassemble(&[wire]),
            [Assembled::Frame(Frame {
                meta,
                data: b"k1".to_vec(),
            })],
            "{format}"
        );
    }
    // Codec number 3 is nothing: the datagram is dropped as malformed.
    let wire = Bytes::from(unhex(
        "010d 0000 09000000 0000 0100 02000000 402f7cc7da430600 c4090000 0200 0000 00000000 6b31",
    ));
    assert_eq!(reassemble(&[wire]), []);
}

/// Sections 7.1 and 7.5: a viewer that gave up on frame 12 says it has
/// nothing from there on; the host answers with frame 20, an HEVC frame
/// flagged as a recovery frame that refers to nothing from frame 12 on,
/// and the viewer decodes on from it.
#[test]
fn video_recovery() {
    let request = RecoveryRequest {
        stream: 0,
        from: 12,
        resending: false,
    };
    let wire = unhex("0b 00 0000 0c000000");
    assert_eq!(request.encode()[..], wire[..]);
    assert_eq!(RecoveryRequest::parse(&wire), Some(request));
    // The same, asked early beside resends: answered only if it can be.
    let early = RecoveryRequest {
        resending: true,
        ..request
    };
    let wire = unhex("0b 01 0000 0c000000");
    assert_eq!(early.encode()[..], wire[..]);
    assert_eq!(RecoveryRequest::parse(&wire), Some(early));

    let base = FrameMeta {
        stream: 0,
        frame: 10,
        keyframe: true,
        reduced: false,
        format: Format::new(Codec::Hevc, Chroma::Yuv420),
        capture_us: 1_763_456_789_000_000,
        host_us: 2500,
        recovers_from: None,
    };
    let answer = FrameMeta {
        frame: 20,
        keyframe: false,
        capture_us: base.capture_us + 166_667,
        recovers_from: Some(12),
        ..base
    };
    let wire = Bytes::from(unhex(
        "0124 0000 14000000 0000 0100 02000000 4bba7ec7da430600 c4090000 0200 0000 0c000000 7231",
    ));
    let mut out = Vec::new();
    Packetizer::new(0).packetize(answer, b"r1", 1200, &mut out);
    assert_eq!(out, std::slice::from_ref(&wire));

    let timing = Timing {
        rtt: Duration::from_millis(40),
        frame_interval: Duration::from_millis(16),
    };
    let mut r = Reassembler::new(timing);
    let now = Instant::now();
    let cut = |meta: FrameMeta| {
        let mut out = Vec::new();
        Packetizer::new(0).packetize(meta, b"..", 1200, &mut out);
        out.remove(0)
    };
    // Frames 10 and 11 arrive; 12 never does, and 13 waits behind it.
    for frame in [10, 11, 13] {
        r.push(
            &cut(FrameMeta {
                frame,
                keyframe: frame == 10,
                ..base
            }),
            now,
        );
    }
    let mut asked = None;
    let mut at = now;
    while asked.is_none() && at < now + Duration::from_secs(1) {
        at += Duration::from_millis(1);
        while let Some(out) = r.poll(at) {
            if let Assembled::Recover(req) = out {
                asked = Some(req);
            }
        }
    }
    assert_eq!(asked, Some(request));
    r.push(&wire, at);
    assert_eq!(
        r.poll(at),
        Some(Assembled::Frame(Frame {
            meta: answer,
            data: b"r1".to_vec(),
        }))
    );
}

/// Section 7.4: resend requests for one fragment and for a whole frame.
#[test]
fn resend_requests() {
    for (req, hex) in [
        (vec![1], "02 00 0000 07000000 0100 0100"),
        (vec![], "02 00 0000 07000000 0000"),
    ] {
        let req = ResendRequest {
            stream: 0,
            frame: 7,
            indices: req,
        };
        let wire = unhex(hex);
        assert_eq!(req.encode()[..], wire[..]);
        assert_eq!(ResendRequest::parse(&wire), Some(req));
    }
}

/// Section 6: one event of each kind.
#[test]
fn input_events() {
    let vectors = [
        (
            InputEvent::PointerAbs {
                x: 0x8000,
                y: 0x4000,
            },
            "01 0080 0040",
        ),
        (InputEvent::PointerRel { dx: -3, dy: 5 }, "02 fdff 0500"),
        (
            InputEvent::Button {
                button: 1,
                down: true,
            },
            "03 01 01",
        ),
        (InputEvent::Wheel { dx: 0, dy: -120 }, "04 0000 88ff"),
        (
            InputEvent::Key {
                usage: 0x04,
                down: true,
            },
            "05 0400 01",
        ),
        (InputEvent::Text("hé✓".into()), "06 0600 68c3a9e29c93"),
    ];
    let mut stream = Vec::new();
    for (event, hex) in &vectors {
        let mut wire = Vec::new();
        event.encode(&mut wire);
        assert_eq!(wire, unhex(hex), "{event:?}");
        stream.extend(wire);
    }
    let mut decoder = InputDecoder::default();
    decoder.push(&stream);
    for (event, _) in vectors {
        assert_eq!(decoder.next_event(), Ok(Some(event)));
    }
    assert_eq!(decoder.next_event(), Ok(None));
}

/// Section 8: an audio datagram carrying the previous frame too.
#[test]
fn audio_datagram() {
    let packet = AudioPacket {
        frame_samples: 240,
        seq: 41,
        capture_us: 1_763_456_789_000_000,
        frame: &[0xfc, 0x01, 0x02],
        prev: Some(&[0xfc, 0xaa]),
    };
    let wire = unhex("03 00 f000 29000000 402f7cc7da430600 0300 0200 fc0102 fcaa");
    assert_eq!(packet.encode(&mut BytesMut::new())[..], wire[..]);
    assert_eq!(AudioPacket::parse(&wire), Some(packet));
}

/// A length-prefixed JSON message: the prefix, then the text exactly.
fn framed(prefix: &str, json: &str) -> Vec<u8> {
    let mut out = unhex(prefix);
    assert_eq!(
        u32::from_le_bytes(out[..4].try_into().unwrap()) as usize,
        json.len()
    );
    out.extend_from_slice(json.as_bytes());
    out
}

/// A host with one monitor, `width` by `height`, shown.
fn one_monitor(width: u32, height: u32) -> Monitors {
    Monitors {
        one_screen: None,
        monitors: vec![Monitor {
            id: "DP-1".into(),
            name: "DP-1".into(),
            x: 0,
            y: 0,
            width,
            height,
            primary: true,
            arranged: None,
        }],
        shown: Shown::Monitor("DP-1".into()),
        all: false,
        chosen_on_host: false,
        all_size: None,
        added: None,
        join: None,
        fitted: None,
        privacy: None,
        withheld: None,
        only_screen: false,
    }
}

/// Sections 4.2, 4.3 and 5: Hello, Welcome, FleetHello and FleetWelcome.
#[test]
fn control_messages() {
    let fleet = || {
        Some(FleetState {
            id: "f5800109e1a21ae5".into(),
            roster_version: 3,
            digest: String::new(),
        })
    };
    let vectors = [
        (
            Control::Hello {
                version: 3,
                name: "laptop".into(),
                codecs: vec![Codec::Hevc, Codec::H264],
                codecs_444: vec![Codec::Hevc],
                codecs_hw: vec![Codec::Hevc, Codec::H264],
                codec_asked: None,
                max_fps: 60,
                bitrate_kbps: 0,
                display: Some([2560, 1440]),
                scale: 100,
                view: None,
                audio: true,
                gamepads: None,
                scaled_hevc: false,
                h264_recovery: false,
                h264_baseline: false,
                join: None,
                opens: Default::default(),
                upright: false,
                show: None,
                privacy: false,
                metered: false,
                focus_hints: false,
                gives_up: pace_protocol::control::GivesUp::FrameRate,
                delay_first: false,
                agent: None,
                draw_pointer: false,
            },
            "b8000000",
            r#"{"type":"hello","version":3,"name":"laptop","codecs":["hevc","h264"],"codecs_444":["hevc"],"codecs_hw":["hevc","h264"],"max_fps":60,"bitrate_kbps":0,"display":[2560,1440],"audio":true}"#,
        ),
        (
            Control::Welcome {
                version: 3,
                name: "desk".into(),
                codec: Codec::Hevc,
                chroma: Chroma::Yuv444,
                width: 2560,
                height: 1440,
                fps: 60,
                bitrate_kbps: 20000,
                encoder: "NVIDIA NVENC".into(),
                audio: Some(AudioState::On),
                os: "linux".into(),
                gamepads: None,
                monitors: one_monitor(2560, 1440),
                takes: Vec::new(),
            },
            "3d010000",
            r#"{"type":"welcome","version":3,"name":"desk","codec":"hevc","chroma":"444","width":2560,"height":1440,"fps":60,"bitrate_kbps":20000,"encoder":"NVIDIA NVENC","audio":"on","os":"linux","monitors":{"monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"primary":true}],"shown":{"monitor":"DP-1"}}}"#,
        ),
        // After 0.1.0, negotiated: a host that takes `preset` and `view`
        // says so in its welcome (section 13), and only such a host is sent
        // them. The window's size also travels in `hello`, which a host of
        // 0.1.0 ignores as it does any field it does not know.
        (
            Control::Welcome {
                version: 3,
                name: "desk".into(),
                codec: Codec::Hevc,
                chroma: Chroma::Yuv444,
                width: 2560,
                height: 1440,
                fps: 60,
                bitrate_kbps: 20000,
                encoder: "NVIDIA NVENC".into(),
                audio: Some(AudioState::On),
                os: "linux".into(),
                gamepads: None,
                monitors: one_monitor(2560, 1440),
                takes: vec![Takes::Preset, Takes::View],
            },
            "57010000",
            r#"{"type":"welcome","version":3,"name":"desk","codec":"hevc","chroma":"444","width":2560,"height":1440,"fps":60,"bitrate_kbps":20000,"encoder":"NVIDIA NVENC","audio":"on","os":"linux","monitors":{"monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"primary":true}],"shown":{"monitor":"DP-1"}},"takes":["preset","view"]}"#,
        ),
        (
            Control::Hello {
                version: 3,
                name: "laptop".into(),
                codecs: vec![Codec::Hevc, Codec::H264],
                codecs_444: Vec::new(),
                codecs_hw: Vec::new(),
                codec_asked: None,
                max_fps: 60,
                bitrate_kbps: 0,
                display: Some([2560, 1440]),
                scale: 100,
                view: Some([1600, 900]),
                audio: false,
                gamepads: None,
                scaled_hevc: false,
                h264_recovery: false,
                h264_baseline: false,
                join: None,
                opens: Default::default(),
                upright: false,
                show: None,
                privacy: false,
                metered: false,
                focus_hints: false,
                gives_up: pace_protocol::control::GivesUp::FrameRate,
                delay_first: false,
                agent: None,
                draw_pointer: false,
            },
            "8b000000",
            r#"{"type":"hello","version":3,"name":"laptop","codecs":["hevc","h264"],"max_fps":60,"bitrate_kbps":0,"display":[2560,1440],"view":[1600,900]}"#,
        ),
        (
            Control::View {
                width: 1600,
                height: 900,
            },
            "29000000",
            r#"{"type":"view","width":1600,"height":900}"#,
        ),
        (
            Control::Preset {
                max_fps: 120,
                bitrate_kbps: 0,
                gives_up: pace_protocol::control::GivesUp::Size,
                delay_first: true,
            },
            "55000000",
            r#"{"type":"preset","max_fps":120,"bitrate_kbps":0,"gives_up":"size","delay_first":true}"#,
        ),
        (
            Control::FleetHello {
                version: 3,
                purpose: Purpose::View,
                fleet: fleet(),
                invite: None,
            },
            "68000000",
            r#"{"type":"fleet_hello","version":3,"purpose":"view","fleet":{"id":"f5800109e1a21ae5","roster_version":3}}"#,
        ),
        (
            Control::FleetHello {
                version: 3,
                purpose: Purpose::TakeOver,
                fleet: fleet(),
                invite: None,
            },
            "6d000000",
            r#"{"type":"fleet_hello","version":3,"purpose":"take_over","fleet":{"id":"f5800109e1a21ae5","roster_version":3}}"#,
        ),
        (
            Control::FleetWelcome {
                fleet: fleet(),
                roster: None,
                rivals: Vec::new(),
                services: Some(HostServices {
                    ssh: Some(47601),
                    version: "0.0.2-nightly.20261118.1".into(),
                    viewers: vec!["laptop".into(), "tablet".into()],
                    guests: Vec::new(),
                    asking: Vec::new(),
                    ssh_shared: false,
                }),
                wake: Vec::new(),
                key_change: None,
            },
            "a9000000",
            r#"{"type":"fleet_welcome","fleet":{"id":"f5800109e1a21ae5","roster_version":3},"services":{"ssh":47601,"version":"0.0.2-nightly.20261118.1","viewers":["laptop","tablet"]}}"#,
        ),
        (
            Control::FleetWelcome {
                fleet: fleet(),
                roster: None,
                rivals: Vec::new(),
                services: Some(HostServices {
                    ssh: Some(47601),
                    version: "0.0.2-nightly.20261118.1".into(),
                    viewers: Vec::new(),
                    guests: Vec::new(),
                    asking: Vec::new(),
                    ssh_shared: false,
                }),
                wake: Vec::new(),
                key_change: None,
            },
            "8b000000",
            r#"{"type":"fleet_welcome","fleet":{"id":"f5800109e1a21ae5","roster_version":3},"services":{"ssh":47601,"version":"0.0.2-nightly.20261118.1"}}"#,
        ),
        // A guest knocking: every device that checks on the computer hears it.
        (
            Control::FleetWelcome {
                fleet: fleet(),
                roster: None,
                rivals: Vec::new(),
                services: Some(HostServices {
                    ssh: None,
                    version: "0.0.2-nightly.20261118.1".into(),
                    viewers: Vec::new(),
                    guests: Vec::new(),
                    asking: vec![Asker {
                        id: 2,
                        name: "Sam (iPhone)".into(),
                        from: "192.168.1.30".into(),
                    }],
                    ssh_shared: false,
                }),
                wake: Vec::new(),
                key_change: None,
            },
            "bf000000",
            r#"{"type":"fleet_welcome","fleet":{"id":"f5800109e1a21ae5","roster_version":3},"services":{"version":"0.0.2-nightly.20261118.1","asking":[{"id":2,"name":"Sam (iPhone)","from":"192.168.1.30"}]}}"#,
        ),
        // A guest watching: every device that checks on the computer can
        // say a stranger has it open.
        (
            Control::FleetWelcome {
                fleet: fleet(),
                roster: None,
                rivals: Vec::new(),
                services: Some(HostServices {
                    ssh: None,
                    version: "0.0.2-nightly.20261118.1".into(),
                    viewers: vec!["laptop".into()],
                    guests: vec!["Sam (iPhone)".into()],
                    asking: Vec::new(),
                    ssh_shared: false,
                }),
                wake: Vec::new(),
                key_change: None,
            },
            "ae000000",
            r#"{"type":"fleet_welcome","fleet":{"id":"f5800109e1a21ae5","roster_version":3},"services":{"version":"0.0.2-nightly.20261118.1","viewers":["laptop"],"guests":["Sam (iPhone)"]}}"#,
        ),
        (
            Control::PairConfirm {
                mac: vec![0x11; 32],
                viewer: Some(ViewerKey {
                    key: vec![0x30; 4],
                    proof: vec![0x22; 4],
                }),
                vouch: None,
            },
            "7b000000",
            r#"{"type":"pair_confirm","mac":"ERERERERERERERERERERERERERERERERERERERERERE=","viewer":{"key":"MDAwMA==","proof":"IiIiIg=="}}"#,
        ),
        (
            Control::PairConfirm {
                mac: vec![0x11; 32],
                viewer: None,
                vouch: None,
            },
            "4c000000",
            r#"{"type":"pair_confirm","mac":"ERERERERERERERERERERERERERERERERERERERERERE="}"#,
        ),
        (
            Control::Removed {
                signed: "<removal statement>".into(),
            },
            "31000000",
            r#"{"type":"removed","signed":"<removal statement>"}"#,
        ),
    ];
    for (msg, prefix, json) in vectors {
        let wire = framed(prefix, json);
        assert_eq!(msg.encode(), wire);
        assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
    }
}

/// Section 13: what came after 0.1.0 reaches only a peer that asked for
/// it. A host of 0.1.0 says nothing of what it takes, so a viewer sends it
/// no `preset` or `view`; a name a viewer does not know is skipped, not a
/// reason to end the session; and a field a peer does not know, such as
/// `hello`'s `view` at a host of 0.1.0, is ignored.
#[test]
fn what_came_after_0_1_0_is_negotiated() {
    let welcome = |takes: &str| {
        format!(
            r#"{{"type":"welcome","version":3,"name":"desk","codec":"h264","chroma":"420","width":1920,"height":1080,"fps":60,"bitrate_kbps":20000,"encoder":"x","os":"linux","monitors":{{"monitors":[{{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":1920,"height":1080,"primary":true}}],"shown":{{"monitor":"DP-1"}}}}{takes}}}"#
        )
    };
    let takes_of = |json: String| match Control::decode_body(json.as_bytes()).unwrap() {
        Control::Welcome { takes, .. } => takes,
        other => panic!("not a welcome: {other:?}"),
    };
    // A host of 0.1.0.
    assert!(takes_of(welcome("")).is_empty());
    assert_eq!(
        takes_of(welcome(r#","takes":["view","something_later","preset"]"#)),
        vec![Takes::View, Takes::Preset]
    );
    // The fields of `hello` and `welcome` a peer does not know.
    let hello = br#"{"type":"hello","version":3,"name":"v","codecs":["h264"],"max_fps":60,"bitrate_kbps":0,"view":[1600,900],"something_later":{"a":1}}"#;
    assert!(matches!(
        Control::decode_body(hello).unwrap(),
        Control::Hello {
            view: Some([1600, 900]),
            ..
        }
    ));
    assert!(matches!(
        Control::decode_body(welcome(r#","something_later":[1,2]"#).as_bytes()).unwrap(),
        Control::Welcome { .. }
    ));
}

/// Section 9.2: a clipboard offer on the sharing channel.
#[test]
fn share_message() {
    let msg = Share::ClipboardOffer {
        serial: 1,
        items: vec![ClipItem {
            kind: ClipKind::Text,
            size: 12,
        }],
    };
    let wire = framed(
        "49000000",
        r#"{"type":"clipboard_offer","serial":1,"items":[{"kind":"text","size":12}]}"#,
    );
    assert_eq!(msg.encode(), wire);
    assert_eq!(Share::decode_body(&wire[4..]).unwrap(), msg);

    // The host has a viewer's offer on its clipboard: a paste may follow.
    let msg = Share::ClipboardSet {
        serial: 42,
        in_place: true,
    };
    let wire = framed(
        "34000000",
        r#"{"type":"clipboard_set","serial":42,"in_place":true}"#,
    );
    assert_eq!(msg.encode(), wire);
    assert_eq!(Share::decode_body(&wire[4..]).unwrap(), msg);

    // A copy too large to carry, said rather than dropped.
    let msg = Share::ClipboardNotCarried {
        not_carried: pace_protocol::share::NotCarried::TooLarge {
            kind: ClipKind::Png,
            size: 10_380_902,
        },
        alone: true,
    };
    let wire = framed(
        "5c000000",
        r#"{"type":"clipboard_not_carried","why":"too_large","kind":"png","size":10380902,"alone":true}"#,
    );
    assert_eq!(msg.encode(), wire);
    assert_eq!(Share::decode_body(&wire[4..]).unwrap(), msg);
}

// ---- Game controllers (section 6.1) ----------------------------------------
// One block of their own, apart from the vectors above.

mod gamepads {
    use super::{framed, one_monitor, unhex};
    use pace_protocol::{
        control::{Chroma, Codec, Control},
        gamepad::{GamepadAnswer, GamepadKind, GamepadOffer, GamepadState, buttons, caps},
        input::{InputDecoder, InputEvent},
    };

    fn check_gamepad_input(vectors: &[(InputEvent, &str)]) {
        let mut stream = Vec::new();
        for (event, hex) in vectors {
            let mut wire = Vec::new();
            event.encode(&mut wire);
            assert_eq!(wire, unhex(hex), "{event:?}");
            stream.extend(wire);
        }
        let mut decoder = InputDecoder::default();
        decoder.push(&stream);
        for (event, _) in vectors {
            assert_eq!(decoder.next_event().as_ref(), Ok(&Some(event.clone())));
        }
        assert_eq!(decoder.next_event(), Ok(None));
    }

    /// Sections 4.3 and 6.2: a phone whose decoder shows a host's scaled
    /// HEVC; the host's answer; a button change on the stream.
    #[test]
    fn input_datagrams() {
        let vectors = [
            (
                Control::Hello {
                    version: 3,
                    name: "phone".into(),
                    codecs: vec![Codec::Hevc, Codec::H264],
                    codecs_444: vec![],
                    codecs_hw: vec![],
                    codec_asked: None,
                    max_fps: 60,
                    bitrate_kbps: 0,
                    display: None,
                    scale: 100,
                    view: None,
                    audio: false,
                    gamepads: Some(GamepadOffer { rumble: true }),
                    scaled_hevc: true,
                    h264_recovery: false,
                    h264_baseline: false,
                    join: None,
                    opens: Default::default(),
                    upright: false,
                    show: None,
                    privacy: false,
                    metered: false,
                    focus_hints: false,
                    gives_up: pace_protocol::control::GivesUp::FrameRate,
                    delay_first: false,
                    agent: None,
                    draw_pointer: false,
                },
                "90000000",
                r#"{"type":"hello","version":3,"name":"phone","codecs":["hevc","h264"],"max_fps":60,"bitrate_kbps":0,"gamepads":{"rumble":true},"scaled_hevc":true}"#,
            ),
            (
                Control::Welcome {
                    version: 3,
                    name: "desk".into(),
                    codec: Codec::Hevc,
                    chroma: Chroma::Yuv420,
                    width: 1920,
                    height: 1080,
                    fps: 60,
                    bitrate_kbps: 20000,
                    encoder: String::new(),
                    audio: None,
                    os: "linux".into(),
                    gamepads: Some(GamepadAnswer::On {
                        slots: 4,
                        rumble: true,
                    }),
                    monitors: one_monitor(1920, 1080),
                    takes: Vec::new(),
                },
                "50010000",
                r#"{"type":"welcome","version":3,"name":"desk","codec":"hevc","chroma":"420","width":1920,"height":1080,"fps":60,"bitrate_kbps":20000,"encoder":"","os":"linux","gamepads":{"on":{"slots":4,"rumble":true}},"monitors":{"monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":1920,"height":1080,"primary":true}],"shown":{"monitor":"DP-1"}}}"#,
            ),
        ];
        for (msg, prefix, json) in vectors {
            let wire = framed(prefix, json);
            assert_eq!(msg.encode(), wire);
            assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
        }

        check_gamepad_input(&[(
            InputEvent::GamepadButtons {
                slot: 0,
                edges: 1,
                buttons: buttons::SOUTH | buttons::DPAD_UP,
            },
            "0a 00 0100 01080000",
        )]);
    }

    /// Sections 4.3, 5.2 and 6.2: a phone on a metered link; a host taking
    /// input with its history and metered changes; the phone's link no
    /// longer metered; a click after relative motion, named by its mark;
    /// a motion total; and a controller datagram carrying the press of a
    /// tap whose own datagrams were lost.
    #[test]
    fn input_history_and_metered() {
        use pace_protocol::input::{GamepadDatagram, MotionTotal};
        let vectors = [
            (
                Control::Hello {
                    version: 3,
                    name: "phone".into(),
                    codecs: vec![Codec::Hevc, Codec::H264],
                    codecs_444: vec![],
                    codecs_hw: vec![],
                    codec_asked: None,
                    max_fps: 60,
                    bitrate_kbps: 0,
                    display: None,
                    scale: 100,
                    view: None,
                    audio: false,
                    gamepads: Some(GamepadOffer { rumble: true }),
                    scaled_hevc: false,
                    h264_recovery: false,
                    h264_baseline: false,
                    join: None,
                    opens: Default::default(),
                    upright: false,
                    show: None,
                    privacy: false,
                    metered: true,
                    focus_hints: false,
                    gives_up: pace_protocol::control::GivesUp::FrameRate,
                    delay_first: false,
                    agent: None,
                    draw_pointer: false,
                },
                "8c000000",
                r#"{"type":"hello","version":3,"name":"phone","codecs":["hevc","h264"],"max_fps":60,"bitrate_kbps":0,"gamepads":{"rumble":true},"metered":true}"#,
            ),
            (
                Control::Welcome {
                    version: 3,
                    name: "desk".into(),
                    codec: Codec::Hevc,
                    chroma: Chroma::Yuv420,
                    width: 1920,
                    height: 1080,
                    fps: 60,
                    bitrate_kbps: 20000,
                    encoder: String::new(),
                    audio: None,
                    os: "linux".into(),
                    gamepads: Some(GamepadAnswer::On {
                        slots: 4,
                        rumble: true,
                    }),
                    monitors: one_monitor(1920, 1080),
                    takes: Vec::new(),
                },
                "50010000",
                r#"{"type":"welcome","version":3,"name":"desk","codec":"hevc","chroma":"420","width":1920,"height":1080,"fps":60,"bitrate_kbps":20000,"encoder":"","os":"linux","gamepads":{"on":{"slots":4,"rumble":true}},"monitors":{"monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":1920,"height":1080,"primary":true}],"shown":{"monitor":"DP-1"}}}"#,
            ),
            (
                Control::Metered { metered: false },
                "22000000",
                r#"{"type":"metered","metered":false}"#,
            ),
        ];
        for (msg, prefix, json) in vectors {
            let wire = framed(prefix, json);
            assert_eq!(msg.encode(), wire);
            assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
        }

        check_gamepad_input(&[
            (
                InputEvent::MotionMark {
                    seq: 7,
                    x: -3,
                    y: 5,
                },
                "0b 07000000 fdffffff 05000000",
            ),
            (
                InputEvent::Button {
                    button: 1,
                    down: true,
                },
                "03 01 01",
            ),
        ]);

        let total = MotionTotal {
            seq: 7,
            x: -3,
            y: 5,
        };
        let wire = unhex("07 00 0000 07000000 fdffffff 05000000");
        assert_eq!(total.encode()[..], wire[..]);
        assert_eq!(MotionTotal::parse(&wire), Some(total));
        assert_eq!(MotionTotal::parse(&wire[..15]), None);

        let healed = GamepadDatagram {
            slot: 0,
            edges: 2,
            seq: 43,
            state: GamepadState::default(),
            earlier: [buttons::SOUTH | buttons::DPAD_UP, 0, 0],
        };
        let wire = unhex(
            "08 00 0200 2b000000 00000000 0000 0000 0000 0000 0000 0000 01080000 00000000 00000000",
        );
        assert_eq!(healed.encode()[..], wire[..]);
        assert_eq!(GamepadDatagram::parse(&wire), Some(healed));
        assert_eq!(GamepadDatagram::parse(&wire[..24]), None);
    }

    /// Section 6.2: an input-stream tail repeat datagram (kind 12).
    #[test]
    fn input_repeat_datagram() {
        use bytes::Bytes;
        use pace_protocol::input::InputRepeat;
        let wire = Bytes::from(unhex("0c 00 0300 1000000000000000 030101"));
        let rep = InputRepeat {
            offset: 16,
            bytes: Bytes::from_static(&[0x03, 0x01, 0x01]),
        };
        assert_eq!(rep.encode(), wire);
        assert_eq!(InputRepeat::parse(&wire), Some(rep));
    }

    /// Section 6.1: a controller arrives, is held (A down, left stick pushed
    /// right and up, right trigger half pulled), and leaves.
    #[test]
    fn gamepad_events() {
        let held = GamepadState {
            buttons: buttons::SOUTH | buttons::DPAD_UP,
            left_x: 32767,
            left_y: -16384,
            right_x: 0,
            right_y: 0,
            left_trigger: 0,
            right_trigger: 32768,
        };
        check_gamepad_input(&[
            (
                InputEvent::GamepadArrived {
                    slot: 0,
                    kind: GamepadKind::Xbox,
                    caps: caps::RUMBLE,
                },
                "07 00 01 0100",
            ),
            (
                InputEvent::GamepadState {
                    slot: 0,
                    state: held,
                },
                "09 00 01080000 ff7f 00c0 0000 0000 0000 0080",
            ),
            (InputEvent::GamepadLeft { slot: 0 }, "08 00"),
        ]);
    }

    /// Sections 4.3 and 6.1: a viewer offering controllers and rumble, the
    /// host accepting four slots, and a rumble for slot 0.
    #[test]
    fn gamepad_messages() {
        let vectors = [
            (
                Control::Hello {
                    version: 3,
                    name: "laptop".into(),
                    codecs: vec![Codec::H264],
                    codecs_444: vec![],
                    codecs_hw: vec![],
                    codec_asked: None,
                    max_fps: 60,
                    bitrate_kbps: 0,
                    display: None,
                    scale: 100,
                    view: None,
                    audio: false,
                    gamepads: Some(GamepadOffer { rumble: true }),
                    scaled_hevc: false,
                    h264_recovery: false,
                    h264_baseline: false,
                    join: None,
                    opens: Default::default(),
                    upright: false,
                    show: None,
                    privacy: false,
                    metered: false,
                    focus_hints: false,
                    gives_up: pace_protocol::control::GivesUp::FrameRate,
                    delay_first: false,
                    agent: None,
                    draw_pointer: false,
                },
                "77000000",
                r#"{"type":"hello","version":3,"name":"laptop","codecs":["h264"],"max_fps":60,"bitrate_kbps":0,"gamepads":{"rumble":true}}"#,
            ),
            (
                Control::Welcome {
                    version: 3,
                    name: "desk".into(),
                    codec: Codec::H264,
                    chroma: Chroma::Yuv420,
                    width: 1920,
                    height: 1080,
                    fps: 60,
                    bitrate_kbps: 20000,
                    encoder: String::new(),
                    audio: None,
                    os: "linux".into(),
                    gamepads: Some(GamepadAnswer::On {
                        slots: 4,
                        rumble: true,
                    }),
                    monitors: one_monitor(1920, 1080),
                    takes: Vec::new(),
                },
                "50010000",
                r#"{"type":"welcome","version":3,"name":"desk","codec":"h264","chroma":"420","width":1920,"height":1080,"fps":60,"bitrate_kbps":20000,"encoder":"","os":"linux","gamepads":{"on":{"slots":4,"rumble":true}},"monitors":{"monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":1920,"height":1080,"primary":true}],"shown":{"monitor":"DP-1"}}}"#,
            ),
            (
                Control::Welcome {
                    version: 3,
                    name: "desk".into(),
                    codec: Codec::H264,
                    chroma: Chroma::Yuv420,
                    width: 1920,
                    height: 1080,
                    fps: 60,
                    bitrate_kbps: 20000,
                    encoder: String::new(),
                    audio: None,
                    os: "linux".into(),
                    gamepads: Some(GamepadAnswer::Off("no access to /dev/uinput".into())),
                    monitors: one_monitor(1920, 1080),
                    takes: Vec::new(),
                },
                "52010000",
                r#"{"type":"welcome","version":3,"name":"desk","codec":"h264","chroma":"420","width":1920,"height":1080,"fps":60,"bitrate_kbps":20000,"encoder":"","os":"linux","gamepads":{"off":"no access to /dev/uinput"},"monitors":{"monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":1920,"height":1080,"primary":true}],"shown":{"monitor":"DP-1"}}}"#,
            ),
            (
                Control::Rumble {
                    slot: 0,
                    low: 65535,
                    high: 16384,
                    ms: 200,
                },
                "3c000000",
                r#"{"type":"rumble","slot":0,"low":65535,"high":16384,"ms":200}"#,
            ),
        ];
        for (msg, prefix, json) in vectors {
            let wire = framed(prefix, json);
            assert_eq!(msg.encode(), wire);
            assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
        }
    }

    /// Section 6.4: what the host presents of a controller, a game's
    /// light, and one sensor datagram.
    #[test]
    fn gamepad_sensors_and_lights() {
        use pace_protocol::{
            gamepad::{PadFinger, PadMotion, PadSensors},
            input::SensorsDatagram,
        };
        let vectors = [
            (
                Control::PadFeatures {
                    slot: 0,
                    motion: true,
                    touchpad: true,
                },
                "3e000000",
                r#"{"type":"pad_features","slot":0,"motion":true,"touchpad":true}"#,
            ),
            (
                Control::PadLight {
                    slot: 0,
                    red: 255,
                    green: 32,
                    blue: 0,
                },
                "3b000000",
                r#"{"type":"pad_light","slot":0,"red":255,"green":32,"blue":0}"#,
            ),
        ];
        for (msg, prefix, json) in vectors {
            let wire = framed(prefix, json);
            assert_eq!(msg.encode(), wire);
            assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
        }
        let datagram = SensorsDatagram {
            slot: 0,
            seq: 1,
            sensors: PadSensors {
                motion: Some(PadMotion {
                    time_us: 1000,
                    gyro: [160, -16, 0],
                    accel: [0, 8192, 0],
                }),
                fingers: [
                    Some(PadFinger {
                        id: 1,
                        x: 32768,
                        y: 16384,
                    }),
                    None,
                ],
            },
        };
        let wire =
            unhex("0a000300 01000000 e8030000 a000f0ff0000 000000200000 0100800040 0000000000");
        assert_eq!(wire.len(), SensorsDatagram::LEN);
        assert_eq!(&datagram.encode()[..], &wire[..]);
        assert_eq!(SensorsDatagram::parse(&wire), Some(datagram));
        assert_eq!(SensorsDatagram::parse(&wire[..33]), None, "a short one");
        let mut other = wire.clone();
        other[0] = 8;
        assert_eq!(SensorsDatagram::parse(&other), None, "another kind");
    }
}

// ---- Which screen the host shows (section 5.2) -----------------------------

/// A host that starts with the computer saying which screen the viewer
/// is looking at: its sign-in screen, a permission prompt, the desktop,
/// and a sign-in screen behind which shells and files already work.
#[test]
fn showing_messages() {
    use pace_protocol::control::HostScreen;
    let vectors = [
        (
            Control::Showing {
                screen: HostScreen::SignIn,
                shells: false,
                unreadable: None,
                untypeable: None,
            },
            "25000000",
            r#"{"type":"showing","screen":"sign_in"}"#,
        ),
        (
            Control::Showing {
                screen: HostScreen::Prompt,
                shells: false,
                unreadable: None,
                untypeable: None,
            },
            "24000000",
            r#"{"type":"showing","screen":"prompt"}"#,
        ),
        (
            Control::Showing {
                screen: HostScreen::Desktop,
                shells: false,
                unreadable: None,
                untypeable: None,
            },
            "25000000",
            r#"{"type":"showing","screen":"desktop"}"#,
        ),
        (
            Control::Showing {
                screen: HostScreen::SignIn,
                shells: true,
                unreadable: None,
                untypeable: None,
            },
            "33000000",
            r#"{"type":"showing","screen":"sign_in","shells":true}"#,
        ),
        (
            Control::Showing {
                screen: HostScreen::Desktop,
                shells: true,
                unreadable: Some("the Screen Recording permission is off".into()),
                untypeable: None,
            },
            "69000000",
            r#"{"type":"showing","screen":"desktop","shells":true,"unreadable":"the Screen Recording permission is off"}"#,
        ),
        (
            Control::Showing {
                screen: HostScreen::SignIn,
                shells: false,
                unreadable: None,
                untypeable: Some("keys are dropped".into()),
            },
            "45000000",
            r#"{"type":"showing","screen":"sign_in","untypeable":"keys are dropped"}"#,
        ),
    ];
    for (msg, prefix, json) in vectors {
        let wire = framed(prefix, json);
        assert_eq!(msg.encode(), wire);
        assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
    }
}

// ---- The viewer's screen changing size (sections 4.3 and 5.2) --------------

/// Sections 4.3 and 5.2: a host that takes changes of the viewer's screen
/// size, and the viewer's phone turning upright.
#[test]
fn display_messages() {
    let vectors = [
        (
            Control::Welcome {
                version: 3,
                name: "phone-host".into(),
                codec: Codec::Hevc,
                chroma: Chroma::Yuv420,
                width: 2096,
                height: 1176,
                fps: 60,
                bitrate_kbps: 20000,
                encoder: String::new(),
                audio: None,
                os: "macos".into(),
                gamepads: None,
                monitors: one_monitor(2096, 1176),
                takes: Vec::new(),
            },
            "2a010000",
            r#"{"type":"welcome","version":3,"name":"phone-host","codec":"hevc","chroma":"420","width":2096,"height":1176,"fps":60,"bitrate_kbps":20000,"encoder":"","os":"macos","monitors":{"monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":2096,"height":1176,"primary":true}],"shown":{"monitor":"DP-1"}}}"#,
        ),
        (
            Control::Display {
                width: 1179,
                height: 2556,
                scale: 100,
            },
            "2d000000",
            r#"{"type":"display","width":1179,"height":2556}"#,
        ),
    ];
    for (msg, prefix, json) in vectors {
        let wire = framed(prefix, json);
        assert_eq!(msg.encode(), wire);
        assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
    }
}

/// Sections 4.3 and 5.6: a `hello` that asks for the monitor it
/// remembers, a `welcome` listing two monitors of different
/// sizes, and `choose_monitor` and `monitors` both ways.
#[test]
fn monitor_messages() {
    let desk = || {
        vec![
            Monitor {
                id: "DP-1".into(),
                name: "DP-1".into(),
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
                primary: true,
                arranged: None,
            },
            Monitor {
                id: "HDMI-1".into(),
                name: "HDMI-1".into(),
                x: 2560,
                y: 360,
                width: 1920,
                height: 1080,
                primary: false,
                arranged: None,
            },
        ]
    };
    let vectors = [
        (
            Control::Hello {
                version: 3,
                name: "laptop".into(),
                codecs: vec![Codec::H264],
                codecs_444: vec![],
                codecs_hw: vec![],
                codec_asked: None,
                max_fps: 60,
                bitrate_kbps: 0,
                display: None,
                scale: 100,
                view: None,
                audio: false,
                gamepads: None,
                scaled_hevc: false,
                h264_recovery: false,
                h264_baseline: false,
                join: None,
                opens: Default::default(),
                upright: false,
                show: Some(Shown::Monitor("HDMI-1".into())),
                privacy: false,
                metered: false,
                focus_hints: false,
                gives_up: pace_protocol::control::GivesUp::FrameRate,
                delay_first: false,
                agent: None,
                draw_pointer: false,
            },
            "78000000",
            r#"{"type":"hello","version":3,"name":"laptop","codecs":["h264"],"max_fps":60,"bitrate_kbps":0,"show":{"monitor":"HDMI-1"}}"#,
        ),
        (
            Control::Welcome {
                version: 3,
                name: "desk".into(),
                codec: Codec::H264,
                chroma: Chroma::Yuv420,
                width: 1920,
                height: 1080,
                fps: 60,
                bitrate_kbps: 20000,
                encoder: String::new(),
                audio: None,
                os: "linux".into(),
                gamepads: None,
                monitors: Monitors {
                    one_screen: None,
                    monitors: desk(),
                    shown: Shown::Monitor("HDMI-1".into()),
                    all: true,
                    chosen_on_host: false,
                    all_size: None,
                    added: None,
                    join: None,
                    fitted: None,
                    privacy: None,
                    withheld: None,
                    only_screen: false,
                },
                takes: Vec::new(),
            },
            "7d010000",
            r#"{"type":"welcome","version":3,"name":"desk","codec":"h264","chroma":"420","width":1920,"height":1080,"fps":60,"bitrate_kbps":20000,"encoder":"","os":"linux","monitors":{"monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"primary":true},{"id":"HDMI-1","name":"HDMI-1","x":2560,"y":360,"width":1920,"height":1080}],"shown":{"monitor":"HDMI-1"},"all":true}}"#,
        ),
        (
            // A password field, its caret a quarter across and half down.
            Control::FocusHint {
                editable: true,
                password: true,
                field: 7,
                rect: Some([16384, 32768, 3277, 1092]),
            },
            "5e000000",
            r#"{"type":"focus_hint","editable":true,"password":true,"field":7,"rect":[16384,32768,3277,1092]}"#,
        ),
        (
            // The focus left the text field.
            Control::FocusHint {
                editable: false,
                password: false,
                field: 8,
                rect: None,
            },
            "4d000000",
            r#"{"type":"focus_hint","editable":false,"password":false,"field":8,"rect":null}"#,
        ),
        (
            // A phone, which asks for them.
            Control::Hello {
                version: 3,
                name: "phone".into(),
                codecs: vec![Codec::H264],
                codecs_444: vec![],
                codecs_hw: vec![],
                codec_asked: None,
                max_fps: 60,
                bitrate_kbps: 0,
                display: None,
                scale: 100,
                view: None,
                audio: false,
                gamepads: None,
                scaled_hevc: false,
                h264_recovery: false,
                h264_baseline: false,
                join: None,
                opens: Default::default(),
                upright: false,
                show: None,
                privacy: false,
                metered: false,
                focus_hints: true,
                gives_up: pace_protocol::control::GivesUp::FrameRate,
                delay_first: false,
                agent: None,
                draw_pointer: false,
            },
            "6e000000",
            r#"{"type":"hello","version":3,"name":"phone","codecs":["h264"],"max_fps":60,"bitrate_kbps":0,"focus_hints":true}"#,
        ),
        (
            Control::ChooseMonitor { show: Shown::All },
            "26000000",
            r#"{"type":"choose_monitor","show":"all"}"#,
        ),
        (
            Control::Monitors(Monitors {
                one_screen: None,
                monitors: desk(),
                shown: Shown::All,
                all: true,
                chosen_on_host: false,
                all_size: None,
                added: None,
                join: None,
                fitted: None,
                privacy: None,
                withheld: None,
                only_screen: false,
            }),
            "d7000000",
            r#"{"type":"monitors","monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"primary":true},{"id":"HDMI-1","name":"HDMI-1","x":2560,"y":360,"width":1920,"height":1080}],"shown":"all","all":true}"#,
        ),
        (
            // Every monitor as one picture, sent at half the desktop's
            // size: the host scaled it down to fit.
            Control::Monitors(Monitors {
                one_screen: None,
                monitors: desk(),
                shown: Shown::All,
                all: true,
                chosen_on_host: false,
                all_size: Some([2240, 720]),
                added: None,
                join: None,
                fitted: None,
                privacy: None,
                withheld: None,
                only_screen: false,
            }),
            "ed000000",
            r#"{"type":"monitors","monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"primary":true},{"id":"HDMI-1","name":"HDMI-1","x":2560,"y":360,"width":1920,"height":1080}],"shown":"all","all":true,"all_size":[2240,720]}"#,
        ),
        (
            // A Wayland host: one stream, chosen in the system's dialog.
            Control::Monitors(Monitors {
                one_screen: None,
                monitors: vec![Monitor {
                    id: "portal".into(),
                    name: "Chosen on the Computer".into(),
                    x: 0,
                    y: 0,
                    width: 2880,
                    height: 1800,
                    primary: false,
                    arranged: None,
                }],
                shown: Shown::Monitor("portal".into()),
                all: false,
                chosen_on_host: true,
                all_size: None,
                added: None,
                join: None,
                fitted: None,
                privacy: None,
                withheld: None,
                only_screen: false,
            }),
            "aa000000",
            r#"{"type":"monitors","monitors":[{"id":"portal","name":"Chosen on the Computer","x":0,"y":0,"width":2880,"height":1800}],"shown":{"monitor":"portal"},"chosen_on_host":true}"#,
        ),
    ];
    for (msg, prefix, json) in vectors {
        let wire = framed(prefix, json);
        assert_eq!(msg.encode(), wire);
        assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
    }
    // A field a reader does not know (`later`) is read past.
    let later = br#"{"type":"welcome","version":3,"name":"desk","codec":"h264","chroma":"420","width":1920,"height":1080,"fps":60,"bitrate_kbps":20000,"encoder":"NVIDIA NVENC","os":"linux","monitors":{"monitors":[],"shown":"all","later":1}}"#;
    assert!(Control::decode_body(later).is_ok());
}

/// Sections 4.3 and 5.6: a viewer that asks for a screen its own size and
/// for the host's monitors to be blanked, the host saying it did both, and
/// a host that can do neither saying why and sending a black picture.
#[test]
fn fitted_screen_and_privacy_messages() {
    let one = || {
        vec![Monitor {
            id: "DP-1".into(),
            name: "DP-1".into(),
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
            primary: true,
            arranged: None,
        }]
    };
    let vectors = [
        (
            Control::Hello {
                version: 3,
                name: "tablet".into(),
                codecs: vec![Codec::H264],
                codecs_444: vec![],
                codecs_hw: vec![],
                codec_asked: None,
                max_fps: 60,
                bitrate_kbps: 0,
                display: Some([2420, 1668]),
                scale: 200,
                view: None,
                audio: false,
                gamepads: None,
                scaled_hevc: false,
                h264_recovery: false,
                h264_baseline: false,
                join: None,
                opens: Default::default(),
                upright: false,
                show: Some(Shown::Fitted),
                privacy: true,
                metered: false,
                focus_hints: false,
                gives_up: pace_protocol::control::GivesUp::FrameRate,
                delay_first: false,
                agent: None,
                draw_pointer: false,
            },
            "9d000000",
            r#"{"type":"hello","version":3,"name":"tablet","codecs":["h264"],"max_fps":60,"bitrate_kbps":0,"display":[2420,1668],"scale":200,"show":"fitted","privacy":true}"#,
        ),
        (
            Control::ChooseMonitor {
                show: Shown::Fitted,
            },
            "29000000",
            r#"{"type":"choose_monitor","show":"fitted"}"#,
        ),
        (
            // The tablet turned upright.
            Control::Display {
                width: 1668,
                height: 2420,
                scale: 200,
            },
            "39000000",
            r#"{"type":"display","width":1668,"height":2420,"scale":200}"#,
        ),
        (
            Control::Privacy { on: true },
            "1c000000",
            r#"{"type":"privacy","on":true}"#,
        ),
        (
            Control::Monitors(Monitors {
                one_screen: None,
                monitors: one(),
                shown: Shown::Fitted,
                all: false,
                chosen_on_host: false,
                all_size: None,
                added: None,
                join: None,
                fitted: Some(Offer::Yes),
                privacy: Some(Privacy {
                    on: true,
                    can: Offer::Yes,
                }),
                withheld: None,
                only_screen: false,
            }),
            "b4000000",
            r#"{"type":"monitors","monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"primary":true}],"shown":"fitted","fitted":"yes","privacy":{"on":true,"can":"yes"}}"#,
        ),
        (
            Control::Monitors(Monitors {
                one_screen: None,
                monitors: one(),
                shown: Shown::Fitted,
                all: false,
                chosen_on_host: false,
                all_size: None,
                added: None,
                join: None,
                fitted: Some(Offer::No(
                    "Windows needs a display driver that is not installed".into(),
                )),
                privacy: Some(Privacy {
                    on: false,
                    can: Offer::No("it has no monitor of its own to blank".into()),
                }),
                withheld: Some("Windows needs a display driver that is not installed".into()),
                only_screen: false,
            }),
            "58010000",
            r#"{"type":"monitors","monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"primary":true}],"shown":"fitted","fitted":{"no":"Windows needs a display driver that is not installed"},"privacy":{"on":false,"can":{"no":"it has no monitor of its own to blank"}},"withheld":"Windows needs a display driver that is not installed"}"#,
        ),
        // A host with no monitor of its own lit holds back a screen asked
        // for beside its monitors, and says a made screen would be its
        // only one.
        (
            Control::Monitors(Monitors {
                one_screen: None,
                monitors: Vec::new(),
                shown: Shown::Fitted,
                all: false,
                chosen_on_host: false,
                all_size: None,
                added: None,
                join: None,
                fitted: Some(Offer::No("it has no screen of its own lit, so an added screen would be its main and only screen".into())),
                privacy: None,
                withheld: Some("it has no screen of its own lit, so an added screen would be its main and only screen".into()),
                only_screen: true,
            }),
            "10010000",
            r#"{"type":"monitors","monitors":[],"shown":"fitted","fitted":{"no":"it has no screen of its own lit, so an added screen would be its main and only screen"},"withheld":"it has no screen of its own lit, so an added screen would be its main and only screen","only_screen":true}"#,
        ),
    ];
    for (msg, prefix, json) in vectors {
        let wire = framed(prefix, json);
        assert_eq!(msg.encode(), wire);
        assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
    }
    // A viewer that says nothing of its scale is at 100 percent and asks
    // for no privacy; a host that says nothing offers neither.
    let plain = br#"{"type":"hello","version":3,"name":"v","codecs":["h264"],"max_fps":60,"bitrate_kbps":0}"#;
    assert!(matches!(
        Control::decode_body(plain).unwrap(),
        Control::Hello {
            scale: 100,
            view: None,
            privacy: false,
            show: None,
            codec_asked: None,
            ..
        }
    ));
    // A viewer set to one codec still lists every one it decodes, and
    // names the one asked for apart.
    let asked = br#"{"type":"hello","version":3,"name":"v","codecs":["av1","hevc","h264"],"codec_asked":"av1","max_fps":60,"bitrate_kbps":0}"#;
    assert!(matches!(
        Control::decode_body(asked).unwrap(),
        Control::Hello {
            ref codecs,
            codec_asked: Some(Codec::Av1),
            ..
        } if codecs.len() == 3
    ));
    let turned = br#"{"type":"display","width":1179,"height":2556}"#;
    assert_eq!(
        Control::decode_body(turned).unwrap(),
        Control::Display {
            width: 1179,
            height: 2556,
            scale: 100
        }
    );
    let silent = br#"{"type":"monitors","monitors":[],"shown":"all"}"#;
    let Control::Monitors(list) = Control::decode_body(silent).unwrap() else {
        panic!("not a monitors message");
    };
    assert!(!list.can_fit() && !list.privacy_on() && list.privacy.is_none());
    // Asked for a screen its size, a host that offers none shows its
    // primary monitor instead; one that offers it shows that.
    let mut list = Monitors {
        one_screen: None,
        monitors: one(),
        shown: Shown::Monitor("DP-1".into()),
        all: false,
        chosen_on_host: true,
        all_size: None,
        added: None,
        join: None,
        fitted: Some(Offer::No("why".into())),
        privacy: None,
        withheld: None,
        only_screen: false,
    };
    assert_eq!(list.resolve(&Shown::Fitted), Shown::Monitor("DP-1".into()));
    assert!(!list.can_fit());
    list.fitted = Some(Offer::Yes);
    assert_eq!(list.resolve(&Shown::Fitted), Shown::Fitted);
    // A screen its size can be had even where the monitors were chosen
    // on the host, and "Next Monitor" never steps onto it.
    assert!(list.can_fit() && !list.choosable());
    assert!(!list.choices().contains(&Shown::Fitted));
}

/// Section 5.6: how a made screen joins the desktop. A viewer remembers a
/// way and asks for it in `hello`, changes it with `join`, and the host
/// says how it joined and why it cannot join the other way.
#[test]
fn made_screen_join_messages() {
    let vectors = [
        (
            Control::Hello {
                version: 3,
                name: "tablet".into(),
                codecs: vec![Codec::H264],
                codecs_444: vec![],
                codecs_hw: vec![],
                codec_asked: None,
                max_fps: 60,
                bitrate_kbps: 0,
                display: Some([2420, 1668]),
                scale: 200,
                view: None,
                audio: false,
                gamepads: None,
                scaled_hevc: false,
                h264_recovery: false,
                h264_baseline: false,
                show: Some(Shown::Fitted),
                privacy: false,
                join: Some(Join::Beside),
                opens: Default::default(),
                upright: false,
                metered: false,
                focus_hints: false,
                gives_up: pace_protocol::control::GivesUp::FrameRate,
                delay_first: false,
                agent: None,
                draw_pointer: false,
            },
            r#"{"type":"hello","version":3,"name":"tablet","codecs":["h264"],"max_fps":60,"bitrate_kbps":0,"display":[2420,1668],"scale":200,"show":"fitted","join":"beside"}"#,
        ),
        (
            Control::Join { how: Join::Main },
            r#"{"type":"join","how":"main"}"#,
        ),
        (Control::AskAtComputer, r#"{"type":"ask_at_computer"}"#),
        (
            Control::AtComputer { someone: true },
            r#"{"type":"at_computer","someone":true}"#,
        ),
        (
            Control::Restored(Restored {
                wanted: Shown::Monitor("HDMI-1".into()),
                why_not: Some("that monitor is not connected now".into()),
            }),
            r#"{"type":"restored","wanted":{"monitor":"HDMI-1"},"why_not":"that monitor is not connected now"}"#,
        ),
        (
            Control::Monitors(Monitors {
                one_screen: None,
                monitors: vec![],
                shown: Shown::Fitted,
                all: false,
                chosen_on_host: false,
                all_size: None,
                added: Some(Area {
                    x: 1920,
                    y: 0,
                    width: 1210,
                    height: 834,
                }),
                fitted: Some(Offer::Yes),
                join: Some(Joining {
                    now: Some(Join::Main),
                    main: Offer::Yes,
                    beside: Offer::No("it has no monitor of its own".into()),
                    held: false,
                }),
                privacy: None,
                withheld: None,
                only_screen: false,
            }),
            r#"{"type":"monitors","monitors":[],"shown":"fitted","added":{"x":1920,"y":0,"width":1210,"height":834},"fitted":"yes","join":{"now":"main","main":"yes","beside":{"no":"it has no monitor of its own"}}}"#,
        ),
    ];
    for (msg, json) in vectors {
        let mut wire = (json.len() as u32).to_le_bytes().to_vec();
        wire.extend_from_slice(json.as_bytes());
        assert_eq!(msg.encode(), wire);
        assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
    }
    // A host that has made nothing and heard nothing says no `now`, and a
    // viewer that says nothing leaves the choice to the host.
    let open =
        br#"{"type":"monitors","monitors":[],"shown":"all","join":{"main":"yes","beside":"yes"}}"#;
    let Control::Monitors(list) = Control::decode_body(open).unwrap() else {
        panic!("not a monitors message");
    };
    let join = list.join.unwrap();
    assert_eq!((join.now, join.held), (None, false));
    // A viewer that opens the computer as a second screen says so.
    let second = br#"{"type":"hello","version":3,"name":"v","codecs":["h264"],"max_fps":60,"bitrate_kbps":0,"show":"fitted","join":"beside","opens":"second_screen"}"#;
    assert!(matches!(
        Control::decode_body(second).unwrap(),
        Control::Hello {
            opens: Opens::SecondScreen,
            upright: false,
            join: Some(Join::Beside),
            ..
        }
    ));
    let plain = br#"{"type":"hello","version":3,"name":"v","codecs":["h264"],"max_fps":60,"bitrate_kbps":0}"#;
    assert!(matches!(
        Control::decode_body(plain).unwrap(),
        Control::Hello { join: None, .. }
    ));
}

/// Section 7.8: a receiver report, viewer to host.
#[test]
fn receiver_report() {
    let report = ReceiverReport {
        stream: 0,
        seq: 7,
        interval_us: 100_250,
        bytes: 26_000,
        packets: 23,
        samples: 6,
        train_kbps: 4_752,
        delay_us: -1_234_567,
        decoded: Some(1_201),
        finished: 4,
        behind_ms: 0,
    };
    let wire = unhex(
        "04 01 0000 07000000 9a870100 90650000 17000000 0600 2901 7929edffffffffff b1040000 0400 0000",
    );
    assert_eq!(report.encode()[..], wire[..]);
    assert_eq!(ReceiverReport::parse(&wire), Some(report));
}

/// Section 5.2: host stats with the rate controller's state, and without
/// it.
#[test]
fn host_stats() {
    let msg = Control::HostStats {
        fps: 30.0,
        capture_ms: 0.5,
        encode_ms: 2.5,
        send_ms: 0.25,
        bitrate_kbps: 1950,
        no_picture: None,
        rate: RateState {
            target_kbps: 2100,
            fps: 30,
            reduced: true,
            decoder: false,
            encoder: false,
            queue_ms: 8.5,
            loss_percent: 0.5,
            scale_percent: 100,
        },
        held_by: None,
        codec_note: None,
    };
    let wire = framed(
        "ce000000",
        r#"{"type":"host_stats","fps":30.0,"capture_ms":0.5,"encode_ms":2.5,"send_ms":0.25,"bitrate_kbps":1950,"rate":{"target_kbps":2100,"fps":30,"reduced":true,"queue_ms":8.5,"loss_percent":0.5,"scale_percent":100}}"#,
    );
    assert_eq!(msg.encode(), wire);
    assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
    // Another device's slower link holds the picture down: it is named.
    let Control::HostStats {
        fps,
        capture_ms,
        encode_ms,
        send_ms,
        bitrate_kbps,
        rate,
        no_picture,
        ..
    } = msg
    else {
        unreachable!()
    };
    let held = Control::HostStats {
        fps,
        capture_ms,
        encode_ms,
        send_ms,
        bitrate_kbps,
        rate,
        no_picture,
        held_by: Some("tablet".into()),
        codec_note: None,
    };
    let wire = framed(
        "e1000000",
        r#"{"type":"host_stats","fps":30.0,"capture_ms":0.5,"encode_ms":2.5,"send_ms":0.25,"bitrate_kbps":1950,"rate":{"target_kbps":2100,"fps":30,"reduced":true,"queue_ms":8.5,"loss_percent":0.5,"scale_percent":100},"held_by":"tablet"}"#,
    );
    assert_eq!(held.encode(), wire);
    assert_eq!(Control::decode_body(&wire[4..]).unwrap(), held);
    // The codec this viewer asked for is not the one sent: the host says
    // why, in words.
    let noted = Control::HostStats {
        fps,
        capture_ms,
        encode_ms,
        send_ms,
        bitrate_kbps,
        rate,
        no_picture: None,
        held_by: None,
        codec_note: Some("AV1 is not used while iPhone watches: it takes only H.264".into()),
    };
    let wire = framed(
        "17010000",
        r#"{"type":"host_stats","fps":30.0,"capture_ms":0.5,"encode_ms":2.5,"send_ms":0.25,"bitrate_kbps":1950,"rate":{"target_kbps":2100,"fps":30,"reduced":true,"queue_ms":8.5,"loss_percent":0.5,"scale_percent":100},"codec_note":"AV1 is not used while iPhone watches: it takes only H.264"}"#,
    );
    assert_eq!(noted.encode(), wire);
    assert_eq!(Control::decode_body(&wire[4..]).unwrap(), noted);
    // Reduced for the viewer's decoder, which kept up with no more: said
    // so, and absent (false) otherwise.
    let slow = Control::HostStats {
        fps,
        capture_ms,
        encode_ms,
        send_ms,
        bitrate_kbps,
        rate: RateState {
            fps: 12,
            decoder: true,
            scale_percent: 75,
            ..rate
        },
        no_picture: None,
        held_by: None,
        codec_note: None,
    };
    let wire = framed(
        "dc000000",
        r#"{"type":"host_stats","fps":30.0,"capture_ms":0.5,"encode_ms":2.5,"send_ms":0.25,"bitrate_kbps":1950,"rate":{"target_kbps":2100,"fps":12,"reduced":true,"decoder":true,"queue_ms":8.5,"loss_percent":0.5,"scale_percent":75}}"#,
    );
    assert_eq!(slow.encode(), wire);
    assert_eq!(Control::decode_body(&wire[4..]).unwrap(), slow);
    // Reduced for the host's own encoder, which made no more: said so,
    // and absent (false) otherwise.
    let busy = Control::HostStats {
        fps,
        capture_ms,
        encode_ms,
        send_ms,
        bitrate_kbps,
        rate: RateState {
            fps: 34,
            encoder: true,
            ..rate
        },
        no_picture: None,
        held_by: None,
        codec_note: None,
    };
    let wire = framed(
        "dd000000",
        r#"{"type":"host_stats","fps":30.0,"capture_ms":0.5,"encode_ms":2.5,"send_ms":0.25,"bitrate_kbps":1950,"rate":{"target_kbps":2100,"fps":34,"reduced":true,"encoder":true,"queue_ms":8.5,"loss_percent":0.5,"scale_percent":100}}"#,
    );
    assert_eq!(busy.encode(), wire);
    assert_eq!(Control::decode_body(&wire[4..]).unwrap(), busy);
    // `rate` is required: every host has a rate controller.
    let without_rate = br#"{"type":"host_stats","fps":60.0,"capture_ms":0.5,"encode_ms":2.5,"send_ms":0.25,"bitrate_kbps":19000}"#;
    assert!(Control::decode_body(without_rate).is_err());
}

/// Section 5.2: host stats from a host sending no picture, and a stage
/// from a newer host.
#[test]
fn host_stats_without_a_picture() {
    let msg = Control::HostStats {
        fps: 0.0,
        capture_ms: 0.0,
        encode_ms: 0.0,
        send_ms: 0.0,
        bitrate_kbps: 0,
        rate: RateState {
            target_kbps: 20000,
            fps: 60,
            reduced: false,
            decoder: false,
            encoder: false,
            queue_ms: 0.0,
            loss_percent: 0.0,
            scale_percent: 100,
        },
        held_by: None,
        codec_note: None,
        no_picture: Some(NoPicture {
            stage: Stage::Encoder,
            owed_ms: 3500,
            reason: "its encoder (Apple VideoToolbox) returned nothing for all 210 frames it was given at 1366x768".into(),
        }),
    };
    let wire = framed(
        "64010000",
        r#"{"type":"host_stats","fps":0.0,"capture_ms":0.0,"encode_ms":0.0,"send_ms":0.0,"bitrate_kbps":0,"rate":{"target_kbps":20000,"fps":60,"reduced":false,"queue_ms":0.0,"loss_percent":0.0,"scale_percent":100},"no_picture":{"stage":"encoder","owed_ms":3500,"reason":"its encoder (Apple VideoToolbox) returned nothing for all 210 frames it was given at 1366x768"}}"#,
    );
    assert_eq!(msg.encode(), wire);
    assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
    // A field the viewer does not know is read past.
    let unknown_field = br#"{"type":"host_stats","fps":60.0,"capture_ms":0.5,"encode_ms":2.5,"send_ms":0.25,"bitrate_kbps":19000,"rate":{"target_kbps":20000,"fps":60,"reduced":false,"queue_ms":0.0,"loss_percent":0.0,"scale_percent":100},"from_the_future":{"a":1}}"#;
    assert!(matches!(
        Control::decode_body(unknown_field).unwrap(),
        Control::HostStats { .. }
    ));
    // A stage this viewer does not know still reads, as `other`.
    let newer = br#"{"type":"host_stats","fps":0.0,"capture_ms":0.0,"encode_ms":0.0,"send_ms":0.0,"bitrate_kbps":0,"rate":{"target_kbps":20000,"fps":60,"reduced":false,"queue_ms":0.0,"loss_percent":0.0,"scale_percent":100},"no_picture":{"stage":"scaler","owed_ms":4000,"reason":"its scaler returned nothing"}}"#;
    assert!(matches!(
        Control::decode_body(newer).unwrap(),
        Control::HostStats {
            no_picture: Some(NoPicture {
                stage: Stage::Other,
                ..
            }),
            ..
        }
    ));
}

/// Section 5.5: waking a sleeping machine. The exchange's `wake` purpose,
/// a request carrying a host's signed facts, the report, and the magic
/// packet the host sends; a card from a newer host with an adapter kind
/// and a setting this reader does not know.
#[test]
fn wake_messages() {
    use pace_protocol::wake::{
        Adapter, AdapterKind, WakeCard, WakeFacts, WakeOn, WakeSent, magic_packet, parse_mac,
    };
    let facts = WakeFacts {
        host: "sha256:2847401ec3f124da3aeef8b8b28e850fd3dca128e87f399b5b831920e2d4dfc5".into(),
        made: 1763456789,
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
    };
    let card = serde_json::to_string(&facts).unwrap();
    assert_eq!(
        card,
        r#"{"host":"sha256:2847401ec3f124da3aeef8b8b28e850fd3dca128e87f399b5b831920e2d4dfc5","made":1763456789,"os":"linux","adapters":[{"name":"enp5s0","mac":"00:11:22:33:44:55","kind":"wired","network":"192.168.1.0/24","broadcast":"192.168.1.255","gateway":"00:11:22:33:44:01","wake":"on"}]}"#
    );
    let vectors = [
        (
            Control::FleetHello {
                version: 3,
                purpose: Purpose::Wake,
                fleet: Some(FleetState {
                    id: "f5800109e1a21ae5".into(),
                    roster_version: 3,
                    digest: String::new(),
                }),
                invite: None,
            },
            "68000000",
            r#"{"type":"fleet_hello","version":3,"purpose":"wake","fleet":{"id":"f5800109e1a21ae5","roster_version":3}}"#.to_owned(),
        ),
        (
            Control::WakeRequest {
                card: WakeCard {
                    card: card.clone(),
                    key: vec![0x30; 4],
                    signature: vec![0x22; 4],
                },
            },
            "94010000",
            format!(
                r#"{{"type":"wake_request","card":{{"card":{},"key":"MDAwMA==","signature":"IiIiIg=="}}}}"#,
                serde_json::to_string(&card).unwrap()
            ),
        ),
        (
            Control::WakeReport {
                sent: vec![WakeSent {
                    mac: "00:11:22:33:44:55".into(),
                    to: "192.168.1.255:9".into(),
                    via: Some("enp3s0".into()),
                }],
                same_network: true,
            },
            "75000000",
            r#"{"type":"wake_report","sent":[{"mac":"00:11:22:33:44:55","to":"192.168.1.255:9","via":"enp3s0"}],"same_network":true}"#.to_owned(),
        ),
    ];
    for (msg, prefix, json) in vectors {
        let wire = framed(prefix, &json);
        assert_eq!(msg.encode(), wire);
        assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
    }

    let packet = magic_packet(parse_mac("00:11:22:33:44:55").unwrap());
    assert_eq!(
        packet.to_vec(),
        unhex(&format!("ffffffffffff{}", "001122334455".repeat(16)))
    );

    // A newer host's adapter kind and setting read as Other and Unknown,
    // and a field this reader does not know is passed over.
    let newer: WakeFacts = serde_json::from_str(
        r#"{"host":"sha256:00","made":1,"os":"linux","adapters":[{"name":"wwan0","mac":"00:11:22:33:44:66","kind":"cellular","wake":"on_pattern","speed":10}]}"#,
    )
    .unwrap();
    assert_eq!(newer.adapters[0].kind, AdapterKind::Other);
    assert_eq!(newer.adapters[0].wake, WakeOn::Unknown);

    // A card without `os` or `adapters` is refused: a host always says
    // both.
    for left_out in [
        r#"{"host":"sha256:00","made":1,"adapters":[]}"#,
        r#"{"host":"sha256:00","made":1,"os":"linux"}"#,
    ] {
        assert!(serde_json::from_str::<WakeFacts>(left_out).is_err());
    }

    // A welcome with no cards.
    match Control::decode_body(br#"{"type":"fleet_welcome","services":{"version":"0.1.0"}}"#) {
        Ok(Control::FleetWelcome { wake, .. }) => assert!(wake.is_empty()),
        other => panic!("not a welcome: {other:?}"),
    }
}

/// Sections 10.7, 11.3 and 11.2: a recovery (`fleet_hello` with purpose
/// `recover`, the proof), the end of an exchange naming the fleet, a host
/// handing a witness a line of its log and the answer, and a read of what
/// a witness keeps.
#[test]
fn recovery_and_witness_messages() {
    let line = r#"{"seq":1,"time":"2026-11-19T16:21:35Z","device":"laptop","node":"laptop","action":"kept_new","summary":"build","result":"ok","prev":"0000000000000000000000000000000000000000000000000000000000000000","key":"sha256:4444444444444444444444444444444444444444444444444444444444444444","hash":"6d2c599125655003ed8dcb2f0576d5f220a7be869dfe90295f87a7f27e78565a"}"#;
    let vectors = [
        (
            Control::FleetHello {
                version: 3,
                purpose: Purpose::Recover,
                fleet: None,
                invite: None,
            },
            r#"{"type":"fleet_hello","version":3,"purpose":"recover"}"#.to_owned(),
        ),
        (
            Control::Recover {
                proof: vec![0x11; 32],
            },
            r#"{"type":"recover","proof":"ERERERERERERERERERERERERERERERERERERERERERE="}"#.to_owned(),
        ),
        (
            Control::FleetDone {
                roster_version: 4,
                fleet: Some("f5800109e1a21ae5".into()),
            },
            r#"{"type":"fleet_done","roster_version":4,"fleet":"f5800109e1a21ae5"}"#.to_owned(),
        ),
        (
            Control::FleetHello {
                version: 3,
                purpose: Purpose::Witness,
                fleet: Some(FleetState {
                    id: "f5800109e1a21ae5".into(),
                    roster_version: 3,
                    digest: String::new(),
                }),
                invite: None,
            },
            r#"{"type":"fleet_hello","version":3,"purpose":"witness","fleet":{"id":"f5800109e1a21ae5","roster_version":3}}"#.to_owned(),
        ),
        (
            Control::Witness {
                lines: vec![line.to_owned()],
            },
            format!(
                r#"{{"type":"witness","lines":[{}]}}"#,
                serde_json::to_string(line).unwrap()
            ),
        ),
        (
            Control::Witness { lines: Vec::new() },
            r#"{"type":"witness"}"#.to_owned(),
        ),
        (
            Control::Witnessed {
                seq: 1,
                line: None,
            },
            r#"{"type":"witnessed","seq":1}"#.to_owned(),
        ),
        (
            Control::AuditRead {
                before: None,
                limit: 200,
                proof: vec![0x11; 32],
                of: Some(
                    "sha256:2847401ec3f124da3aeef8b8b28e850fd3dca128e87f399b5b831920e2d4dfc5"
                        .into(),
                ),
            },
            r#"{"type":"audit_read","limit":200,"proof":"ERERERERERERERERERERERERERERERERERERERERERE=","of":"sha256:2847401ec3f124da3aeef8b8b28e850fd3dca128e87f399b5b831920e2d4dfc5"}"#.to_owned(),
        ),
    ];
    for (msg, json) in vectors {
        let mut wire = (json.len() as u32).to_le_bytes().to_vec();
        wire.extend_from_slice(json.as_bytes());
        assert_eq!(msg.encode(), wire, "{json}");
        assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
    }
    // An end of exchange from a host in no fleet names none.
    assert_eq!(
        Control::decode_body(br#"{"type":"fleet_done","roster_version":4}"#).unwrap(),
        Control::FleetDone {
            roster_version: 4,
            fleet: None
        }
    );
}

/// Section 11.2: a host's own log names the keys it signed lines with
/// before its current one, and a witness's copy names the one key its
/// lines were checked against and no earlier ones.
#[test]
fn an_audit_answer_names_the_keys_a_log_was_signed_with() {
    let earlier = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEEREREREREREREREREREREREREREREREREREREREREREREREREREREREREREREREREREREREREREREREREREREQ==";
    let own = Control::AuditEntries {
        entries: Vec::new(),
        total: 12,
        intact: true,
        problems: Vec::new(),
        signer: None,
        earlier: vec![earlier.to_owned()],
    };
    let json = format!(
        r#"{{"type":"audit_entries","entries":[],"total":12,"intact":true,"earlier":["{earlier}"]}}"#
    );
    let mut wire = (json.len() as u32).to_le_bytes().to_vec();
    wire.extend_from_slice(json.as_bytes());
    assert_eq!(own.encode(), wire);
    assert_eq!(Control::decode_body(&wire[4..]).unwrap(), own);
    // A copy, or a log whose key never changed, leaves the field out.
    let copy = Control::AuditEntries {
        entries: Vec::new(),
        total: 0,
        intact: true,
        problems: Vec::new(),
        signer: Some(earlier.to_owned()),
        earlier: Vec::new(),
    };
    let json = format!(
        r#"{{"type":"audit_entries","entries":[],"total":0,"intact":true,"signer":"{earlier}"}}"#
    );
    assert_eq!(&copy.encode()[4..], json.as_bytes());
    assert_eq!(Control::decode_body(json.as_bytes()).unwrap(), copy);
}

/// Section 5.2: who has the screen open, as each viewer is told it. The
/// entry for the session the message goes to says `you`.
#[test]
fn viewers_message() {
    let msg = Control::Viewers {
        viewers: vec![
            Viewer {
                id: 1,
                name: "laptop".into(),
                you: false,
                guest: false,
                seat: None,
                screens: None,
                unseen: None,
            },
            Viewer {
                id: 4,
                name: "tablet".into(),
                you: true,
                guest: false,
                seat: None,
                screens: None,
                unseen: None,
            },
        ],
    };
    let wire = framed(
        "5b000000",
        r#"{"type":"viewers","viewers":[{"id":1,"name":"laptop"},{"id":4,"name":"tablet","you":true}]}"#,
    );
    assert_eq!(msg.encode(), wire);
    assert_eq!(Control::decode_body(&wire[4..]).unwrap(), msg);
    // One of the person's devices disconnects another, by its number.
    let remove = Control::RemoveViewer { id: 1 };
    let wire = framed("1f000000", r#"{"type":"remove_viewer","id":1}"#);
    assert_eq!(remove.encode(), wire);
    assert_eq!(Control::decode_body(&wire[4..]).unwrap(), remove);
    // A later host's entry with a field this viewer does not know.
    let newer = br#"{"type":"viewers","viewers":[{"id":2,"name":"Sam","since":7}]}"#;
    assert!(matches!(
        Control::decode_body(newer).unwrap(),
        Control::Viewers { viewers } if viewers.len() == 1 && viewers[0].id == 2
    ));
}

/// Sections 4.2, 5.2 and 10.10: a guest's exchange, what it is told of
/// its seat, and how one of the owner's devices looks after guests.
#[test]
fn guest_messages() {
    use pace_protocol::control::{
        DoorBlocked, Elsewhere, GuestScreens, InviteState, OpenedBy, Seat,
    };
    let seat = |controller, keyboard_mouse| Seat {
        controller,
        keyboard_mouse,
    };
    let cases = [
        (
            "47000000",
            r#"{"type":"fleet_hello","version":3,"purpose":"guest","invite":305419896}"#,
            Control::FleetHello {
                version: 3,
                purpose: Purpose::Guest,
                fleet: None,
                invite: Some(0x1234_5678),
            },
        ),
        (
            "18000000",
            r#"{"type":"guest_waiting"}"#,
            Control::GuestWaiting,
        ),
        (
            "43000000",
            r#"{"type":"guest_welcome","name":"studio","seat":{"controller":true}}"#,
            Control::GuestWelcome {
                name: "studio".into(),
                seat: seat(true, false),
            },
        ),
        // The owner gave the guest the keyboard and mouse, then took
        // everything back.
        (
            "37000000",
            r#"{"type":"seat","controller":true,"keyboard_mouse":true}"#,
            Control::Seat(seat(true, true)),
        ),
        ("0f000000", r#"{"type":"seat"}"#, Control::Seat(seat(false, false))),
        (
            "6a000000",
            r#"{"type":"fleet_hello","version":3,"purpose":"invite","fleet":{"id":"f5800109e1a21ae5","roster_version":3}}"#,
            Control::FleetHello {
                version: 3,
                purpose: Purpose::Invite,
                fleet: Some(FleetState {
                    id: "f5800109e1a21ae5".into(),
                    roster_version: 3,
                    digest: String::new(),
                }),
                invite: None,
            },
        ),
        (
            "3f000000",
            r#"{"type":"guest_invite","ask":true,"screens":{"monitor":"DP-1"}}"#,
            Control::GuestInvite {
                ask: true,
                elsewhere: false,
                screens: GuestScreens::Monitor("DP-1".into()),
            },
        ),
        (
            "43000000",
            r#"{"type":"guest_invite","ask":true,"elsewhere":true,"screens":"all"}"#,
            Control::GuestInvite {
                ask: true,
                elsewhere: true,
                screens: GuestScreens::All,
            },
        ),
        (
            "42000000",
            r#"{"type":"guest_answer","invite":305419896,"asker":2,"let_in":true}"#,
            Control::GuestAnswer {
                invite: 0x1234_5678,
                asker: 2,
                let_in: true,
            },
        ),
        (
            "40000000",
            r#"{"type":"guest_grant","invite":305419896,"keyboard_mouse":false}"#,
            Control::GuestGrant {
                invite: 0x1234_5678,
                controller: None,
                keyboard_mouse: Some(false),
                screens: None,
            },
        ),
        (
            "3a000000",
            r#"{"type":"guest_grant","invite":305419896,"screens":"main"}"#,
            Control::GuestGrant {
                invite: 0x1234_5678,
                controller: None,
                keyboard_mouse: None,
                screens: Some(GuestScreens::Main),
            },
        ),
        (
            "27000000",
            r#"{"type":"guest_end","invite":305419896}"#,
            Control::GuestEnd {
                invite: 0x1234_5678,
            },
        ),
        (
            "00000000",
            r#"{"type":"guests","invites":[{"invite":305419896,"link":"https://remote.greg.tech/guest#0938NKR-04HMASW9NF6YY41J?at=192.168.1.20:47603&end=1795312345","ends":1795298845,"ask":true,"seat":{"controller":true},"screens":{"monitor":"DP-1"},"asking":[{"id":2,"name":"Sam (iPhone)","from":"192.168.1.30"}]}],"made":305419896,"monitors":[{"id":"DP-1","name":"Dell U2720Q (Left)","x":0,"y":0,"width":2560,"height":1440,"primary":true},{"id":"DP-2","name":"Dell U2720Q (Right)","x":2560,"y":0,"width":2560,"height":1440}]}"#,
            Control::Guests {
                invites: vec![InviteState {
                    invite: 0x1234_5678,
                    link: "https://remote.greg.tech/guest#0938NKR-04HMASW9NF6YY41J?at=192.168.1.20:47603&end=1795312345".into(),
                    ends: Some(1_795_298_845),
                    ask: true,
                    guest: None,
                    here: false,
                    unseen: None,
                    seat: seat(true, false),
                    screens: GuestScreens::Monitor("DP-1".into()),
                    asking: vec![Asker {
                        id: 2,
                        name: "Sam (iPhone)".into(),
                        from: "192.168.1.30".into(),
                    }],
                    elsewhere: None,
                }],
                made: Some(0x1234_5678),
                refused: None,
                monitors: vec![
                    Monitor {
                        id: "DP-1".into(),
                        name: "Dell U2720Q (Left)".into(),
                        x: 0,
                        y: 0,
                        width: 2560,
                        height: 1440,
                        primary: true,
                        arranged: None,
                    },
                    Monitor {
                        id: "DP-2".into(),
                        name: "Dell U2720Q (Right)".into(),
                        x: 2560,
                        y: 0,
                        width: 2560,
                        height: 1440,
                        primary: false,
                        arranged: None,
                    },
                ],
            },
        ),
        (
            "00000000",
            r#"{"type":"guests","invites":[{"invite":305419896,"link":"https://remote.greg.tech/guest#0938NKR-04HMASW9NF6YY41J?at=203.0.113.7:47603,192.168.1.20:47603&end=1795312345","ends":1795312345,"seat":{"controller":true},"screens":"all","elsewhere":{"state":"open","at":"203.0.113.7:47603","by":"upnp"}},{"invite":2,"link":"https://remote.greg.tech/guest#0000002-04HMASW9NF6YY41J?at=192.168.1.20:47603&end=1795312345","ends":1795312345,"seat":{"controller":true},"screens":"main","elsewhere":{"state":"blocked","why":"carrier_nat"}}]}"#,
            Control::Guests {
                invites: vec![
                    InviteState {
                        invite: 0x1234_5678,
                        link: "https://remote.greg.tech/guest#0938NKR-04HMASW9NF6YY41J?at=203.0.113.7:47603,192.168.1.20:47603&end=1795312345".into(),
                        ends: Some(1_795_312_345),
                        ask: false,
                        guest: None,
                        here: false,
                        unseen: None,
                        seat: seat(true, false),
                        screens: GuestScreens::All,
                        asking: Vec::new(),
                        elsewhere: Some(Elsewhere::Open {
                            at: "203.0.113.7:47603".parse().unwrap(),
                            by: OpenedBy::Upnp,
                            also: None,
                            no_ipv4: None,
                        }),
                    },
                    InviteState {
                        invite: 2,
                        link: "https://remote.greg.tech/guest#0000002-04HMASW9NF6YY41J?at=192.168.1.20:47603&end=1795312345".into(),
                        ends: Some(1_795_312_345),
                        ask: false,
                        guest: None,
                        here: false,
                        unseen: None,
                        seat: seat(true, false),
                        screens: GuestScreens::Main,
                        asking: Vec::new(),
                        elsewhere: Some(Elsewhere::Blocked {
                            why: DoorBlocked::CarrierNat,
                        }),
                    },
                ],
                made: None,
                refused: None,
                monitors: Vec::new(),
            },
        ),
        // A guest of one monitor here while the picture shows another.
        (
            "00000000",
            r#"{"type":"guests","invites":[{"invite":7,"link":"https://remote.greg.tech/guest#0000007-04HMASW9NF6YY41J?at=192.168.1.20:47603&end=1795312345","guest":"Sam (iPhone)","here":true,"unseen":"elsewhere","seat":{"controller":true},"screens":{"monitor":"DP-1"}}]}"#,
            Control::Guests {
                invites: vec![InviteState {
                    invite: 7,
                    link: "https://remote.greg.tech/guest#0000007-04HMASW9NF6YY41J?at=192.168.1.20:47603&end=1795312345".into(),
                    ends: None,
                    ask: false,
                    guest: Some("Sam (iPhone)".into()),
                    here: true,
                    unseen: Some(GuestUnseen::Elsewhere),
                    seat: seat(true, false),
                    screens: GuestScreens::Monitor("DP-1".into()),
                    asking: Vec::new(),
                    elsewhere: None,
                }],
                made: None,
                refused: None,
                monitors: Vec::new(),
            },
        ),
        (
            "00000000",
            r#"{"type":"guests","refused":"this computer has as many invites as it keeps at once"}"#,
            Control::Guests {
                invites: Vec::new(),
                made: None,
                refused: Some("this computer has as many invites as it keeps at once".into()),
                monitors: Vec::new(),
            },
        ),
    ];
    for (prefix, json, msg) in cases {
        // The length is checked where the document shows it; the JSON
        // always is.
        let wire = msg.encode();
        assert_eq!(&wire[4..], json.as_bytes(), "{json}");
        if prefix != "00000000" {
            assert_eq!(wire, framed(prefix, json), "{json}");
        }
        assert_eq!(Control::decode_body(json.as_bytes()).unwrap(), msg);
    }

    // A guest in the list of who is here: as an owner's device is told
    // it, with what the guest may do, and as a guest is, where the
    // owner's devices are one entry with no name and no number.
    let to_owner = Control::Viewers {
        viewers: vec![
            Viewer {
                id: 1,
                name: "laptop".into(),
                you: true,
                guest: false,
                seat: None,
                screens: None,
                unseen: None,
            },
            Viewer {
                id: 5,
                name: "Sam (iPhone)".into(),
                you: false,
                guest: true,
                seat: Some(seat(true, false)),
                screens: Some(GuestScreens::Monitor("DP-1".into())),
                unseen: Some(GuestUnseen::OneScreen),
            },
        ],
    };
    assert_eq!(
        &to_owner.encode()[4..],
        br#"{"type":"viewers","viewers":[{"id":1,"name":"laptop","you":true},{"id":5,"name":"Sam (iPhone)","guest":true,"seat":{"controller":true},"screens":{"monitor":"DP-1"},"unseen":"one_screen"}]}"#
    );
    let to_guest = Control::Viewers {
        viewers: vec![
            Viewer {
                id: 0,
                name: String::new(),
                you: false,
                guest: false,
                seat: None,
                screens: None,
                unseen: None,
            },
            Viewer {
                id: 5,
                name: "Sam (iPhone)".into(),
                you: true,
                guest: true,
                seat: None,
                screens: None,
                unseen: None,
            },
        ],
    };
    assert_eq!(
        &to_guest.encode()[4..],
        br#"{"type":"viewers","viewers":[{"id":0,"name":""},{"id":5,"name":"Sam (iPhone)","you":true,"guest":true}]}"#
    );

    // The invite link itself (section 10.10).
    let link = pace_protocol::guest::GuestLink {
        at: vec!["192.168.1.20:47603".parse().unwrap()],
        invite: 0x1234_5678,
        secret: [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x10, 0x32],
        ends: 1_795_312_345,
        name: "Family PC".to_owned(),
        web: Vec::new(),
    };
    assert_eq!(
        link.to_text(),
        "https://remote.greg.tech/guest#0938NKR-04HMASW9NF6YY41J?at=192.168.1.20:47603\
         &end=1795312345&name=Family%20PC"
    );
    assert_eq!(
        pace_protocol::guest::GuestLink::parse(&link.to_text()),
        Ok(link.clone())
    );

    // From a computer that takes guests in a browser too: the certificate
    // it shows one, by its SHA-256.
    let web = pace_protocol::guest::GuestLink {
        web: vec![std::array::from_fn(|i| i as u8)],
        ..link
    };
    assert_eq!(
        web.to_text(),
        "https://remote.greg.tech/guest#0938NKR-04HMASW9NF6YY41J?at=192.168.1.20:47603\
         &end=1795312345&name=Family%20PC&web=AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8"
    );
    assert_eq!(
        pace_protocol::guest::GuestLink::parse(&web.to_text()),
        Ok(web)
    );
}

/// Section 6.3: where the host's pointer is, for a viewer that is not the
/// one moving it, and the datagram that says it is not to be drawn.
#[test]
fn pointer_datagrams() {
    let at = PointerAt {
        seq: 258,
        shown: true,
        x: 32768,
        y: 16384,
    };
    let wire = unhex("09 01 0201 0080 0040");
    assert_eq!(at.encode()[..], wire[..]);
    assert_eq!(PointerAt::parse(&wire), Some(at));
    let gone = PointerAt {
        seq: 259,
        shown: false,
        x: 0,
        y: 0,
    };
    let wire = unhex("09 00 0301 0000 0000");
    assert_eq!(gone.encode()[..], wire[..]);
    assert_eq!(PointerAt::parse(&wire), Some(gone));
    // No other datagram reads as one, and it reads as no other.
    assert_eq!(PointerAt::parse(&unhex("04 00 0201 0080 0040")), None);
    assert_eq!(ResendRequest::parse(&at.encode()), None);
    assert_eq!(ReceiverReport::parse(&at.encode()), None);
}

/// Sections 7.3 and 7.5: a viewer that is sent only part of a frame's
/// parity (its share, the last of the parity fragments, when another
/// viewer of the same frame needs more) rebuilds from what it gets as it
/// would from all of it, and asks again for exactly what is still missing.
#[test]
fn a_share_of_the_parity_recovers_as_all_of_it_does() {
    let meta = FrameMeta {
        stream: 0,
        frame: 3,
        keyframe: true,
        reduced: false,
        format: Format::H264_420,
        capture_us: 1_763_456_789_000_000,
        host_us: 900,
        recovers_from: None,
    };
    let data: Vec<u8> = (0..1000u32).map(|i| (i * 7 + 3) as u8).collect();
    let mut packets = Vec::new();
    // Ten data fragments, and four of parity for the viewer that needs
    // the most.
    let count = Packetizer::new(40).packetize(
        meta,
        &data,
        pace_protocol::video::HEADER_LEN + 100,
        &mut packets,
    );
    assert_eq!((count, packets.len()), (10, 14));
    let share = |parity: usize| -> Vec<Bytes> {
        packets[..count]
            .iter()
            .chain(&packets[packets.len() - parity..])
            .cloned()
            .collect()
    };
    let timing = Timing {
        rtt: Duration::from_millis(40),
        frame_interval: Duration::from_millis(16),
    };

    // A share of two, with two data fragments lost: rebuilt at once.
    let mut r = Reassembler::new(timing);
    let now = Instant::now();
    for (i, p) in share(2).iter().enumerate() {
        if i != 1 && i != 6 {
            r.push(p, now);
        }
    }
    let Some(Assembled::Frame(frame)) = r.poll(now) else {
        panic!("two parity fragments cover two losses");
    };
    assert_eq!(frame.data, data);
    assert_eq!(r.stats().frames_rebuilt, 1);

    // A share of one, with two lost: the last fragment the host sends to
    // this viewer is the last of the frame, so the loss is noticed when it
    // arrives, and one fragment is asked for, not two.
    let mut r = Reassembler::new(timing);
    for (i, p) in share(1).iter().enumerate() {
        if i != 1 && i != 6 {
            r.push(p, now);
        }
    }
    assert!(r.poll(now).is_none());
    let later = now + timing.reorder_window() + Duration::from_millis(1);
    let Some(Assembled::Resend(req)) = r.poll(later) else {
        panic!("the missing fragment is asked for after the reorder window");
    };
    assert_eq!((req.frame, req.indices.as_slice()), (3, &[1u16][..]));
    // The resend, from the store every viewer shares, completes it.
    r.push(&packets[1], later);
    let Some(Assembled::Frame(frame)) = r.poll(later) else {
        panic!("one resent fragment and one of parity rebuild the frame");
    };
    assert_eq!(frame.data, data);
}
