//! What a connection shares with the app and outlives it: the host's
//! figures, the pointer, the monitors and displays it said it has, and
//! the queues frames, input and sharing travel on.

use pace_network::Fingerprint;
use pace_network::lock::Locked;
use pace_protocol::{
    control::{Chroma, Codec, Control},
    input::InputEvent,
    now_micros,
    video::Frame,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicI64, AtomicU64, Ordering},
};
use tokio::sync::mpsc;

/// What the host said about its own work, once a second.
#[derive(Default, Clone, Copy)]
pub struct HostStats {
    pub fps: f32,
    pub capture_ms: f32,
    pub encode_ms: f32,
    pub send_ms: f32,
    pub bitrate_kbps: u32,
    /// The host's rate controller; `None` until its first stats arrive.
    pub rate: Option<pace_protocol::control::RateState>,
}

/// One device that has the computer's screen open, as the host lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Here {
    pub id: u32,
    pub name: String,
    /// This session's own entry.
    pub you: bool,
    /// A guest, whose `name` is its own word.
    pub guest: bool,
    /// What a guest may do, as the owner's devices are told it.
    pub seat: Option<pace_protocol::control::Seat>,
    /// Which of the computer's screens a guest sees, as the owner's
    /// devices are told it.
    pub screens: Option<pace_protocol::control::GuestScreens>,
    /// A guest sent nothing of the picture now, and why, as the owner's
    /// devices are told it.
    pub unseen: Option<pace_protocol::control::GuestUnseen>,
}

/// Where the host's pointer is, as it last said: for a device that is not
/// the one moving it. Packed into a single atomic so incoming datagrams and
/// the render loop never contend on a mutex.
#[derive(Default)]
pub struct RemotePointer {
    /// 0 before the first datagram; otherwise bit 63 set, bit 48 = shown,
    /// bits 32..48 = seq, bits 16..32 = x, bits 0..16 = y.
    last: AtomicU64,
    /// When it arrived, and when this device last moved the pointer
    /// itself (this device's clock, Unix micros).
    told_us: AtomicU64,
    own_us: AtomicU64,
    /// This device has the mouse locked: it draws the host's pointer even
    /// while it is the one moving it.
    followed: std::sync::atomic::AtomicBool,
}

impl RemotePointer {
    const VALID: u64 = 1 << 63;
    const SHOWN: u64 = 1 << 48;

    fn pack(at: pace_protocol::pointer::PointerAt) -> u64 {
        Self::VALID
            | if at.shown { Self::SHOWN } else { 0 }
            | ((at.seq as u64) << 32)
            | ((at.x as u64) << 16)
            | (at.y as u64)
    }

    fn unpack(raw: u64) -> Option<pace_protocol::pointer::PointerAt> {
        if raw & Self::VALID == 0 {
            return None;
        }
        Some(pace_protocol::pointer::PointerAt {
            shown: raw & Self::SHOWN != 0,
            seq: ((raw >> 32) & 0xffff) as u16,
            x: ((raw >> 16) & 0xffff) as u16,
            y: (raw & 0xffff) as u16,
        })
    }

    pub(super) fn told(&self, at: pace_protocol::pointer::PointerAt) {
        let next = Self::pack(at);
        let mut cur = self.last.load(Ordering::Relaxed);
        loop {
            // A datagram that overtook a newer one says nothing new.
            if let Some(was) = Self::unpack(cur)
                && !at.newer_than(was.seq)
            {
                return;
            }
            match self
                .last
                .compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => break,
                Err(seen) => cur = seen,
            }
        }
        self.told_us.store(now_micros(), Ordering::Relaxed);
    }

    /// This device moved the pointer: it draws its own from here.
    pub fn moved_here(&self) {
        self.own_us.store(now_micros(), Ordering::Relaxed);
    }

    /// Whether this device has the mouse locked.
    pub fn followed(&self) -> bool {
        self.followed.load(Ordering::Relaxed)
    }

    /// The mouse was locked or let go here.
    pub fn set_followed(&self, on: bool) {
        self.followed.store(on, Ordering::Relaxed);
    }

    /// A new connection numbers its datagrams from the start.
    pub(super) fn start_over(&self) {
        self.last.store(0, Ordering::Relaxed);
        self.told_us.store(0, Ordering::Relaxed);
    }

    /// The last datagram taken, with when it arrived and when this device
    /// last moved the pointer: for a trace, whether or not it is drawn.
    pub fn heard(&self) -> Option<(pace_protocol::pointer::PointerAt, u64, u64)> {
        let at = Self::unpack(self.last.load(Ordering::Relaxed))?;
        Some((
            at,
            self.told_us.load(Ordering::Relaxed),
            self.own_us.load(Ordering::Relaxed),
        ))
    }

    /// Whether this device moved the pointer since the host last said
    /// where it is: its own place is the one to draw.
    pub fn ours(&self) -> bool {
        let own = self.own_us.load(Ordering::Relaxed);
        !self.followed() && own != 0 && self.told_us.load(Ordering::Relaxed) <= own
    }

    /// Where to draw the host's pointer, as fractions of the picture:
    /// only while what the host said is newer than this device's own last
    /// movement, and the pointer is in the picture.
    pub fn place(&self) -> Option<(f64, f64)> {
        if !self.followed()
            && self.told_us.load(Ordering::Relaxed) <= self.own_us.load(Ordering::Relaxed)
        {
            return None;
        }
        let at = Self::unpack(self.last.load(Ordering::Relaxed))?;
        at.shown
            .then_some((at.x as f64 / 65535.0, at.y as f64 / 65535.0))
    }
}

