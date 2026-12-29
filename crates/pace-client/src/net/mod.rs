//! The session's network side: one connection, from connecting to its end.
//! Connect, run the fleet exchange, say hello, then hand reassembled
//! frames to the app and carry input and control the other way.
//!
//! Every client runs on this: the phone and tablet apps through UniFFI,
//! and the desktop app and its viewer through `crate::native`. The
//! reconnect loop around it is in `lib.rs`.

use crate::{CursorImage, EndKind, FocusHint, FocusRect, SessionListener};
use anyhow::Context;
use pace_network::lock::Locked;
use pace_network::{
    Fingerprint, Identity, NetError, ServerTrust,
    exchange::{self, HostStanding},
    fleet::FleetDir,
    quinn, recv_control, send_control,
};
use pace_protocol::{
    VERSION,
    control::{Chroma, Codec, Control, Format, Purpose, SteadyCursor},
    input::InputSplitter,
    now_micros,
    video::{Assembled, Reassembler, Timing},
};
use std::{
    net::SocketAddr,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
use tokio::sync::mpsc::{self, error::TrySendError};

mod ending;
mod shared;

pub use ending::{Ending, Step, explain_error, guest_unreachable};
pub(crate) use ending::{note_turned_away, other_build, said_bye, turned_away};
pub use shared::{Ask, Channels, Decoded, Delivery, FRAMES_WAITING, Here, HostStats, Shared};

pub struct Options {
    /// The host as the user named it, for messages.
    pub target: String,
    pub addr: SocketAddr,
    /// The way `addr` leads there, which the words name when nothing
    /// answers.
    pub way: pace_network::reach::Way,
    /// The fleet knows how to wake it: Wake is offered when nothing
    /// answers.
    pub wakeable: bool,
    /// Why it can't be woken from here though it says it can be (a phone
    /// in a fleet of one computer): said where nothing answers.
    pub no_sender: Option<String>,
    pub trust: ServerTrust,
    /// `trust` is the key the roster lists for this computer, rather than
    /// one this session was shown earlier.
    pub roster_pin: bool,
    /// This device's own key.
    pub own: Fingerprint,
    /// This device's fleet directory. The fleet exchange runs first on
    /// every connection: the host expects it.
    pub fleet: FleetDir,
    pub name: String,
    /// Codecs the app's decoder handles, best first, and those it also
    /// handles in 4:4:4.
    pub codecs: Vec<Codec>,
    pub codecs_444: Vec<Codec>,
    /// Of `codecs`, those it decodes in hardware.
    pub codecs_hw: Vec<Codec>,
    /// The one codec the person asked for (`Hello::codec_asked`).
    pub codec_asked: Option<Codec>,
    /// The preset for a computer none was chosen for.
    pub picture: Option<crate::preset::PicturePreset>,
    /// Whether HEVC from a host that scales its picture shows on this
    /// decoder (`Hello::scaled_hevc`).
    pub scaled_hevc: bool,
    /// Whether this decoder takes an H.264 recovery frame
    /// (`Hello::h264_recovery`).
    pub h264_recovery: bool,
    /// The H.264 decoder shows only Constrained Baseline at once
    /// (`Hello::h264_baseline`).
    pub h264_baseline: bool,
    /// Whether to offer the host this device's game controllers.
    pub gamepads: bool,
    /// Whether to ask the host where text fields have focus
    /// (`Hello::focus_hints`).
    pub focus_hints: bool,
    /// The session is an AI agent's, by the name it gives
    /// (`Hello::agent`).
    pub agent: Option<String>,
    /// Where the monitor chosen for each host is remembered, asked for in
    /// `Hello`; `None` when the app remembers it itself.
    pub remembered: Option<crate::monitors::Remembered>,
    /// Testing only: the percentage of video and audio packets to throw
    /// away on arrival (and of resend requests on the way out), and the
    /// average length of a run of lost packets.
    pub loss: (f32, f32),
    /// Where the host's sound goes; `None` when this session plays none.
    pub sound: Option<Arc<crate::sound::Sound>>,
    /// The screen's physical pixels; `None` for no limit.
    pub display: Option<[u32; 2]>,
    /// The host hears them long side across, and which way the device is
    /// held apart (`Hello::upright`): a phone, whose picture fills it held
    /// either way.
    pub landscape: bool,
    /// The screen's display scale, in percent (`Hello::scale`).
    pub scale: u32,
    /// Where it is remembered that this device asked a computer for a
    /// screen of its own size, and for the privacy screen.
    pub screens: Option<crate::monitors::Screens>,
    /// The person chose Disconnect Others: the next connection ends
    /// every other device's session on the computer. Cleared after the
    /// first attempt: a reconnect only takes this device's own place.
    pub take_over: bool,
    /// The device is held upright as it connects: a screen made for it
    /// is made that way round.
    pub upright: bool,
    /// This device is a guest at the computer, let in by an invite: the
    /// guest's exchange runs in place of the fleet's, on every connection.
    pub guest: Option<Guest>,
}

/// What a guest connects with: the invite's link and the name it gives
/// itself.
#[derive(Debug, Clone)]
pub struct Guest {
    pub link: pace_protocol::guest::GuestLink,
    pub name: String,
}

pub struct Welcomed {
    pub codec: Codec,
    pub chroma: Chroma,
    pub host_name: String,
    pub host_key: Fingerprint,
    /// The host's name in this device's fleet, when the roster lists it.
    pub member: Option<String>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub encoder: String,
    /// The host's operating system (`linux`, `windows`, `macos`).
    pub os: String,
    /// Why there is no sound this session, or `None` while it plays.
    pub sound_off: Option<String>,
    /// Whether the host takes game controllers (`None` when it did not
    /// answer the offer).
    pub gamepads: Option<pace_protocol::gamepad::GamepadAnswer>,
}

/// How often the recovery timing follows the connection's round-trip time.
const TIMING_REFRESH: Duration = Duration::from_millis(250);

/// The input stream's priority among this device's streams: above the
/// control stream's 0.
const INPUT_PRIORITY: i32 = 10;

/// A silence from the host at least this long is noted in the log (at
/// debug) when it ends: an outage, and how soon the picture came back.
const SILENCE_NOTED: Duration = Duration::from_millis(60);

/// How often a stream of datagrams updates `Shared::last_heard_us`.
const HEARD_TOLD_EVERY: Duration = Duration::from_millis(100);

/// Least time between two keyframe requests. A keyframe is many times the
/// size of a normal frame, so asking again before one could arrive only
/// makes a bad link worse.
const KEYFRAME_REQUEST_GAP: Duration = Duration::from_millis(250);

/// The message of an attempt that went unanswered while reconnecting.
pub const NO_ANSWER: &str = "No answer from the computer yet.";

/// How long nothing may arrive on a session before a fresh handshake is
/// tried beside it: pings go twice a second, so this is several missed
/// answers. The connection itself waits for QUIC's idle timeout (30 s),
/// which keeps a session across a lift or a tunnel; a computer that
/// answers a new handshake while the session hears nothing has restarted,
/// or its network moved, and the session is given up at once for a new
/// one.
const PROBE_AFTER: Duration = Duration::from_secs(3);

/// How often the fresh handshake is tried again while the session stays
/// silent and nothing answers it either (the link itself is out).
const PROBE_EVERY: Duration = Duration::from_secs(2);

/// Initial network path label derived synchronously from the connected socket
/// address; Tailscale paths are later refined asynchronously into Direct vs
/// Relay when the local Tailscale API can be queried.
fn initial_path_label(addr: SocketAddr) -> String {
    if addr.ip().is_loopback() {
        return "Loopback".to_owned();
    }
    match pace_network::reach::way_to(addr, pace_network::tailnet::built_in().is_some()) {
        pace_network::reach::Way::Tailscale | pace_network::reach::Way::BuiltIn => {
            "Tailscale".to_owned()
        }
        pace_network::reach::Way::Lan => "LAN Direct".to_owned(),
        pace_network::reach::Way::Open | pace_network::reach::Way::Given => "Direct".to_owned(),
    }
}

/// One connection, from connecting to its end. `welcomed` is called once
/// the host has accepted the session, before any video is handed on. A
/// reconnect gives up when the host has not answered within `patience`
/// (`pace_network::reconnect`, as the desktop viewer).
pub async fn connection(
    options: &Options,
    identity: &Identity,
    shared: &Arc<Shared>,
    channels: &mut Channels,
    listener: &Arc<dyn SessionListener>,
    patience: Option<Duration>,
    welcomed: impl FnOnce(Welcomed),
) -> Ending {
    let started = Instant::now();
    // How it is tried, for a session that gets no answer to say.
    {
        let mut path = shared.path_label.locked();
        if path.is_empty() {
            *path = initial_path_label(options.addr);
        }
    }
    let connected = match patience {
        Some(patience) => match pace_network::reconnect::attempt(
            options.addr,
            identity,
            options.trust.clone(),
            patience,
        )
        .await
        {
            Ok(connected) => connected,
            Err(pace_network::reconnect::NoAnswer) => {
                return Ending::new(EndKind::Unreachable, NO_ANSWER, true);
            }
        },
        // Every computer would refuse it: said at once, and in the same words
        // whatever version the computer has.
        None if options.guest.is_none()
            && options
                .fleet
                .load()
                .ok()
                .flatten()
                .is_some_and(|f| f.roster.holds_back(&identity.fingerprint())) =>
        {
            Err(NetError::Refused(exchange::HOST_ONLY_REASON.into()))
        }
        None => first_connect(options, identity, listener).await,
    };
    let session = match connected {
        Ok(session) => session,
        Err(e) => return explain_error(&e.into(), options),
    };
    // Record the initial connection path synchronously, and refine Tailscale
    // paths asynchronously into Direct vs Relay once disco settles (re-checking
    // every 30s while connected so Direct<->Relay transitions stay accurate).
    // Wrapped in an abort-on-drop guard so `tokio::select!` cancellation (e.g.
    // `slept_past_idle`) never leaks a background polling task.
    struct AbortOnDrop(Option<tokio::task::JoinHandle<()>>);
    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            if let Some(task) = self.0.take() {
                task.abort();
            }
        }
    }
    let initial_path = initial_path_label(options.addr);
    *shared.path_label.locked() = initial_path;
    let _path_task = AbortOnDrop(if pace_network::reach::is_tailnet(options.addr.ip()) {
        let shared_path = Arc::clone(shared);
        let peer_ip = options.addr.ip();
        Some(tokio::spawn(async move {
            let mut initial = [Duration::from_millis(250), Duration::from_secs(5)].into_iter();
            loop {
                let delay = initial.next().unwrap_or(Duration::from_secs(30));
                tokio::time::sleep(delay).await;
                let Some(api) = pace_network::tailscale::here() else {
                    return;
                };
                if let Some(path) = api.peer_path(peer_ip).await {
                    let label = match path {
                        pace_network::tailscale::PeerPath::Direct => "Tailscale Direct".to_owned(),
                        pace_network::tailscale::PeerPath::Relay(code) if !code.is_empty() => {
                            format!("Tailscale Relay ({code})")
                        }
                        pace_network::tailscale::PeerPath::Relay(_) => "Tailscale Relay".to_owned(),
                    };
                    *shared_path.path_label.locked() = label;
                }
            }
        }))
    } else {
        None
    });
    let conn = session.conn.clone();
    let mut steps = Steps::new(started);
    steps.mark("handshake");
    let ending = match stream(
        session, options, identity, shared, channels, listener, welcomed, steps,
    )
    .await
    {
        Ok(ending) => ending,
        // Nearly every failure is the connection going away, and QUIC
        // knows why: the host's decision, a refused key (which a TLS 1.3
        // client only learns after its own handshake finished), or a lost
        // link. A stream can end a moment before the close that explains
        // it arrives, so give that a moment.
        Err(e) => {
            // This device turned the host down and closed the connection
            // itself: the reason is the error, and the close says only
            // that this side closed it.
            let decided_here = matches!(
                e.downcast_ref::<NetError>(),
                Some(
                    NetError::Fleet(_) | NetError::HostRemoved { .. } | NetError::OtherBuild { .. }
                )
            );
            if !decided_here {
                let _ = tokio::time::timeout(Duration::from_secs(1), conn.closed()).await;
            }
            let closed = conn.close_reason();
            let code = match &closed {
                Some(quinn::ConnectionError::ApplicationClosed(close)) => {
                    Some(u64::from(close.error_code))
                }
                _ => None,
            };
            let host_could_not_read =
                code == Some(pace_protocol::control::CLOSE_OTHER_BUILD.into());
            match (e.downcast_ref::<NetError>(), closed) {
                // The host couldn't read this device: its close says its
                // version, which the words compare.
                (_, Some(reason)) if host_could_not_read => {
                    explain_error(&NetError::Lost(reason).into(), options)
                }
                // This device couldn't read the host: the version it said
                // in its welcome, where it got that far.
                (Some(NetError::OtherBuild { .. }), _) => {
                    other_build(&options.target, shared.host_version.locked().as_deref())
                }
                // A goodbye says why; its close says whether the computer
                // decided, or the session failed there (code 4). A guest's
                // is said as a guest's, unless it failed: a guest that was
                // let in hears that the computer could not, as anyone does.
                (Some(NetError::Refused(reason)), _)
                    if options.guest.is_none() || code == Some(4) =>
                {
                    said_bye(&options.target, reason, code == Some(4))
                }
                (_, Some(reason)) if !decided_here => {
                    explain_error(&NetError::Lost(reason).into(), options)
                }
                _ => explain_error(&e, options),
            }
        }
    };
    drop(_path_task);
    // A connection given up to connect again at once says so: the host
    // keeps a moment what it had for this device.
    conn.close(
        0u32.into(),
        if ending.redial {
            pace_protocol::control::VIEWER_BACK
        } else {
            pace_protocol::control::VIEWER_CLOSED
        },
    );
    // Let the close frame leave.
    tokio::time::sleep(Duration::from_millis(50)).await;
    ending
}

