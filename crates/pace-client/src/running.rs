//! Starting a session and running it: the connection, the frames handed
//! to the app's decoder, and what it says while no picture comes.

use super::*;
use pace_cli::for_ai::Trouble;
use pace_network::lock::Locked;

/// How a host's name becomes an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lookup {
    /// The system's resolver, which on a phone on the tailnet knows the
    /// tailnet's names.
    System,
    /// Among the tailnet's devices first, so a name cannot land on a
    /// machine of the same name on the local network; then ordinary DNS.
    Tailnet,
}

/// Everything a session is started with.
pub(crate) struct Start {
    pub name: String,
    pub address: String,
    pub options: ConnectOptions,
    pub codecs: Vec<Codec>,
    pub codecs_444: Vec<Codec>,
    pub codecs_hw: Vec<Codec>,
    pub scaled_hevc: bool,
    pub h264_recovery: bool,
    /// The H.264 decoder shows only Constrained Baseline at once
    /// (`Hello::h264_baseline`).
    pub h264_baseline: bool,
    pub gamepads: bool,
    pub focus_hints: bool,
    pub remembered: Option<monitors::Remembered>,
    /// Where a screen of this device's size and the privacy screen are
    /// remembered per computer.
    pub screens: Option<monitors::Screens>,
    /// What to show and whether to blank the computer's own monitors,
    /// asked for this session whatever is remembered; `None` for what is
    /// remembered.
    pub show: Option<pace_protocol::monitor::Shown>,
    pub privacy: Option<bool>,
    pub loss: (f32, f32),
    pub lookup: Lookup,
    /// Connect even if the address is neither on a tailnet nor this
    /// machine.
    pub any_address: bool,
    /// The screen's size is given either way round, and the host hears it
    /// turned to landscape: a phone, which turns to fit the picture.
    pub landscape: bool,
    /// The session is a guest's: the invite's link, read (or why it could
    /// not be), and the name this device gives itself.
    pub guest: Option<Result<net::Guest, String>>,
    /// The session is an AI agent's, by the name it gives
    /// (`Hello::agent`).
    pub agent: Option<String>,
}

