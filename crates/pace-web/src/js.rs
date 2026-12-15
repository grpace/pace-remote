//! What the page calls (`apps/web/src/worker.js`). Numbers of microseconds
//! cross as doubles, which hold them exactly for the next two centuries;
//! messages cross as JSON, as they are on the wire, with every word of the
//! computer's made safe to show.

use crate::{
    proof::{Proved, Proving},
    session::{Browser, ControlReader, Session, Video},
};
use pace_protocol::{
    control::{self, Control, Seat},
    gamepad::{GamepadKind, GamepadState},
    guest::{GuestLink, web, words},
    text::{shown, shown_within},
};
use serde::Serialize;
use wasm_bindgen::prelude::*;

/// An invite, read from its link.
#[wasm_bindgen]
pub struct Invite(GuestLink);

#[wasm_bindgen]
impl Invite {
    #[wasm_bindgen(constructor)]
    pub fn new(link: &str) -> Result<Self, String> {
        GuestLink::parse(link).map(Self).map_err(|e| e.to_string())
    }

    /// The computer's name as its owner shows it; empty when it names none.
    pub fn computer(&self) -> String {
        self.0.name.clone()
    }

    /// Its number, to know it by.
    pub fn number(&self) -> u32 {
        self.0.invite
    }

    /// Where to try, in order, each as the address WebTransport takes.
    pub fn places(&self) -> Vec<String> {
        self.0
            .at
            .iter()
            .map(|at| format!("https://{at}{}", web::PATH))
            .collect()
    }

    /// The certificates to hold the computer to, by their SHA-256. None
    /// for a computer that takes guests in the app alone.
    pub fn certificates(&self) -> Vec<String> {
        self.0.web.iter().map(web::certificate_text).collect()
    }
}

/// A certificate's SHA-256 as bytes, from a link's text or the computer's.
#[wasm_bindgen(js_name = certificateHash)]
pub fn certificate_hash(text: &str) -> Option<Vec<u8>> {
    web::certificate_of(text).map(Vec::from)
}

/// The name a guest types, as the computer will show it.
#[wasm_bindgen(js_name = shownName)]
pub fn shown_name(name: &str) -> String {
    shown_within(name.trim(), pace_protocol::guest::MAX_NAME).into_owned()
}

/// Words from another machine (a computer's name, why it closed), as the
/// apps show them: no control or invisible characters, at most `most`
/// characters, cut between characters.
#[wasm_bindgen(js_name = shownText)]
pub fn shown_text(text: &str, most: u32) -> String {
    shown_within(text, most as usize).into_owned()
}

/// Whether a computer's reason for turning this browser away means the
/// invite will never let it in, so nothing kept for it is worth keeping.
#[wasm_bindgen(js_name = overForGood)]
pub fn over_for_good(reason: &str) -> bool {
    pace_protocol::guest::words::refused::for_good(reason)
}

/// The invite's proof, step by step (`crate::proof`).
#[wasm_bindgen]
pub struct Proof {
    begun: Option<Proving>,
    proved: Option<Proved>,
    opening: Vec<u8>,
}

#[wasm_bindgen]
impl Proof {
    /// `certificate` is the text of the one this connection was pinned to,
    /// and `key` the browser's public key, SPKI.
    #[wasm_bindgen(constructor)]
    pub fn new(invite: &Invite, certificate: &str, key: &[u8], name: &str) -> Result<Self, String> {
        let certificate = web::certificate_of(certificate).ok_or("not a certificate's hash")?;
        let begun = Proving::begin(&invite.0, certificate, key);
        Ok(Self {
            opening: begun.opening(&invite.0, name),
            begun: Some(begun),
            proved: None,
        })
    }

    pub fn opening(&self) -> Vec<u8> {
        self.opening.clone()
    }

    /// Takes the computer's half, and gives what the browser's key signs.
    pub fn heard(&mut self, from_host: &[u8]) -> Option<Vec<u8>> {
        self.proved = self.begun.take()?.heard(from_host);
        self.proved.as_ref().map(Proved::to_sign)
    }

