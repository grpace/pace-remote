//! A guest's session from `hello` on, with no I/O: the page hands in what
//! arrives and the time it arrived, and takes out what is to be sent and
//! what is to be shown. The rules are the apps' (`pace_client::net`,
//! `pace_client::keeping_up`): what is asked for again and when, what the
//! receiver reports say, what is dropped while nothing arrives.
//!
//! Times are microseconds since the Unix epoch on the browser's clock
//! (`performance.timeOrigin + performance.now()`), and [`Instant`]s made
//! from the same.

use pace_protocol::{
    audio::AudioPacket,
    control::{Chroma, Codec, Control, ControlError, Format, HostScreen, Seat, Upcoming},
    gamepad::{GamepadAnswer, GamepadKind, GamepadOffer, GamepadState, Pacer},
    input::{InputEvent, InputSplitter},
    monitor::Opens,
    pointer::PointerAt,
    report::{DECODER_HOLDS, REPORT_EVERY_US, ReportBuilder},
    time::{Duration, Instant},
    video::{Assembled, Frame, FrameMeta, Reassembler, Timing},
};
use serde::Deserialize;
use std::collections::{BTreeSet, VecDeque};

/// A viewer asks for a keyframe at most this often.
const KEYFRAME_GAP: Duration = Duration::from_millis(250);
/// How long nothing may arrive before what is pressed is dropped rather
/// than reach the computer late (`pace_client::ended::QUIET_AFTER`).
pub const QUIET_US: u64 = 2_000_000;
/// Until a ping has come back, the round trip is taken to be this.
const FIRST_RTT: Duration = Duration::from_millis(100);
const PING_EVERY_US: u64 = 500_000;
/// Empty reports while nothing is heard (docs/protocol.md, section 7.8):
/// when they begin, how often, and for how long.
const SILENT_AFTER_US: u64 = 300_000;
const SILENT_FOR_US: u64 = 10_000_000;
const SILENT_EVERY_US: u64 = 10_000;
/// A frame that has waited this long for its decoder is dropped, with
/// those behind it, for one that skips them; at most once a second.
const SKIP_PAST: Duration = Duration::from_millis(500);
const SKIP_EVERY: Duration = Duration::from_secs(1);
/// Most frames inside the browser's decoder and before it.
const WAITING_MOST: usize = 64;

/// What this browser decodes and shows, for its `hello`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Browser {
    /// By their names on the wire, best first.
    pub codecs: Vec<Codec>,
    pub codecs_hw: Vec<Codec>,
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// The display's scale in percent.
    pub scale: u32,
    pub max_fps: u32,
    pub audio: bool,
    pub gamepads: bool,
    pub h264_recovery: bool,
    pub h264_baseline: bool,
    pub metered: bool,
}

/// A frame for the decoder.
pub struct Video {
    pub frame: Frame,
    /// The codec's name in WebCodecs' terms, when the decoder is to be set
    /// up with it before this frame.
    pub configure: Option<String>,
    /// The keyframe of the change the page opened a decoder for ahead
    /// (`Control::Upcoming`): it goes to that decoder from here on.
    pub ahead: bool,
}

/// A change of the stream the computer said is coming, which the page
/// opens a second decoder for before it comes, so it costs no pause.
pub struct Ahead {
    pub id: u32,
    /// The codec's name in WebCodecs' terms.
    pub codec: String,
    /// A blank keyframe made as the stream to come is: decoded, never shown.
    /// Taken by the page once.
    pub start: Vec<u8>,
    /// Its parameter sets, which the keyframe that brings the change has.
    sets: Vec<u8>,
}

/// One frame of sound for the decoder, in order.
pub struct Sound {
    pub opus: Vec<u8>,
    pub capture_us: u64,
    /// Frames missing just before it, which nothing can bring back.
    pub missing: u32,
}

/// How the session does, for the page's statistics.
#[derive(Debug, Default, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub rtt_ms: f64,
    /// Bytes of video and sound since the last look.
    pub bytes: u64,
    pub rebuilt: u64,
    pub resent: u64,
    pub given_up: u64,
    pub recovered: u64,
    pub silent_ms: u64,
}