/// Counters and clocks the app reads without asking the network task.
#[derive(Default)]
pub struct Shared {
    /// The Pace Remote version the computer said it runs, in its fleet
    /// welcome: what an ending of two builds that can't talk compares.
    pub host_version: Mutex<Option<String>>,
    /// Host clock minus this device's clock, in microseconds.
    pub clock_offset_us: AtomicI64,
    pub keyframe_requests: AtomicU64,
    pub rtt_us: AtomicU64,
    pub frames_rebuilt: AtomicU64,
    pub packets_resent: AtomicU64,
    pub resend_requests: AtomicU64,
    pub frames_given_up: AtomicU64,
    pub recovered: AtomicU64,
    /// When the host was last heard from (this device's clock, Unix
    /// micros). The host answers a ping every half second, so a long
    /// silence means the link is in trouble well before QUIC gives up.
    pub last_heard_us: AtomicU64,
    /// The app's window does not have the keyboard focus: what the host
    /// copies is then not taken (`crate::share`). Never set on a phone.
    pub unfocused: std::sync::atomic::AtomicBool,
    /// The fleet's name for the host, once an exchange said it.
    pub member: Mutex<Option<String>>,
    pub host: Mutex<HostStats>,
    /// What the host last said is producing no picture, while it sends
    /// none.
    pub no_picture: Mutex<Option<pace_protocol::control::NoPicture>>,
    /// What decides whether this session's picture may be kept for the
    /// computer's card.
    pub(crate) pictures: Mutex<crate::pictures::Gate>,
    /// The connected host's operating system, for its shortcuts.
    pub host_os: Mutex<String>,
    /// The host's encoder, as it named it.
    pub encoder: Mutex<String>,
    /// Whether this device decodes the stream's codec on its GPU, once
    /// there is a stream.
    pub decodes_hw: Mutex<Option<bool>>,
    /// The stream's size in pixels, from the last `Welcome`.
    pub stream_size: Mutex<(u32, u32)>,
    /// The host's sound, when this session plays it.
    pub sound: Option<Arc<crate::sound::Sound>>,
    /// The picture preset chosen for the host in this session; `None`
    /// until one is, or the host's remembered one was read.
    pub preset: Mutex<Option<crate::preset::PicturePreset>>,
    /// Ends the connection and connects again at once, with nothing
    /// changed (`Session::connect_again`, for measuring a reconnect).
    pub redial: tokio::sync::Notify,
    /// What this device asks before a preset changes it: its own frame
    /// rate and bitrate, and the most its screen shows
    /// (`ConnectOptions`), for a preset chosen mid-session.
    pub device_ask: Mutex<(u32, u32, u32)>,
    /// The most frames a second the host sends, where its `Welcome` said
    /// fewer than were asked; 0 where it did not.
    pub fps_most: std::sync::atomic::AtomicU32,
    /// The connected host takes `Control::Preset` (`Welcome::takes`). A
    /// host of 0.1.0 does not, and hears a new preset by a reconnect.
    pub takes_preset: std::sync::atomic::AtomicBool,
    /// The app's game controllers.
    pub gamepads: crate::gamepad::Hub,
    /// The screen's size as the app last gave it, and the way to tell the
    /// host. One lock for both, so a change is never lost between them.
    pub display: Mutex<DisplayState>,
    /// The host's monitors, the app's choice, and the way to tell the host.
    pub monitors: Mutex<MonitorState>,
    /// Whether the app says the link costs money by the byte, and the way
    /// to tell the host.
    pub metered: Mutex<MeteredState>,
    /// The app says this session's picture is off its screen (a screen
    /// open behind another): the host sends it no video.
    pub stream_hidden: std::sync::atomic::AtomicBool,
    /// The app itself is off the device's screen (`Session::set_away`): no
    /// video then either.
    pub away: std::sync::atomic::AtomicBool,
    /// Whether the screen runs slower than it can
    /// (`Session::screen_runs_at`).
    pub held_screen: Mutex<crate::preset::HeldScreen>,
    /// Whether this device shows the computer's own pointer, drawn into the
    /// picture (`crate::PointerChoice`), and whether the host said it does.
    pub pointer_wanted: std::sync::atomic::AtomicBool,
    pub pointer_in_picture: std::sync::atomic::AtomicBool,
    /// Whether this device shares its clipboard (the app's Settings).
    pub clipboard: pace_network::share::ClipboardSwitch,
    /// Who holds this device's clipboard for a large copy from the host
    /// until something pastes it. Without one (phones), a copy is fetched
    /// at once.
    pub claimer: Mutex<Option<Arc<dyn pace_clipboard::Claimer>>>,
    /// Every device that has the computer open now, as the host last
    /// listed them; `None` until it has, on this connection.
    pub here: Mutex<Option<Vec<Here>>>,
    /// The other devices as the app was last told of them
    /// (`Session::here_now_news`); `None` before the first time. Kept
    /// across a reconnect, so the same devices are not announced again.
    pub here_told: Mutex<Option<Vec<crate::OtherDevice>>>,
    /// The guests the app was told see nothing (`Session::take_guest_blank`),
    /// by the host's number for each: told once, until they see again.
    pub blank_told: Mutex<Vec<u32>>,
    /// The device whose slower link holds the picture down for everyone,
    /// when the host named one.
    pub held_by: Mutex<Option<String>>,
    /// The frames waiting for the decoder, and how many it finished
    /// (`crate::keeping_up`).
    pub backlog: Mutex<crate::keeping_up::Backlog>,
    /// Whether the decoder still can't keep up.
    pub lagging: Mutex<crate::keeping_up::Lagging>,
    /// The picture's last state, kept a moment past its cause
    /// (`crate::picture_state`).
    pub picture_state: Mutex<crate::picture_state::Kept>,
    /// The frame rate agreed at connect, from the last `Welcome`.
    pub agreed_fps: std::sync::atomic::AtomicU32,
    /// The bitrate the last `Welcome` started at: the host's own ceiling,
    /// or the preset's where that is lower.
    pub agreed_kbps: std::sync::atomic::AtomicU32,
    /// The mouse was locked to the picture in this session.
    pub mouse_played: std::sync::atomic::AtomicBool,
    /// Statistics' line stays over the picture (`Session::statistics_kept`).
    pub statistics_kept: std::sync::atomic::AtomicBool,
    /// Why the picture is not in the codec this device asked for, as the
    /// host says it.
    pub codec_note: Mutex<Option<String>>,
    /// Where the host's pointer is, for when this device is not the one
    /// moving it.
    pub pointer: RemotePointer,
    /// This connection's control queue, for what the app asks of the host
    /// mid-session that needs no state kept here.
    pub to_host: Mutex<Option<mpsc::Sender<Control>>>,
    /// This device's microphone, for a computer that takes one.
    pub mic: crate::microphone::Mic,
    /// For a guest: what it may do as the computer last said.
    pub seat: Mutex<Option<pace_protocol::control::Seat>>,
    /// Human-readable active network path (`LAN Direct`, `Tailscale Direct`,
    /// `Tailscale Relay`, `Loopback`, `Direct`).
    pub path_label: Mutex<String>,
    /// Active video codec label (`AV1`, `HEVC`, `H.264`).
    pub codec_label: Mutex<String>,
    /// Its color, beside it in Statistics (`4:2:0`, `4:4:4`).
    pub chroma_label: Mutex<&'static str>,
    /// The host this session last compared rosters with, and the rosters
    /// both then held: a reconnect to that host while this device holds
    /// the same says hello beside the exchange, a round trip sooner.
    pub in_step: Mutex<Option<(Fingerprint, pace_protocol::control::FleetState)>>,
}

