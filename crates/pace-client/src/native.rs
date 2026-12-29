//! Sessions for a desktop: the app and its viewer, which call this crate
//! from Rust and decode with FFmpeg. The session is the same one the phone
//! runs (`crate::net`); what differs is what only a desktop has: 4:4:4, a
//! clipboard that follows what is copied, a window that can lose the
//! keyboard focus, the monitor remembered per computer, and the wire's own
//! input events.
//!
//! A desktop also walks the same flows as a phone (`crate::flow`), over
//! the places the `pace` command keeps this device's keys and fleet: it
//! gives a [`Desk`] and gets a [`Device`] ([`device`]).
//!
//! Nothing here is exported through UniFFI.

use crate::{
    ClientError, ConnectOptions, Device, Lookup, Seat, Session, SessionListener, Start,
    UpcomingReady, monitors::Remembered, share,
};
use pace_network::lock::Locked;
use pace_network::{Identity, fleet::FleetDir};
use pace_protocol::{
    control::{Chroma, Codec, NoPicture, RateState, Upcoming},
    input::InputEvent,
    monitor::{Monitors, Shown},
    share::Clip,
    video::Frame,
};
use std::sync::{Arc, atomic::Ordering};

/// What a desktop app gives a [`Device`] in place of a phone's own folder,
/// resolver and Keychain: the places and the Tailscale the `pace` command
/// uses, so the app, the command and this computer's host share one fleet.
pub trait Desk: Send + Sync + 'static {
    /// Where this machine keeps its keys and its fleet.
    fn paths(&self) -> pace_cli::Paths;
    /// How a computer's name becomes an address.
    fn resolver(&self) -> pace_cli::Resolver;
    /// Tailscale on this computer, as last asked: this device there, or
    /// why it is not, as a sentence without its full stop ("Tailscale is
    /// turned off"). `None` while the first answer is awaited.
    fn tailnet(&self) -> Option<Result<Tailnet, String>>;
    /// Where this device waits to join and offers the fleet's key, when
    /// that is not its tailnet address (a stand-in fleet on one machine).
    fn join_listen(&self) -> Option<std::net::SocketAddr> {
        None
    }
    /// This computer as one the fleet opens.
    fn host(&self) -> Arc<dyn Host>;
    /// `text` as this app shows what a program printed: a stand-in
    /// fleet's example names in place of the real machine's.
    fn shown(&self, text: &str) -> String {
        text.to_owned()
    }
    /// The person's own devices on this computer's tailnet, by name, this
    /// one left out: where Use Recovery Code looks for the fleet's
    /// computers. A stand-in fleet's app gives its stand-in tailnet's.
    fn tailnet_peers(&self) -> std::pin::Pin<Box<dyn Future<Output = Vec<String>> + Send>> {
        Box::pin(pace_cli::recovery::own_tailnet_peers())
    }
}

/// This device on its tailnet.
#[derive(Debug, Clone)]
pub struct Tailnet {
    /// Its name there, without the tailnet's: `studio`.
    pub name: String,
    /// Its address there, when it has one.
    pub ip: Option<std::net::IpAddr>,
    /// When its key expires, as Unix seconds; `None` when key expiry is
    /// off.
    pub key_expires: Option<u64>,
}

/// One of `pace-host doctor`'s checks.
#[derive(Debug, Clone)]
pub struct HostCheck {
    /// What is checked, in a few words.
    pub name: String,
    /// What it is needed for.
    pub purpose: String,
    /// It is in place.
    pub ok: bool,
    /// Sharing does not work without it.
    pub required: bool,
    /// What was found.
    pub detail: String,
    /// What a person can do about it, when it is not in place.
    pub fix: Option<String>,
    /// The one thing that puts it in place, when the app can do it:
    /// `get-openh264`, `add-screens` or `remove-screens`.
    pub action: Option<String>,
    /// With an action, the other ways, or what to read before taking it.
    pub alternatives: Option<String>,
    /// A downloaded copy of Cisco's OpenH264 is here, and can be removed.
    pub removable: bool,
}

