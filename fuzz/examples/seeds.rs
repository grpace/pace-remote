//! Writes each fuzz target's seeds into `fuzz/seeds/<target>/`, from real
//! examples: the JSON and hex test vectors in docs/protocol.md and the
//! crates' tests, the sample streams in crates/pace-viewer/probe, what the
//! real encoders and signers make, and what `pace-conform --keep` captured
//! from a stand-in session (docs/fuzzing.md, "Seeds").
//!
//!     cargo run --example seeds -- [CAPTURED_DIR]

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use bytes::{Bytes, BytesMut};
use pace_network::{
    fleet::{Roster, SignedRemoval},
    recovery::SignedSuccession,
    witness::Entry,
};
use pace_protocol::{
    audio::AudioPacket,
    control::{Control, Format},
    gamepad::{GamepadState, PadSensors},
    input::{GamepadDatagram, InputEvent, InputRepeat, MotionTotal, SensorsDatagram},
    pointer::PointerAt,
    report::ReceiverReport,
    share::Share,
    video::{FrameMeta, Packetizer, RecoveryRequest, ResendRequest},
    wake::WakeFacts,
};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

struct Seeds {
    dir: PathBuf,
    written: BTreeSet<(String, Vec<u8>)>,
}

impl Seeds {
    /// Writes `bytes` as a seed of `target`, named by what it is.
    fn put(&mut self, target: &str, name: &str, bytes: impl AsRef<[u8]>) {
        let bytes = bytes.as_ref().to_vec();
        if !self.written.insert((target.to_owned(), bytes.clone())) {
            return;
        }
        let dir = self.dir.join(target);
        fs::create_dir_all(&dir).unwrap();
        let n = fs::read_dir(&dir).unwrap().count();
        fs::write(dir.join(format!("{n:03}-{name}")), bytes).unwrap();
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_owned()
}

fn read(path: &str) -> String {
    fs::read_to_string(repo().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Every JSON object written out in `text`, as it stands there.
fn json_objects(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = text[at..].find('{') {
        let start = at + i;
        let mut stream =
            serde_json::Deserializer::from_str(&text[start..]).into_iter::<serde_json::Value>();
        match stream.next() {
            Some(Ok(value)) if value.is_object() => {
                let end = start + stream.byte_offset();
                out.push(text[start..end].to_owned());
                at = end;
            }
            _ => at = start + 1,
        }
    }
    out
}

/// Every string of hex digits and spaces in `text` (a test vector's bytes).
fn hex_strings(text: &str) -> Vec<Vec<u8>> {
    text.split('"')
        .skip(1)
        .step_by(2)
        .filter(|s| s.len() >= 6 && s.chars().all(|c| c.is_ascii_hexdigit() || c == ' '))
        .filter_map(|s| {
            let s: String = s.split_whitespace().collect();
            s.len().is_multiple_of(2).then(|| {
                (0..s.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
                    .collect()
            })
        })
        .collect()
}

fn framed(body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(body);
    out
}

/// Datagrams one after another, each after a 2-byte length.
fn datagrams<'a>(packets: impl IntoIterator<Item = &'a [u8]>) -> Vec<u8> {
    let mut out = Vec::new();
    for p in packets {
        out.extend_from_slice(&(p.len() as u16).to_le_bytes());
        out.extend_from_slice(p);
    }
    out
}

/// Steering bytes, then documents, as `pace_fuzz::documents` splits them.
fn documents(steer: &[u8], docs: &[&str]) -> Vec<u8> {
    let mut out = steer.to_vec();
    for doc in docs {
        out.push(0xFF);
        out.extend_from_slice(doc.as_bytes());
    }
    out
}

fn main() {
    let dir = repo().join("fuzz/seeds");
    let _ = fs::remove_dir_all(&dir);
    let mut seeds = Seeds {
        dir,
        written: BTreeSet::new(),
    };
    let captured = std::env::args().nth(1).map(PathBuf::from);

    // JSON from the protocol document and the crates' test vectors.
    let mut texts = vec![
        read("docs/protocol.md"),
        read("crates/pace-protocol/tests/vectors.rs"),
        read("crates/pace-network/tests/vectors.rs"),
        read("docs/updates.md"),
    ];
    for path in [
        "crates/pace-update/src/lib.rs",
        "crates/pace-network/src/witness.rs",
    ] {
        texts.push(read(path));
    }
    let objects: Vec<String> = texts.iter().flat_map(|t| json_objects(t)).collect();
    let mut rosters = Vec::new();
    let mut entries = Vec::new();
    let mut cards = Vec::new();
    let mut chains = Vec::new();
    for json in &objects {
        if Control::decode_body(json.as_bytes()).is_ok() {
            seeds.put("control", "vector", framed(json.as_bytes()));
        }
        if Share::decode_body(json.as_bytes()).is_ok() {
            seeds.put("share", "vector", framed(json.as_bytes()));
        }
        if serde_json::from_str::<Roster>(json).is_ok() {
            rosters.push(json.clone());
        }
        if json.contains("\"roster\"") && json.contains("\"signature\"") {
            seeds.put("roster", "signed", json);
            if let Some(inner) = serde_json::from_str::<serde_json::Value>(json)
                .ok()
                .and_then(|v| v["roster"].as_str().map(str::to_owned))
            {
                rosters.push(inner);
            }
        }
        if SignedRemoval::from_text(json).is_ok() {
            seeds.put("roster", "removal", json);
        }
        if serde_json::from_str::<SignedSuccession>(json).is_ok() {
            chains.push(json.clone());
        }
        if serde_json::from_str::<Entry>(json).is_ok() {
            entries.push(json.clone());
        }
        if serde_json::from_str::<WakeFacts>(json).is_ok() {
            cards.push(json.clone());
        }
        if json.contains("\"payload\"") || json.contains("\"artifacts\"") {
            seeds.put(
                "manifest",
                "vector",
                documents(&[0; 18], &[json, json, "0.1.0"]),
            );
        }
        if json.contains("\"shells\"") {
            seeds.put("sftp", "list", json);
        }
    }
    // Control messages as they also come inside a fleet's documents.
    for json in &objects {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(json) {
            for key in ["card", "statement"] {
                if let Some(inner) = value[key].as_str() {
                    if serde_json::from_str::<WakeFacts>(inner).is_ok() {
                        cards.push(inner.to_owned());
                    }
                    if serde_json::from_str::<Entry>(inner).is_ok() {
                        entries.push(inner.to_owned());
                    }
                }
            }
        }
    }

    // Rosters: as received, and as an admin device signs them.
    for roster in &rosters {
        seeds.put("roster", "roster", roster);
        seeds.put("roster_signed", "one", documents(&[], &[roster]));
        for other in &rosters {
            seeds.put(
                "roster_signed",
                "two",
                documents(&[], &[roster, other, roster]),
            );
        }
    }
    let root = pace_network::fleet::RootKey::generate().unwrap();
    let signed = root.sign(&Roster::new()).unwrap();
    seeds.put("roster", "fresh", &signed);
    for json in &chains {
        seeds.put(
            "pairing",
            "chain",
            documents(&[0; 64], &["{}", &format!("[{json}]")]),
        );
    }
    if chains.len() >= 2 {
        let chain = format!("[{}]", chains.join(","));
        seeds.put("pairing", "chain", documents(&[0; 64], &["{}", &chain]));
    }
    for card in &cards {
        seeds.put("pairing", "card", documents(&[0; 64], &[card, "[]"]));
    }
    for entry in &entries {
        seeds.put("witness", "entry", documents(&[0, 16, 0], &[entry]));
        seeds.put(
            "witness",
            "entries",
            documents(&[0, 16, 0, 0x80, 2, 1, 3], &[entry, entry, entry, entry]),
        );
    }

    // Codes, keys and names.
    let network = read("crates/pace-network/tests/vectors.rs");
    for line in network.lines().chain(read("docs/protocol.md").lines()) {
        for word in line.split(['"', '`', ' ']) {
            let word = word.trim_matches(|c: char| c == ',' || c == ';' || c == ')');
            let code_like = word.len() >= 10
                && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                && word.contains('-');
            if code_like || word.starts_with("sha256:") || (word.len() >= 40 && word.ends_with('='))
            {
                seeds.put("codes", "word", word);
            }
        }
    }
    for addr in ["100.64.1.2:47600", "192.168.1.20:47602", "10.0.0.7:47602"] {
        let code = pace_network::join::JoinCode::new(addr.parse().unwrap()).unwrap();
        seeds.put("codes", "join", code.to_string());
    }
    let code = pace_network::recovery::RecoveryCode::generate().unwrap();
    seeds.put("codes", "recovery", code.to_string());
    for name in [
        "report.pdf",
        "../../.ssh/authorized_keys",
        "C:\\Users\\me\\x.txt",
        "CON",
        "  notes.txt. . ",
        "Résumé 2026.docx",
        "a\u{1f}b\u{1f}..\u{1f}c.txt",
        "paceremote://guest/0001x2-abcdefghjkmnpqrs?at=192.168.1.20:47603,[fd7a:115c:a1e0::1]:47603&end=1763460000",
        "00:1a:2b:3c:4d:5e",
        "a name\u{202e}txt.exe\nwith a break",
    ] {
        seeds.put("names", "name", name);
    }

    // Input and datagrams, through the real encoders.
    let pad = GamepadState {
        buttons: 0x1201,
        ..Default::default()
    };
    let events = [
        InputEvent::PointerAbs {
            x: 0x8000,
            y: 0x4000,
        },
        InputEvent::PointerRel { dx: -3, dy: 5 },
        InputEvent::Button {
            button: 1,
            down: true,
        },
        InputEvent::Wheel { dx: 0, dy: -120 },
        InputEvent::Key {
            usage: 0x04,
            down: true,
        },
        InputEvent::Text("hé✓".into()),
        InputEvent::GamepadArrived {
            slot: 1,
            kind: pace_protocol::gamepad::GamepadKind::PlayStation,
            caps: 3,
        },
        InputEvent::GamepadState {
            slot: 1,
            state: pad,
        },
        InputEvent::GamepadButtons {
            slot: 1,
            edges: 4,
            buttons: 0x1201,
        },
        InputEvent::MotionMark {
            seq: 9,
            x: -40,
            y: 12,
        },
        InputEvent::GamepadLeft { slot: 1 },
    ];
    let mut stream = vec![7u8];
    for event in &events {
        let mut one = vec![255u8];
        event.encode(&mut one);
        seeds.put("input", "event", &one);
        event.encode(&mut stream);
    }
    seeds.put("input", "stream", &stream);
    let mut packets: Vec<Bytes> = vec![
        GamepadDatagram {
            slot: 1,
            edges: 4,
            seq: 77,
            state: pad,
            earlier: [1, 2, 3],
        }
        .encode(),
        SensorsDatagram {
            slot: 0,
            seq: 5,
            sensors: PadSensors::default(),
        }
        .encode(),
        MotionTotal {
            seq: 9,
            x: -40,
            y: 12,
        }
        .encode(),
        PointerAt {
            seq: 3,
            shown: true,
            x: 100,
            y: 200,
        }
        .encode(),
        ReceiverReport {
            seq: 7,
            interval_us: 100_250,
            bytes: 26_000,
            packets: 23,
            samples: 6,
            train_kbps: 4_752,
            delay_us: -1_234_567,
            decoded: Some(1_201),
            ..Default::default()
        }
        .encode(),
        ResendRequest {
            stream: 0,
            frame: 7,
            indices: vec![0, 2],
        }
        .encode(),
        RecoveryRequest {
            stream: 0,
            from: 7,
            resending: true,
        }
        .encode(),
        AudioPacket {
            frame_samples: 240,
            seq: 41,
            capture_us: 1_763_456_789_000_000,
            frame: &[0xfc, 0x01, 0x02],
            prev: Some(&[0xfc, 0xaa]),
        }
        .encode(&mut BytesMut::new()),
    ];
    for hex in hex_strings(&read("crates/pace-protocol/tests/vectors.rs")) {
        packets.push(Bytes::from(hex));
    }
    for p in &packets {
        seeds.put("datagrams", "one", datagrams([&p[..]]));
        if p.first() == Some(&3) {
            seeds.put("sound", "one", datagrams([&p[..], &[][..]]));
        }
        if p.first() == Some(&1) {
            seeds.put("video", "fragment", datagrams([&p[..]]));
        }
    }
    seeds.put(
        "datagrams",
        "all",
        datagrams(packets.iter().map(|p| &p[..])),
    );
    // The input stream in two pieces (a first byte of 0, as the target
    // reads one) around a repeat of its tail, cut inside an event the
    // repeat completes.
    let events = &stream[1..];
    let repeat = InputRepeat {
        offset: 5,
        bytes: Bytes::copy_from_slice(&events[5..22]),
    }
    .encode();
    let piece = |bytes: &[u8]| [&[0u8][..], bytes].concat();
    seeds.put(
        "datagrams",
        "merge",
        datagrams([
            &piece(&events[..7])[..],
            &repeat[..],
            &piece(&events[7..])[..],
        ]),
    );

    // Video: frames as the host cuts them, whole and with losses.
    let mut packetizer = Packetizer::new(15);
    let mut frames = Vec::new();
    for (n, len) in [11usize, 3000, 40, 9000].into_iter().enumerate() {
        let meta = FrameMeta {
            stream: 0,
            frame: n as u32,
            keyframe: n == 0,
            reduced: false,
            format: Format::H264_420,
            capture_us: 1_763_456_789_000_000 + n as u64 * 16_000,
            host_us: 2500,
            recovers_from: (n == 3).then_some(2),
        };
        let data: Vec<u8> = (0..len).map(|i| i as u8).collect();
        let mut out = Vec::new();
        packetizer.packetize(meta, &data, 1200, &mut out);
        frames.extend(out);
    }
    seeds.put("video", "frames", datagrams(frames.iter().map(|p| &p[..])));
    seeds.put(
        "video",
        "lossy",
        datagrams(
            frames
                .iter()
                .enumerate()
                .filter(|(i, _)| i % 3 != 1)
                .map(|(_, p)| &p[..]),
        ),
    );

    // Bitstreams: the probe's samples, a frame each after the codec byte.
    for (file, codec) in [
        ("h264.264", 0u8),
        ("h264-baseline.264", 0),
        ("hevc.265", 1),
        ("hevc444.265", 1),
        ("av1.obu", 2),
    ] {
        let bytes = fs::read(repo().join("crates/pace-viewer/probe").join(file)).unwrap();
        let mut seed = vec![codec];
        seed.extend_from_slice(&bytes[..bytes.len().min(64 << 10)]);
        seeds.put("nal", file, &seed);
        if codec == 2 {
            seeds.put("av1", file, &bytes);
        }
    }

    // Clipboard images: the brand kit's small PNGs, of several kinds.
    for png in [
        "brand/icon/tray/tray-44.png",
        "brand/icon/tray/tray-connected-16.png",
        "brand/icon/tray/tray-connected-20.png",
    ] {
        let bytes = fs::read(repo().join(png)).unwrap();
        seeds.put("bitmap", "png", &bytes);
        seeds.put("share", "png", framed(&bytes));
    }

    // Certificates as the programs make them, and others.
    for alg in [
        &rcgen::PKCS_ECDSA_P256_SHA256,
        &rcgen::PKCS_ECDSA_P384_SHA384,
        &rcgen::PKCS_ED25519,
    ] {
        let key = rcgen::KeyPair::generate_for(alg).unwrap();
        let cert = rcgen::CertificateParams::new(vec!["paceremote".into()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        seeds.put("certificates", "rcgen", cert.der());
    }
    for hex in hex_strings(&network) {
        if hex.first() == Some(&0x30) {
            seeds.put("certificates", "vector", &hex);
        }
    }
    let cert_hex: String = network
        .lines()
        .find(|l| l.starts_with("const CERT"))
        .and_then(|l| l.split('"').nth(1))
        .unwrap_or_default()
        .to_owned();
    if let Ok(cert) = (0..cert_hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&cert_hex[i..i + 2], 16))
        .collect::<Result<Vec<u8>, _>>()
    {
        seeds.put("certificates", "vector", &cert);
    }

    // A release manifest, signed as the release tool signs one.
    let manifest = serde_json::json!({
        "channel": "nightly", "version": "0.4.0-nightly.20261118.1", "commit": "abc1234",
        "protocol": 3, "min_protocol": 3, "published": 1_763_456_789u64, "expires": 1_765_000_000u64,
        "artifacts": {"linux-x86_64": {"url": "https://example.com/pace.tar.zst", "size": 3,
            "sha256": "039058c6f2c0cb492c533b0a4d14ef77cc0f78abccced5287d84a1a2011cfb81"}},
    })
    .to_string();
    let envelope = pace_update::Envelope::sign(
        &serde_json::from_str(&manifest).unwrap(),
        &pace_update::test_signing_key(),
    )
    .to_json();
    let mut steer = 1_763_500_000u64.to_le_bytes().to_vec();
    steer.extend_from_slice(&1_763_456_789u64.to_le_bytes());
    steer.extend_from_slice(&[1, 0, 1, 2, 3]);
    seeds.put(
        "manifest",
        "signed",
        documents(&steer, &[&envelope, &manifest, "0.3.0"]),
    );

    // SFTP packets as clients and servers send them, without the length.
    use russh_sftp::protocol::{
        Attrs, Data, File, FileAttributes, Handle, Init, Name, Open, OpenFlags, Packet, Read,
        Status, StatusCode, Version,
    };
    let sftp = [
        Packet::Init(Init::new()),
        Packet::Version(Version::new()),
        Packet::Open(Open {
            id: 1,
            filename: "/home/me/notes.txt".into(),
            pflags: OpenFlags::READ,
            attrs: FileAttributes::default(),
        }),
        Packet::Read(Read {
            id: 2,
            handle: "1".into(),
            offset: 0,
            len: 32768,
        }),
        Packet::Handle(Handle {
            id: 1,
            handle: "1".into(),
        }),
        Packet::Data(Data {
            id: 2,
            data: b"hello".to_vec(),
        }),
        Packet::Status(Status {
            id: 3,
            status_code: StatusCode::Ok,
            error_message: "ok".into(),
            language_tag: "en-US".into(),
        }),
        Packet::Name(Name {
            id: 4,
            files: vec![File::new("notes.txt", FileAttributes::default())],
        }),
        Packet::Attrs(Attrs {
            id: 5,
            attrs: FileAttributes::default(),
        }),
    ];
    for packet in sftp {
        if let Ok(bytes) = Bytes::try_from(packet) {
            seeds.put("sftp", "packet", &bytes[4..]);
        }
    }
    for name in [
        "build",
        "pace-kept new build",
        "pace-kept rename a b",
        "\u{ef80}\u{efff}x",
    ] {
        seeds.put("sftp", "name", name);
    }

    // A shell's output: titles, links, colors, and a command never ended.
    for out in [
        &b"\x40\x1b]0;a title\x07plain text\r\n\x1b[1;31mred\x1b[0m"[..],
        b"\x10\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\",
        b"\x01\x1b]52;c;aGVsbG8=\x07\x1b[?1049h\x1b[2J\x1b[H",
        b"\x80\x1bP1$r0m\x1b\\\x1b[38;2;10;20;30mx\x1b[6n",
        b"\x05\x1b]0;never ends",
    ] {
        seeds.put("terminal", "output", out);
    }

    // Answers from a router.
    let mut natpmp = vec![0u8, 129, 0, 0, 0, 0, 0, 1];
    natpmp.extend_from_slice(&[0xb9, 0x80, 0xb9, 0x80, 0, 0, 0x1c, 0x20]);
    seeds.put("router", "natpmp", &natpmp);
    seeds.put(
        "router",
        "outside",
        [0u8, 128, 0, 0, 0, 0, 0, 1, 203, 0, 113, 7],
    );
    let mut pcp = vec![2u8, 0x81, 0, 0, 0, 0, 0x1c, 0x20];
    pcp.extend_from_slice(&[0; 16]);
    pcp.extend_from_slice(b"twelve bytes");
    pcp.extend_from_slice(&[17, 0, 0, 0, 0xb9, 0x80, 0xb9, 0x80]);
    pcp.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 203, 0, 113, 7]);
    seeds.put("router", "pcp", &pcp);
    seeds.put(
        "router",
        "ssdp",
        "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=120\r\nLOCATION: http://192.168.1.1:5000/rootDesc.xml\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n\r\n",
    );
    seeds.put(
        "router",
        "description",
        "<root><device><serviceList><service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType><controlURL>/ctl/IPConn</controlURL></service><service><serviceType>urn:schemas-upnp-org:service:WANIPv6FirewallControl:1</serviceType><controlURL>http://[fe80::1]:5000/ctl/IP6FCtl</controlURL></service></serviceList></device></root>",
    );
    seeds.put(
        "router",
        "soap",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4c\r\n<s:Envelope><s:Body><u:GetSpecificPortMappingEntryResponse><NewInternalPort>47603\r\n2c\r\n</NewInternalPort><NewInternalClient>192.168.1.20</NewInternalClient>\r\n0\r\n\r\n",
    );

    // A browser at the guest port: the seeds' own bytes, as
    // fuzz/seeds/web holds them (written once by hand from the tests in
    // crates/pace-network/tests/web.rs).
    for (name, bytes) in [
        ("request", &include_bytes!("../seeds/web/000-request")[..]),
        ("settings", include_bytes!("../seeds/web/001-settings")),
        ("capsules", include_bytes!("../seeds/web/002-capsules")),
        ("client-hello", include_bytes!("../seeds/web/003-client-hello")),
    ] {
        seeds.put("web", name, bytes);
    }

    // What a stand-in session sent, as `pace-conform --keep` kept it.
    if let Some(captured) = captured {
        for side in ["host", "viewer"] {
            let side_dir = captured.join(side);
            let Ok(kinds) = fs::read_dir(&side_dir) else {
                continue;
            };
            for kind in kinds.flatten() {
                let kind_name = kind.file_name().to_string_lossy().into_owned();
                let mut files: Vec<PathBuf> = fs::read_dir(kind.path())
                    .unwrap()
                    .flatten()
                    .map(|e| e.path())
                    .collect();
                files.sort();
                let all: Vec<Vec<u8>> = files.iter().map(|f| fs::read(f).unwrap()).collect();
                let name = format!("captured-{side}");
                match kind_name.as_str() {
                    "control" => all.iter().for_each(|b| seeds.put("control", &name, b)),
                    "share" => all.iter().for_each(|b| seeds.put("share", &name, b)),
                    "input" => all.iter().for_each(|b| {
                        let mut seed = vec![255u8];
                        seed.extend_from_slice(b);
                        seeds.put("input", &name, seed)
                    }),
                    "datagram-1" => {
                        for chunk in all.chunks(16) {
                            seeds.put("video", &name, datagrams(chunk.iter().map(Vec::as_slice)));
                        }
                        seeds.put(
                            "datagrams",
                            &name,
                            datagrams(all.iter().take(4).map(Vec::as_slice)),
                        );
                    }
                    _ => {
                        for b in &all {
                            seeds.put("datagrams", &name, datagrams([b.as_slice()]));
                        }
                        seeds.put("datagrams", &name, datagrams(all.iter().map(Vec::as_slice)));
                    }
                }
            }
        }
    }

    let _ = B64.encode([0]);
    for entry in fs::read_dir(&seeds.dir).unwrap().flatten() {
        let n = fs::read_dir(entry.path()).unwrap().count();
        println!("{:16} {n}", entry.file_name().to_string_lossy());
    }
}