/// How long a first connection waits for the computer to answer, in
/// all. A moment of nothing on the way (a phone's radio waking, a
/// tunnel's lost handshake, which WireGuard tries again after 5 s) must
/// not read as a computer that is off: through a shaped path a 4.5 s
/// blackout at the start failed three times in four within 5 s.
const FIRST_PATIENCE: Duration = Duration::from_secs(10);

/// How long each try of a first connection waits to hear from the
/// computer before the next starts afresh: a new handshake's first packet
/// goes at once, where the one before would wait out a retransmission
/// timer grown to seconds. Three tries at most: a host that got the
/// others' first packets holds each a while (`HANDSHAKE_TIMEOUT`) among the
/// four it reads at once from one address.
const FIRST_TRY: Duration = Duration::from_millis(3300);

/// The pause before trying again a host that said it is too busy to take
/// a connection (stopping or starting, or reading as many handshakes as
/// it does at once).
const BUSY_PAUSE: Duration = Duration::from_secs(1);

/// After this a first connection says it is still trying.
const STILL_TRYING: Duration = Duration::from_secs(3);

/// A first connection: tries afresh while nothing has answered, or the
/// host says it is busy, for up to `FIRST_PATIENCE`, saying after
/// `STILL_TRYING` that it still is. Nothing heard by then is nothing
/// answering, said then.
async fn first_connect(
    options: &Options,
    identity: &Identity,
    listener: &Arc<dyn SessionListener>,
) -> Result<pace_network::Session, NetError> {
    let deadline = Instant::now() + FIRST_PATIENCE;
    let tries = async {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match pace_network::connect_within(
                options.addr,
                identity,
                options.trust.clone(),
                FIRST_TRY.min(left),
            )
            .await
            {
                Err(NetError::Unreachable(_)) if deadline > Instant::now() => {
                    tracing::info!("no answer from {} yet: trying afresh", options.addr);
                }
                Err(NetError::Lost(e))
                    if pace_network::reconnect::not_taking(&e)
                        && deadline > Instant::now() + BUSY_PAUSE =>
                {
                    tracing::info!("{} is busy: trying again", options.addr);
                    tokio::time::sleep(BUSY_PAUSE).await;
                }
                other => return other,
            }
        }
    };
    tokio::pin!(tries);
    tokio::select! {
        connected = &mut tries => return connected,
        () = tokio::time::sleep(STILL_TRYING) => {}
    }
    listener.state_changed(crate::ended::still_connecting(&options.target));
    tries.await
}