/// How this copy stands with the desktop's launcher (Linux, a copy no
/// package installed), when something there needs fixing.
#[derive(Debug, Clone)]
pub struct LauncherFacts {
    /// Where this copy is.
    pub here: String,
    /// It is an AppImage ("this file"), not a folder of programs.
    pub appimage: bool,
    /// What the launcher's entry starts, and whether that is still there;
    /// `None` when there is no entry.
    pub entry: Option<(String, bool)>,
    /// The service that shares this computer starts a file that is gone.
    pub service_lost: Option<String>,
}

/// What is known of this computer's host now.
#[derive(Debug, Clone, Default)]
pub struct HostFacts {
    /// The doctor's checks; `None` while they are asked for, an error when
    /// they could not be.
    pub checks: Option<Result<Vec<HostCheck>, String>>,
    /// The process of a host running from this device's folders.
    pub running: Option<u32>,
    /// A stand-in fleet, where no service is ever installed and the host
    /// runs as the app's child: whether it runs now.
    pub demo: Option<bool>,
    /// How this copy stands with the desktop's launcher, when something
    /// there needs fixing.
    pub launcher: Option<LauncherFacts>,
    /// What macOS calls the host in its prompts and in System Settings:
    /// the app for the programs in its bundle, `pace-host` for a build
    /// from source. Empty elsewhere.
    pub listed_as: String,
    /// The host's settings for the ways in beside the tailnet: also on
    /// the local network, and open to the internet. `None` until read.
    pub local_network: Option<bool>,
    /// Whether it listens on every address, for a port forwarded from a
    /// router. `None` until read.
    pub open_to_internet: Option<bool>,
    /// Whether the devices that open it may play games on it with their
    /// game controllers (and touch controllers). `None` until read.
    pub gamepads: Option<bool>,
    /// Whether an AI agent's outline and pointer show on its screen (its
    /// `agent-marks` setting); `None` until it says.
    pub agent_marks: Option<bool>,
    /// The UDP port its screen is served on.
    pub port: Option<u16>,
    /// Each way the running host listens now, as "Tailscale at
    /// 100.64.0.1:47600"; empty when none runs.
    pub reached: Vec<String>,
    /// The permissions the host measured itself (`pace-host doctor
    /// --permissions`); `None` until it has said.
    pub permissions: Option<Vec<crate::permissions::Measured>>,
}

/// A change to how this computer is shared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostChange {
    /// Start sharing: now, and at each sign-in.
    Start,
    /// Stop sharing: now, and at each sign-in.
    Stop,
    /// Keep Sharing at the Sign-In and Lock Screen, on or off: the service that starts
    /// with the computer.
    AtSignIn(bool),
    /// Download Cisco's OpenH264 from Cisco.
    GetOpenH264,
    /// Remove the copy of it that was downloaded.
    RemoveOpenH264,
    /// Windows: install Pace Remote's display driver, or remove it.
    DisplayDriver(bool),
    /// Put this copy in the launcher (or point its entry here), or take
    /// it out.
    Launcher(bool),
    /// Also listen on the local network, or stop.
    LocalNetwork(bool),
    /// With no tailnet in use, turn Local Network on, unless its person
    /// already chose: a computer that shares needs some way in.
    LocalNetworkIfNoTailnet,
    /// Listen on every address, for a port forwarded from a router, or
    /// stop.
    OpenToInternet(bool),
    /// Linux Wayland: prompt the desktop's screen-sharing consent dialog now
    /// (`pace-host consent`) so unattended connections work.
    AskConsent,
    /// macOS: clear Pace Remote's own entries in Screen Recording and
    /// Accessibility, forget that this build asked, and restart sharing,
    /// so macOS asks afresh (`pace doctor reset-permissions`).
    ResetPermissions,
    /// Let the devices that open it play with their game controllers, or
    /// stop.
    GameControllers(bool),
    /// Show an AI agent's outline and pointer on this computer's screen,
    /// or not (its chip with Stop shows either way).
    AgentMarks(bool),
}