/// Starts a session for `seat`. Returns at once.
pub(crate) fn start(
    seat: Arc<dyn Seat>,
    start: Start,
    listener: Arc<dyn SessionListener>,
    sink: Box<dyn FrameSink>,
) -> Arc<Session> {
    let sound = if start.options.sound {
        match sound::Sound::new() {
            Ok(sound) => Some(Arc::new(sound)),
            Err(e) => {
                tracing::warn!("no sound: {e}");
                None
            }
        }
    } else {
        None
    };
    let shared = Arc::new(net::Shared {
        sound,
        device_ask: Mutex::new((
            start.options.max_fps,
            start.options.bitrate_kbps,
            start.options.screen_fps,
        )),
        // The computer of a guest's visit is someone else's, and an agent's
        // session is nobody's to look back on.
        pictures: Mutex::new(crate::pictures::Gate::new(
            start.guest.is_some() || start.agent.is_some(),
        )),
        ..Default::default()
    });
    {
        let mut m = shared.monitors.locked();
        (m.wanted, m.privacy) = (start.show.clone(), start.privacy);
        m.second_screen = start.options.second_screen;
    }
    let (input_tx, input_rx) = mpsc::unbounded_channel();
    let (ask_tx, ask_rx) = mpsc::unbounded_channel();
    let (wake_tx, wake_rx) = mpsc::unbounded_channel();
    let (rouse_tx, rouse_rx) = mpsc::unbounded_channel();
    let (share_tx, share_rx) = mpsc::unbounded_channel();
    let (frame_tx, frame_rx) = mpsc::channel::<net::Delivery>(net::FRAMES_WAITING);
    let session = Arc::new(Session {
        input: Mutex::new(Some(input_tx)),
        asks: ask_tx.clone(),
        wake: wake_tx,
        rouse: rouse_tx,
        share: share_tx,
        shared: shared.clone(),
        meter: Arc::new(Mutex::new(Meter::new())),
        pointer: Mutex::new(Pointer::default()),
        cmd_as_ctrl: std::sync::atomic::AtomicBool::new(false),
        control_swapped: std::sync::atomic::AtomicBool::new(false),
        shown: here::Shown::of(seat.fleet().load().ok().flatten().as_ref()),
        held_back: Mutex::default(),
        pasted_at: Mutex::default(),
        pictures: seat.pictures(),
    });
    // Its words call it as people named it ("Family PC").
    let shown = session.shown.name(&shown_name(
        &start.name,
        &start.address,
        start.guest.is_some(),
    ));
    // How it is reached is said once it is known; an address and port
    // mean nothing to a person.
    listener.state_changed(crate::ended::connecting(&shown, ""));
    // Frames go to the app from a thread of their own, for the whole
    // session, so a slow listener holds up the queue of frames, not
    // the network.
    {
        let meter = session.meter.clone();
        let shared = shared.clone();
        let h264_recovery = start.h264_recovery;
        let _ = std::thread::Builder::new()
            .name("pace-frames".into())
            .spawn(move || deliver_frames(frame_rx, sink, meter, &shared, ask_tx, h264_recovery));
    }
    let outer_listener = listener.clone();
    let channels = net::Channels {
        frames: frame_tx,
        input: input_rx,
        asks: ask_rx,
        share: share_rx,
    };
    // The task holds the queues' far ends, not the session: when the
    // app lets go of the session, its input queue closes and it ends.
    // On a thread of this session's own while there is one to have,
    // and its connection is made there, every reconnect too: each batch
    // of packets then passes from QUIC to the session without waking
    // another thread, and nothing this session waits for while it
    // connects holds up another that is streaming
    // (`pace_network::QuicThread`).
    let thread = pace_network::QuicThread::for_session();
    let guest = start.guest.is_some();
    let known = shared.clone();
    let inner = thread.clone().spawn({
        let (shown, known) = (shown.clone(), known.clone());
        let member = start.name.clone();
        async move {
            // The thread is this session's for as long as it runs.
            let _thread = thread;
            let _streaming = pace_network::frame_path::Streaming::begin();
            let ending = run(
                seat,
                start,
                shared,
                listener.clone(),
                channels,
                wake_rx,
                rouse_rx,
            )
            .await
            .unwrap_or_else(net::Ending::left);
            net::note_turned_away(&member, Some(&ending));
            listener.state_changed(ended(ending, &shown, &known, guest));
        }
    });
    // A bug that panics inside the session must still end it, or the
    // app would wait on "Connecting" forever.
    runtime().spawn(async move {
        if let Err(e) = inner.await
            && e.is_panic()
        {
            let bug = net::Ending::other(
                "A bug in Pace Remote stopped it. Open it again, and report the bug if it keeps \
                 happening.",
            )
            .titled(format!("The session with {shown} stopped"))
            .offering(net::Step::OpenAgain)
            .about(Trouble::Bug);
            outer_listener.state_changed(ended(bug, &shown, &known, guest));
        }
    });
    session
}

/// What a session called `name` at `address` is called in its words: a
/// guest's computer has no name of its own here.
fn shown_name(name: &str, address: &str, guest: bool) -> String {
    match name.trim() {
        "" if guest => "the computer".to_owned(),
        "" => hosts::normalize(address).unwrap_or_else(|_| address.to_owned()),
        _ => name.to_owned(),
    }
}

/// The state of a session with `shown` that ended as `ending` says.
/// `known` is what the session learned, for Copy for AI.
fn ended(ending: net::Ending, shown: &str, known: &net::Shared, guest: bool) -> SessionState {
    SessionState::Ended {
        panel: crate::ended::EndedPanel {
            for_ai: crate::for_ai::ended(known, guest, ending.trouble),
            ..crate::ended::panel(&ending, shown)
        },
        kind: ending.kind,
        message: ending.message,
    }
}

/// Resolves once the app has let go of the session (its input queue
/// closed); what it sends meanwhile is thrown away.
async fn left(input: &mut mpsc::UnboundedReceiver<InputEvent>) {
    while input.recv().await.is_some() {}
}