pub struct Session {
    reassembler: Reassembler,
    reports: ReportBuilder,
    splitter: InputSplitter,
    pads: Pacer,
    pad: Option<(GamepadKind, u16)>,
    pad_known: bool,
    pad_slots: u8,
    /// What is on its way out: datagrams, bytes of the input stream, and
    /// control messages.
    datagrams: VecDeque<Vec<u8>>,
    stream: Vec<u8>,
    control: Vec<u8>,
    frames: VecDeque<Video>,
    sounds: VecDeque<Sound>,
    sound_next: Option<u32>,
    pointer: Option<PointerAt>,
    pointer_seq: Option<u16>,
    format: Option<Format>,
    /// The parameter sets of the stream being decoded.
    sets: Option<Vec<u8>>,
    ahead: Option<Ahead>,
    offered: Vec<Codec>,
    /// Frames handed to the decoder and not out of it yet.
    waiting: VecDeque<(FrameMeta, Instant)>,
    finished: u32,
    decoded: Option<(u16, u32)>,
    skipped_at: Option<Instant>,
    need_key: bool,
    key_asked: Option<Instant>,
    frame_interval: Duration,
    rtt: Duration,
    best_rtt: u64,
    probes: u32,
    clock_offset_us: i64,
    heard_us: u64,
    reported_us: u64,
    pinged_us: u64,
    bytes: u64,
    welcomed: bool,
    seat: Seat,
    keys: BTreeSet<u16>,
    buttons: BTreeSet<u8>,
    said: ControlReader,
    showing: Option<HostScreen>,
}

/// Control messages out of a stream's bytes.
#[derive(Default)]
pub struct ControlReader {
    held: Vec<u8>,
}

impl ControlReader {
    pub fn push(&mut self, bytes: &[u8]) {
        self.held.extend_from_slice(bytes);
    }

    pub fn next_message(&mut self) -> Result<Option<Control>, ControlError> {
        let Some(prefix) = self.held.first_chunk::<4>() else {
            return Ok(None);
        };
        let length = Control::body_len(*prefix)?;
        let Some(body) = self.held.get(4..4 + length) else {
            return Ok(None);
        };
        let message = Control::decode_body(body)?;
        self.held.drain(..4 + length);
        Ok(Some(message))
    }
}

impl Session {
    /// A session about to say `hello`, let in with `seat`.
    pub fn new(seat: Seat, now_us: u64) -> Self {
        let frame_interval = Duration::from_millis(17);
        Self {
            reassembler: Reassembler::new(Timing {
                rtt: FIRST_RTT,
                frame_interval,
            }),
            reports: ReportBuilder::new(),
            splitter: InputSplitter::default(),
            pads: Pacer::default(),
            pad: None,
            pad_known: false,
            pad_slots: 0,
            datagrams: VecDeque::new(),
            stream: Vec::new(),
            control: Vec::new(),
            frames: VecDeque::new(),
            sounds: VecDeque::new(),
            sound_next: None,
            pointer: None,
            pointer_seq: None,
            format: None,
            sets: None,
            ahead: None,
            offered: Vec::new(),
            waiting: VecDeque::new(),
            finished: 0,
            decoded: None,
            skipped_at: None,
            need_key: false,
            key_asked: None,
            frame_interval,
            rtt: FIRST_RTT,
            best_rtt: u64::MAX,
            probes: 0,
            clock_offset_us: 0,
            heard_us: now_us,
            reported_us: now_us,
            pinged_us: 0,
            bytes: 0,
            welcomed: false,
            seat,
            keys: BTreeSet::new(),
            buttons: BTreeSet::new(),
            said: ControlReader::default(),
            showing: None,
        }
    }

