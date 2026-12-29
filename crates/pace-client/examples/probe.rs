//! Connects to a host through pace-client, as the apps do, and prints what
//! happens: for checking the client without an app around it.
//!
//! cargo run -p pace-client --example probe -- <data-dir> <host[:port]> [seconds]
//! cargo run -p pace-client --example probe -- <data-dir> join <name> <listen-address>
//! cargo run -p pace-client --example probe -- <data-dir> status | hosts | sync
//! cargo run -p pace-client --example probe -- <data-dir> guest <link> <name> [seconds]
//!
//! `guest` walks Join as a Guest with an invite's link, as an app does,
//! then opens the computer as its guest and prints what the guest may do
//! whenever its owner changes it. It needs no fleet. After the seconds it
//! takes `pad` and `move` as below, and `type`, which taps the A key
//! once a second (and says so), to see the keyboard given and taken back;
//! `hold`, which presses Left Shift three seconds in and never lets go,
//! to see what the host does with a held key when its screen changes;
//! and `count`, which prints how many frames came in each two seconds.
//! `heard` prints the host's word on its pointer (shown, and where, or
//! not shown) whenever it changes, with each new pointer shape's size.
//! `show=ID` (or `show=all`) asks for that a second in, which the host does not
//! hear from a guest; whenever the picture is black for a screen the
//! guest may not see, it prints what the guest is told.
//!
//! `files <member> <ssh-port> ls|put|get|holds|rm ...` uses a computer's
//! files as the phones do (`RemoteFiles`).
//!
//! `join` walks the first-run flow as an app does (`pace_client::flow`),
//! printing each screen it would draw: a way to see a flow without a UI.
//! It waits with a code of its own. With `PACE_PROBE_ROOT_STORE=keep` it
//! keeps the fleet key as a phone does (in memory, here), so it can be made
//! an admin device; `refuse` answers as a person declining the system's
//! prompt.
//!
//! While it views, it prints the other devices that have the computer
//! open whenever they change, and where the host's pointer is when
//! another device moves it; `others` disconnects them two seconds in,
//! `move` moves the pointer across the picture, and `--disconnect-others` joins
//! by disconnecting them.
//!
//! A session takes, after the seconds, `paste=TEXT` (paste it on the host
//! once connected; with `terminal`, as the Terminal Keyboard does),
//! `send=PATH` (send that file to its Downloads) and
//! `pad` (plays a game controller once connected: A pressed and released,
//! the left stick once round a circle, then the controller leaves; rumble
//! the host sends is printed), `still-pad` (a DualShock 4 that gives one
//! motion reading the first time the host asks for motion and then lies
//! still: what the host's controller reads after a reconnect), `type=TEXT` (types it as a phone's
//! keyboard does), `display=WxH` (say this screen size; `scale=200` its scale; `upright` says it again as a
//! phone's stream view does: as given at once, then, once the host said what
//! it shows, long side across), `fit` (ask for a
//! screen that size), `show=ID` (show that monitor, a second in) and
//! `click=X,Y` (click there, as fractions of the picture, three seconds
//! in), `aim=X,Y;X,Y` (the pointer to each, four seconds apart). The
//! monitors are printed whenever they change. `second` opens the
//! computer as a second screen, and `one` turns One Screen on three
//! seconds in; a notice the apps would show of either is printed. `codecs=h264,hevc`
//! offers those codecs (HEVC and H.264 otherwise), `asked=av1` asks for
//! one as a Video Codec setting does; the codec of the frames is printed
//! whenever it changes, and the host's word on why it is not the one
//! asked for (`codec_note`). `hide` says the
//! picture is off the screen from three to six seconds in, and prints the
//! frames that arrived in each three seconds.
//!
//! `picture` hands over a made picture for the computer's card as the
//! session ends, as an app does its own (`Session::picture_due`), and prints
//! the card it then has.
//!
//! `mic` turns Use My Microphone on a second in and plays a quiet tone
//! into it (1 kHz at -26 dBFS, silence for its first two seconds, then
//! tone), printing the host's answers and the wall-clock time the tone
//! began; `mic=N` turns it off again N seconds in. `sound` prints how
//! many of the host's sound frames have arrived, every two seconds, and
//! how loud that tone is in them: a host sending a device's own
//! microphone back.