/// Whether the device's link is metered, for `Hello` and for `Metered`
/// mid-session.
#[derive(Default)]
pub struct MeteredState {
    /// As the app last said (`Session::set_metered`).
    pub metered: bool,
    /// The picture preset saves data: the host hears a metered link, as
    /// it does for one that costs money, whatever the app says of it.
    pub saves_data: bool,
    /// What this connection's host was last told.
    pub told: Option<bool>,
    /// This connection's control queue.
    pub to_host: Option<mpsc::Sender<Control>>,
}

impl MeteredState {
    /// Tells the host, if it is connected and has not heard it.
    pub fn tell_host(&mut self) {
        let Some(tx) = &self.to_host else {
            return;
        };
        let metered = self.metered || self.saves_data;
        if self.told == Some(metered) {
            return;
        }
        if tx.try_send(Control::Metered { metered }).is_ok() {
            self.told = Some(metered);
        }
    }
}

impl Shared {
    /// Nothing shows this session's picture: the host sends no video.
    pub fn unseen(&self) -> bool {
        use std::sync::atomic::Ordering;
        self.stream_hidden.load(Ordering::Relaxed) || self.away.load(Ordering::Relaxed)
    }

    /// Tells the connected host whether the picture is seen, if that is
    /// not what it was (`was`).
    pub fn tell_unseen(&self, was: bool) {
        let hidden = self.unseen();
        if hidden == was {
            return;
        }
        let tx = self.to_host.locked().clone();
        if let Some(tx) = tx
            && let Err(mpsc::error::TrySendError::Full(message)) =
                tx.try_send(Control::StreamHidden { hidden })
        {
            // Never dropped: a screen that came back would stay blank.
            crate::runtime().spawn(async move {
                let _ = tx.send(message).await;
            });
        }
    }