    /// Says what this browser decodes and shows: the first message on the
    /// control stream.
    pub fn hello(&mut self, browser: Browser) {
        self.reassembler.set_h264_recovery(browser.h264_recovery);
        self.offered.clone_from(&browser.codecs);
        self.say(&Control::Hello {
            version: pace_protocol::VERSION,
            name: browser.name,
            codecs: browser.codecs,
            // Not one browser says it shows 4:4:4 as it is, so none is
            // asked for it.
            codecs_444: Vec::new(),
            codecs_hw: browser.codecs_hw,
            codec_asked: None,
            max_fps: browser.max_fps.max(1),
            bitrate_kbps: 0,
            display: (browser.width > 0 && browser.height > 0)
                .then_some([browser.width, browser.height]),
            scale: browser.scale.max(25),
            view: None,
            audio: browser.audio,
            gamepads: browser.gamepads.then_some(GamepadOffer { rumble: true }),
            scaled_hevc: true,
            h264_recovery: browser.h264_recovery,
            h264_baseline: browser.h264_baseline,
            // A guest chooses nothing of what is shown.
            show: None,
            privacy: false,
            join: None,
            upright: false,
            opens: Opens::Remembered,
            metered: browser.metered,
            focus_hints: false,
            gives_up: Default::default(),
            delay_first: false,
            agent: None,
            draw_pointer: false,
        });
    }

    fn say(&mut self, message: &Control) {
        self.control.extend(message.encode());
    }

    /// Takes bytes of the control stream.
    pub fn control(&mut self, bytes: &[u8], now_us: u64) {
        self.heard_us = now_us;
        self.said.push(bytes);
    }

    /// The next message from the computer that the page has a use for;
    /// what is the session's own is acted on here.
    pub fn message(&mut self, now_us: u64) -> Result<Option<Control>, ControlError> {
        while let Some(message) = self.said.next_message()? {
            match &message {
                Control::Pong { t_us, peer_us } => {
                    self.ponged(*t_us, *peer_us, now_us);
                    continue;
                }
                // Said once: another would have the page open its input
                // and its sound again.
                Control::Welcome { .. } if self.welcomed => continue,
                Control::Welcome {
                    codec,
                    chroma,
                    fps,
                    gamepads,
                    ..
                } => {
                    self.welcomed = true;
                    self.frame_interval = Duration::from_secs_f64(1.0 / f64::from((*fps).max(1)));
                    self.timing();
                    self.format = Some(Format::new(*codec, *chroma));
                    self.pad_slots = gamepads.as_ref().map_or(0, GamepadAnswer::slots);
                }
                Control::Seat(seat) => self.seated(*seat),
                // Answered here unless the page opens a decoder ahead.
                Control::Upcoming(upcoming) if !self.upcoming(upcoming) => continue,
                _ => {}
            }
            return Ok(Some(message));
        }
        Ok(None)
    }

    /// The computer's stream is about to change: whether the page is to
    /// open a decoder for it ahead ([`Session::ahead`]). Otherwise the
    /// computer is told at once that nothing is to be waited for: the page
    /// never holds a change back.
    fn upcoming(&mut self, upcoming: &Upcoming) -> bool {
        let format = Format::new(upcoming.codec, upcoming.chroma);
        let known = format.chroma == Chroma::Yuv420
            && self.offered.contains(&format.codec)
            && upcoming.start.len() <= Upcoming::START_MOST;
        let ahead = known
            .then(|| {
                let codec = crate::codec::name(format, &upcoming.start)?;
                let sets = crate::codec::sets(format, &upcoming.start)?;
                // The same stream goes on in the decoder in use.
                (self.sets.as_ref() != Some(&sets)).then(|| Ahead {
                    id: upcoming.id,
                    codec,
                    start: upcoming.start.clone(),
                    sets,
                })
            })
            .flatten();
        match ahead {
            Some(ahead) => {
                self.ahead = Some(ahead);
                true
            }
            None => {
                self.ahead = None;
                self.upcoming_ready(upcoming.id);
                false
            }
        }
    }

    /// The change the page is to open a decoder for: its number and codec.
    pub fn ahead(&self) -> Option<(u32, &str)> {
        let ahead = self.ahead.as_ref()?;
        Some((ahead.id, &ahead.codec))
    }