/// Connects, and reconnects while it is worth it. Returns why the
/// session ended, or `None` when the app left it.
pub(super) async fn run(
    seat: Arc<dyn Seat>,
    start: Start,
    shared: Arc<net::Shared>,
    listener: Arc<dyn SessionListener>,
    mut channels: net::Channels,
    mut wake: mpsc::UnboundedReceiver<()>,
    mut rouse: mpsc::UnboundedReceiver<()>,
) -> Option<net::Ending> {
    let Start {
        name,
        address,
        options,
        codecs,
        codecs_444,
        codecs_hw,
        scaled_hevc,
        h264_recovery,
        h264_baseline,
        gamepads,
        focus_hints,
        remembered,
        screens,
        show: _,
        privacy: _,
        loss,
        lookup,
        any_address,
        landscape,
        guest,
        agent,
    } = start;
    let wake_first = options.wake;
    let guest = match guest {
        Some(Ok(guest)) => Some(guest),
        Some(Err(message)) => {
            return Some(net::Ending::new(EndKind::Other, message, false));
        }
        None => None,
    };
    // `shown` is what it is looked up by; `called`, what the words call
    // it, as people named it.
    let shown = shown_name(&name, &address, guest.is_some());
    let target = hosts::normalize(&address).unwrap_or(address);
    let fleet = seat.fleet();
    let called = here::Shown::of(fleet.load().ok().flatten().as_ref()).name(&shown);
    // The roster decides which hosts to trust, after the fleet
    // exchange: a device in no fleet trusts none. (A guest trusts the
    // one computer that proves its invite, and has no need of a fleet.)
    if guest.is_none() && !matches!(fleet.load(), Ok(Some(_))) {
        return Some(
            net::Ending::new(
                EndKind::NotInFleet,
                "Choose Join a Fleet, and show its code to an admin device.",
                false,
            )
            .titled("This device isn't in a fleet yet")
            .about(Trouble::NotInAFleet),
        );
    }
    // The computer being opened must prove the key the roster lists for
    // it, whichever way it was reached: any other host of the fleet is
    // not it. A guest has its invite's proof instead, and an address the
    // roster does not know is judged by the fleet exchange.
    let roster_key = if guest.is_none() {
        ways::roster_key(&fleet, &shown, &target)
    } else {
        None
    };
    // Whether the fleet knows how to wake it, for Wake where nothing
    // answers; and whether this device is waking it now, here or from
    // another program (Wake in a menu, `pace wake`): a session opened
    // meanwhile waits for it, as long as a wake takes.
    let wakeable = seat.waker().is_some()
        && roster_key.is_some_and(|key| pace_cli::wake::can_wake(&fleet, &key));
    let no_sender =
        roster_key.and_then(|key| pace_cli::wake::no_sender_words(&fleet, &key, &called));
    let being_woken = || roster_key.and_then(|key| pace_network::wake::waking_since(&fleet, &key));
    // Woken first, when its person chose Wake.
    if wake_first && guest.is_none() {
        let asking = {
            let (listener, called) = (listener.clone(), called.clone());
            move |asked| listener.state_changed(crate::ended::waking(&called, asked))
        };
        listener.state_changed(crate::ended::waking(&called, WAKE_FINDING.to_owned()));
        tokio::select! {
            woke = waking::wake(&seat, &shown, &called, asking) => {
                if let Err(ending) = woke {
                    return Some(ending);
                }
            }
            () = left(&mut channels.input) => return None,
        }
        listener.state_changed(crate::ended::connecting(&called, ""));
    }
    // Wherever the computer is reached: over the tailnet, or on the local
    // network (`ways`). Both lookups begin with the tailnet's own names.
    // A guest goes where its invite says, the first place first.
    let _ = lookup;
    let found = match &guest {
        Some(guest) => {
            // Which Tailscale this device uses, for a tailnet address.
            pace_network::tailnet::choose_lately(fleet.path()).await;
            let addr = guest.link.at[0];
            ways::Found {
                addr,
                way: pace_network::reach::way_to(addr, pace_network::tailnet::built_in().is_some()),
            }
        }
        None => loop {
            let message =
                match ways::find(&fleet, &seat.identity(), &shown, &target, any_address).await {
                    Ok(found) => break found,
                    Err(message) => message,
                };
            // Not to be found while it wakes: looked for again.
            if let Some(ago) = being_woken() {
                listener.state_changed(crate::ended::waiting_for_wake(&called, ago));
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_secs(2)) => {}
                    () = left(&mut channels.input) => return None,
                }
                continue;
            }
            let ending =
                net::Ending::new(EndKind::Unreachable, message, false).about(Trouble::NotFound);
            return Some(if wakeable {
                net::Ending {
                    message: format!("{} If it's asleep, Wake starts it.", ending.message),
                    ..ending.offering(net::Step::Wake)
                }
            } else {
                ending.offering(net::Step::TryAgain)
            });
        },
    };
    if guest.is_none() {
        listener.state_changed(crate::ended::connecting(
            &called,
            crate::ended::reached(found.way),
        ));
    }
    let mut options = net::Options {
        target: called,
        addr: found.addr,
        way: found.way,
        wakeable,
        no_sender,
        trust: roster_key.map_or(ServerTrust::FirstUse, ServerTrust::Pinned),
        roster_pin: roster_key.is_some(),
        own: seat.identity().fingerprint(),
        fleet: seat.fleet(),
        name: options.device_name,
        codecs,
        codecs_444,
        codecs_hw,
        codec_asked: options.asked_codec.map(Codec::from),
        picture: options.picture,
        scaled_hevc,
        h264_recovery,
        h264_baseline,
        gamepads,
        focus_hints,
        agent,
        remembered,
        loss,
        sound: shared.sound.clone(),
        display: (options.display_width > 0 && options.display_height > 0)
            .then_some([options.display_width, options.display_height]),
        landscape,
        scale: match options.display_scale {
            0 => 100,
            scale => scale,
        },
        screens,
        take_over: options.take_over,
        upright: landscape && options.display_height > options.display_width,
        guest,
    };
    // A guest's invite names several places: each is tried in turn until
    // one answers, and that one is kept.
    let places: Vec<std::net::SocketAddr> = options
        .guest
        .as_ref()
        .map(|guest| guest.link.at.clone())
        .unwrap_or_default();
    let mut place = 0;

    let mut worked = false;
    let mut attempts = pace_network::reconnect::Attempts::default();
    let mut nudges = pace_network::reconnect::Nudges::new();
    // Why the session that worked dropped, and since when nothing has
    // arrived from the computer, kept through the attempts.
    let mut cause: Option<String> = None;
    let mut quiet_since: Option<std::time::SystemTime> = None;
    // Whether the fleet was asked about a key the roster did not expect.
    let mut asked_fleet = false;
    // Since when a guest that was in has not been let back in.
    let mut out_since: Option<Instant> = None;
    loop {
        if attempts.reconnecting() && options.guest.is_none() {
            // Look the host up again, as the first connect did: a name
            // may point somewhere else now. Where nothing answers, the
            // last address is tried again.
            if let Ok(found) = ways::find(
                &seat.fleet(),
                &seat.identity(),
                &shown,
                &target,
                any_address,
            )
            .await
                && found.addr != options.addr
            {
                tracing::info!(
                    "{target} is now at {}, over {}",
                    found.addr,
                    found.way.words()
                );
                (options.addr, options.way) = (found.addr, found.way);
            }
        }
        let started = Instant::now();
        let mut welcomed_key = None;
        let identity = seat.identity();
        let connection = net::connection(
            &options,
            &identity,
            &shared,
            &mut channels,
            &listener,
            if !worked && places.len() > 1 {
                Some(guest::PLACE_PATIENCE)
            } else {
                attempts.reconnecting().then(|| attempts.patience())
            },
            |info| {
                welcomed_key = Some(info.host_key);
                let codec = match info.codec {
                    Codec::Hevc => VideoCodec::Hevc,
                    Codec::Av1 => VideoCodec::Av1,
                    Codec::H264 => VideoCodec::H264,
                };
                listener.state_changed(SessionState::Connected {
                    info: StreamInfo {
                        host_name: info.host_name,
                        host_key: info.host_key.to_string(),
                        codec,
                        width: info.width,
                        height: info.height,
                        fps: info.fps,
                        bitrate_kbps: info.bitrate_kbps,
                        encoder: info.encoder,
                        fleet_member: info.member,
                        host_os: info.os,
                        sound_off: info.sound_off,
                    },
                });
            },
        );
        // A sleep longer than the host waits ends the connection now.
        let ending = tokio::select! {
            ending = connection => ending,
            ending = reconnecting::slept_past_idle(&options.target) => ending,
        };
        // Taking over was the first attempt's: a reconnect is this
        // device's own place.
        options.take_over = false;
        if welcomed_key.is_some() {
            out_since = None;
        } else if worked {
            out_since.get_or_insert_with(Instant::now);
        }
        if let Some(key) = welcomed_key {
            worked = true;
            net::note_turned_away(&name, None);
            // Reconnect to exactly the host that was just shown.
            options.trust = ServerTrust::Pinned(key);
            options.roster_pin = false;
            attempts.worked(started.elapsed());
            (cause, quiet_since) = (None, None);
        }
        // A computer set up again has a new key, which this device's
        // roster may not have heard of. Only a newer roster the root key
        // signed can change what is expected, so ask once and go by it.
        if ending.wrong_key && !worked && !asked_fleet {
            asked_fleet = true;
            let _ = tokio::time::timeout(
                Duration::from_secs(6),
                fleet::exchange_checked(
                    seat.fleet(),
                    seat.identity(),
                    target.clone(),
                    String::new(),
                ),
            )
            .await;
            if let Some(key) = ways::roster_key(&seat.fleet(), &shown, &target)
                && !matches!(options.trust, ServerTrust::Pinned(was) if was == key)
            {
                tracing::info!("the fleet's roster now lists another key for {target}");
                options.trust = ServerTrust::Pinned(key);
                continue;
            }
        }
        // Asked to come back with another preset: at once, and with no word
        // of a dropped link.
        if ending.redial {
            continue;
        }
        if ending.kind == EndKind::Closed && !ending.retry && channels.input.is_closed() {
            return None;
        }
        // Nothing answered at this place of a guest's invite: the next.
        if !worked && ending.kind == EndKind::Unreachable && !places.is_empty() {
            place += 1;
            match places.get(place) {
                Some(next) => {
                    options.addr = *next;
                    continue;
                }
                None => {
                    return Some(
                        net::Ending::new(
                            EndKind::Unreachable,
                            net::guest_unreachable(&options.target),
                            false,
                        )
                        .about(Trouble::GuestNoAnswer),
                    );
                }
            }
        }
        // A computer that is being woken is waited for, as long as a wake
        // takes, and says so.
        if !worked
            && ending.kind == EndKind::Unreachable
            && let Some(ago) = being_woken()
        {
            listener.state_changed(crate::ended::waiting_for_wake(&options.target, ago));
            tokio::select! {
                () = tokio::time::sleep(Duration::from_secs(2)) => {}
                () = left(&mut channels.input) => return None,
            }
            continue;
        }
        // A connection that never worked is not retried: the address,
        // the host or the network is wrong, and waiting will not fix it.
        if !ending.retry || !worked {
            return Some(ending);
        }
        // A guest kept out this long is not let back in: a computer that
        // restarted holds none of its invites, so trying on would show
        // "Reconnecting" until the invite's end.
        if options.guest.is_some()
            && out_since.is_some_and(|since| since.elapsed() >= guest::OUT_PATIENCE)
        {
            return Some(
                net::Ending::new(
                    EndKind::Unreachable,
                    guest::not_back_words(&options.target),
                    false,
                )
                .about(Trouble::GuestNoAnswer),
            );
        }
        // Unanswered attempts while the link is down come one after
        // another; each starts its handshake afresh.
        let failure = reconnecting::failure(&ending, &options.target);
        let unanswered = matches!(failure, pace_network::reconnect::Failure::NoAnswer);
        let (attempt, wait) = attempts.failed(failure);
        let reason = reconnecting::reason(&mut cause, ending.message);
        // Since nothing arrived, not since the session noticed: a lost
        // link is noticed only once it has been quiet for a while.
        let since = *quiet_since.get_or_insert_with(|| reconnecting::last_heard(&shared));
        tracing::info!("{reason}; reconnecting in {wait:?} (attempt {attempt})");
        listener.state_changed(SessionState::Reconnecting {
            banner: crate::ended::reconnecting_banner(
                &options.target,
                &reason,
                since,
                // Nothing answers: it may be asleep.
                if options.wakeable && unanswered {
                    crate::ended::WakeOffer::Offer
                } else {
                    crate::ended::WakeOffer::No
                },
            ),
            reason,
            attempt,
            wait_ms: wait.as_millis() as u64,
        });
        // A closed input queue means the app left.
        let next = reconnecting::wait(
            wait,
            started,
            &mut nudges,
            &mut wake,
            &mut rouse,
            &mut channels.input,
        )
        .await?;
        if next == reconnecting::Next::Wake {
            // Woken from the banner: it says so, and the next attempt
            // comes once the computer answers, or at Reconnect Now.
            // No attempt runs meanwhile: Reconnect Now stays pressable,
            // and stops waiting for the wake.
            let asking = |reason: String| SessionState::Reconnecting {
                banner: crate::ended::reconnecting_banner(
                    &options.target,
                    &reason,
                    since,
                    crate::ended::WakeOffer::Waking,
                ),
                reason,
                attempt,
                wait_ms: pace_cli::wake::DEFAULT_WAIT.as_millis() as u64,
            };
            listener.state_changed(asking(WAKE_FINDING.to_owned()));
            let say = {
                let listener = listener.clone();
                move |asked| listener.state_changed(asking(asked))
            };
            tokio::select! {
                woke = waking::wake(&seat, &shown, &options.target, say) => {
                    if let Err(ending) = woke {
                        cause = Some(format!("{}. {}", ending.title, ending.message));
                    }
                }
                Some(()) = wake.recv() => {}
                () = left(&mut channels.input) => return None,
            }
        }
    }
}