/// How a [`HostChange`] went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostChanged {
    /// Sharing started.
    Started,
    /// Windows' prompt for the service was refused, so the task that
    /// starts at sign-in shares in its place.
    StartedAtSignInOnly,
    /// A stand-in fleet's host, the app's child.
    StartedDemo,
    /// Sharing stopped.
    Stopped,
    /// The system service was removed, and the key is the person's again.
    StoppedSystemService,
    /// Sharing at the Sign-In Screen is on, or off.
    AtSignIn(bool),
    /// Cisco's OpenH264 was downloaded.
    GotOpenH264,
    /// The downloaded copy of OpenH264 was removed.
    RemovedOpenH264,
    /// Windows: the display driver was installed, or removed.
    DisplayDriver(bool),
    /// What the launcher step did, a line each.
    Launcher(Vec<String>),
    /// Local Network is on, or off.
    LocalNetwork(bool),
    /// No tailnet is in use, so Local Network was turned on.
    LocalNetworkForNoTailnet,
    /// Nothing needed changing.
    WaysKept,
    /// Open to the Internet is on, or off.
    OpenToInternet(bool),
    /// Game Controllers is on, or off.
    GameControllers(bool),
    /// Show What Agents Do is on, or off.
    AgentMarks(bool),
    /// Linux Wayland screen-sharing consent was saved.
    AskedConsent,
    /// macOS forgot Pace Remote's permissions, and sharing restarted.
    ResetPermissions,
}

/// Why a [`HostChange`] did not happen.
#[derive(Debug, Clone)]
pub enum HostFailed {
    /// Nobody approved the system's prompt for an administrator.
    NotApproved,
    /// The prompt could not be opened: why, and the command that does the
    /// same in a terminal.
    NoPrompt {
        /// Why the prompt could not be opened.
        why: String,
        /// The command that does the same in a terminal.
        command: String,
    },
    /// The host program is not beside the app: what starting it said.
    NoProgram(String),
    /// What the program or the system said.
    Said(String),
}

/// One line of this computer's own audit log.
#[derive(Debug, Clone)]
pub struct OwnLogEntry {
    /// When, in UTC, as the log wrote it.
    pub time: String,
    /// The device that did it, by its name in the roster.
    pub device: String,
    /// The address it came from.
    pub node: String,
    /// What it did, as the log names it.
    pub action: String,
    /// What was asked, without contents.
    pub summary: String,
    /// How it ended.
    pub result: String,
}

/// What reading this computer's own audit log produced.
#[derive(Debug, Clone)]
pub enum OwnLog {
    /// The log file was read and cryptographically checked.
    Read {
        entries: Vec<OwnLogEntry>,
        /// Verified hash-chain or signature failures only — never process or
        /// permission errors.
        tampered: Vec<String>,
    },
    /// This computer shares through a system service whose root-owned log
    /// file cannot be read directly by the desktop user; read it from the
    /// running service instead.
    HeldByService,
}

/// This computer as one the fleet opens: what its host program says and
/// does. The app runs `pace-host` and the system's service manager; the
/// flows say what it means (`crate::flows::share`).
pub trait Host: Send + Sync + 'static {
    /// What is known now. Cheap: the app keeps it current while This
    /// Computer shows.
    fn facts(&self) -> HostFacts;
    /// Ask all of it again (clears cached checks so a spinner shows).
    fn check_again(&self);
    /// Re-run host checks in the background without clearing the current
    /// checklist (used by periodic permission auto-rechecks).
    fn recheck_quietly(&self) {
        self.check_again();
    }
    /// Measure the host's permissions again, in the background, without
    /// running every other check.
    fn recheck_permissions(&self) {}
    /// Measure the host's permissions now, and keep the answer as
    /// [`HostFacts::permissions`]. Blocks; `None` when the host couldn't
    /// say.
    fn measure_permissions(&self) -> Option<Vec<crate::permissions::Measured>> {
        self.facts().permissions
    }
    /// Where this computer's host is reached: `studio:47600`. Blocks.
    fn address(&self) -> String;
    /// Makes one change. Blocks; may ask for an administrator.
    fn change(&self, change: HostChange) -> Result<HostChanged, HostFailed>;
    /// This computer's own audit log, newest first, distinguishing verified
    /// tampering from operational errors or a system-service-owned log. Blocks.
    fn own_log(&self) -> Result<OwnLog, String>;
}