    /// The blank keyframe to start that decoder with, once.
    pub fn take_ahead_start(&mut self) -> Vec<u8> {
        self.ahead
            .as_mut()
            .map(|ahead| std::mem::take(&mut ahead.start))
            .unwrap_or_default()
    }

    /// The decoder opened ahead for the change numbered `id` is ready, or
    /// none could be: the computer need not wait for this page.
    pub fn upcoming_ready(&mut self, id: u32) {
        self.say(&Control::UpcomingReady { id });
    }

    fn ponged(&mut self, t_us: u64, peer_us: u64, now_us: u64) {
        let rtt = now_us.saturating_sub(t_us);
        self.probes += 1;
        // Forget the best now and then, so drift is followed.
        if self.probes.is_multiple_of(60) {
            self.best_rtt = u64::MAX;
        }
        if rtt <= self.best_rtt {
            self.best_rtt = rtt;
            self.clock_offset_us = peer_us as i64 - (t_us + rtt / 2) as i64;
        }
        self.rtt = Duration::from_micros(rtt);
        self.timing();
    }

    fn timing(&mut self) {
        self.reassembler.set_timing(Timing {
            rtt: self.rtt,
            frame_interval: self.frame_interval,
        });
    }

    /// What the computer's screen showed before `now`, for its words.
    pub fn showed(&mut self, now: HostScreen) -> Option<HostScreen> {
        self.showing.replace(now)
    }

    /// Takes a datagram that arrived.
    pub fn datagram(&mut self, datagram: &[u8], now_us: u64) {
        self.heard_us = now_us;
        if let Some(at) = PointerAt::parse(datagram) {
            if self.pointer_seq.is_none_or(|last| at.newer_than(last)) {
                self.pointer_seq = Some(at.seq);
                self.pointer = Some(at);
            }
            return;
        }
        self.bytes += datagram.len() as u64;
        if let Some(sound) = AudioPacket::parse(datagram) {
            self.sound(&sound);
            return;
        }
        self.reports.on_datagram(datagram, now_us);
        if let Some(report) = self.reports.take_probe(now_us) {
            self.datagrams.push_back(report.encode().to_vec());
        }
        self.reassembler.push(datagram, Instant::now());
        self.assemble();
    }

    /// Files one frame of sound: in order, each once, a lost one from the
    /// copy the next carries.
    fn sound(&mut self, sound: &AudioPacket<'_>) {
        let behind = self.sound_next.map(|next| sound.seq.wrapping_sub(next));
        // Played already, or a late copy.
        if behind.is_some_and(|behind| behind > u32::MAX / 2) {
            return;
        }
        let mut missing = behind.unwrap_or(0);
        let frame_us = u64::from(sound.frame_samples) * 1_000_000
            / u64::from(pace_protocol::audio::SAMPLE_RATE);
        if missing > 0
            && let Some(prev) = sound.prev
        {
            self.sounds.push_back(Sound {
                opus: prev.to_vec(),
                capture_us: sound.capture_us.saturating_sub(frame_us),
                missing: missing - 1,
            });
            missing = 0;
        }
        self.sounds.push_back(Sound {
            opus: sound.frame.to_vec(),
            capture_us: sound.capture_us,
            missing,
        });
        self.sound_next = Some(sound.seq.wrapping_add(1));
    }

    fn assemble(&mut self) {
        let now = Instant::now();
        while let Some(out) = self.reassembler.poll(now) {
            match out {
                Assembled::Frame(frame) => self.assembled(frame, now),
                Assembled::NeedKeyframe => self.need_key = true,
                Assembled::Resend(asked) => self.datagrams.push_back(asked.encode().to_vec()),
                Assembled::Recover(asked) => self.datagrams.push_back(asked.encode().to_vec()),
            }
        }
        self.ask_key(now);
    }