    /// The picture preset in use for the connected computer.
    pub fn preset_now(&self) -> crate::preset::PicturePreset {
        self.preset.locked().unwrap_or_default()
    }

    /// The stream is in this format from now on.
    pub fn streams(&self, codec: pace_protocol::control::Codec, chroma: Chroma) {
        *self.codec_label.locked() = codec.label().to_owned();
        *self.chroma_label.locked() = chroma.label();
    }

    /// What the host said of its rate, where the picture is less than it
    /// was asked to be and a person could see it (`picture_state::shows`).
    pub fn rate_shown(
        &self,
        rate: Option<pace_protocol::control::RateState>,
    ) -> Option<pace_protocol::control::RateState> {
        use std::sync::atomic::Ordering;
        let (fps, kbps, screen) = *self.device_ask.locked();
        let asked = match self.preset_now().ask(fps, kbps, screen).bitrate_kbps {
            0 => self.agreed_kbps.load(Ordering::Relaxed),
            asked => asked,
        };
        let agreed = self.agreed_fps.load(Ordering::Relaxed);
        let size = *self.stream_size.locked();
        rate.filter(|r| crate::picture_state::shows(r, agreed, asked, size))
    }

    /// Whether the preset in use would rather have the present than every
    /// frame: one that gives up the picture's size before its frame rate
    /// (Games, and Balanced on a screen that shows more
    /// than 60 frames a second). What a loss is answered by then
    /// (`pace_protocol::video::Reassembler::set_present_first`).
    pub fn present_first(&self) -> bool {
        let (fps, kbps, screen) = *self.device_ask.locked();
        self.preset_now().ask(fps, kbps, screen).gives_up == pace_protocol::control::GivesUp::Size
    }

    /// Tells the connected host what the preset in use asks, mid-session
    /// (`Control::Preset`), with the link's word beside it when the preset
    /// saves data. The session goes on; while it is reconnecting, the next
    /// `Hello` says it. A host that does not take `Preset` (one of 0.1.0)
    /// hears it as 0.1.0 did, by connecting again at once with the new
    /// `Hello`, when `redial`; otherwise at the next connection.
    pub fn tell_preset(&self, redial: bool) {
        use std::sync::atomic::Ordering;
        let preset = self.preset_now();
        if let Some(sound) = &self.sound {
            sound.set_low_latency(preset.low_latency_audio());
        }
        let (fps, kbps, screen) = *self.device_ask.locked();
        let ask = preset.ask(fps, kbps, screen);
        {
            let mut m = self.metered.locked();
            m.saves_data = ask.saves_data;
            m.tell_host();
        }
        let most = self.fps_most.load(Ordering::Relaxed);
        self.agreed_fps.store(
            if most > 0 {
                ask.max_fps.min(most)
            } else {
                ask.max_fps
            },
            Ordering::Relaxed,
        );
        // No live connection: the next `Hello` says it.
        let Some(tx) = self.to_host.locked().clone().filter(|tx| !tx.is_closed()) else {
            return;
        };
        if !self.takes_preset.load(Ordering::Relaxed) {
            // Kept for the session's wait if it is not waiting yet (the
            // preset was chosen as it connected).
            if redial {
                self.redial.notify_one();
            }
            return;
        }
        let message = Control::Preset {
            max_fps: ask.max_fps,
            bitrate_kbps: ask.bitrate_kbps,
            gives_up: ask.gives_up,
            delay_first: ask.delay_first,
        };
        if let Err(mpsc::error::TrySendError::Full(message)) = tx.try_send(message) {
            // Never dropped: the host would steer to the old preset.
            crate::runtime().spawn(async move {
                let _ = tx.send(message).await;
            });
        }
    }
}