/// What a wake says before it has asked anyone.
const WAKE_FINDING: &str = "Finding a computer of your fleet that can wake it.";

/// Hands the stream to the app's decoder, in order, on a thread of its
/// own. A frame the decoder could not take asks the host for a keyframe;
/// one it took is what the connection's receiver reports name. A frame
/// that waited [`keeping_up::SKIP_PAST`] for the decoder skips to the
/// present: it and what waits behind it are dropped, and the host asked
/// for a frame that skips them.
fn deliver_frames(
    mut rx: mpsc::Receiver<net::Delivery>,
    mut sink: Box<dyn FrameSink>,
    meter: Arc<Mutex<Meter>>,
    shared: &net::Shared,
    asks: mpsc::UnboundedSender<net::Ask>,
    h264_recovery: bool,
) {
    pace_network::frame_path::raise(pace_network::frame_path::Work::Picture);
    let mut decoded = net::Decoded::default();
    let mut skip = keeping_up::Skip::default();
    while let Some(delivery) = rx.blocking_recv() {
        match delivery {
            // Every connection starts a new stream, maybe in another codec.
            net::Delivery::Stream(codec, chroma, size, its_decoded) => {
                decoded = its_decoded;
                skip.from = None;
                sink.stream(codec, chroma, size);
                let mut meter = meter.locked();
                (meter.stream_since, meter.shown) = (Some(Instant::now()), false);
                meter.undecodable = None;
            }
            net::Delivery::Upcoming(upcoming) => {
                let ready = UpcomingReady {
                    asks: asks.clone(),
                    id: upcoming.id,
                };
                sink.upcoming(upcoming, ready);
            }
            net::Delivery::Frame(frame, received_us) => {
                meter
                    .locked()
                    .received(frame.data.len(), frame.meta.capture_us);
                let (meta, now) = (frame.meta, Instant::now());
                // Skipping: nothing goes to the decoder until a frame that
                // starts its chain again without what was dropped.
                if let Some(from) = skip.from {
                    if !from.answered_for(h264_recovery, &meta) {
                        shared.backlog.locked().dropped(meta.capture_us);
                        continue;
                    }
                    skip.from = None;
                }
                // How long it waited for the decoder to take it: what a
                // skip saves.
                let waited = Duration::from_micros(now_micros().saturating_sub(received_us));
                if skip.now(waited, meta.keyframe, now) {
                    tracing::info!(
                        "frame {} waited {} ms for the decoder: skipping to the present",
                        meta.frame,
                        waited.as_millis()
                    );
                    skip.from = Some(pace_protocol::video::RecoveryRequest {
                        stream: meta.stream,
                        from: meta.frame,
                        resending: false,
                    });
                    shared.backlog.locked().dropped(meta.capture_us);
                    shared.lagging.locked().skipped(now);
                    let _ = asks.send(net::Ask::SkipFrom(meta, decoded.clone()));
                    continue;
                }
                let taken = sink.frame(frame, received_us);
                if taken.decoded {
                    decoded.took(meta.stream, meta.frame);
                    if taken.pictured {
                        shared.backlog.locked().finished(meta.capture_us);
                    }
                } else {
                    shared.backlog.locked().dropped(meta.capture_us);
                }
                if taken.want_key {
                    let _ = asks.send(net::Ask::Keyframe);
                }
            }
        }
    }
}