    fn assembled(&mut self, frame: Frame, now: Instant) {
        let meta = frame.meta;
        // Too far behind: skip to the present, from this frame.
        let late = self
            .waiting
            .get(DECODER_HOLDS)
            .is_some_and(|(_, at)| now.saturating_duration_since(*at) >= SKIP_PAST);
        let skipped_lately = self
            .skipped_at
            .is_some_and(|at| now.saturating_duration_since(at) < SKIP_EVERY);
        if meta.keyframe && self.waiting.len() >= WAITING_MOST {
            // A decoder this far behind starts again at this keyframe (the
            // page empties it): what it held will never be told decoded.
            self.waiting.clear();
        }
        if !meta.keyframe && ((late && !skipped_lately) || self.waiting.len() >= WAITING_MOST) {
            self.skipped_at = Some(now);
            self.reassembler.not_taken(&meta, now);
            return;
        }
        let mut configure = None;
        let mut ahead = false;
        if meta.keyframe {
            // Only what was offered is decodable, and a guest offers no
            // 4:4:4.
            let known =
                meta.format.chroma == Chroma::Yuv420 && self.offered.contains(&meta.format.codec);
            configure = known
                .then(|| crate::codec::name(meta.format, &frame.data))
                .flatten();
            if configure.is_none() {
                self.need_key = true;
                return;
            }
            self.format = Some(meta.format);
            self.sets = crate::codec::sets(meta.format, &frame.data);
            if let Some(coming) = &self.ahead
                && self.sets.as_ref() == Some(&coming.sets)
            {
                ahead = true;
                self.ahead = None;
            }
        } else if self.format != Some(meta.format) {
            self.need_key = true;
            return;
        }
        self.waiting.push_back((meta, now));
        self.frames.push_back(Video {
            frame,
            configure,
            ahead,
        });
    }

    fn ask_key(&mut self, now: Instant) {
        if self.need_key
            && self.welcomed
            && self
                .key_asked
                .is_none_or(|at| now.saturating_duration_since(at) >= KEYFRAME_GAP)
        {
            self.need_key = false;
            self.key_asked = Some(now);
            self.say(&Control::RequestKeyframe);
        }
    }

    /// The decoder failed on a frame or was started again: nothing it had
    /// is worth waiting for.
    pub fn decoder_failed(&mut self) {
        self.waiting.clear();
        self.frames.clear();
        self.need_key = true;
        self.ask_key(Instant::now());
    }

    /// The decoder gave the picture of the frame captured at `capture_us`:
    /// it and every frame before it are done.
    pub fn decoded(&mut self, capture_us: u64) {
        while let Some((meta, _)) = self
            .waiting
            .front()
            .filter(|(meta, _)| meta.capture_us <= capture_us)
        {
            self.decoded = Some((meta.stream, meta.frame));
            self.finished += 1;
            self.waiting.pop_front();
        }
    }

    /// How long ago, on the computer's clock, that frame was captured.
    pub fn age_us(&self, capture_us: u64, now_us: u64) -> i64 {
        now_us as i64 + self.clock_offset_us - capture_us as i64
    }

    /// Does what is due by now: asks again, reports, pings, repeats. Call
    /// it every few milliseconds and after anything arrives; the next time
    /// something is due is [`Session::due`].
    pub fn tick(&mut self, now_us: u64) {
        let now = Instant::now();
        self.assemble();
        if now_us.saturating_sub(self.reported_us) >= REPORT_EVERY_US {
            self.report(now, now_us, false);
        } else if (SILENT_AFTER_US..SILENT_AFTER_US + SILENT_FOR_US)
            .contains(&self.silent_us(now_us))
            && now_us.saturating_sub(self.reported_us) >= SILENT_EVERY_US
        {
            self.report(now, now_us, true);
        }
        if self.welcomed && now_us.saturating_sub(self.pinged_us) >= PING_EVERY_US {
            self.pinged_us = now_us;
            self.say(&Control::Ping { t_us: now_us });
        }
        self.controllers(now);
        let datagrams = &mut self.datagrams;
        self.splitter
            .repeat(now, &mut |d| datagrams.push_back(d.to_vec()));
    }