/// Hands `host` the rosters it turned out to lack on a connection that
/// finished its side of the exchange at once ([`exchange::client_at_once`]):
/// a sync of its own, on a connection of its own, pinned to the same key.
/// A sync that fails leaves it for the next connection's exchange.
async fn pass_rosters_on(addr: SocketAddr, identity: Identity, dir: FleetDir, host: Fingerprint) {
    let synced = async {
        let session = pace_network::connect(addr, &identity, ServerTrust::Pinned(host)).await?;
        let own = identity.fingerprint();
        let done = exchange::client(&session.conn, &dir, own, host, Purpose::Sync).await;
        session.conn.close(0u32.into(), b"done");
        done
    };
    match tokio::time::timeout(Duration::from_secs(10), synced).await {
        Ok(Ok(_)) => tracing::info!("passed the host the rosters it lacked"),
        Ok(Err(e)) => tracing::info!("could not pass the host the rosters it lacks: {e}"),
        Err(_) => tracing::info!("could not pass the host the rosters it lacks: no answer"),
    }
}

/// Where the time to the first picture goes on a connect, said once in the
/// log: the handshake, the fleet exchange, hello to welcome, and the first
/// frame (which includes the host opening its capture and encoder before
/// its welcome, and encoding a keyframe after it).
struct Steps {
    started: Instant,
    last: Instant,
    said: String,
}

impl Steps {
    fn new(started: Instant) -> Self {
        Self {
            started,
            last: started,
            said: String::new(),
        }
    }

    fn mark(&mut self, step: &str) {
        let now = Instant::now();
        use std::fmt::Write;
        let _ = write!(
            self.said,
            "{}{step} {:.0} ms",
            if self.said.is_empty() { "" } else { ", " },
            (now - self.last).as_secs_f64() * 1000.0
        );
        self.last = now;
    }

    fn done(mut self) {
        self.mark("first frame");
        tracing::info!(
            "first picture {:.0} ms after connecting: {}",
            self.started.elapsed().as_secs_f64() * 1000.0,
            self.said
        );
    }
}