/// The answer to a change the host said is coming
/// ([`FrameSink::upcoming`]): given once a decoder is open for it, or none
/// is needed.
pub struct UpcomingReady {
    asks: mpsc::UnboundedSender<net::Ask>,
    id: u32,
}

impl UpcomingReady {
    /// The host may change the stream.
    pub fn say(self) {
        let _ = self.asks.send(net::Ask::Ready(self.id));
    }
}

/// Rates and latency, kept for `stats`.
pub(super) struct Meter {
    pub(super) since: Instant,
    pub(super) frames: u64,
    pub(super) bytes: u64,
    /// The frames and kilobits a second of the last whole count.
    pub(super) last_rates: (f64, f64),
    /// When this connection's stream began, and whether the app has shown
    /// a frame of it.
    pub(super) stream_since: Option<Instant>,
    pub(super) shown: bool,
    /// Latency of the last frames shown, in microseconds, with when each
    /// showed: only the last few seconds count.
    pub(super) latency_us: VecDeque<(Instant, u64)>,
    /// The last frames handed to the decoder: what each was captured at,
    /// and when it was handed over. A fixed ring, so nothing allocates
    /// per frame.
    pub(super) handed: [(u64, Option<Instant>); HANDED],
    pub(super) handed_next: usize,
    /// The delay the bar showed when frames last moved, kept while the
    /// screen is still.
    pub(super) last_delay_ms: f64,
    /// Frames that would not decode, while none has shown since.
    pub(super) undecodable: Option<Undecodable>,
    /// The refresh rate the device's screen is asked for.
    pub(super) panel: crate::preset::PanelRate,
}