    pub fn confirm(&self, signature: Vec<u8>) -> Option<Vec<u8>> {
        self.proved.as_ref().map(|p| p.confirm(signature))
    }

    pub fn check(&self, theirs: &[u8]) -> bool {
        self.proved.as_ref().is_some_and(|p| p.check(theirs))
    }
}

/// What the page reads of a message while it proves its invite.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Answer {
    PairStart { spake: Vec<u8> },
    PairConfirm { mac: Vec<u8> },
    Waiting,
    Welcome { computer: String, seat: Seat },
    Bye { reason: String },
    Other,
}

/// The exchange's stream, read into messages.
#[wasm_bindgen]
#[derive(Default)]
pub struct Exchange(ControlReader);

#[wasm_bindgen]
impl Exchange {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.0.push(bytes);
    }

    pub fn next(&mut self) -> Result<Option<String>, String> {
        let answer = match self.0.next_message().map_err(|e| e.to_string())? {
            None => return Ok(None),
            Some(Control::PairStart { spake, .. }) => Answer::PairStart { spake },
            Some(Control::PairConfirm { mac, .. }) => Answer::PairConfirm { mac },
            Some(Control::GuestWaiting) => Answer::Waiting,
            Some(Control::GuestWelcome { name, seat }) => Answer::Welcome {
                computer: shown_within(&name, 64).into_owned(),
                seat,
            },
            Some(Control::Bye { reason }) => Answer::Bye {
                reason: shown(&reason).into_owned(),
            },
            Some(_) => Answer::Other,
        };
        Ok(Some(json(&answer)))
    }
}

fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).expect("plain values always serialize")
}

/// A frame for the page's decoder.
#[wasm_bindgen]
pub struct Picture {
    video: Video,
}

#[wasm_bindgen]
impl Picture {
    /// The encoded frame. Once: it is handed over, not copied twice.
    pub fn data(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.video.frame.data)
    }
    #[wasm_bindgen(getter)]
    pub fn key(&self) -> bool {
        self.video.frame.meta.keyframe
    }
    /// The decoder's codec, when it starts a stream it may not be set to.
    #[wasm_bindgen(getter)]
    pub fn codec(&self) -> Option<String> {
        self.video.configure.clone()
    }
    /// The keyframe of the change a decoder was opened ahead for.
    #[wasm_bindgen(getter)]
    pub fn ahead(&self) -> bool {
        self.video.ahead
    }
    #[wasm_bindgen(getter, js_name = capturedUs)]
    pub fn captured_us(&self) -> f64 {
        self.video.frame.meta.capture_us as f64
    }
    #[wasm_bindgen(getter)]
    pub fn reduced(&self) -> bool {
        self.video.frame.meta.reduced
    }
}

/// A frame of sound for the page's decoder.
#[wasm_bindgen]
pub struct SoundFrame {
    opus: Vec<u8>,
    #[wasm_bindgen(readonly, js_name = capturedUs)]
    pub captured_us: f64,
    #[wasm_bindgen(readonly)]
    pub missing: u32,
}

#[wasm_bindgen]
impl SoundFrame {
    pub fn data(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.opus)
    }
}

/// A guest's session (`crate::session`).
#[wasm_bindgen]
pub struct Guest {
    session: Session,
    computer: String,
    /// The pointer's last shape, as its pixels: taken by the page as bytes
    /// (`Guest::cursorImage`), not written into JSON.
    cursor: Vec<u8>,
}

#[wasm_bindgen]
impl Guest {
    #[wasm_bindgen(constructor)]
    pub fn new(computer: String, seat: &str, now_us: f64) -> Result<Self, String> {
        let seat: Seat = serde_json::from_str(seat).map_err(|e| e.to_string())?;
        Ok(Self {
            session: Session::new(seat, now_us as u64),
            cursor: Vec::new(),
            computer,
        })
    }

    /// `browser` is a [`Browser`] as JSON.
    pub fn hello(&mut self, browser: &str) -> Result<(), String> {
        let browser: Browser = serde_json::from_str(browser).map_err(|e| e.to_string())?;
        self.session.hello(browser);
        Ok(())
    }