/// This device on a desktop, for the flows: `desk` says where its keys
/// and fleet are and how it reaches the others.
pub fn device(desk: Arc<dyn Desk>) -> Result<Arc<Device>, ClientError> {
    Device::at_desk(desk)
}

/// Where a session's video goes: the app's decoder. Called in order, on
/// one thread of this library's that does nothing else.
pub trait FrameSink: Send + 'static {
    /// A connection begins, sending this, at about this size (the host
    /// may change it later). Comes before its frames, again after every
    /// reconnect.
    fn stream(&mut self, codec: Codec, chroma: Chroma, size: (u32, u32));
    /// One whole frame, as the host's encoder made it (Annex B), and when
    /// its last packet arrived on this device's clock.
    fn frame(&mut self, frame: Frame, received_us: u64) -> Taken;
    /// The stream changes to this soon, at a keyframe. A decoder that would
    /// have to start afresh for it is opened now, on another thread, on
    /// `upcoming.start` (never shown), while this one goes on; `ready` is
    /// said once it has. The stream that then comes is the one it was
    /// opened for when its keyframe carries the same parameter sets
    /// (`parameter_sets`).
    fn upcoming(&mut self, upcoming: Upcoming, ready: UpcomingReady) {
        let _ = upcoming;
        ready.say();
    }
}

/// What became of a frame handed to a [`FrameSink`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Taken {
    /// The decoder took it: the host may make later frames refer back to
    /// it (protocol section 7.5). A frame skipped while the decoder waits
    /// for a keyframe, or one it refused, was not.
    pub decoded: bool,
    /// Its picture came out of the decoder before `frame` returned: a
    /// decoder that works as it is called. One that works on a thread of
    /// its own says when through `Session::frame_shown` instead, which is
    /// how the session knows whether the decoder keeps up
    /// (`crate::keeping_up`).
    pub pictured: bool,
    /// The host should be asked for a keyframe: the frame did not decode.
    pub want_key: bool,
}

/// What a desktop session is started with, beside [`ConnectOptions`]
/// (whose `codecs` it replaces).
pub struct Native {
    /// This device's key.
    pub identity: Arc<Identity>,
    /// This device's fleet, shared with its host and the `pace` command.
    pub fleet: FleetDir,
    /// Codecs the decoder handles, best first, and those it also handles
    /// in 4:4:4.
    pub codecs: Vec<Codec>,
    /// Of `codecs`, those the decoder also handles in 4:4:4.
    pub codecs_444: Vec<Codec>,
    /// Of `codecs`, those decoded in hardware.
    pub codecs_hw: Vec<Codec>,
    /// Whether HEVC from a host that scales its picture shows on this
    /// decoder.
    pub scaled_hevc: bool,
    /// Whether this decoder takes an H.264 recovery frame
    /// (`Hello::h264_recovery`).
    pub h264_recovery: bool,
    /// The H.264 decoder shows only Constrained Baseline at once
    /// (`Hello::h264_baseline`).
    pub h264_baseline: bool,
    /// Whether to offer the host this computer's game controllers.
    pub gamepads: bool,
    /// Where the monitor chosen for each computer is remembered.
    pub remembered: Option<Remembered>,
    /// What to show and whether to blank the computer's own monitors for
    /// this session, whatever is remembered; `None` for what is.
    pub show: Option<Shown>,
    /// Whether to blank the computer's own monitors this session; `None`
    /// for what is remembered.
    pub privacy: Option<bool>,
    /// Connect even if the address is neither on a tailnet nor this
    /// machine.
    pub any_address: bool,
    /// Testing only: the percentage of packets to throw away as they
    /// arrive, and the average length of a run of them.
    pub loss: (f32, f32),
    /// The session is a guest's, at a computer outside this device's
    /// fleet: an invite's link and the name this device gives itself
    /// (`Effect::OpenGuest`). `address` is then not used, and no fleet is
    /// needed.
    pub guest: Option<(String, String)>,
    /// What waking a computer of the fleet takes here, for Wake on the
    /// session's panel and banner; `None` where this device can't.
    pub waker: Option<Waker>,
    /// The session is an AI agent's, by the name it gives
    /// (`Hello::agent`); `None` for a person's.
    pub agent: Option<String>,
}