/// The host's monitors and what the app chose to show.
#[derive(Default)]
pub struct MonitorState {
    /// An added screen asked for and not yet answered.
    pub add_asked: Option<pace_protocol::monitor::Join>,
    /// The main screen was asked for; the host has not said whether
    /// someone is at the computer.
    main_waiting: bool,
    /// Someone is: the person is to be asked.
    main_confirm_due: bool,
    /// The computer has no monitor of its own lit, so the screen asked for
    /// would be its only one (`Monitors::only_screen`): the person is to
    /// be asked.
    only_confirm_due: bool,
    /// That was asked about the screen the host is withholding now, so a
    /// list that says so again does not ask again.
    only_asked: bool,
    /// The question last taken was that one.
    confirming_only: bool,
    /// As the host last listed them; `None` before it answered.
    pub list: Option<pace_protocol::monitor::Monitors>,
    /// What the app last chose, asked for again in a reconnect's `Hello`.
    pub wanted: Option<pace_protocol::monitor::Shown>,
    /// What was chosen last and when, until the host's list shows it: Next
    /// Monitor pressed again before then steps on from it.
    pending: Option<(pace_protocol::monitor::Shown, std::time::Instant)>,
    /// This connection's control queue.
    pub to_host: Option<mpsc::Sender<Control>>,
    /// Where the choice is remembered for the connected host.
    pub remember: Option<(crate::monitors::Remembered, Fingerprint)>,
    /// Where a screen of this device's size and the privacy screen are
    /// remembered for the connected host.
    pub screens: Option<(crate::monitors::Screens, Fingerprint)>,
    /// What the app last said of the privacy screen, asked for again in a
    /// reconnect's `Hello`; `None` until it said.
    pub privacy: Option<bool>,
    /// The privacy screen as last asked, until the host's list answers it.
    privacy_asked: crate::monitors::Pending,
    /// How the person said a made screen joins the desktop, likewise.
    pub join: Option<pace_protocol::monitor::Join>,
    /// One Screen, as the app last said it (on, and sized): asked for
    /// again as each connection opens, from what is remembered for the
    /// host until the app says.
    pub one_screen: Option<(bool, bool)>,
    /// One Screen was asked on, and the host has not said what came of it.
    one_asked: bool,
    /// It said it did not go on, and why: the person is to be told, once.
    one_failed: Option<String>,
    /// This session is the device used as a second screen: a made screen
    /// beside the monitors, nothing blanked, nothing remembered.
    pub second_screen: bool,
    /// Whether it has been said where that screen went.
    pub second_said: bool,
    /// What the host said it opened from memory, until an app has said so.
    pub restored: Option<pace_protocol::monitor::Restored>,
}

impl MonitorState {
    /// Shows `show` from now on: told to the host, remembered for it, and
    /// asked for again after a reconnect.
    pub fn choose(&mut self, show: pace_protocol::monitor::Shown) {
        if let Some(tx) = &self.to_host {
            let _ = tx.try_send(Control::ChooseMonitor { show: show.clone() });
        }
        if let Some((remembered, host)) = &self.remember {
            remembered.put(*host, &show);
        }
        if let Some((screens, host)) = &self.screens {
            let fitted = show == pace_protocol::monitor::Shown::Fitted;
            screens.change(*host, |asked| asked.fitted = fitted);
        }
        self.pending = Some((show.clone(), std::time::Instant::now()));
        self.wanted = Some(show);
    }

    /// What Next Monitor goes to: the choice after the one last asked for
    /// while the host has not shown it yet, so every press counts however
    /// quickly they come (the host takes a moment to restart its stream),
    /// else after the one shown. `None` when there is no choice.
    pub fn next(&self) -> Option<pace_protocol::monitor::Shown> {
        /// Longer than a host takes to show a choice; a choice it never
        /// showed (it fell back) is forgotten then.
        const PENDING: std::time::Duration = std::time::Duration::from_secs(3);
        let list = self.list.as_ref().filter(|l| l.choosable())?;
        let from = self
            .pending
            .as_ref()
            .filter(|(_, at)| at.elapsed() < PENDING)
            .map_or(&list.shown, |(show, _)| show);
        list.next_from(from)
    }