    fn report(&mut self, now: Instant, now_us: u64, empty: bool) {
        self.reported_us = now_us;
        if let Some((stream, frame)) = self.decoded {
            self.reports.decoded(stream, frame);
        }
        let report = if empty {
            self.reports.take_empty(now_us)
        } else {
            let behind = self
                .waiting
                .get(DECODER_HOLDS)
                .map_or(Duration::ZERO, |(_, at)| now.saturating_duration_since(*at));
            self.reports.decoder(
                std::mem::take(&mut self.finished),
                behind.as_millis() as u32,
            );
            self.reports.take(now_us)
        };
        if let Some(report) = report {
            self.datagrams.push_back(report.encode().to_vec());
        }
    }

    /// How long until [`Session::tick`] has something to do.
    pub fn due(&self) -> Duration {
        let now = Instant::now();
        [
            self.reassembler.next_deadline(),
            self.pads.next_due(now, |slot| slot == 0 && self.pad_known),
            self.splitter.next_repeat(),
        ]
        .into_iter()
        .flatten()
        .min()
        .map_or(Duration::from_millis(10), |at| {
            at.saturating_duration_since(now)
                .clamp(Duration::from_millis(1), Duration::from_millis(10))
        })
    }

    pub fn silent_us(&self, now_us: u64) -> u64 {
        now_us.saturating_sub(self.heard_us)
    }

    // What the guest does.

    fn input(&mut self, event: InputEvent) {
        let datagrams = &mut self.datagrams;
        self.splitter.push(&event, &mut self.stream, &mut |d| {
            datagrams.push_back(d.to_vec());
        });
    }

    /// Whether a press, a move or text goes: only with the owner's leave,
    /// and never into a silence, to arrive all at once after it.
    fn may(&self, now_us: u64) -> bool {
        self.welcomed && self.seat.keyboard_mouse && self.silent_us(now_us) < QUIET_US
    }

    /// The pointer is here, as fractions of the picture from 0 to 1.
    pub fn pointer_to(&mut self, x: f64, y: f64, now_us: u64) {
        if self.may(now_us) {
            let part = |v: f64| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
            self.input(InputEvent::PointerAbs {
                x: part(x),
                y: part(y),
            });
        }
    }

    /// The pointer moved this far, with the mouse locked.
    pub fn pointer_by(&mut self, dx: i32, dy: i32, now_us: u64) {
        if self.may(now_us) {
            let cut = |v: i32| v.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
            self.input(InputEvent::PointerRel {
                dx: cut(dx),
                dy: cut(dy),
            });
        }
    }

    pub fn button(&mut self, button: u8, down: bool, now_us: u64) {
        if down && self.may(now_us) {
            self.buttons.insert(button);
            self.input(InputEvent::Button { button, down });
        } else if !down && self.buttons.remove(&button) {
            self.input(InputEvent::Button { button, down });
        }
    }

    /// Scrolls in 120ths of a notch: right and up are positive.
    pub fn wheel(&mut self, dx: i16, dy: i16, now_us: u64) {
        if self.may(now_us) && (dx, dy) != (0, 0) {
            self.input(InputEvent::Wheel { dx, dy });
        }
    }

    /// A key by its USB HID usage.
    pub fn key(&mut self, usage: u16, down: bool, now_us: u64) {
        if down && self.may(now_us) {
            self.keys.insert(usage);
            self.input(InputEvent::Key { usage, down });
        } else if !down && self.keys.remove(&usage) {
            self.input(InputEvent::Key { usage, down });
        }
    }

    /// Text as an on-screen keyboard gives it.
    pub fn text(&mut self, text: &str, now_us: u64) {
        if !self.may(now_us) {
            return;
        }
        let mut rest = text;
        while !rest.is_empty() {
            let mut end = rest.len().min(pace_protocol::input::MAX_TEXT);
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            let (now, later) = rest.split_at(end);
            self.input(InputEvent::Text(now.to_owned()));
            rest = later;
        }
    }

    /// Lets go of every key and button held: the page lost the focus.
    pub fn let_go(&mut self) {
        for usage in std::mem::take(&mut self.keys) {
            self.input(InputEvent::Key { usage, down: false });
        }
        for button in std::mem::take(&mut self.buttons) {
            self.input(InputEvent::Button {
                button,
                down: false,
            });
        }
    }