    pub fn control(&mut self, bytes: &[u8], now_us: f64) {
        self.session.control(bytes, now_us as u64);
    }

    /// The next message for the page, as JSON.
    pub fn message(&mut self, now_us: f64) -> Result<Option<String>, String> {
        let message = self
            .session
            .message(now_us as u64)
            .map_err(|e| e.to_string())?;
        Ok(message.map(|message| self.told(message)))
    }

    pub fn datagram(&mut self, bytes: &[u8], now_us: f64) {
        self.session.datagram(bytes, now_us as u64);
    }

    /// Does what is due, and says in how many milliseconds to come back.
    pub fn tick(&mut self, now_us: f64) -> f64 {
        self.session.tick(now_us as u64);
        self.session.due().as_secs_f64() * 1000.0
    }

    pub fn picture(&mut self) -> Option<Picture> {
        self.session.take_video().map(|video| Picture { video })
    }
    pub fn sound(&mut self) -> Option<SoundFrame> {
        self.session.take_sound().map(|sound| SoundFrame {
            opus: sound.opus,
            captured_us: sound.capture_us as f64,
            missing: sound.missing,
        })
    }
    /// Where the computer's pointer went: shown or not, and the place as
    /// fractions of the picture. Empty when it did not move.
    pub fn pointer(&mut self) -> Vec<f64> {
        self.session.take_pointer().map_or_else(Vec::new, |at| {
            vec![
                f64::from(u8::from(at.shown)),
                f64::from(at.x) / 65535.0,
                f64::from(at.y) / 65535.0,
            ]
        })
    }
    #[wasm_bindgen(js_name = outDatagram)]
    pub fn out_datagram(&mut self) -> Option<Vec<u8>> {
        self.session.take_datagram()
    }
    #[wasm_bindgen(js_name = outInput)]
    pub fn out_input(&mut self) -> Option<Vec<u8>> {
        self.session.take_input()
    }
    #[wasm_bindgen(js_name = outControl)]
    pub fn out_control(&mut self) -> Option<Vec<u8>> {
        self.session.take_control()
    }