use pace_client::{
    ConnectOptions, ControllerKind, ControllerListener, ControllerState, CursorImage, Device,
    FilesOutcome, FilesProgress, FocusHint, HomeChoice, PictureMoment, PixelOrder, Session,
    SessionListener, SessionState, TakenPicture, VideoCodec, VideoFrame,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

struct Print {
    frames: Mutex<u64>,
    ended: Mutex<bool>,
    codec: Mutex<Option<VideoCodec>>,
}

/// The codecs `codecs=` names, or HEVC and H.264.
fn offered(rest: &[String]) -> Vec<VideoCodec> {
    rest.iter()
        .find_map(|a| a.strip_prefix("codecs="))
        .map_or(vec![VideoCodec::Hevc, VideoCodec::H264], |list| {
            list.split(',').filter_map(codec_named).collect()
        })
}

/// The codec `asked=` names.
fn asked(rest: &[String]) -> Option<VideoCodec> {
    rest.iter()
        .find_map(|a| a.strip_prefix("asked="))
        .and_then(codec_named)
}

/// Prints the host's word on the codec when it changed since `said`.
fn note(session: &Session, said: &mut String) {
    let now = session.stats().codec_note;
    if now != *said {
        println!("codec note: {now:?}");
        *said = now;
    }
}

fn codec_named(name: &str) -> Option<VideoCodec> {
    match name {
        "h264" => Some(VideoCodec::H264),
        "hevc" => Some(VideoCodec::Hevc),
        "av1" => Some(VideoCodec::Av1),
        _ => None,
    }
}

impl SessionListener for Print {
    fn state_changed(&self, state: SessionState) {
        println!("state: {state:?}");
        if matches!(state, SessionState::Ended { .. }) {
            *self.ended.lock().unwrap() = true;
        }
    }
    fn upcoming(&self, id: u32, start: VideoFrame) {
        println!(
            "told of change {id}: {:?} at {}x{}, {} bytes to start on",
            start.codec,
            start.width,
            start.height,
            start.data.len()
        );
    }

    fn frame(&self, frame: VideoFrame) -> bool {
        let mut n = self.frames.lock().unwrap();
        let mut codec = self.codec.lock().unwrap();
        if *codec != Some(frame.codec) {
            println!("frames in {:?} from frame {}", frame.codec, *n);
            *codec = Some(frame.codec);
        }
        if *n == 0 {
            println!(
                "first frame: keyframe {}, {} parameter sets, {} bytes",
                frame.keyframe,
                frame.parameter_sets.len(),
                frame.data.len()
            );
        }
        *n += 1;
        // Taken, as by a viewer whose decoder keeps up.
        true
    }
    fn cursor(&self, cursor: CursorImage) {
        println!(
            "cursor: {}x{}, hot spot {},{}",
            cursor.width, cursor.height, cursor.hot_x, cursor.hot_y
        );
    }
    fn focus(&self, hint: FocusHint) {
        println!("focus: {hint:?}");
    }
    fn showing(&self, screen: pace_client::HostScreen, title: String, detail: String) {
        println!("showing: {screen:?}: {title} {detail}");
    }
    fn sharing(&self, clipboard: bool, files: bool) {
        println!("sharing: clipboard {clipboard}, files {files}");
        SHARING_HEARD.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    fn host_clipboard_not_carried(&self, why: pace_client::NotCarried, alone: bool) {
        println!(
            "host clipboard not carried: {} ({}){}",
            why.what,
            why.reason,
            if alone { "" } else { ", the rest came" }
        );
    }
    fn dragged(&self, serial: u64, items: Vec<pace_client::DraggedItem>, why_not: Option<String>) {
        println!("dragged ({serial}): {items:?} {why_not:?}");
    }
    fn paste_failed(&self, on_host: bool, why: String) {
        println!("paste failed (on host: {on_host}): {why}");
    }
    fn host_clipboard(&self, text: Option<String>, png: Option<Vec<u8>>) {
        println!(
            "host clipboard: {text:?}{}",
            png.map(|p| format!(", PNG of {} bytes", p.len()))
                .unwrap_or_default()
        );
    }
    fn files_progress(&self, p: FilesProgress) {
        println!(
            "sending {} ({}/{}): {} of {} bytes",
            p.name, p.index, p.count, p.sent, p.total
        );
    }
    fn files_sent(&self, outcome: FilesOutcome) {
        println!(
            "files: {}",
            pace_client::files_outcome_lines(outcome, "studio".into()).join(" ")
        );
    }
}

struct PrintRumble;

impl ControllerListener for PrintRumble {
    fn rumble(&self, slot: u8, low: u16, high: u16, duration_ms: u16) {
        println!("rumble: controller {slot}, low {low}, high {high}, {duration_ms} ms");
    }
    fn features(&self, slot: u8, motion: bool, touchpad: bool) {
        println!("features: controller {slot}, motion {motion}, touchpad {touchpad}");
    }
    fn light(&self, slot: u8, red: u8, green: u8, blue: u8) {
        println!("light: controller {slot}, {red} {green} {blue}");
    }
}

/// `still-pad`: prints what the host presents, and notes when it first
/// asks for motion.
struct StillPad {
    asked: std::sync::atomic::AtomicBool,
}

impl ControllerListener for StillPad {
    fn rumble(&self, _: u8, _: u16, _: u16, _: u16) {}
    fn features(&self, slot: u8, motion: bool, touchpad: bool) {
        println!("features: controller {slot}, motion {motion}, touchpad {touchpad}");
        if motion {
            self.asked.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
    fn light(&self, _: u8, _: u8, _: u8, _: u8) {}
}

/// A controller in slot 0: A pressed and released, the left stick once
/// round a circle, everything let go, and the controller gone.
fn play_controller(session: &Session, kind: ControllerKind) {
    println!(
        "controller slots the host takes: {}{}",
        session.controller_slots(),
        session
            .controllers_off()
            .map(|why| format!(" ({why})"))
            .unwrap_or_default()
    );
    let wait = |ms| std::thread::sleep(Duration::from_millis(ms));
    session.controller_arrived(
        0,
        kind,
        pace_client::ControllerCaps {
            rumble: true,
            motion: true,
            touchpad: true,
            light: true,
        },
    );
    wait(300);
    let rest = ControllerState::default();
    session.controller_state(
        0,
        ControllerState {
            buttons: 1, // south: A
            ..rest
        },
    );
    println!("controller: A down");
    wait(200);
    session.controller_state(0, rest);
    println!("controller: A up");
    wait(200);
    session.controller_state(
        0,
        ControllerState {
            right_trigger: 65535,
            ..rest
        },
    );
    println!("controller: right trigger down");
    wait(200);
    session.controller_state(0, rest);
    wait(200);
    println!("controller: left stick round a circle");
    for step in 0..=48 {
        let angle = step as f64 / 48.0 * std::f64::consts::TAU;
        session.controller_state(
            0,
            ControllerState {
                left_x: (angle.cos() * 30000.0) as i16,
                left_y: (angle.sin() * 30000.0) as i16,
                ..rest
            },
        );
        wait(20);
    }
    session.controller_state(0, rest);
    wait(200);
    // Motion and touch reach a host that asked for them: a slow turn with
    // gravity on y, one finger across the surface, and a second for a
    // moment. Nothing goes out for a host that did not ask.
    println!("controller: motion and touch");
    for step in 0..120u32 {
        let t = step as f32 / 120.0;
        session.controller_motion(
            0,
            pace_client::ControllerMotion {
                gyro_x: (t * std::f32::consts::TAU).sin(),
                gyro_y: 0.5,
                accel_y: 9.80665,
                ..Default::default()
            },
        );
        let finger = |id, x| pace_client::ControllerFinger { id, x, y: 0.5 };
        let first = (20..100).contains(&step).then(|| finger(1, t));
        let second = (50..70).contains(&step).then(|| finger(2, 1.0 - t));
        session.controller_touch(0, first, second);
        // The surface pressed for a moment, while a finger is on it.
        if step == 30 || step == 40 {
            let buttons = if step == 30 { 1 << 20 } else { 0 };
            session.controller_state(0, ControllerState { buttons, ..rest });
        }
        wait(10);
    }
    session.controller_touch(0, None, None);
    wait(200);
    session.controller_left(0);
    println!("controller: left");
}

/// Join as a Guest, then the guest's session: what an app does with an
/// invite's link.
fn guest(device: &Arc<Device>, link: &str, name: &str, rest: &[String]) {
    let flow = device
        .clone()
        .start_flow(pace_client::FlowKind::JoinAsGuest { link: link.into() });
    flow.set_text("name".into(), name.into());
    flow.press("join".into());
    let mut shown = String::new();
    let opened = loop {
        let mut opened = None;
        for effect in flow.take_effects() {
            println!("effect: {effect:?}");
            if let pace_client::Effect::OpenGuest {
                computer,
                link,
                name,
            } = effect
            {
                opened = Some((computer, link, name));
            }
        }
        if let Some(opened) = opened {
            break opened;
        }
        let screen = flow.screen();
        let now = format!("{:#?}", screen.blocks);
        if now != shown {
            println!("screen: {}\n{now}", screen.title);
            shown = now;
        }
        // Not asking anymore, and not let in: it said why above.
        if screen.finished || screen.buttons.iter().any(|b| b.id == "join") {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let (computer, link, name) = opened;
    let seconds: u64 = rest.first().and_then(|s| s.parse().ok()).unwrap_or(5);
    let listener = Arc::new(Print {
        frames: Mutex::new(0),
        ended: Mutex::new(false),
        codec: Mutex::new(None),
    });
    let session = device.clone().connect_guest(
        computer.clone(),
        link,
        name,
        ConnectOptions {
            device_name: "probe".into(),
            codecs: offered(rest),
            codecs_444: Vec::new(),
            hardware_codecs: Vec::new(),
            // It decodes nothing.
            h264_recovery: false,
            max_fps: 60,
            bitrate_kbps: 0,
            screen_fps: 0,
            sound: true,
            display_width: 0,
            display_height: 0,
            display_scale: 100,
            take_over: false,
            second_screen: false,
            picture: None,
            asked_codec: asked(rest),
            wake: false,
        },
        listener.clone(),
    );
    let has = |word: &str| rest.iter().any(|a| a == word);
    let (pad, typing, moves) = (has("pad"), has("type"), has("move"));
    let (hold, count) = (has("hold"), has("count"));
    // `show=ID`: ask for another monitor, as a guest's app never does.
    let show = rest.iter().find_map(|a| a.strip_prefix("show="));
    let mut counted = 0;
    let mut unseen = String::new();
    if pad {
        session.set_controller_listener(Some(Arc::new(PrintRumble)));
    }
    let (mut seat, mut here) = (None, Vec::new());
    let mut noted = String::new();
    for tick in 0..seconds * 10 {
        std::thread::sleep(Duration::from_millis(100));
        if tick % 10 == 9 {
            note(&session, &mut noted);
            // What the panel over a black picture would say.
            let now = session
                .no_picture("studio".into())
                .filter(|p| !p.try_again && p.title == pace_client::monitors::unseen_title())
                .map(|p| p.body)
                .unwrap_or_default();
            if now != unseen {
                println!("unseen: {now:?}");
                unseen = now;
            }
        }
        if let Some(id) = show.filter(|_| tick == 10) {
            println!("asking for monitor {id}");
            session.show_monitor((id != "all").then(|| id.to_owned()));
        }
        let now = session
            .guest_seat()
            .map(|s| (s.controller, s.keyboard_mouse));
        if now != seat {
            println!("seat: {:?}", session.guest_seat());
            seat = now;
        }
        let others = session.here_now();
        let news = session.here_now_news(computer.clone());
        if others != here || !news.is_empty() {
            println!(
                "here now: {:?} {news:?}",
                pace_client::here_now_label(others.clone())
            );
            here = others;
        }
        if pad && tick == 20 {
            play_controller(&session, ControllerKind::Xbox);
        }
        // The A key, once a second: the computer takes it only while the
        // owner lets this guest type.
        if typing && tick % 10 == 5 {
            println!("typed: a");
            session.tap_key(4);
        }
        if moves && tick % 10 == 0 {
            session.pointer(0.2 + 0.05 * (tick / 10 % 10) as f64, 0.4);
        }
        if hold && tick == 30 {
            println!("holding: left shift");
            session.key(0xE1, true);
        }
        if count && tick % 20 == 19 {
            let now = *listener.frames.lock().unwrap();
            println!("frames in 2 s: {}", now - counted);
            counted = now;
        }
        if *listener.ended.lock().unwrap() {
            return;
        }
    }
    println!("frames: {}", listener.frames.lock().unwrap());
    session.close();
    std::thread::sleep(Duration::from_millis(500));
}

/// The host has said what it shares: the session can carry a paste or a
/// file now.
static SHARING_HEARD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct Quiet;

impl pace_client::ScreenListener for Quiet {
    fn changed(&self) {}
}

/// A computer's files through what the phones use: `ls DIR`, `put PATH
/// DIR`, `get PATH DIR`, `holds DIR`, `rm DIR`.
fn files(device: &Arc<Device>, member: &str, port: u16, what: &str, args: &[String]) {
    let remote = device
        .clone()
        .open_files(member.to_owned(), port, Arc::new(Quiet))
        .expect("files");
    let wait = |id: u64| loop {
        let t = remote.transfer(id).expect("the transfer");
        use pace_client::TransferPhase::*;
        if matches!(t.phase, Done | Failed | Canceled) {
            println!(
                "{:?}: {} files, {} bytes {} {:?}",
                t.phase, t.files, t.bytes, t.line, t.notes
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    match (what, args) {
        ("ls", [dir]) => {
            for e in remote.list(dir.clone()).expect("a listing").entries {
                println!("{:?} {} {:?}", e.kind, e.shown, e.modified);
            }
        }
        ("put", [path, dir]) => wait(remote.upload(vec![path.clone()], dir.clone())),
        ("get", [path, dir]) => wait(remote.download(vec![path.clone()], dir.clone())),
        ("holds", [dir]) => println!("{}", remote.folder_holds(dir.clone())),
        ("rm", [dir]) => println!("{:?}", remote.delete(dir.clone(), true)),
        _ => eprintln!("files: ls DIR, put PATH DIR, get PATH DIR, holds DIR, rm DIR"),
    }
    remote.close();
}

/// A phone's store for the fleet key, in memory ([`main`]'s `join`).
struct PhoneStore {
    refuse: bool,
    key: Mutex<Option<Vec<u8>>>,
}

impl pace_client::RootKeyStore for PhoneStore {
    fn load(
        &self,
        _to: String,
        _fresh_auth: bool,
    ) -> Result<Option<Vec<u8>>, pace_client::ClientError> {
        Ok(self.key.lock().unwrap().clone())
    }
    fn save(&self, pkcs8: Vec<u8>) -> Result<(), pace_client::ClientError> {
        if self.refuse {
            return Err(pace_client::ClientError::Unavailable {
                title: "Face ID or the passcode is needed".into(),
                detail: "The fleet key is kept only after one of them. Nothing changed.".into(),
            });
        }
        *self.key.lock().unwrap() = Some(pkcs8);
        Ok(())
    }
    fn holds(&self) -> bool {
        self.key.lock().unwrap().is_some()
    }
    fn delete(&self) {
        *self.key.lock().unwrap() = None;
    }
    fn forget(&self) {}
    fn ready(&self) -> Result<(), pace_client::ClientError> {
        Ok(())
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, dir, host, rest @ ..] = args.as_slice() else {
        eprintln!("usage: probe <data-dir> <host[:port]> [seconds]");
        std::process::exit(2);
    };
    let device = Device::open(dir.clone()).expect("device");
    match (host.as_str(), rest) {
        ("join", [name, listen]) => {
            device.stand_in_listen(listen.clone()).expect("an address");
            // A phone's key store, for joining as an admin device:
            // `PACE_PROBE_ROOT_STORE=keep` keeps the key in memory, `refuse`
            // answers as a person declining the system's prompt.
            if let Ok(how) = std::env::var("PACE_PROBE_ROOT_STORE") {
                device.set_root_store(Arc::new(PhoneStore {
                    refuse: how == "refuse",
                    key: Mutex::new(None),
                }));
            }
            let flow = device
                .clone()
                .start_flow(pace_client::FlowKind::Setup { name: name.clone() });
            flow.press("join".into());
            // Joining starts at typing an admin device's code: this waits
            // with a code of its own instead.
            flow.press("show-join-code".into());
            // What an app's listener would do: read the effects and the
            // screen whenever something may have changed.
            let mut shown = String::new();
            loop {
                for effect in flow.take_effects() {
                    println!("effect: {effect:?}");
                }
                let screen = flow.screen();
                let now = format!("{:#?}", screen.blocks);
                if now != shown {
                    println!("screen: {}\n{now}", screen.title);
                    shown = now;
                }
                if screen.finished || !screen.busy {
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        ("guest", [link, name, ..]) => {
            return guest(&device, link, name, &rest[2..]);
        }
        ("files", [member, port, what, args @ ..]) => {
            return files(&device, member, port.parse().expect("a port"), what, args);
        }
        ("status", []) => return println!("{:?}", device.fleet_status()),
        ("hosts", []) => return println!("{:#?}", device.host_entries()),
        ("sync", []) => return println!("{:?}", device.sync_fleet()),
        _ => {}
    }
    let seconds: u64 = rest.first().and_then(|s| s.parse().ok()).unwrap_or(5);
    let listener = Arc::new(Print {
        frames: Mutex::new(0),
        ended: Mutex::new(false),
        codec: Mutex::new(None),
    });
    let display = rest
        .iter()
        .find_map(|a| a.strip_prefix("display="))
        .and_then(|d| d.split_once('x'))
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .unwrap_or((0, 0));
    let session = device.clone().connect(
        String::new(),
        host.clone(),
        ConnectOptions {
            device_name: "probe".into(),
            codecs: offered(rest),
            codecs_444: Vec::new(),
            hardware_codecs: Vec::new(),
            // It decodes nothing.
            h264_recovery: false,
            max_fps: 60,
            bitrate_kbps: 0,
            screen_fps: 0,
            sound: true,
            display_width: display.0,
            display_height: display.1,
            display_scale: rest
                .iter()
                .find_map(|a| a.strip_prefix("scale="))
                .and_then(|s| s.parse().ok())
                .unwrap_or(100),
            take_over: rest.iter().any(|a| a == "--disconnect-others"),
            second_screen: rest.iter().any(|a| a == "second"),
            picture: None,
            asked_codec: asked(rest),
            wake: false,
        },
        listener.clone(),
    );
    if rest.iter().any(|a| a == "upright") {
        session.set_display(display.0, display.1);
        let session = session.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            session.set_display(display.0.max(display.1), display.0.min(display.1));
        });
    }
    let heard_wanted = rest.iter().any(|a| a == "heard");
    let mut heard: Option<(bool, f64, f64)> = None;
    let (others, moves) = (
        rest.iter().any(|a| a == "others"),
        rest.iter().any(|a| a == "move"),
    );
    let mut here = Vec::new();
    let mut pointer = None;
    let paste = rest.iter().find_map(|a| a.strip_prefix("paste="));
    let typed = rest.iter().find_map(|a| a.strip_prefix("type="));
    let terminal = rest.iter().any(|a| a == "terminal");
    let pad = rest.iter().any(|a| a == "pad" || a.starts_with("pad="));
    if let Some(n) = rest.iter().find_map(|a| a.strip_prefix("rel=")) {
        let n: u32 = n.parse().expect("a count");
        let session = session.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            for _ in 0..n {
                session.pointer_motion(1.0, 1.0);
                std::thread::sleep(Duration::from_millis(30));
            }
            println!("moved by {n},{n}");
        });
    }
    let pad_kind = match rest.iter().find_map(|a| a.strip_prefix("pad=")) {
        Some("playstation") => ControllerKind::PlayStation,
        Some("nintendo") => ControllerKind::Nintendo,
        Some("xbox") => ControllerKind::Xbox,
        _ => ControllerKind::Generic,
    };
    if let Some(name) = rest.iter().find_map(|a| a.strip_prefix("preset=")) {
        let preset = pace_client::picture_presets(0)
            .into_iter()
            .find(|p| p.name.to_lowercase().replace(' ', "-") == name)
            .map(|p| p.preset)
            .expect("no such preset");
        let session = session.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            println!("choosing preset {preset:?}");
            session.set_picture_preset(preset);
        });
    }
    if pad {
        session.set_controller_listener(Some(Arc::new(PrintRumble)));
    }
    let still = rest.iter().any(|a| a == "still-pad").then(|| {
        Arc::new(StillPad {
            asked: false.into(),
        })
    });
    let mut still_told = false;
    if let Some(still) = &still {
        session.set_controller_listener(Some(still.clone()));
    }
    let send = rest.iter().find_map(|a| a.strip_prefix("send="));
    let show = rest.iter().find_map(|a| a.strip_prefix("show="));
    let fit = rest.iter().any(|a| a == "fit");
    let one_screen = rest.iter().any(|a| a == "one");
    let click = rest
        .iter()
        .find_map(|a| a.strip_prefix("click="))
        .and_then(|c| c.split_once(','))
        .and_then(|(x, y)| Some((x.parse::<f64>().ok()?, y.parse::<f64>().ok()?)));
    // `aim=X,Y;X,Y;...`: the pointer to each place in turn, four seconds
    // apart from three seconds in, as a touch that does not press.
    let aims: Vec<(f64, f64)> = rest
        .iter()
        .find_map(|a| a.strip_prefix("aim="))
        .map(|list| {
            list.split(';')
                .filter_map(|p| p.split_once(','))
                .filter_map(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)))
                .collect()
        })
        .unwrap_or_default();
    let mut listed = String::new();
    // Pull sound as a device would, 10 ms at a time, so it is counted as
    // played; the samples go nowhere.
    // With `sound`, how loud the 1 kHz tone `mic` plays is in it, each
    // two seconds: a host that sends a device's own microphone back.
    let measure = rest.iter().any(|a| a == "sound");
    let puller = {
        let session = session.clone();
        std::thread::spawn(move || {
            // The tone, and 3 kHz, which nothing of a probe's plays.
            let (mut sum, mut other, mut n) = ((0f64, 0f64), (0f64, 0f64), 0usize);
            let mut power = 0f64;
            for _ in 0..seconds * 100 {
                let samples = session.audio_render(480, 10_000);
                std::thread::sleep(Duration::from_millis(10));
                if !measure {
                    continue;
                }
                for frame in samples.chunks(2) {
                    let phase = n as f64 * 2.0 * std::f64::consts::PI * 1000.0 / 48_000.0;
                    let v = f64::from(frame[0]);
                    sum.0 += v * phase.cos();
                    sum.1 += v * phase.sin();
                    other.0 += v * (3.0 * phase).cos();
                    other.1 += v * (3.0 * phase).sin();
                    power += v * v;
                    n += 1;
                }
                if n >= 96_000 {
                    println!(
                        "sound heard: 1 kHz at {:.4}, 3 kHz at {:.4}, rms {:.4}",
                        2.0 * sum.0.hypot(sum.1) / n as f64,
                        2.0 * other.0.hypot(other.1) / n as f64,
                        (power / n as f64).sqrt()
                    );
                    (sum, other, n, power) = ((0.0, 0.0), (0.0, 0.0), 0, 0.0);
                }
            }
        })
    };
    let mic = rest.iter().any(|a| a == "mic" || a.starts_with("mic="));
    let mic_off: Option<u64> = rest
        .iter()
        .find_map(|a| a.strip_prefix("mic="))
        .and_then(|n| n.parse().ok());
    let mut mic_said = session.microphone();
    if mic {
        let session = session.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            println!("microphone: turning it on");
            session.set_microphone(true);
            // 10 ms at a time, paced by the clock so nothing drifts.
            let start = std::time::Instant::now();
            let mut fed: u64 = 0;
            let mut toned = false;
            let mut since: Option<std::time::Instant> = None;
            loop {
                if start.elapsed() >= Duration::from_secs(seconds) {
                    return;
                }
                let on = session.microphone().on;
                let mut pcm = Vec::with_capacity(480 * 4);
                for i in 0..480u64 {
                    let n = fed + i;
                    // Silence for two seconds after the host said yes,
                    // then the tone.
                    let s = if toned {
                        (n as f32 * 2.0 * std::f32::consts::PI * 1000.0 / 48_000.0).sin() * 0.05
                    } else {
                        0.0
                    };
                    pcm.extend_from_slice(&s.to_le_bytes());
                }
                if on {
                    let since = *since.get_or_insert_with(std::time::Instant::now);
                    if !toned && fed >= 2 * 48_000 {
                        toned = true;
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default();
                        println!("microphone: tone from {:.3}", now.as_secs_f64());
                    }
                    session.microphone_feed(pcm);
                    fed += 480;
                    let next = since + Duration::from_micros(fed * 1_000_000 / 48_000);
                    std::thread::sleep(next.saturating_duration_since(std::time::Instant::now()));
                } else {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        });
    }
    let hide = rest.iter().any(|a| a == "hide");
    let mut counted = 0;
    let mut acted = false;
    let mut noted = String::new();
    for tick in 0..seconds * 10 {
        std::thread::sleep(Duration::from_millis(100));
        if tick % 10 == 9 {
            note(&session, &mut noted);
        }
        if tick % 20 == 19 && rest.iter().any(|a| a == "sound") {
            let stats = session.stats();
            println!(
                "sound at {} s: {} frames, {} lost, muted {}",
                (tick + 1) / 10,
                stats.audio_frames,
                stats.audio_lost,
                stats.audio_muted
            );
        }
        let said = session.microphone();
        if said != mic_said {
            println!("microphone: {said:?}");
            mic_said = said;
        }
        if mic_off.is_some_and(|n| tick == n * 10) {
            println!("microphone: turning it off");
            session.set_microphone(false);
        }
        if hide && tick % 30 == 29 {
            let frames = *listener.frames.lock().unwrap();
            println!("frames in the last 3 s: {}", frames - counted);
            counted = frames;
            if tick == 29 {
                println!("hidden");
                session.set_stream_hidden(true);
            } else if tick == 59 {
                println!("shown");
                session.set_stream_hidden(false);
            }
        }
        // `heard`: the host's word on its pointer, whenever it changes.
        if heard_wanted {
            let now = session.pointer_heard().map(|h| (h.shown, h.x, h.y));
            if now != heard {
                heard = now;
                match now {
                    Some((true, x, y)) => println!("pointer: shown at {x:.3}, {y:.3}"),
                    Some((false, ..)) => println!("pointer: not shown"),
                    None => {}
                }
            }
        }
        // Who else is here, and where the pointer is when one of them
        // moves it.
        let now = session.here_now();
        let news = session.here_now_news("the host".into());
        if now != here || !news.is_empty() {
            println!("here now: {now:?} {news:?}");
            here = now;
        }
        if let Some(list) = session.monitors("the host".into()) {
            let ways = list
                .menu
                .add_rows
                .iter()
                .map(|r| format!("{:?}{}", r.way, if r.chosen { "*" } else { "" }))
                .collect::<Vec<_>>()
                .join(" ");
            let now = format!(
                "{:?} fitted={} privacy={} join=[{ways}] one_screen={} can_one={} ({}) \
                 withheld={:?}",
                list.monitors,
                list.fitted_shown,
                list.privacy_on,
                list.one_screen_on,
                list.can_one_screen,
                list.cannot_one_screen,
                list.withheld
            );
            if now != listed {
                println!("monitors: {now}");
                listed = now;
            }
        }
        // A probe has nobody to ask: it says yes, and says it did.
        if let Some(asked) = session.take_main_confirm("the host".into()) {
            println!("asked first: {}", asked.title);
            session.confirm_main();
        }
        if let Some(said) = session.take_restored("the host".into()) {
            println!("restored: {said:?}");
        }
        if let Some(lines) = session.take_screen_answer("the host".into()) {
            println!("notice: {lines:?}");
        }
        if tick == 40 {
            match rest.iter().find_map(|a| a.strip_prefix("join=")) {
                Some("main") => session.add_screen(pace_client::monitors::JoinWay::Main),
                Some("beside") => session.add_screen(pace_client::monitors::JoinWay::Beside),
                _ => {}
            }
        }
        if tick == 10 {
            if let Some(id) = show {
                session.show_monitor((id != "all").then(|| id.to_owned()));
            }
            if fit {
                session.add_screen(pace_client::monitors::JoinWay::Beside);
            }
        }
        if one_screen && tick == 30 {
            println!("turning One Screen on");
            session.set_one_screen(true, false);
        }
        if let Some((x, y)) = click.filter(|_| tick == 30) {
            println!("clicking at {x}, {y}");
            session.click(pace_client::MouseButton::Left, x, y);
        }
        if tick >= 30
            && (tick - 30) % 40 == 0
            && let Some(&(x, y)) = aims.get(((tick - 30) / 40) as usize)
        {
            println!("aiming at {x}, {y}");
            session.pointer(x, y);
        }
        let at = session.remote_pointer().map(|p| (p.x, p.y));
        if at != pointer {
            println!("the host's pointer: {at:?}");
            pointer = at;
        }
        if moves && (20..40).contains(&tick) {
            let f = (tick - 20) as f64 / 20.0;
            session.pointer(0.2 + 0.5 * f, 0.3 + 0.3 * f);
        }
        if others && tick == 20 {
            println!("disconnecting the others");
            session.disconnect_others();
        }
        // Once the session is up and has heard what is shared.
        if !acted && SHARING_HEARD.load(std::sync::atomic::Ordering::Relaxed) {
            acted = true;
            if let Some(text) = paste {
                session.paste(
                    "studio".into(),
                    Some(text.to_owned()),
                    None,
                    terminal,
                    pace_client::PasteKeys::Automatic,
                );
            }
            if let Some(text) = typed {
                session.text(text.to_owned());
            }
            if let Some(path) = send {
                session.send_files(vec![path.to_owned()]);
            }
            if pad {
                play_controller(&session, pad_kind);
            }
            if still.is_some() {
                session.controller_arrived(
                    0,
                    ControllerKind::PlayStation,
                    pace_client::ControllerCaps {
                        rumble: false,
                        motion: true,
                        touchpad: false,
                        light: false,
                    },
                );
                println!("controller: a DualShock 4 arrived");
            }
        }
        if let Some(still) = &still
            && !still_told
            && still.asked.load(std::sync::atomic::Ordering::Relaxed)
        {
            still_told = true;
            // Level, turning slowly about y: then never again.
            session.controller_motion(
                0,
                pace_client::ControllerMotion {
                    gyro_y: 0.5,
                    accel_y: 9.80665,
                    ..Default::default()
                },
            );
            println!("controller: one motion reading, then still");
        }
        if *listener.ended.lock().unwrap() {
            return;
        }
    }
    println!(
        "frames: {}; {:?}",
        listener.frames.lock().unwrap(),
        session.stats()
    );
    if rest.iter().any(|a| a == "picture") {
        let due = session.picture_due(PictureMoment::Leaving);
        println!("a picture may be kept: {due}");
        if due {
            // A screen's size, each pixel its place.
            let (width, height) = (1920u32, 1080u32);
            let pixel = |at: u32| [(at % width / 8) as u8, (at / width / 5) as u8, 120, 255];
            session.keep_picture(TakenPicture::Pixels {
                width,
                height,
                stride: width * 4,
                order: PixelOrder::Rgba,
                pixels: (0..width * height).flat_map(pixel).collect(),
            });
            device.finish_last_pictures();
        }
        let page = pace_client::home_page(
            device.fleet_devices(),
            Vec::new(),
            Vec::new(),
            HomeChoice::default(),
        );
        for card in page.lead.iter().chain(&page.cards) {
            println!("{}: {:?}", card.label, card.picture);
        }
    }
    session.close();
    let _ = puller.join();
    std::thread::sleep(Duration::from_millis(500));
}