/// Frames that arrive and will not decode: why the last one failed, when
/// the first did, and when the last did.
pub(super) struct Undecodable {
    pub(super) why: String,
    pub(super) since: Instant,
    pub(super) last: Instant,
}

impl Undecodable {
    /// Why, once it has gone on long enough to say and is still going on.
    /// One frame that failed as its computer went away is not a stream
    /// that can't be decoded: nothing arrives after it, and whatever comes
    /// next starts a new stream.
    pub(super) fn said(&self) -> Option<&str> {
        (self.since.elapsed() >= NO_PICTURE && self.last.elapsed() < STILL_FAILING)
            .then_some(self.why.as_str())
    }
}

/// About two seconds of frames at 60 per second.
pub(super) const LATENCY_WINDOW: usize = 120;

/// How long a latency counts toward the bar's delay.
pub(super) const LATENCY_KEPT: Duration = Duration::from_secs(3);

/// The frames remembered as handed to the decoder.
pub(super) const HANDED: usize = 8;

/// A frame shown this long after it was handed over, once a later frame
/// had arrived, was held by the decoder until the next one came (a still
/// screen sends one now and then): its wait is the screen's stillness, not
/// the connection's delay, and the bar leaves it out.
const HELD_PAST: Duration = Duration::from_millis(150);