/// What waking a computer takes on a desktop: this device's places, and
/// how a computer's name becomes an address.
#[derive(Clone)]
pub struct Waker {
    pub paths: pace_cli::Paths,
    pub resolver: pace_cli::Resolver,
}

impl Waker {
    /// The places under `data_dir` (or this user's own), names looked up
    /// as the `pace` command does.
    pub fn at(data_dir: Option<std::path::PathBuf>) -> Option<Self> {
        let paths = pace_cli::Paths::new(data_dir).ok()?;
        Some(Self {
            resolver: pace_cli::fleet_resolver(&paths),
            paths,
        })
    }
}

struct DeskSeat {
    identity: Arc<Identity>,
    fleet: FleetDir,
    waker: Option<Waker>,
}

impl Seat for DeskSeat {
    fn identity(&self) -> Arc<Identity> {
        self.identity.clone()
    }

    fn fleet(&self) -> FleetDir {
        self.fleet.clone()
    }

    fn waker(&self) -> Option<Waker> {
        self.waker.clone()
    }

    fn pictures(&self) -> Option<Arc<crate::pictures::Keeper>> {
        let paths = &self.waker.as_ref()?.paths;
        // The fleet this session trusts, not another folder's.
        (paths.fleet.path() == self.fleet.path()).then(|| crate::pictures::Keeper::of(paths))
    }
}

/// Starts a session with the computer at `address` (a tailnet name or
/// address, with an optional port), called `name` in messages. Returns at
/// once; what happens reaches `listener`, and the video `sink`. A session
/// that worked and then dropped reconnects by itself.
pub fn connect(
    name: String,
    address: String,
    options: ConnectOptions,
    native: Native,
    listener: Arc<dyn SessionListener>,
    sink: Box<dyn FrameSink>,
) -> Arc<Session> {
    crate::start(
        Arc::new(DeskSeat {
            identity: native.identity,
            fleet: native.fleet,
            waker: native.waker,
        }),
        Start {
            name,
            address,
            options,
            codecs: native.codecs,
            codecs_444: native.codecs_444,
            codecs_hw: native.codecs_hw,
            scaled_hevc: native.scaled_hevc,
            h264_recovery: native.h264_recovery,
            h264_baseline: native.h264_baseline,
            gamepads: native.gamepads,
            // A desktop has its keyboard out already.
            focus_hints: false,
            screens: native.remembered.as_ref().map(Remembered::screens),
            remembered: native.remembered,
            show: native.show,
            privacy: native.privacy,
            loss: native.loss,
            lookup: Lookup::Tailnet,
            any_address: native.any_address,
            landscape: false,
            guest: native
                .guest
                .map(|(link, name)| crate::guest::ticket(&link, &name)),
            agent: native.agent,
        },
        listener,
        sink,
    )
}