    pub fn decoded(&mut self, captured_us: f64) {
        self.session.decoded(captured_us as u64);
    }
    /// The blank keyframe to start the decoder opened ahead with.
    #[wasm_bindgen(js_name = upcomingStart)]
    pub fn upcoming_start(&mut self) -> Vec<u8> {
        self.session.take_ahead_start()
    }
    /// The decoder opened ahead for change `id` is ready, or none could be.
    #[wasm_bindgen(js_name = upcomingReady)]
    pub fn upcoming_ready(&mut self, id: u32) {
        self.session.upcoming_ready(id);
    }
    /// The pixels of the shape last told, once.
    #[wasm_bindgen(js_name = cursorImage)]
    pub fn cursor_image(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.cursor)
    }
    #[wasm_bindgen(js_name = decoderFailed)]
    pub fn decoder_failed(&mut self) {
        self.session.decoder_failed();
    }
    /// How old a frame is, in milliseconds.
    pub fn age(&self, captured_us: f64, now_us: f64) -> f64 {
        self.session.age_us(captured_us as u64, now_us as u64) as f64 / 1000.0
    }

    #[wasm_bindgen(js_name = pointerTo)]
    pub fn pointer_to(&mut self, x: f64, y: f64, now_us: f64) {
        self.session.pointer_to(x, y, now_us as u64);
    }
    #[wasm_bindgen(js_name = pointerBy)]
    pub fn pointer_by(&mut self, dx: i32, dy: i32, now_us: f64) {
        self.session.pointer_by(dx, dy, now_us as u64);
    }
    pub fn button(&mut self, button: u8, down: bool, now_us: f64) {
        self.session.button(button, down, now_us as u64);
    }
    pub fn wheel(&mut self, dx: i16, dy: i16, now_us: f64) {
        self.session.wheel(dx, dy, now_us as u64);
    }
    pub fn key(&mut self, usage: u16, down: bool, now_us: f64) {
        self.session.key(usage, down, now_us as u64);
    }
    pub fn text(&mut self, text: &str, now_us: f64) {
        self.session.text(text, now_us as u64);
    }
    #[wasm_bindgen(js_name = letGo)]
    pub fn let_go(&mut self) {
        self.session.let_go();
    }

    /// The guest's controller: its kind and what it can do as on the wire
    /// (docs/protocol.md, section 6.1), or none.
    pub fn controller(&mut self, kind: Option<u8>, caps: u16) {
        self.session
            .controller(kind.map(|kind| (GamepadKind::from_wire(kind), caps)));
    }
    /// Its buttons, sticks from -1 to 1 and triggers from 0 to 1.
    #[wasm_bindgen(js_name = controllerState)]
    pub fn controller_state(&mut self, buttons: u32, axes: &[f64]) {
        let stick = |i: usize| {
            let v = axes.get(i).copied().unwrap_or(0.0).clamp(-1.0, 1.0);
            (if v < 0.0 { v * 32768.0 } else { v * 32767.0 }).round() as i16
        };
        let trigger =
            |i: usize| (axes.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0) * 65535.0) as u16;
        self.session.controller_state(GamepadState {
            buttons,
            left_x: stick(0),
            left_y: stick(1),
            right_x: stick(2),
            right_y: stick(3),
            left_trigger: trigger(4),
            right_trigger: trigger(5),
        });
    }

    pub fn hidden(&mut self, hidden: bool) {
        self.session.hidden(hidden);
    }
    pub fn display(&mut self, width: u32, height: u32, scale: u32) {
        self.session.display(width, height, scale);
    }
    #[wasm_bindgen(js_name = followPointer)]
    pub fn follow_pointer(&mut self, on: bool) {
        self.session.follow_pointer(on);
    }

    pub fn stats(&mut self, now_us: f64) -> String {
        json(&self.session.stats(now_us as u64))
    }
    #[wasm_bindgen(js_name = silentMs)]
    pub fn silent_ms(&self, now_us: f64) -> f64 {
        self.session.silent_us(now_us as u64) as f64 / 1000.0
    }
}

/// What the page is told of the computer's messages: what it draws, in the
/// words it shows.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Told {
    Welcome {
        computer: String,
        width: u32,
        height: u32,
        fps: u32,
        codec: &'static str,
        encoder: String,
        /// Why there is no sound, when there is none.
        sound_off: Option<String>,
        sound: bool,
        controllers: u8,
        controllers_off: Option<String>,
        unseen: Option<Said>,
    },
    Seat {
        seat: Seat,
        label: String,
        detail: &'static str,
    },
    Unseen {
        unseen: Option<Said>,
    },
    Cursor {
        width: u16,
        height: u16,
        hot_x: u16,
        hot_y: u16,
    },
    Rumble {
        low: f64,
        high: f64,
        ms: u16,
    },
    Stats {
        fps: f32,
        kbps: u32,
        reduced: bool,
        encode_ms: f32,
        no_picture: Option<Said>,
    },
    Notice {
        title: String,
        detail: String,
    },
    AskingOwner {
        reason: String,
    },
    Certificate {
        sha256: String,
    },
    /// Open a decoder for the stream to come, start it on
    /// `Guest::upcomingStart`, and say `Guest::upcomingReady` with `id`.
    Upcoming {
        id: u32,
        codec: String,
    },
    Bye {
        reason: String,
    },
    Other,
}

#[derive(Serialize)]
struct Said {
    title: String,
    detail: String,
}

impl From<words::Said> for Said {
    fn from(said: words::Said) -> Self {
        Self {
            title: said.title,
            detail: said.detail,
        }
    }
}