/// A connection that has shown no picture this long says so: a host sends
/// its first picture within a second.
const NO_PICTURE: Duration = Duration::from_secs(4);

/// A stream that can't be decoded fails again at each keyframe, and a
/// decoder asks for one a second: past this, the failures have stopped.
const STILL_FAILING: Duration = Duration::from_secs(3);

/// A sentence for a stream from `host` that arrives and will not decode
/// here.
pub(crate) fn cannot_decode_words(host: &str, why: &str) -> String {
    format!(
        "{host} is sending a picture, but this device can't decode it ({why}). Disconnect and \
         open it again. If it happens again, try another Video Codec in Settings."
    )
}

/// `Session::no_picture`'s words: what `host` said is producing nothing,
/// or how long a stream that began at `unshown_since` has shown nothing.
pub(super) fn no_picture_words(
    host: &str,
    said: Option<&pace_protocol::control::NoPicture>,
    unshown_since: Option<Instant>,
) -> String {
    let waited = unshown_since.map(|since| since.elapsed());
    match (said, waited) {
        (None, waited) if waited.is_none_or(|waited| waited < NO_PICTURE) => String::new(),
        (said, waited) => {
            let seconds = waited.map_or(0, |waited| waited.as_secs());
            pace_protocol::guest::words::no_picture(host, said, seconds).detail
        }
    }
}