/// Whether the computer at `address` answers and would let this device
/// in, as the apps' lamps ask (`Device::check_hosts`): a roster exchange
/// of at most five seconds, never a session. `Ready` names the devices
/// that have its screen open, as it said. Blocks.
pub fn answers(paths: &pace_cli::Paths, address: &str) -> crate::Reach {
    let identity = match paths.viewer() {
        Ok(identity) => Arc::new(identity),
        Err(e) => {
            return crate::Reach::Refused {
                why: format!("Couldn't read this device's key: {e:#}"),
            };
        }
    };
    let exchange = crate::fleet::exchange_checked(
        paths.fleet.clone(),
        identity,
        address.to_owned(),
        String::new(),
    );
    // The timer is the runtime's: made inside it.
    let answered = crate::runtime().block_on(async move {
        tokio::time::timeout(std::time::Duration::from_secs(5), exchange).await
    });
    match answered {
        Ok(Ok(exchanged)) => {
            let shown = |names: &[String]| {
                names
                    .iter()
                    .take(pace_protocol::control::MAX_VIEWERS)
                    .map(|n| pace_protocol::text::shown_within(n, 64).into_owned())
                    .filter(|n| !n.is_empty())
                    .collect()
            };
            let services = exchanged.services.as_ref();
            crate::Reach::Ready {
                open_on: services.map(|s| shown(&s.viewers)).unwrap_or_default(),
                guests: services.map(|s| shown(&s.guests)).unwrap_or_default(),
            }
        }
        Ok(Err(e)) if e.refused => crate::Reach::Refused { why: e.why },
        _ => crate::Reach::Offline,
    }
}

/// What the host last said about its own work.
#[derive(Debug, Clone, Default)]
pub struct HostSaid {
    /// What it sent over the last second, in kilobits.
    pub sent_kbps: u32,
    /// Frames it sent a second.
    pub fps: f32,
    /// Its time to capture a frame, in milliseconds.
    pub capture_ms: f32,
    /// Its time to encode a frame, in milliseconds.
    pub encode_ms: f32,
    /// Its time to send a frame, in milliseconds.
    pub send_ms: f32,
    /// Its rate controller, from hosts that have one.
    pub rate: Option<RateState>,
    /// What is producing nothing, while it sends no picture.
    pub no_picture: Option<NoPicture>,
    /// Another device viewing the same computer whose slower link holds
    /// the picture down for everyone, when the host named one.
    pub held_by: Option<String>,
    /// Why the picture is not in the codec this device asked for, when
    /// the host said.
    pub codec_note: Option<String>,
}

/// What loss recovery has done so far in this session.
#[derive(Debug, Clone, Copy, Default)]
pub struct Recovery {
    /// Frames completed by rebuilding lost packets from parity.
    pub frames_rebuilt: u64,
    /// Packets that arrived after being asked for again.
    pub packets_resent: u64,
    /// Requests made for packets to be sent again.
    pub resend_requests: u64,
    /// Frames that could not be recovered in time.
    pub frames_given_up: u64,
    /// Times decoding went on from a recovery frame, with the pictures
    /// this device had, instead of waiting for a keyframe.
    pub recovered: u64,
    /// Keyframes this device asked for.
    pub keyframe_requests: u64,
}

impl Session {
    /// An input event as the wire has it.
    pub fn input(&self, event: InputEvent) {
        self.send(event);
    }

    /// The person is at the keyboard or the mouse while the session waits
    /// to reconnect: try now (no sooner than a second after the last
    /// attempt began). Nothing reaches the host.
    pub fn nudge(&self) {
        self.send(InputEvent::PointerRel { dx: 0, dy: 0 });
    }

    /// Mono samples at 48 kHz from this device's microphone, as the
    /// desktop viewer records them.
    pub fn microphone_samples(&self, samples: &[f32]) {
        self.shared.mic.feed(samples);
    }

    /// Fills `buf` with the host's sound for the audio device: interleaved
    /// stereo at 48 kHz, with `ahead_us` microseconds of sound already queued
    /// ahead of it, to play as it is (the buffer follows the host's clock
    /// itself). Called on the audio thread: it allocates nothing. Silence
    /// when the session has no sound.
    pub fn audio_fill(&self, buf: &mut [f32], ahead_us: u64) {
        match &self.shared.sound {
            Some(sound) => sound.render(
                buf,
                ahead_us,
                self.shared.clock_offset_us.load(Ordering::Relaxed),
            ),
            None => buf.fill(0.0),
        }
    }