impl Guest {
    fn told(&mut self, message: Control) -> String {
        let unseen = |list: &pace_protocol::monitor::Monitors| {
            list.withheld
                .as_deref()
                .map(|why| words::unseen(why).into())
        };
        let computer = self.computer.clone();
        let told = match message {
            Control::Welcome {
                codec,
                width,
                height,
                fps,
                encoder,
                audio,
                gamepads,
                monitors,
                ..
            } => {
                use pace_protocol::{audio::AudioState, gamepad::GamepadAnswer};
                Told::Welcome {
                    computer,
                    width,
                    height,
                    fps,
                    codec: codec.label(),
                    encoder: shown_within(&encoder, 80).into_owned(),
                    sound: matches!(audio, Some(AudioState::On)),
                    sound_off: match audio {
                        Some(AudioState::Off(why)) => Some(shown(&why).into_owned()),
                        _ => None,
                    },
                    controllers: gamepads.as_ref().map_or(0, GamepadAnswer::slots),
                    controllers_off: match gamepads {
                        Some(GamepadAnswer::Off(why)) => {
                            Some(words::controller_refused("A controller", &why))
                        }
                        _ => None,
                    },
                    unseen: unseen(&monitors),
                }
            }
            Control::Monitors(list) => Told::Unseen {
                unseen: unseen(&list),
            },
            Control::Seat(seat) => Told::Seat {
                seat,
                label: words::seat_label(seat),
                detail: words::seat_detail(seat),
            },
            Control::Cursor {
                width,
                height,
                hot_x,
                hot_y,
                rgba,
            } => {
                // Sizes come from the network: checked before anything is
                // drawn by them.
                let sides = 1..=control::MAX_CURSOR_SIDE;
                let sane = sides.contains(&width)
                    && sides.contains(&height)
                    && hot_x < width
                    && hot_y < height
                    && rgba.len() == usize::from(width) * usize::from(height) * 4;
                if sane {
                    self.cursor = rgba;
                    Told::Cursor {
                        width,
                        height,
                        hot_x,
                        hot_y,
                    }
                } else {
                    Told::Other
                }
            }
            Control::Rumble {
                slot: 0,
                low,
                high,
                ms,
            } => Told::Rumble {
                low: f64::from(low) / 65535.0,
                high: f64::from(high) / 65535.0,
                ms,
            },
            Control::HostStats {
                fps,
                encode_ms,
                bitrate_kbps,
                rate,
                no_picture,
                ..
            } => Told::Stats {
                fps,
                encode_ms,
                kbps: bitrate_kbps,
                reduced: rate.reduced,
                no_picture: no_picture
                    .map(|why| words::no_picture(&computer, Some(&why), 0).into()),
            },
            Control::Showing {
                screen,
                shells,
                unreadable,
                untypeable,
            } => {
                let was = self.session.showed(screen);
                let said = match &unreadable {
                    Some(why) => Some(control::unreadable_notice(&computer, Some(why))),
                    None => screen.notice(&computer, was, shells, untypeable.as_deref()),
                };
                match said {
                    Some([title, detail]) => Told::Notice { title, detail },
                    None => Told::Other,
                }
            }
            Control::AskingOwner { reason } => Told::AskingOwner {
                reason: shown(&reason).into_owned(),
            },
            // A certificate's hash, or nothing: it is kept, and connected to.
            Control::GuestCertificate { sha256 }
                if pace_protocol::guest::web::certificate_of(&sha256).is_some() =>
            {
                Told::Certificate { sha256 }
            }
            Control::Upcoming(_) => match self.session.ahead() {
                Some((id, codec)) => Told::Upcoming {
                    id,
                    codec: codec.to_owned(),
                },
                None => Told::Other,
            },
            Control::Bye { reason } => Told::Bye {
                reason: shown(&reason).into_owned(),
            },
            _ => Told::Other,
        };
        json(&told)
    }
}