impl Meter {
    pub(super) fn new() -> Self {
        Self {
            since: Instant::now(),
            frames: 0,
            bytes: 0,
            last_rates: (0.0, 0.0),
            stream_since: None,
            shown: false,
            latency_us: VecDeque::with_capacity(LATENCY_WINDOW),
            handed: [(0, None); HANDED],
            handed_next: 0,
            last_delay_ms: 0.0,
            undecodable: None,
            panel: crate::preset::PanelRate::default(),
        }
    }

    /// The frames a second and kilobits a second since the last count, or
    /// the last count's while this one is too young to say.
    pub(crate) fn rates(&self) -> (f64, f64) {
        let seconds = self.since.elapsed().as_secs_f64();
        if seconds < 0.5 {
            return self.last_rates;
        }
        (
            self.frames as f64 / seconds,
            self.bytes as f64 * 8.0 / 1000.0 / seconds,
        )
    }

    /// The device shows this session again, which was sent no video: the
    /// wait for a stream's first picture starts now.
    pub(super) fn seen_again(&mut self) {
        self.stream_since = self.stream_since.map(|_| Instant::now());
    }

    pub(super) fn received(&mut self, bytes: usize, capture_us: u64) {
        self.frames += 1;
        self.bytes += bytes as u64;
        self.handed[self.handed_next] = (capture_us, Some(Instant::now()));
        self.handed_next = (self.handed_next + 1) % HANDED;
    }

    /// Whether the frame captured at `capture_us`, shown `now`, waited in
    /// the decoder for a later frame to push it out ([`HELD_PAST`]).
    pub(super) fn held_for_next(&self, capture_us: u64, now: Instant) -> bool {
        let Some(at) = self
            .handed
            .iter()
            .find_map(|&(c, at)| (c == capture_us).then_some(at).flatten())
        else {
            return false;
        };
        let later = self
            .handed
            .iter()
            .any(|&(_, other)| other.is_some_and(|o| o > at));
        later && now.saturating_duration_since(at) > HELD_PAST
    }

    /// The delay the Session Bar shows beside the Meter: the middle of the
    /// last few seconds' frames, else what it was when the picture last
    /// moved.
    pub(crate) fn delay_ms(&mut self, now: Instant) -> f64 {
        while self
            .latency_us
            .front()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) > LATENCY_KEPT)
        {
            self.latency_us.pop_front();
        }
        if self.latency_us.len() >= 3 {
            let mut recent: Vec<u64> = self.latency_us.iter().map(|(_, l)| *l).collect();
            recent.sort_unstable();
            self.last_delay_ms = Self::percentile(&recent, 0.5);
        }
        self.last_delay_ms
    }

    pub(super) fn percentile(sorted: &[u64], p: f64) -> f64 {
        if sorted.is_empty() {
            return 0.0;
        }
        let i = ((sorted.len() - 1) as f64 * p).round() as usize;
        sorted[i] as f64 / 1000.0
    }
}