    /// The owner changed what this guest may do. The computer holds to it
    /// whatever is sent; what is held here is let go as it is there.
    fn seated(&mut self, seat: Seat) {
        if self.seat.keyboard_mouse && !seat.keyboard_mouse {
            self.let_go();
        }
        self.seat = seat;
    }

    pub fn seat(&self) -> Seat {
        self.seat
    }

    /// The guest's one controller, or that it has none now.
    pub fn controller(&mut self, pad: Option<(GamepadKind, u16)>) {
        if self.pad != pad && self.pad_known {
            self.pad_known = false;
            self.pads.clear(0);
            self.input(InputEvent::GamepadState {
                slot: 0,
                state: GamepadState::default(),
            });
            self.input(InputEvent::GamepadLeft { slot: 0 });
        }
        self.pad = pad;
        self.controllers(Instant::now());
    }

    /// The controller reads `state`. The Guide button is the guest's own
    /// system's, and stays here.
    pub fn controller_state(&mut self, mut state: GamepadState) {
        state.buttons &= !pace_protocol::gamepad::buttons::GUIDE;
        self.pads.update(0, state);
        self.controllers(Instant::now());
    }

    fn controllers(&mut self, now: Instant) {
        // A controller is announced to a computer that takes one, whether
        // or not the owner lets it play yet: the computer plugs it in when
        // the owner does.
        if let Some((kind, caps)) = self.pad
            && !self.pad_known
            && self.welcomed
            && self.pad_slots > 0
        {
            self.pad_known = true;
            self.pads.resend(0);
            self.input(InputEvent::GamepadArrived {
                slot: 0,
                kind,
                caps,
            });
        }
        let mut due = Vec::new();
        let known = self.pad_known;
        self.pads
            .due(now, |slot| slot == 0 && known, |_, state| due.push(state));
        for state in due {
            self.input(InputEvent::GamepadState { slot: 0, state });
        }
    }

    /// The page is out of sight, or back.
    pub fn hidden(&mut self, hidden: bool) {
        if self.welcomed {
            self.say(&Control::StreamHidden { hidden });
        }
    }

    /// The page's size in physical pixels changed.
    pub fn display(&mut self, width: u32, height: u32, scale: u32) {
        if self.welcomed {
            self.say(&Control::Display {
                width,
                height,
                scale,
            });
        }
    }

    /// The mouse is locked or let go: locked, the page has no pointer of
    /// its own to draw.
    pub fn follow_pointer(&mut self, on: bool) {
        if self.welcomed {
            self.say(&Control::FollowPointer { on });
        }
    }

    // What goes out and what is shown.

    pub fn take_datagram(&mut self) -> Option<Vec<u8>> {
        self.datagrams.pop_front()
    }

    pub fn take_input(&mut self) -> Option<Vec<u8>> {
        let datagrams = &mut self.datagrams;
        self.splitter
            .flush(&mut |d| datagrams.push_back(d.to_vec()));
        (!self.stream.is_empty()).then(|| std::mem::take(&mut self.stream))
    }

    pub fn take_control(&mut self) -> Option<Vec<u8>> {
        (!self.control.is_empty()).then(|| std::mem::take(&mut self.control))
    }

    pub fn take_video(&mut self) -> Option<Video> {
        self.frames.pop_front()
    }

    pub fn take_sound(&mut self) -> Option<Sound> {
        self.sounds.pop_front()
    }

    /// Where the computer's pointer went, once: `(shown, x, y)`.
    pub fn take_pointer(&mut self) -> Option<PointerAt> {
        self.pointer.take()
    }

    pub fn stats(&mut self, now_us: u64) -> Stats {
        let recovery = self.reassembler.stats();
        Stats {
            rtt_ms: self.rtt.as_secs_f64() * 1000.0,
            bytes: std::mem::take(&mut self.bytes),
            rebuilt: recovery.frames_rebuilt,
            resent: recovery.fragments_resent,
            given_up: recovery.frames_given_up,
            recovered: recovery.recovered,
            silent_ms: self.silent_us(now_us) / 1000,
        }
    }
}