/// Says hello, then carries video, control and input until one of them
/// ends. An error is for `connection` to explain from the connection's
/// state.
#[allow(clippy::too_many_arguments)]
async fn stream(
    session: pace_network::Session,
    options: &Options,
    identity: &Identity,
    shared: &Arc<Shared>,
    channels: &mut Channels,
    listener: &Arc<dyn SessionListener>,
    welcomed: impl FnOnce(Welcomed),
    mut steps: Steps,
) -> anyhow::Result<Ending> {
    let own = identity.fingerprint();
    let conn = session.conn.clone();
    let Channels {
        frames,
        input,
        asks: decoder_asks,
        share,
    } = channels;

    let mut loss = LossSim::new(options.loss.0, options.loss.1);
    // A reconnect says the screen's size as it is now, not at connect.
    let (display, upright, scale, view) = {
        let mut d = shared.display.locked();
        d.to_host = None;
        let size = d.latest.or(options.display);
        let scale = d.scale.unwrap_or(options.scale).max(25);
        d.told = size.map(|size| (size, scale));
        d.view_told = d.view;
        // A phone's stream view says its size as a screen made for it would
        // stand until the computer says what it shows, often before this
        // connects. Said so here, a picture of the computer's own monitor
        // opened fitted to the phone's short side, and was made again at
        // the right size a moment later.
        let on_end = options.landscape && size.is_some_and(|[w, h]| h > w);
        let across = size.map(|[w, h]| if on_end { [h, w] } else { [w, h] });
        (across, options.upright || on_end, scale, d.view)
    };
    // What was chosen in this session, or else for this host before: a
    // monitor, a screen of this device's size, and the privacy screen.
    let (show, privacy, join, opens, preset) = {
        use pace_protocol::monitor::{Join, Opens, Shown};
        let mut m = shared.monitors.locked();
        m.to_host = None;
        // A second screen is for now: it changes nothing remembered.
        let second = m.second_screen;
        m.remember = options
            .remembered
            .clone()
            .filter(|_| !second)
            .map(|r| (r, session.peer));
        m.screens = options
            .screens
            .clone()
            .filter(|_| !second)
            .map(|s| (s, session.peer));
        let asked = options
            .screens
            .as_ref()
            .map(|s| s.get(session.peer))
            .unwrap_or_default();
        let show = m
            .wanted
            .clone()
            .or_else(|| {
                options
                    .remembered
                    .as_ref()
                    .and_then(|r| r.get(session.peer))
            })
            .or(asked
                .fitted
                .then_some(pace_protocol::monitor::Shown::Fitted));
        // A preset chosen for this computer, else the device's default.
        // One other than Balanced was chosen, whatever wrote it.
        let chosen = asked.preset_chosen || asked.preset != Default::default();
        let preset = *shared.preset.locked().get_or_insert(if chosen {
            asked.preset
        } else {
            options.picture.unwrap_or_default()
        });
        shared
            .statistics_kept
            .store(asked.statistics, Ordering::Relaxed);
        // What the person chose in this session or for this one stands;
        // otherwise this is only what this device remembers, and what the
        // computer remembers comes first.
        let opens = if second {
            Opens::SecondScreen
        } else if m.wanted.is_some() || m.privacy.is_some() || m.join.is_some() {
            Opens::Chosen
        } else {
            Opens::Remembered
        };
        let privacy = m.privacy.unwrap_or(asked.privacy);
        let join = m.join.or(asked.join);
        if second {
            (
                Some(Shown::Fitted),
                false,
                // Beside the monitors, unless the person agreed to it as
                // the main and only screen in this session.
                Some(m.join.unwrap_or(Join::Beside)),
                opens,
                preset,
            )
        } else {
            (show, privacy, join, opens, preset)
        }
    };
    // The screen's frame rate as it is now: the window may have moved to
    // another display since connecting (`Session::set_screen_fps`).
    let ask = {
        let (fps, kbps, screen) = *shared.device_ask.locked();
        preset.ask(fps, kbps, screen)
    };
    let metered = {
        let mut m = shared.metered.locked();
        m.to_host = None;
        m.saves_data = ask.saves_data;
        let metered = m.metered || m.saves_data;
        m.told = Some(metered);
        metered
    };
    let hello = Control::Hello {
        version: VERSION,
        name: options.name.clone(),
        codecs: options.codecs.clone(),
        codecs_444: options.codecs_444.clone(),
        codecs_hw: options.codecs_hw.clone(),
        codec_asked: options.codec_asked,
        max_fps: ask.max_fps,
        bitrate_kbps: ask.bitrate_kbps,
        display,
        scale,
        view,
        // A second screen is a screen: the computer's sound plays where it
        // does already (on the computer, or the device that opened it).
        audio: options.sound.is_some() && opens != pace_protocol::monitor::Opens::SecondScreen,
        gamepads: options
            .gamepads
            .then_some(pace_protocol::gamepad::GamepadOffer { rumble: true }),
        scaled_hevc: options.scaled_hevc,
        h264_recovery: options.h264_recovery,
        h264_baseline: options.h264_baseline,
        show,
        privacy,
        join,
        upright,
        opens,
        metered,
        focus_hints: options.focus_hints,
        gives_up: ask.gives_up,
        delay_first: ask.delay_first,
        agent: options.agent.clone(),
        draw_pointer: shared.pointer_wanted.load(Ordering::Relaxed),
    };

    // The fleet exchange comes first on every connection, a reconnect
    // included: rosters compared and the newer passed on, and in a fleet
    // the host's key checked against the roster before anything else. A
    // guest proves its invite instead, every time, and is told nothing of
    // any fleet: the computer proving the invite back is its whole trust
    // in it.
    //
    // A reconnect to the host this session last compared rosters with,
    // pinned to its key, while this device holds what both held then, has
    // nothing to pass on: it finishes its side of the exchange with its
    // hello and says `Hello` beside it, a round trip sooner (protocol
    // section 4.2).
    let explain = |e: NetError| match e {
        NetError::Lost(e) => pace_network::explain(e, own),
        e => e,
    };
    let now_held = || {
        options
            .fleet
            .load()
            .ok()
            .flatten()
            .map(|fleet| fleet.state())
    };
    let pinned = matches!(options.trust, ServerTrust::Pinned(key) if key == session.peer);
    let in_step = shared.in_step.locked().clone();
    let at_once = options.guest.is_none()
        && !options.take_over
        && pinned
        && in_step
            .as_ref()
            .is_some_and(|(host, held)| *host == session.peer && Some(held) == now_held().as_ref());
    if !at_once && in_step.is_some() {
        tracing::debug!(
            "hello after the exchange: pinned {pinned}, last compared with this host {}",
            in_step
                .as_ref()
                .is_some_and(|(host, _)| *host == session.peer)
        );
    }
    let (standing, mut ctl_send, mut ctl_recv) = match &options.guest {
        Some(guest) => {
            let welcome = pace_network::guest::knock(
                &conn,
                &guest.link,
                own,
                session.peer,
                &guest.name,
                || {},
            )
            .await
            .map_err(explain)?;
            *shared.seat.locked() = Some(welcome.seat);
            steps.mark("fleet exchange");
            let (mut ctl_send, ctl_recv) = conn.open_bi().await?;
            send_control(&mut ctl_send, &hello).await?;
            (HostStanding::Local, ctl_send, ctl_recv)
        }
        None if at_once => {
            let begun = exchange::client_at_once(&conn, &options.fleet, Purpose::View)
                .await
                .map_err(explain)?;
            let (mut ctl_send, ctl_recv) = conn.open_bi().await?;
            send_control(&mut ctl_send, &hello).await?;
            let exchanged = begun
                .rest(&conn, &options.fleet, own, session.peer)
                .await
                .map_err(explain)?;
            steps.mark("fleet exchange with hello");
            if !exchanged.behind {
                // A roster taken from the host is one both hold.
                if let Some(held) = now_held() {
                    *shared.in_step.locked() = Some((session.peer, held));
                }
            } else {
                // Rosters it lacks after all, passed on beside the session.
                *shared.in_step.locked() = None;
                tokio::spawn(pass_rosters_on(
                    options.addr,
                    identity.clone(),
                    options.fleet.clone(),
                    session.peer,
                ));
            }
            *shared.host_version.locked() = exchanged.services.map(|s| s.version);
            (exchanged.standing, ctl_send, ctl_recv)
        }
        None => {
            let purpose = if options.take_over {
                Purpose::TakeOver
            } else {
                Purpose::View
            };
            let exchanged = exchange::client(&conn, &options.fleet, own, session.peer, purpose)
                .await
                .map_err(explain)?;
            // What it lacked it has now, as far as this device knows.
            if let Some(held) = now_held() {
                *shared.in_step.locked() = Some((session.peer, held));
            }
            steps.mark("fleet exchange");
            *shared.host_version.locked() = exchanged.services.map(|s| s.version);
            let (mut ctl_send, ctl_recv) = conn.open_bi().await?;
            send_control(&mut ctl_send, &hello).await?;
            (exchanged.standing, ctl_send, ctl_recv)
        }
    };
    if let HostStanding::Member(name) = &standing {
        *shared.member.locked() = Some(name.clone());
    }
    // The host may first say its owner is being asked to allow this.
    // Meanwhile what arrives is reported, as it is all session: the host
    // may probe the path while it opens the picture (protocol section
    // 7.8, "Probes").
    let mut reports = pace_protocol::report::ReportBuilder::new();
    let reply = {
        let answer = async {
            loop {
                match recv_control(&mut ctl_recv).await? {
                    // What the host opened from memory, just before its welcome.
                    Some(Control::Restored(restored)) => {
                        let why_not = restored
                            .why_not
                            .map(|why| pace_protocol::text::shown(&why).into_owned());
                        shared.monitors.locked().restored =
                            Some(pace_protocol::monitor::Restored {
                                why_not,
                                ..restored
                            });
                    }
                    Some(Control::AskingOwner { reason }) => {
                        let reason = pace_protocol::text::shown(&reason);
                        listener.state_changed(crate::ended::connecting(
                            &options.target,
                            &format!("{reason}."),
                        ));
                    }
                    other => break anyhow::Ok(other),
                }
            }
        };
        let reporting = async {
            let mut tick = tokio::time::interval(Duration::from_micros(
                pace_protocol::report::REPORT_EVERY_US,
            ));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    datagram = conn.read_datagram() => {
                        // A lost connection is the answer's to say.
                        let Ok(datagram) = datagram else {
                            return std::future::pending::<()>().await;
                        };
                        reports.on_datagram(&datagram, now_micros());
                        if let Some(report) = reports.take_probe(now_micros()) {
                            let _ = conn.send_datagram(report.encode());
                        }
                    }
                    _ = tick.tick() => {
                        if let Some(report) = reports.take(now_micros()) {
                            let _ = conn.send_datagram(report.encode());
                        }
                    }
                }
            }
        };
        tokio::select! {
            reply = answer => reply?,
            // It goes on until the answer: never first.
            () = reporting => None,
        }
    };
    let info = match reply {
        Some(Control::Welcome {
            name,
            codec,
            chroma,
            width,
            height,
            fps,
            bitrate_kbps,
            encoder,
            os,
            audio,
            gamepads,
            monitors,
            takes,
            ..
        }) => {
            // What this host takes of what came after 0.1.0: a host of
            // 0.1.0 ends a session on a message it does not know.
            shared.takes_preset.store(
                takes.contains(&pace_protocol::control::Takes::Preset),
                Ordering::Relaxed,
            );
            shared.display.locked().takes_view =
                takes.contains(&pace_protocol::control::Takes::View);
            // The host's words: shown nowhere with a line break or escape.
            let name = pace_protocol::text::shown(&name).into_owned();
            let encoder = pace_protocol::text::shown(&encoder).into_owned();
            shared.monitors.locked().listed(monitors.names_made_safe());
            let offered = match chroma {
                Chroma::Yuv420 => &options.codecs,
                Chroma::Yuv444 => &options.codecs_444,
            };
            if !offered.contains(&codec) {
                return Ok(Ending::other(format!(
                    "The computer chose {} {}, which this device didn't offer.",
                    codec.label(),
                    chroma.label()
                )));
            }
            shared.streams(codec, chroma);
            Welcomed {
                codec,
                chroma,
                host_name: name,
                host_key: session.peer,
                member: match standing {
                    HostStanding::Member(name) => Some(name),
                    HostStanding::Local => None,
                },
                width,
                height,
                fps,
                bitrate_kbps,
                encoder,
                os,
                sound_off: match &options.sound {
                    Some(sound) => sound.session(audio.as_ref()),
                    None => Some("sound is off on this device".to_owned()),
                },
                gamepads,
            }
        }
        // Its words, and the code it closes with, say why.
        Some(Control::Bye { reason }) => return Err(NetError::Refused(reason).into()),
        Some(other) => anyhow::bail!("unexpected reply from the computer: {other:?}"),
        None => anyhow::bail!("the computer closed the connection before answering"),
    };
    steps.mark("hello to welcome");
    let (codec, chroma) = (info.codec, info.chroma);
    let host_name = info.host_name.clone();
    let gamepad_answer = info.gamepads.clone();
    *shared.host_os.locked() = info.os.clone();
    *shared.encoder.locked() = info.encoder.clone();
    *shared.decodes_hw.locked() = Some(options.codecs_hw.contains(&codec));
    *shared.stream_size.locked() = (info.width.max(1), info.height.max(1));
    shared.agreed_fps.store(info.fps, Ordering::Relaxed);
    shared
        .agreed_kbps
        .store(info.bitrate_kbps, Ordering::Relaxed);
    // A host that sends fewer frames than were asked sends no more after a
    // preset that asks for more.
    shared.fps_most.store(
        if info.fps < ask.max_fps { info.fps } else { 0 },
        Ordering::Relaxed,
    );
    *shared.no_picture.locked() = None;
    shared
        .pictures
        .locked()
        .connected(info.host_key, Instant::now());
    *shared.held_by.locked() = None;
    *shared.codec_note.locked() = None;
    *shared.here.locked() = None;
    shared.pointer.start_over();
    let frame_interval = Duration::from_secs_f64(1.0 / info.fps.max(1) as f64);
    shared.last_heard_us.store(now_micros(), Ordering::Relaxed);
    welcomed(info);
    let size = *shared.stream_size.locked();
    let decoded = Decoded::default();
    shared.backlog.locked().clear();
    if frames
        .send(Delivery::Stream(codec, chroma, size, decoded.clone()))
        .await
        .is_err()
    {
        return Ok(Ending::left());
    }
    // Input made while there was no connection is thrown away, never
    // replayed into a session that has moved on.
    while input.try_recv().is_ok() {}

    let mut input_stream = conn.open_uni().await?;
    // Ahead of everything else this device sends on a stream: a key or a
    // click never waits behind a control message, as it never waits
    // behind the sharing channel, which is lowered
    // (`pace_network::share::PRIORITY`). Datagrams (reports, resend
    // requests) leave ahead of any stream as it is.
    let _ = input_stream.set_priority(INPUT_PRIORITY);
    let (ctl_tx, mut ctl_rx) = mpsc::channel::<Control>(16);
    // From here a new size goes straight to the host; one given since
    // `Hello` goes now.
    {
        let mut d = shared.display.locked();
        d.to_host = Some(ctl_tx.clone());
        d.tell_host();
    }
    // The link's cost, if the app changed its word since `Hello`, and
    // from here as it changes.
    {
        let mut m = shared.metered.locked();
        m.to_host = Some(ctl_tx.clone());
        m.tell_host();
    }
    {
        let mut m = shared.monitors.locked();
        m.to_host = Some(ctl_tx.clone());
        m.ask_one_screen();
    }
    *shared.to_host.locked() = Some(ctl_tx.clone());
    // Apply the preset's audio latency bounds from the start of the session.
    if let Some(sound) = &shared.sound {
        sound.set_low_latency(shared.preset_now().low_latency_audio());
    }
    // A preset chosen since `Hello` was said: said now.
    if shared.preset_now() != preset {
        shared.tell_preset(true);
    }
    shared.mic.connected(conn.clone(), ctl_tx.clone());
    // A session opened behind another, or hidden while it reconnected.
    if shared.unseen() {
        let _ = ctl_tx.try_send(Control::StreamHidden { hidden: true });
    }
    if shared.pointer.followed() {
        let _ = ctl_tx.try_send(Control::FollowPointer { on: true });
    }
    // Asked for in `Hello`, and again in case the app chose since it was
    // said; the host answers either way.
    shared.pointer_in_picture.store(false, Ordering::Relaxed);
    if shared.pointer_wanted.load(Ordering::Relaxed) {
        let _ = ctl_tx.try_send(Control::DrawPointer { on: true });
    }

    let to_decoder = frames.clone();
    let video_in = {
        let (conn, ctl_tx, shared) = (conn.clone(), ctl_tx.clone(), shared.clone());
        let rate = session.rate.clone();
        let sound = options.sound.clone();
        let (offered, offered_444) = (options.codecs.clone(), options.codecs_444.clone());
        let h264_recovery = options.h264_recovery;
        let mut format = Format::new(codec, chroma);
        let mut steps = Some(steps);
        async move {
            let timing = |conn: &quinn::Connection| {
                let fps = shared.agreed_fps.load(Ordering::Relaxed);
                Timing {
                    rtt: conn.rtt(),
                    frame_interval: if fps > 0 {
                        Duration::from_secs_f64(1.0 / fps as f64)
                    } else {
                        frame_interval
                    },
                }
            };
            let mut reassembler = Reassembler::new(timing(&conn));
            reassembler.set_h264_recovery(h264_recovery);
            reassembler.set_present_first(shared.present_first());
            // What arrives, reported to the host's rate controller, as it
            // was from `Hello` on.
            let mut reports = reports;
            let mut report_tick = tokio::time::interval(Duration::from_micros(
                pace_protocol::report::REPORT_EVERY_US,
            ));
            report_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // While nothing is heard from the host at all, empty reports
            // go often: the first to get through tells the host the link
            // is back, one way, not a round trip later.
            let mut silent_tick = tokio::time::interval(pace_network::SILENT_REPORT_EVERY);
            silent_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut timing_set = Instant::now();
            let mut timing_warm = false;
            let mut last_request: Option<Instant> = None;
            // The decoder waits for a keyframe, and how often it was asked
            // for since it began to. Asked for again until one comes: a
            // host takes a request soon after a keyframe to be about that
            // one, and a still screen sends nothing more that would ask.
            let mut key_owed: Option<u32> = None;
            let mut last_stats = reassembler.stats();
            // Recovery's next timer. Re-armed only when the deadline moves
            // earlier or after it fires, avoiding per-packet timer-wheel churn.
            let timer = tokio::time::sleep(Duration::ZERO);
            tokio::pin!(timer);
            let mut armed: Option<Instant> = None;
            // When the host was last heard, for the log after a silence,
            // and when that was last told to `last_heard_us` (a tenth of
            // a second is close enough for anything that reads it).
            let mut heard_at = Instant::now();
            let mut heard_told = heard_at;
            loop {
                let mut need_key = false;
                let mut timer_due = false;
                let now = tokio::select! {
                    biased;
                    datagram = conn.read_datagram() => {
                        let datagram = datagram?;
                        let arrived = Instant::now();
                        let gap = arrived - heard_at;
                        heard_at = arrived;
                        // The picture counts as hearing the host, as its
                        // answers to pings do.
                        if arrived - heard_told >= HEARD_TOLD_EVERY {
                            heard_told = arrived;
                            shared.last_heard_us.store(now_micros(), Ordering::Relaxed);
                        }
                        if gap >= SILENCE_NOTED {
                            tracing::debug!(
                                "the host heard again after {} ms",
                                gap.as_millis()
                            );
                        }
                        // Where the host's pointer is: eight bytes that
                        // are no part of the video, nor of what the
                        // receiver reports count.
                        if let Some(at) = pace_protocol::pointer::PointerAt::parse(&datagram) {
                            shared.pointer.told(at);
                            continue;
                        }
                        // Audio goes straight to its own buffer, never
                        // through video's reassembly. Simulated loss
                        // takes it too.
                        if !loss.drop_one() && !sound.as_ref().is_some_and(|s| s.feed(&datagram)) {
                            reports.on_datagram(&datagram, now_micros());
                            if let Some(report) = reports.take_probe(now_micros()) {
                                let _ = conn.send_datagram(report.encode());
                            }
                            reassembler.push(&datagram, arrived);
                        }
                        arrived
                    }
                    () = &mut timer, if armed.is_some() => {
                        armed = None;
                        timer_due = true;
                        Instant::now()
                    }
                    Some(ask) = decoder_asks.recv() => {
                        let now = Instant::now();
                        match ask {
                            Ask::Keyframe => {
                                need_key = true;
                                key_owed.get_or_insert(0);
                            }
                            Ask::Ready(id) => {
                                let _ = ctl_tx.try_send(Control::UpcomingReady { id });
                            }
                            // The frame thread dropped what waited for a
                            // decoder too far behind: a frame that skips it is
                            // asked for, as for a loss.
                            Ask::SkipFrom(meta, of) => {
                                if of.same(&decoded) {
                                    reassembler.not_taken(&meta, now);
                                    timer_due = true;
                                }
                            }
                        }
                        now
                    }
                    _ = report_tick.tick() => {
                        let now = Instant::now();
                        if let Some((stream, frame)) = decoded.newest() {
                            reports.decoded(stream, frame);
                        }
                        let (finished, behind_ms) = shared.backlog.locked().report(now);
                        reports.decoder(finished, behind_ms);
                        if let Some(report) = reports.take(now_micros()) {
                            let _ = conn.send_datagram(report.encode());
                        }
                        now
                    }
                    _ = silent_tick.tick(), if rate.link_silent() => {
                        if let Some((stream, frame)) = decoded.newest() {
                            reports.decoded(stream, frame);
                        }
                        if let Some(report) = reports.take_empty(now_micros()) {
                            let _ = conn.send_datagram(report.encode());
                        }
                        Instant::now()
                    }
                };
                let refresh = if timing_warm {
                    TIMING_REFRESH
                } else {
                    Duration::from_millis(50)
                };
                if now - timing_set >= refresh {
                    timing_set = now;
                    timing_warm = true;
                    reassembler.set_timing(timing(&conn));
                    // The preset may have changed since.
                    reassembler.set_present_first(shared.present_first());
                }
                let check_timers = timer_due || armed.is_some_and(|at| now >= at);
                while let Some(out) = if check_timers {
                    reassembler.poll(now)
                } else {
                    reassembler.pop()
                } {
                    match out {
                        Assembled::Frame(frame) => {
                            // The host changed format: it starts at a
                            // keyframe, in something this device offered.
                            // Anything else cannot be decoded, so the next
                            // keyframe is asked for.
                            if frame.meta.format != format {
                                let new = frame.meta.format;
                                let list = match new.chroma {
                                    Chroma::Yuv420 => &offered,
                                    Chroma::Yuv444 => &offered_444,
                                };
                                if !frame.meta.keyframe || !list.contains(&new.codec) {
                                    need_key = true;
                                    continue;
                                }
                                let size = *shared.stream_size.locked();
                                let stream =
                                    Delivery::Stream(new.codec, new.chroma, size, decoded.clone());
                                match frames.try_send(stream) {
                                    Ok(()) => {
                                        shared.backlog.locked().clear();
                                        shared.streams(new.codec, new.chroma);
                                    }
                                    // Taken as the keyframe not handed
                                    // over, below: the next keyframe in
                                    // the new format tries again.
                                    Err(TrySendError::Full(_)) => {
                                        reassembler.not_taken(&frame.meta, now);
                                        continue;
                                    }
                                    Err(TrySendError::Closed(_)) => return anyhow::Ok(()),
                                }
                                tracing::info!(
                                    "the host changed the stream from {format} to {new}"
                                );
                                format = new;
                            }
                            if let Some(steps) = steps.take() {
                                steps.done();
                            }
                            // Never waited for: while the decoder is
                            // behind, datagrams, reports, resends and sound
                            // go on. A frame it has no room for is not
                            // handed over, and the host is asked for one
                            // that skips it.
                            let meta = frame.meta;
                            match frames.try_send(Delivery::Frame(frame, now_micros())) {
                                Ok(()) => {
                                    shared.backlog.locked().arrived(meta.capture_us, now);
                                    if meta.keyframe {
                                        key_owed = None;
                                    }
                                }
                                Err(TrySendError::Full(_)) => {
                                    tracing::debug!(
                                        "the decoder is {FRAMES_WAITING} frames behind: \
                                         frame {} not handed to it",
                                        meta.frame
                                    );
                                    reassembler.not_taken(&meta, now);
                                }
                                // The app is gone.
                                Err(TrySendError::Closed(_)) => return anyhow::Ok(()),
                            }
                        }
                        Assembled::NeedKeyframe => need_key = true,
                        // A datagram, repeated by the reassembler until a
                        // recovery frame or a keyframe answers it.
                        Assembled::Recover(req) => {
                            tracing::debug!(
                                "asking for a frame that skips from frame {}{}",
                                req.from,
                                if req.resending {
                                    ", beside resends"
                                } else {
                                    ""
                                }
                            );
                            if !loss.drop_one() {
                                let _ = conn.send_datagram(req.encode());
                            }
                        }
                        Assembled::Resend(req) => {
                            // A datagram, not the control stream: it leaves
                            // now, behind nothing, and if it is lost the
                            // reassembler asks again.
                            if !loss.drop_one() {
                                let _ = conn.send_datagram(req.encode());
                            }
                        }
                    }
                }
                let s = reassembler.stats();
                if s.frames_rebuilt != last_stats.frames_rebuilt
                    || s.fragments_resent != last_stats.fragments_resent
                    || s.resend_requests != last_stats.resend_requests
                    || s.frames_given_up != last_stats.frames_given_up
                    || s.recovered != last_stats.recovered
                {
                    last_stats = s;
                    shared
                        .frames_rebuilt
                        .store(s.frames_rebuilt, Ordering::Relaxed);
                    shared
                        .packets_resent
                        .store(s.fragments_resent, Ordering::Relaxed);
                    shared
                        .resend_requests
                        .store(s.resend_requests, Ordering::Relaxed);
                    shared
                        .frames_given_up
                        .store(s.frames_given_up, Ordering::Relaxed);
                    shared.recovered.store(s.recovered, Ordering::Relaxed);
                }
                // Owed one, each wait is twice the last, to two seconds.
                let gap = match key_owed {
                    Some(asked) if !need_key => KEYFRAME_REQUEST_GAP * (1 << asked.min(3)),
                    _ => KEYFRAME_REQUEST_GAP,
                };
                if (need_key || (key_owed.is_some() && !shared.unseen()))
                    && last_request.is_none_or(|t| t.elapsed() >= gap)
                {
                    key_owed = key_owed.map(|asked| asked + 1);
                    last_request = Some(now);
                    shared.keyframe_requests.fetch_add(1, Ordering::Relaxed);
                    let _ = ctl_tx.try_send(Control::RequestKeyframe);
                }
                // Only mutate the Tokio timer wheel when no timer is armed,
                // when the deadline moved earlier, or when no deadline remains.
                let deadline = reassembler.next_deadline();
                match (deadline, armed) {
                    (None, Some(_)) => armed = None,
                    (Some(at), None) => {
                        armed = Some(at);
                        timer.as_mut().reset(at.into());
                    }
                    (Some(at), Some(cur)) if at < cur => {
                        armed = Some(at);
                        timer.as_mut().reset(at.into());
                    }
                    _ => {}
                }
            }
        }
    };

    let control_in = {
        let shared = shared.clone();
        let (offered, offered_444) = (options.codecs.clone(), options.codecs_444.clone());
        async move {
            // The clock offset comes from the probe with the shortest round
            // trip: the less time in flight, the less it can be wrong by.
            let mut best_rtt = u64::MAX;
            let mut probes = 0u32;
            // What the host last said its own screen shows.
            let mut showing: Option<pace_protocol::control::HostScreen> = None;
            // Whether the host last said it cannot read its screen.
            let mut unread = false;
            let mut steady = SteadyCursor::default();
            loop {
                let message = recv_control(&mut ctl_recv).await?;
                shared.last_heard_us.store(now_micros(), Ordering::Relaxed);
                match message {
                    None => {
                        return anyhow::Ok(Ending::new(
                            EndKind::Lost,
                            "The computer closed the session.",
                            true,
                        ));
                    }
                    // Its words, and the code it closes with, say why.
                    Some(Control::Bye { reason }) => {
                        return Err(NetError::Refused(reason).into());
                    }
                    Some(Control::Pong { t_us, peer_us }) => {
                        let now = now_micros();
                        let rtt = now.saturating_sub(t_us);
                        probes += 1;
                        // Forget the best now and then, so drift is followed.
                        if probes.is_multiple_of(60) {
                            best_rtt = u64::MAX;
                        }
                        if rtt <= best_rtt {
                            best_rtt = rtt;
                            let offset = peer_us as i64 - (t_us + rtt / 2) as i64;
                            shared.clock_offset_us.store(offset, Ordering::Relaxed);
                        }
                        shared.rtt_us.store(rtt, Ordering::Relaxed);
                    }
                    Some(Control::HostStats {
                        fps,
                        capture_ms,
                        encode_ms,
                        send_ms,
                        bitrate_kbps,
                        rate,
                        no_picture,
                        held_by,
                        codec_note,
                    }) => {
                        // A peer's word: plain text, cut short.
                        *shared.held_by.locked() = held_by
                            .map(|name| pace_protocol::text::shown_within(&name, 64).into_owned())
                            .filter(|name| !name.is_empty());
                        *shared.codec_note.locked() = codec_note
                            .map(|note| pace_protocol::text::shown_within(&note, 160).into_owned())
                            .filter(|note| !note.is_empty());
                        *shared.no_picture.locked() = no_picture;
                        shared.lagging.locked().rate(Some(rate), Instant::now());
                        *shared.host.locked() = HostStats {
                            fps,
                            capture_ms,
                            encode_ms,
                            send_ms,
                            bitrate_kbps,
                            rate: Some(rate),
                        };
                    }
                    Some(Control::Cursor {
                        width,
                        height,
                        hot_x,
                        hot_y,
                        rgba,
                    }) => {
                        // Sizes come from the network: checked before
                        // anything indexes the pixels.
                        if let Some((hot_x, hot_y)) = steady.hot(width, height, hot_x, hot_y, &rgba)
                        {
                            listener.cursor(CursorImage {
                                width,
                                height,
                                hot_x,
                                hot_y,
                                rgba,
                            });
                        }
                    }
                    Some(Control::PointerDrawn { drawn }) => {
                        shared.pointer_in_picture.store(drawn, Ordering::Relaxed);
                    }
                    Some(Control::Rumble {
                        slot,
                        low,
                        high,
                        ms,
                    }) => shared.gamepads.rumble(slot, low, high, ms),
                    Some(Control::PadFeatures {
                        slot,
                        motion,
                        touchpad,
                    }) => shared.gamepads.features(slot, motion, touchpad),
                    Some(Control::PadLight {
                        slot,
                        red,
                        green,
                        blue,
                    }) => shared.gamepads.light(slot, red, green, blue),
                    Some(Control::AtComputer { someone }) => {
                        shared.monitors.locked().at_computer(someone);
                    }
                    Some(Control::Upcoming(upcoming)) => {
                        let offered = match upcoming.chroma {
                            Chroma::Yuv420 => &offered,
                            Chroma::Yuv444 => &offered_444,
                        };
                        // With the decoder behind, or for something it never
                        // offered, nothing is opened ahead, and the host
                        // waits a moment for an answer that never comes.
                        if offered.contains(&upcoming.codec)
                            && upcoming.start.len() <= pace_protocol::control::Upcoming::START_MOST
                        {
                            let _ = to_decoder.try_send(Delivery::Upcoming(upcoming));
                        }
                    }
                    Some(Control::Monitors(list)) => {
                        shared.monitors.locked().listed(list.names_made_safe());
                    }
                    Some(Control::Viewers { viewers }) => {
                        // The host's words: plain text, cut short, and no
                        // more entries than a computer shows at once.
                        *shared.here.locked() = Some(
                            viewers
                                .into_iter()
                                .take(pace_protocol::control::MAX_VIEWERS)
                                .map(|v| Here {
                                    id: v.id,
                                    name: pace_protocol::text::shown_within(&v.name, 64)
                                        .into_owned(),
                                    you: v.you,
                                    guest: v.guest,
                                    seat: v.seat,
                                    screens: v.screens,
                                    unseen: v.unseen,
                                })
                                .collect(),
                        );
                    }
                    // A guest's seat changed: the owner gave or took
                    // back the keyboard and mouse, or the controller.
                    Some(Control::Seat(seat)) => {
                        if let Some(was) = &mut *shared.seat.locked() {
                            *was = seat;
                        }
                    }
                    Some(Control::MicrophoneState { on, why }) => {
                        let why = why.map(|why| pace_protocol::text::shown(&why).into_owned());
                        shared.mic.answered(on, why);
                    }
                    Some(Control::Showing {
                        screen,
                        shells,
                        unreadable,
                        untypeable,
                    }) => {
                        shared.pictures.locked().showing(
                            screen.into(),
                            unreadable.is_some(),
                            Instant::now(),
                        );
                        let was = showing.replace(screen);
                        let was_unread = std::mem::replace(&mut unread, unreadable.is_some());
                        // A screen that cannot be read is said with its
                        // reason, and said again once it can; what the
                        // screen is comes after, as for any other change.
                        let words = if unreadable.is_some() || (was_unread && was == Some(screen)) {
                            Some(pace_protocol::control::unreadable_notice(
                                &host_name,
                                unreadable.as_deref(),
                            ))
                        } else {
                            screen.notice(&host_name, was, shells, untypeable.as_deref())
                        };
                        if let Some([title, detail]) = words {
                            listener.showing(screen.into(), title, detail);
                        }
                    }
                    Some(Control::FocusHint {
                        editable,
                        password,
                        field,
                        rect,
                    }) => {
                        shared
                            .pictures
                            .locked()
                            .focus(editable && password, Instant::now());
                        let part = |v: u16| v as f64 / u16::MAX as f64;
                        listener.focus(FocusHint {
                            editable,
                            password,
                            field,
                            rect: rect.map(|[x, y, width, height]| FocusRect {
                                x: part(x),
                                y: part(y),
                                width: part(width),
                                height: part(height),
                            }),
                        })
                    }
                    Some(_) => {}
                }
            }
        }
    };

    let ping_shared = shared.clone();
    let control_out = async move {
        let mut ping = tokio::time::interval(Duration::from_millis(500));
        // A phone that slept does not say the pings it missed.
        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let msg = tokio::select! {
                Some(msg) = ctl_rx.recv() => msg,
                _ = ping.tick() => {
                    // A window or tab that settled at a new size.
                    ping_shared.display.locked().tell_view();
                    Control::Ping { t_us: now_micros() }
                }
            };
            send_control(&mut ctl_send, &msg).await?;
        }
        #[allow(unreachable_code)]
        anyhow::Ok(())
    };

    // Game controllers, announced afresh on every connection; their events
    // join the app's other input on the same stream.
    let (pad_tx, mut pad_rx) = mpsc::unbounded_channel();
    let pad_conn = conn.clone();
    let gamepads = shared
        .gamepads
        .serve(gamepad_answer, pad_tx, move |datagram| {
            // Too large or no room: the next reading replaces it.
            let _ = pad_conn.send_datagram(datagram);
        });

    let input_conn = conn.clone();
    let input_shared = shared.clone();
    let input_out = async move {
        let conn = input_conn;
        // What is pressed or typed while nothing arrives from the host is
        // dropped, never sent late: a key typed into a frozen picture
        // would otherwise reach the computer, Return and all, in one
        // burst when the link comes back. The banner says so
        // (`ended::quiet_banner`). Releases still go, so nothing stays
        // held there.
        let dropped = |event: &pace_protocol::input::InputEvent| {
            crate::reconnecting::dropped_while_quiet(event)
                && crate::ended::quiet(crate::reconnecting::silent_for(&input_shared))
        };
        let mut wire = Vec::with_capacity(256);
        // Controller states and relative motion go as datagrams, so a lost
        // packet holds back nothing behind it
        // (`pace_protocol::input::InputSplitter`).
        let mut splitter = InputSplitter::default();
        let mut send = |datagram| {
            // Too large or no room: the next state replaces it.
            let _ = conn.send_datagram(datagram);
        };
        loop {
            // The last motion total goes again shortly after motion stops,
            // so its loss is healed too.
            let repeat = splitter.next_repeat();
            let event = tokio::select! {
                event = input.recv() => match event {
                    Some(event) => event,
                    None => break,
                },
                Some(event) = pad_rx.recv() => event,
                () = async {
                    match repeat {
                        Some(at) => tokio::time::sleep_until(at.into()).await,
                        None => std::future::pending().await,
                    }
                } => {
                    splitter.repeat(Instant::now(), &mut send);
                    continue;
                }
            };
            wire.clear();
            // Everything already queued goes in one write.
            let mut next = Some(event);
            while let Some(event) = next {
                if !dropped(&event) {
                    splitter.push(&event, &mut wire, &mut send);
                }
                next = input.try_recv().ok().or_else(|| pad_rx.try_recv().ok());
            }
            splitter.flush(&mut send);
            if !wire.is_empty() {
                input_stream
                    .write_all(&wire)
                    .await
                    .context("sending input")?;
            }
        }
        // The app closed the session: a deliberate goodbye.
        anyhow::Ok(())
    };

    // A guest shares nothing with the computer, and the computer would
    // refuse the channel: it is never opened.
    let is_guest = options.guest.is_some();
    let sharing = async {
        if is_guest {
            return std::future::pending().await;
        }
        crate::share::run(
            &conn,
            share,
            shared.clipboard.watch(),
            &shared.unfocused,
            &shared.claimer,
            listener,
        )
        .await
    };

    // A session that hears nothing tries a fresh handshake beside it
    // (`PROBE_AFTER`). Not a guest's: a computer's guest door hears a
    // connection that proves no invite as a stranger's knock.
    let probing = {
        let (shared, addr, trust) = (shared.clone(), options.addr, options.trust.clone());
        async move {
            if is_guest {
                return std::future::pending().await;
            }
            loop {
                tokio::time::sleep(PROBE_EVERY).await;
                if crate::reconnecting::silent_for(&shared) < PROBE_AFTER {
                    continue;
                }
                let tried = Instant::now();
                let fresh = pace_network::reconnect::attempt(
                    addr,
                    identity,
                    trust.clone(),
                    pace_network::reconnect::ANSWER,
                )
                .await;
                if let Ok(Ok(fresh)) = fresh {
                    fresh
                        .conn
                        .close(0u32.into(), pace_protocol::control::VIEWER_BACK);
                    // The session heard from the host meanwhile: it is the
                    // link that was slow, and the session goes on.
                    let silent = crate::reconnecting::silent_for(&shared);
                    if silent >= PROBE_AFTER {
                        tracing::info!(
                            "nothing from the host for {} ms, and it answered a fresh handshake in                              {} ms: connecting again",
                            silent.as_millis(),
                            tried.elapsed().as_millis()
                        );
                        return;
                    }
                }
            }
        }
    };

    tokio::select! {
        biased;
        r = video_in => r.map(|()| Ending::left()),
        r = input_out => r.map(|()| Ending::left()),
        () = gamepads => Ok(Ending::left()),
        r = control_in => r,
        r = control_out => r.map(|()| Ending::left()),
        () = sharing => Ok(Ending::left()),
        () = probing => Ok(Ending::new(
            EndKind::Lost,
            format!(
                "{} answered a new connection while this one heard nothing: it restarted, or \
                 its network changed.",
                options.target
            ),
            true,
        )),
        () = shared.redial.notified() => {
            // Closed before this side's streams end, so the host reads why
            // the session ended rather than only that its streams did: it
            // keeps what it had for this device.
            conn.close(0u32.into(), pace_protocol::control::VIEWER_BACK);
            Ok(Ending {
                redial: true,
                ..Ending::new(EndKind::Other, "Connecting again.", true)
            })
        }
    }
}