/// The page's words, each by its name, with what it is about.
#[wasm_bindgen]
pub fn say(what: &str, a: &str, b: &str, n: u32) -> String {
    let name = || Some(a).filter(|a| !a.is_empty());
    let said = |said: words::Said| json(&Said::from(said));
    let seat = || {
        serde_json::from_str::<Seat>(a).unwrap_or(Seat {
            controller: false,
            keyboard_mouse: false,
        })
    };
    let ended = |end| {
        let (what, again) = words::visit_ended(a, end);
        json(&serde_json::json!({"title": what.title, "detail": what.detail, "again": again}))
    };
    match what {
        "join-title" => words::JOIN_TITLE.into(),
        "join-again" => words::JOIN_AGAIN.into(),
        "name-label" => words::NAME_LABEL.into(),
        "name-placeholder" => words::NAME_PLACEHOLDER.into(),
        "name-hint" => words::name_hint(!a.is_empty()).into(),
        "name-missing" => words::NAME_MISSING.into(),
        "have-invite" => words::have_invite(name()),
        "asking" => words::asking(name()),
        "waiting" => words::waiting(name()),
        "not-let-in" => said(words::not_let_in(a)),
        "not-the-one" => said(words::not_the_one(words::NOT_PROVED)),
        "no-answer" => said(words::no_answer()),
        "connection-lost" => said(words::connection_lost(a)),
        "damaged" => said(words::damaged()),
        "seat-label" => words::seat_label(seat()),
        "seat-detail" => words::seat_detail(seat()).into(),
        "ended-refused" => ended(words::VisitEnd::Refused),
        "ended-said" => ended(words::VisitEnd::Said(b)),
        "ended-left" => ended(words::VisitEnd::Left),
        "not-back" => words::not_back(a),
        "full" => said(words::full(a)),
        "reconnecting" => {
            // `b` is the clock's reading, a line break and the reason.
            let (since, why) = b.split_once('\n').unwrap_or((b, ""));
            said(words::reconnecting(a, since, why))
        }
        "quiet" => said(words::quiet(a, n.into())),
        "stopped" => words::stopped(a, b),
        "timed-out" => words::timed_out(a, n.into()),
        "unreachable" => words::unreachable(a),
        "no-picture" => said(words::no_picture(a, None, n.into())),
        "controller-refused" => words::controller_refused(a, b),
        _ => String::new(),
    }
}

/// The parts of the protocol the page names: how the computer closes a
/// session, and how the page does.
#[wasm_bindgen]
pub fn constants() -> String {
    json(&serde_json::json!({
        "version": pace_protocol::VERSION,
        "closeFull": control::CLOSE_FULL,
        "closeInviteEnded": control::CLOSE_INVITE_ENDED,
        "closeOtherBuild": control::CLOSE_OTHER_BUILD,
        "viewerClosed": String::from_utf8_lossy(control::VIEWER_CLOSED),
        "viewerBack": String::from_utf8_lossy(control::VIEWER_BACK),
        "quietMs": crate::session::QUIET_US / 1000,
    }))
}

/// A picture the browser's decoder is asked for (`crate::probe`).
#[wasm_bindgen(getter_with_clone)]
pub struct Sample {
    /// The codec by its name on the wire, and by WebCodecs'.
    pub wire: String,
    pub name: String,
    pub baseline: bool,
    pub data: Vec<u8>,
}

#[wasm_bindgen]
pub fn samples() -> Vec<Sample> {
    crate::probe::samples()
        .into_iter()
        .map(|sample| Sample {
            wire: json(&sample.codec).trim_matches('"').to_owned(),
            name: sample.name,
            baseline: sample.baseline,
            data: sample.data.to_vec(),
        })
        .collect()
}

/// A stream with frames lost from it (`crate::probe::recovery`).
#[wasm_bindgen]
pub struct Recovery(crate::probe::Recovery);

#[wasm_bindgen]
impl Recovery {
    #[wasm_bindgen(getter)]
    pub fn name(&self) -> String {
        self.0.name.clone()
    }
    #[wasm_bindgen(getter)]
    pub fn length(&self) -> usize {
        self.0.frames.len()
    }
    pub fn frame(&self, at: usize) -> Vec<u8> {
        self.0.frames.get(at).map_or_else(Vec::new, |f| f.to_vec())
    }
    pub fn pictures(&self) -> Vec<String> {
        self.0.pictures.clone()
    }
}

#[wasm_bindgen(js_name = recoveryProbes)]
pub fn recovery_probes() -> Vec<Recovery> {
    crate::probe::recovery().into_iter().map(Recovery).collect()
}

#[wasm_bindgen(js_name = pictureHash)]
pub fn picture_hash(samples: &[u8]) -> String {
    crate::probe::picture_hash(samples)
}