    /// Asks for what the picture should show again, while it is black
    /// because that is not there (`Monitors::withheld`): the host makes the
    /// screen once more. Not remembered: it is what was chosen already.
    pub fn try_again(&mut self) {
        let Some(list) = self.list.as_ref().filter(|l| l.withheld.is_some()) else {
            return;
        };
        // The host's answer may put the question again.
        self.only_asked = false;
        if let Some(tx) = &self.to_host {
            let _ = tx.try_send(Control::ChooseMonitor {
                show: list.shown.clone(),
            });
        }
    }

    /// Blanks the host's own monitors from now on, or shows them again:
    /// told to the host, remembered for it, and asked for again after a
    /// reconnect.
    pub fn set_privacy(&mut self, on: bool) {
        if let Some(tx) = &self.to_host {
            let _ = tx.try_send(Control::Privacy { on });
        }
        if let Some((screens, host)) = &self.screens {
            screens.change(*host, |asked| asked.privacy = on);
        }
        self.privacy = Some(on);
        self.privacy_asked.privacy = Some(on);
    }

    /// What came of the privacy screen last asked for, once the host's
    /// list answers it: said once.
    pub fn take_privacy_answer(&mut self, host: &str) -> Option<Vec<String>> {
        let list = self.list.as_ref()?;
        self.privacy_asked.answered(host, list)
    }

    /// One Screen on or off (`sized`: this device's shape too): told to
    /// the host, remembered for it, and asked for again after a reconnect,
    /// since the host puts everything back as a connection ends.
    pub fn set_one_screen(&mut self, on: bool, sized: bool) {
        if let Some(tx) = &self.to_host {
            self.one_asked = on && tx.try_send(Control::OneScreen { on, sized }).is_ok();
        }
        if let Some((screens, host)) = &self.screens {
            screens.change(*host, |asked| {
                asked.one_screen = on;
                asked.one_screen_sized = on && sized;
            });
        }
        self.one_screen = Some((on, sized));
    }

    /// As a connection opens: One Screen as the app said, or as it is
    /// remembered for the host, asked for again; not where the host says
    /// it cannot (its menu says why).
    pub fn ask_one_screen(&mut self) {
        let asked = self
            .screens
            .as_ref()
            .map(|(screens, host)| screens.get(*host))
            .unwrap_or_default();
        let (on, sized) = self
            .one_screen
            .unwrap_or((asked.one_screen, asked.one_screen_sized));
        let cannot = self
            .list
            .as_ref()
            .and_then(|l| l.one_screen.as_ref())
            .is_some_and(|o| !o.can.is_yes());
        if on
            && !cannot
            && let Some(tx) = &self.to_host
        {
            self.one_asked = tx.try_send(Control::OneScreen { on, sized }).is_ok();
        }
    }

    /// The host's word on One Screen, as a list arrives: one asked for that
    /// did not go on is told to the person, once, and forgotten for this
    /// host, so no connection asks for it again by itself.
    fn heard_one_screen(&mut self, list: &pace_protocol::monitor::Monitors) {
        let Some(one) = list.one_screen.as_ref().filter(|_| self.one_asked) else {
            return;
        };
        if one.on {
            self.one_asked = false;
        } else if let Some(why) = &one.failed {
            self.one_asked = false;
            self.one_failed = Some(why.clone());
            let sized = self.one_screen.is_some_and(|(_, sized)| sized);
            self.one_screen = Some((false, sized));
            if let Some((screens, host)) = &self.screens {
                screens.change(*host, |asked| {
                    asked.one_screen = false;
                    asked.one_screen_sized = false;
                });
            }
        }
    }

    /// Joins a made screen to the desktop this way from now on: told to
    /// the host, remembered for it, and asked for again after a reconnect.
    fn set_join(&mut self, how: pace_protocol::monitor::Join) {
        if let Some(tx) = &self.to_host {
            let _ = tx.try_send(Control::Join { how });
        }
        if let Some((screens, host)) = &self.screens {
            screens.change(*host, |asked| asked.join = Some(how));
        }
        self.join = Some(how);
    }

    /// Asks for an added screen joined this way. Making it the main one
    /// asks first whether someone is using the computer; how it joins
    /// goes before the choice, so it never lands the other way first.
    pub fn add_screen(&mut self, how: pace_protocol::monitor::Join) {
        use pace_protocol::monitor::Join;
        let already = self.list.as_ref().and_then(|l| l.join.as_ref()?.now) == Some(Join::Main)
            && self
                .list
                .as_ref()
                .is_some_and(|l| l.shown == pace_protocol::monitor::Shown::Fitted);
        // A computer with no monitor of its own lit has nothing to put a
        // screen beside: the person is told it would be the only one.
        if how == Join::Beside && !already && self.list.as_ref().is_some_and(|l| l.only_screen) {
            self.only_confirm_due = true;
            return;
        }
        if how == Join::Main && !already {
            if let Some(tx) = &self.to_host {
                self.main_waiting = tx.try_send(Control::AskAtComputer).is_ok();
            }
            return;
        }
        self.do_add(how);
    }