/// Simulated loss, for testing recovery. Independent drops, or bursts from
/// a two-state (Gilbert) model with the same average rate: real links lose
/// runs of packets, which parity sized for scattered losses cannot cover.
struct LossSim {
    percent: f32,
    burst: f32,
    in_burst: bool,
    dice: Dice,
}

impl LossSim {
    fn new(percent: f32, burst: f32) -> Self {
        Self {
            percent: percent.clamp(0.0, 99.0),
            burst: burst.max(1.0),
            in_burst: false,
            dice: Dice(now_micros() | 1),
        }
    }

    /// Whether to lose the next packet.
    fn drop_one(&mut self) -> bool {
        if self.percent <= 0.0 {
            return false;
        }
        if self.burst <= 1.0 {
            return self.dice.percent() < self.percent;
        }
        // A burst ends with chance 1/burst per packet, so bursts average
        // `burst` packets; one starts at the rate that makes the long-run
        // share of lost packets `percent`.
        let p = self.percent / 100.0;
        let switch = if self.in_burst {
            1.0 / self.burst
        } else {
            p / (self.burst * (1.0 - p))
        };
        if self.dice.percent() / 100.0 < switch {
            self.in_burst = !self.in_burst;
        }
        self.in_burst
    }
}

/// A small pseudo-random source for simulated loss. Not for anything that
/// needs to be unpredictable.
struct Dice(u64);

impl Dice {
    /// A value from 0 up to, not including, 100.
    fn percent(&mut self) -> f32 {
        // xorshift64
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % 100_000) as f32 / 1000.0
    }
}