    /// One line on how sound went, for the log.
    pub fn audio_summary(&self) -> Option<String> {
        self.shared.sound.as_ref().map(|s| s.summary())
    }

    /// This machine's clipboard changed: offers it to the host, which
    /// fetches it when something there pastes. An empty clip with
    /// `withheld` set says a copy was too large to go. Nothing goes while
    /// the clipboard switch is off or the host does not share its own.
    pub fn offer_clipboard(&self, clip: Clip) {
        let _ = self.share.send(share::ShareCmd::Offer(clip));
    }

    /// How long nothing has arrived from the host, in milliseconds: 0
    /// before it answered (`quiet_banner` says when that is to be shown).
    pub fn silent_ms(&self) -> u64 {
        crate::reconnecting::silent_for(&self.shared).as_millis() as u64
    }

    /// The host's clock less this device's, in microseconds.
    pub fn clock_offset_us(&self) -> i64 {
        self.shared.clock_offset_us.load(Ordering::Relaxed)
    }

    /// The round trip to the host, in microseconds.
    pub fn rtt_us(&self) -> u64 {
        self.shared.rtt_us.load(Ordering::Relaxed)
    }

    /// What the host last said about its own work.
    pub fn host_said(&self) -> HostSaid {
        let host = *self.shared.host.locked();
        HostSaid {
            sent_kbps: host.bitrate_kbps,
            fps: host.fps,
            capture_ms: host.capture_ms,
            encode_ms: host.encode_ms,
            send_ms: host.send_ms,
            rate: host.rate,
            no_picture: self.shared.no_picture.locked().clone(),
            held_by: self.shared.held_by.locked().clone(),
            codec_note: self.shared.codec_note.locked().clone(),
        }
    }

    /// What loss recovery has done so far.
    pub fn recovery(&self) -> Recovery {
        let s = &self.shared;
        Recovery {
            frames_rebuilt: s.frames_rebuilt.load(Ordering::Relaxed),
            packets_resent: s.packets_resent.load(Ordering::Relaxed),
            resend_requests: s.resend_requests.load(Ordering::Relaxed),
            frames_given_up: s.frames_given_up.load(Ordering::Relaxed),
            recovered: s.recovered.load(Ordering::Relaxed),
            keyframe_requests: s.keyframe_requests.load(Ordering::Relaxed),
        }
    }

    /// The host's monitors as it last listed them; `None` before it
    /// answered.
    pub fn monitor_list(&self) -> Option<Monitors> {
        self.shared.monitors.locked().list.clone()
    }

    /// Shows this from now on: told to the host, remembered for it, and
    /// asked for again after a reconnect.
    pub fn choose_monitor(&self, show: Shown) {
        self.shared.monitors.locked().choose(show);
    }

    /// What Next Monitor goes to: the choice after the one last asked for
    /// while the host has not shown it yet, so every press counts, else
    /// after the one shown. `None` when there is no choice.
    pub fn next_monitor_choice(&self) -> Option<Shown> {
        self.shared.monitors.locked().next()
    }

    /// What to say of how this session opened from what the computer
    /// remembers, once.
    pub fn restored_words(&self, host: &str) -> Option<crate::monitors::RestoredWords> {
        self.shared.monitors.locked().take_restored(host)
    }

    /// The fleet's name for the host, once an exchange said it: what to
    /// call it even when it turned this device away.
    pub fn fleet_member(&self) -> Option<String> {
        self.shared.member.locked().clone()
    }

    /// The host's operating system (`linux`, `windows`, `macos`), or empty
    /// before it answered and from hosts that do not say.
    pub fn host_os(&self) -> String {
        self.shared.host_os.locked().clone()
    }

    /// Whether the app has let go of the session (`close`).
    pub fn closed(&self) -> bool {
        self.input.locked().is_none()
    }
}