    fn do_add(&mut self, how: pace_protocol::monitor::Join) {
        self.set_join(how);
        self.add_asked = Some(how);
        if self
            .list
            .as_ref()
            .is_none_or(|list| list.shown != pace_protocol::monitor::Shown::Fitted)
        {
            self.choose(pace_protocol::monitor::Shown::Fitted);
        }
    }

    /// The host said whether someone is at the computer.
    pub fn at_computer(&mut self, someone: bool) {
        if !std::mem::take(&mut self.main_waiting) {
            return;
        }
        if someone {
            self.main_confirm_due = true;
        } else {
            self.do_add(pace_protocol::monitor::Join::Main);
        }
    }

    /// The host's list of its monitors, as it arrives. A screen it holds
    /// back because it would be the computer's only one is put to the
    /// person, once.
    pub fn listed(&mut self, list: pace_protocol::monitor::Monitors) {
        self.heard_one_screen(&list);
        let held_back = list.only_screen && list.withheld.is_some();
        if held_back && !self.only_asked {
            self.only_confirm_due = true;
        }
        self.only_asked = held_back;
        if self
            .pending
            .as_ref()
            .is_some_and(|(show, _)| *show == list.shown)
        {
            self.pending = None;
        }
        self.list = Some(list);
    }

    /// The question to put to the person, once one is due: `Some(true)`
    /// for the screen that would be the computer's only one, `Some(false)`
    /// for the main screen of a computer someone is using.
    pub fn take_main_confirm(&mut self) -> Option<bool> {
        if std::mem::take(&mut self.only_confirm_due) {
            self.confirming_only = true;
            return Some(true);
        }
        std::mem::take(&mut self.main_confirm_due).then(|| {
            self.confirming_only = false;
            false
        })
    }

    /// The person said yes: the screen is asked for as the main one.
    pub fn confirm_main(&mut self) {
        use pace_protocol::monitor::{Join, Shown};
        let held_back = self
            .list
            .as_ref()
            .is_some_and(|l| l.withheld.is_some() && l.shown == Shown::Fitted);
        if std::mem::take(&mut self.confirming_only) && held_back {
            // The screen chosen already, which the host held back: asked
            // for again, as the main one this time.
            self.set_join(Join::Main);
            self.try_again();
            self.only_asked = true;
            return;
        }
        self.do_add(Join::Main);
    }

    /// What came of a change asked of the computer's screens, once it is
    /// known: One Screen that did not go on, or the added screen last
    /// asked for.
    pub fn take_screen_answer(&mut self, host: &str, os: &str) -> Option<Vec<String>> {
        if let Some(why) = self.one_failed.take() {
            return Some(crate::monitors::one_screen_failed(host, &why));
        }
        let how = self.add_asked?;
        let lines = crate::monitors::add_answered(how, host, os, self.list.as_ref()?)?;
        self.add_asked = None;
        Some(lines)
    }

    /// What to say of how this session opened, once.
    pub fn take_restored(&mut self, host: &str) -> Option<crate::monitors::RestoredWords> {
        let list = self.list.as_ref()?;
        if self.second_screen {
            // Held back until the person agrees to an only screen: the
            // question says why, and where it went is said once it is up.
            if self.second_said || (list.only_screen && list.withheld.is_some()) {
                return None;
            }
            self.second_said = true;
            return Some(crate::monitors::second_screen_words(host, list));
        }
        let restored = self.restored.take()?;
        crate::monitors::restored_words(host, &restored, list)
    }
}

/// The viewer's screen size, for `Hello` and for `Display` mid-session.
#[derive(Default)]
pub struct DisplayState {
    /// The latest size from `Session::set_display`; `None` until the app
    /// calls it, when the connect options' size stands.
    pub latest: Option<[u32; 2]>,
    /// The latest display scale, in percent, from
    /// `Session::set_display_scale`; `None` until the app calls it, when
    /// the connect options' scale stands.
    pub scale: Option<u32>,
    /// The size and scale this connection's host was last told.
    pub told: Option<([u32; 2], u32)>,
    /// The window or tab the picture is drawn in, in physical pixels, from
    /// `Session::set_view`, and since when it has been that size.
    pub view: Option<[u32; 2]>,
    pub view_since: Option<std::time::Instant>,
    /// The view this connection's host was last told (`Hello::view`, or
    /// `Control::View` since).
    pub view_told: Option<[u32; 2]>,
    /// This connection's host takes `Control::View` (`Welcome::takes`). A
    /// host of 0.1.0 does not: it hears the view only in the next
    /// connection's `Hello`, and ignores it there.
    pub takes_view: bool,
    /// This connection's control queue.
    pub to_host: Option<mpsc::Sender<Control>>,
}

/// How long a window or tab holds a size before the host is told of it:
/// a drag at the window's corner passes through many, and each the host
/// heard of would cost it a new encoder.
pub const VIEW_SETTLES: std::time::Duration = std::time::Duration::from_millis(500);

impl DisplayState {
    /// Tells the host the window or tab's size, once it has held still
    /// for `VIEW_SETTLES` and differs from what the host heard. Called
    /// about twice a second.
    pub fn tell_view(&mut self) {
        let (Some(tx), Some(view), Some(since)) = (&self.to_host, self.view, self.view_since)
        else {
            return;
        };
        if !self.takes_view || self.view_told == Some(view) || since.elapsed() < VIEW_SETTLES {
            return;
        }
        let [width, height] = view;
        if tx.try_send(Control::View { width, height }).is_ok() {
            tracing::debug!("the picture is drawn in {width}x{height} now; telling the host");
            self.view_told = Some(view);
        }
    }

    /// Tells the host the latest size and scale, if it is connected and
    /// has not heard them.
    pub fn tell_host(&mut self) {
        let (Some(tx), Some((was, was_scale))) = (&self.to_host, self.told) else {
            return;
        };
        let now = (self.latest.unwrap_or(was), self.scale.unwrap_or(was_scale));
        if now == (was, was_scale) {
            return;
        }
        let ([width, height], scale) = now;
        let said = Control::Display {
            width,
            height,
            scale,
        };
        if tx.try_send(said).is_ok() {
            self.told = Some(now);
        }
    }
}

/// What goes to the frame thread: a new stream starts (after every
/// connect), or one of its frames with when its last packet arrived.
pub enum Delivery {
    /// A stream begins: its format, its size as the host last said, and
    /// where its connection reads which frame the decoder took last.
    Stream(Codec, Chroma, (u32, u32), Decoded),
    Frame(Frame, u64),
    /// What the stream is about to change to, for a decoder opened ahead.
    Upcoming(pace_protocol::control::Upcoming),
}

/// Frames waiting for the frame thread at most. Past this the decoder is
/// that far behind (a quarter of a second at 60 frames a second, while a
/// decoder opens or a keyframe decodes slowly), and the next frame is not
/// handed over: the host is asked for one that skips it, so the network
/// is never held up by the decoder.
pub const FRAMES_WAITING: usize = 16;

/// The newest frame a connection's decoder took, as its frame thread last
/// set it: `1 << 48 | stream << 32 | frame`, 0 before the first. The host
/// may refer back to it (protocol section 7.5), so it is said only once
/// the decoder has the frame.
#[derive(Clone, Default)]
pub struct Decoded(Arc<AtomicU64>);

impl Decoded {
    /// The decoder took this frame.
    pub fn took(&self, stream: u16, frame: u32) {
        self.0.store(
            1 << 48 | (stream as u64) << 32 | frame as u64,
            Ordering::Relaxed,
        );
    }

    /// Whether `other` is this connection's.
    pub(super) fn same(&self, other: &Decoded) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// The newest frame the decoder took, if any.
    pub(super) fn newest(&self) -> Option<(u16, u32)> {
        let d = self.0.load(Ordering::Relaxed);
        (d >> 48 == 1).then_some(((d >> 32) as u16, d as u32))
    }
}

/// What the decoder's side asks of the network task.
pub enum Ask {
    /// The decoder side is ready for the change of this number
    /// (`Delivery::Upcoming`): the host is told.
    Ready(u32),
    /// A frame failed to decode: ask the host for a keyframe.
    Keyframe,
    /// The decoder was too far behind, and the frame thread dropped the
    /// frames from this one on (`crate::keeping_up`): ask for a frame that
    /// skips them, as for a loss. Of the connection whose decoder `Decoded`
    /// follows; a later connection ignores it.
    SkipFrom(pace_protocol::video::FrameMeta, Decoded),
}

/// Queues that outlive a connection: a reconnect keeps using them.
pub struct Channels {
    pub frames: mpsc::Sender<Delivery>,
    pub input: mpsc::UnboundedReceiver<InputEvent>,
    /// What the decoder's side asks of the network task.
    pub asks: mpsc::UnboundedReceiver<Ask>,
    /// Clipboard and files, for the sharing job of each connection.
    pub share: mpsc::UnboundedReceiver<crate::share::ShareCmd>,
}
