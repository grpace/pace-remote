//! One viewer's session: its handshake, then its own jobs side by side.
//! The screen is not the session's: capture, encoding and input belong to
//! the picture (`crate::picture`), which the first device opens and every
//! other joins. What is the session's own is everything that depends on
//! this viewer's link: a send task that takes each frame, already cut
//! into datagrams, from the viewer's queue and sends it at this link's
//! pace, with this viewer's share of its parity, and resends what this
//! viewer lost; a steering task for this link's rate; a control task that
//! answers the viewer; and an input task that reads its events and hands
//! them to the picture's input thread, where every viewer's meet.
//!
//! A guest's session (`Who::guest`) is the same session with less in it:
//! no sharing channel, no say in what the picture shows, no focus hints,
//! one controller, and the keyboard and mouse only while the owner lets
//! it, which the picture's injector decides for every event
//! (`picture::hands`), not this task.
//!
//! When capture, encoding or input fails on this machine, the picture
//! ends and every session with it: each connection is closed with the
//! reason, which its viewer shows; the host goes on listening.

use crate::{
    encode::{ChromaChoice, CodecChoice, EncoderChoice, PresetChoice},
    picture::{
        self, Asking, Cut, Ended, Hub, Leaving, Offer, Picture, Viewer,
        frames::{NoCommonFormat, SMALLEST_SCREEN},
        hands::InputJob,
    },
    platform::{Screen, Shown, ViewerScreen},
    steer::{self, Admitted, Pacer},
};
use anyhow::{Context, bail};
use bytes::Bytes;
use pace_network::{
    Conn, Fingerprint, QuicThread, RateHandle, Session, quinn, recv_control, send_control,
};
use pace_protocol::{
    VERSION,
    control::{Control, asked_of},
    input::{GamepadDatagram, InputEvent, InputMerge, InputRepeat, MotionTotal, SensorsDatagram},
    now_micros,
    report::ReceiverReport,
    video::{RecoveryRequest, ResendRequest},
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

/// The most a viewer may ask for when the owner left `bitrate` on auto.
pub const ASKED_CEILING_KBPS: u32 = 100_000;

/// The most a guest is sent then, whatever its picture: it comes over the
/// internet, on an upload its owner never said a guest may fill.
const GUEST_MOST_KBPS: u32 = 20_000;

/// A picture as its bitrate's ceiling is worked out from it: its pixels at
/// full size and its frames a second.
#[derive(Debug, Clone, Copy)]
pub struct Motion {
    pub pixels: u64,
    pub fps: u32,
}

impl Motion {
    /// The most the picture is sent at when nobody named a bitrate: what
    /// full-screen motion needs to look as it does at 1080p, 60 frames a
    /// second and 20 Mb/s, past which each bit buys less and less.
    ///
    /// It follows the square root of the pixels a second, as measured on a
    /// game's own frames (docs/performance.md, "Bits for Motion"): pictures
    /// closer together differ less, and a larger one of the same scene has
    /// more even ground in each block. A frame at 120 a second is then
    /// smaller than one at 60, and leaves as soon. The codec does not count:
    /// at these bitrates NVENC's H.264 scored as its HEVC did.
    pub fn enough_kbps(self) -> u32 {
        const HD_60: f64 = 1920.0 * 1080.0 * 60.0;
        let motion = self.pixels as f64 * self.fps as f64 / HD_60;
        let kbps = 20_000.0 * motion.sqrt();
        // Whole megabits: a picture a few pixels larger is no other picture.
        (kbps / 1000.0).round().clamp(8.0, 60.0) as u32 * 1000
    }
}

#[derive(Debug, Clone)]
pub struct StreamSettings {
    pub screen: Screen,
    pub max_fps: u32,
    /// The highest bitrate the owner chose: what the rate controller may
    /// climb to, for everyone. `None` on auto: what the picture needs
    /// ([`Motion::enough_kbps`]), and a viewer may ask for more, up to
    /// [`ASKED_CEILING_KBPS`].
    pub bitrate_kbps: Option<u32>,
    /// The lowest it may drop to.
    pub min_bitrate_kbps: u32,
    /// Whether the rate follows the network, or holds at the cap.
    pub adaptive: bool,
    /// Parity per frame, in percent of its data fragments.
    pub fec_percent: u8,
    pub name: String,
    pub encoder: EncoderChoice,
    /// How long the hardware encoder may work on a frame.
    pub preset: PresetChoice,
    /// Which codec to stream, or `Auto` for the best both ends have.
    pub codec: CodecChoice,
    /// Whether to prefer 4:4:4 when both ends can.
    pub chroma: ChromaChoice,
    /// What the viewer may share: the clipboard, dropped files.
    pub share: crate::share::ShareArgs,
    /// The host's settings as they change during the session: the
    /// clipboard follows its setting at once.
    pub live: tokio::sync::watch::Receiver<crate::settings::Resolved>,
    pub audio: crate::audio::AudioArgs,
    pub gamepads: crate::gamepad::GamepadArgs,
    /// What the owner's devices last chose of the screens.
    pub last: crate::display::last::LastScreen,
    /// The most pixels the picture has because its encoder runs on the
    /// CPU (`encode::software_pixels`): set by the picture, for itself,
    /// once its encoder has turned out to be one. `None` for a GPU's.
    pub most_pixels: Option<u64>,
}

impl StreamSettings {
    /// The most a viewer of `motion` that asked for `asked` kilobits (0 for
    /// no opinion) is sent. An owner's chosen `bitrate` is a limit for
    /// everyone; on auto, a device of the fleet may ask for more than the
    /// picture needs, and a guest not.
    pub fn cap_for(&self, asked: u32, guest: bool, motion: Motion) -> u32 {
        let most = match self.bitrate_kbps {
            Some(chosen) => chosen,
            None if guest => motion.enough_kbps().min(GUEST_MOST_KBPS),
            None if asked > 0 => ASKED_CEILING_KBPS,
            None => motion.enough_kbps(),
        };
        if asked == 0 { most } else { asked.min(most) }
    }
}

/// What the host knows of the device a session is for, beside its key.
pub struct Who {
    /// The roster's name for it; empty when the roster does not list it.
    pub name: String,
    /// Writes down that this device disconnected another, by that one's
    /// name, in the host's audit log.
    pub disconnected: Box<dyn Fn(&str) + Send + Sync>,
    /// The device is a guest: `name` is then the name it gave itself.
    pub guest: Option<GuestSession>,
    /// What one of the owner's devices asks about a guest from its
    /// Session Bar, taken to where the invites are kept (`crate::guests`).
    pub guests: Box<dyn Fn(AboutGuest) + Send + Sync>,
    /// Its line on the connected sign, for as long as the session lasts;
    /// `None` for a guest, whose line is its invite's.
    pub sign: Option<crate::connected::OnSign>,
}

/// A guest's session: its invite and seat, and where a change of either
/// is heard.
pub struct GuestSession {
    pub of: picture::GuestOf,
    pub invites: Arc<pace_network::guest::Invites>,
}

/// What one of the owner's devices asks about a guest while viewing.
pub enum AboutGuest {
    /// Remove the guest: its session and its invite end.
    Remove { invite: u32 },
}

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Data on its way this long (or four round trips, if more) with nothing
/// acknowledged is an outage: a live path, however slow, acknowledges
/// something sooner. What was captured before the link returns is dropped
/// as stale.
const STALL: Duration = Duration::from_millis(500);

/// After owing the viewers a picture this long, the host says what is
/// producing nothing: in its log and to each viewer.
const NO_PICTURE: Duration = Duration::from_secs(3);

/// Delay before sending the parity fragment of a tiny (1- or 2-data-packet)
/// frame. Without it, QUIC packs data and parity into one 1200-byte UDP
/// packet, so losing that packet kills both and leaves FEC useless on small
/// frames; 2 ms also separates them across short burst drops while adding
/// 0 ms to clean frames (which complete on data alone) and staying below
/// `TRAIN_MIN_DATAGRAMS` (4) so bandwidth estimates never see the gap.
const SMALL_PARITY_GAP: Duration = Duration::from_millis(2);

/// A connection let in to view, whichever way it came: a device's of the
/// fleet or a guest's app, or a guest's browser (`pace_network::web`).
pub struct Viewing {
    pub conn: Conn,
    /// The key it is known by: proved in TLS, or with a browser's invite.
    pub peer: Fingerprint,
    pub rate: RateHandle,
    pub thread: QuicThread,
}

impl From<Session> for Viewing {
    fn from(session: Session) -> Self {
        Self {
            conn: session.conn.into(),
            peer: session.peer,
            rate: session.rate,
            thread: session.thread,
        }
    }
}

pub async fn run(
    session: Viewing,
    settings: StreamSettings,
    hub: Arc<Hub>,
    who: Who,
) -> anyhow::Result<()> {
    let conn = session.conn.clone();
    let _streaming = pace_network::frame_path::Streaming::begin();

    let (mut ctl_send, mut ctl_recv) = tokio::time::timeout(HANDSHAKE_TIMEOUT, conn.accept_bi())
        .await
        .context("the viewer never opened its control channel")??;
    let hello = match tokio::time::timeout(HANDSHAKE_TIMEOUT, recv_control(&mut ctl_recv))
        .await
        .context("the viewer never said hello")?
    {
        Ok(hello) => hello,
        Err(e) => {
            close_if_other_build(&conn, &e);
            return Err(e.into());
        }
    };
    let Some(Control::Hello {
        version,
        name: viewer_name,
        codecs,
        codecs_444,
        codecs_hw,
        codec_asked,
        max_fps,
        bitrate_kbps,
        display,
        scale,
        view,
        audio: wants_audio,
        gamepads: gamepad_offer,
        scaled_hevc,
        h264_recovery,
        h264_baseline,
        show,
        privacy,
        join,
        upright,
        opens,
        metered,
        focus_hints,
        gives_up,
        delay_first,
        agent,
        draw_pointer,
    }) = hello
    else {
        bail!("the viewer's first message was not a hello");
    };
    if version != VERSION {
        let reason = format!(
            "this computer speaks protocol version {VERSION}, the caller {version}: update the \
             older one"
        );
        say_bye(&mut ctl_send, &reason).await;
        close_if_other_build(
            &conn,
            &pace_network::NetError::OtherBuild {
                theirs: None,
                detail: reason.clone(),
            },
        );
        bail!(reason);
    }
    // An agent of a device whose agents the person at this computer
    // stopped a moment ago is turned away, saying for how long.
    if agent.is_some()
        && let Some(left) = crate::connected::agents_stopped(&session.peer)
    {
        tracing::info!(
            "turned away an agent of {}: the person here stopped its agents",
            picture::shown_name(&who.name)
        );
        conn.close(
            pace_protocol::control::CLOSE_AGENT_STOPPED.into(),
            left.as_secs().max(1).to_string().as_bytes(),
        );
        return Ok(());
    }

    // Sound, when the viewer asked, from a thread of its own that sends
    // its own datagrams; it stops when `_audio` is dropped at the end.
    // A guest's sound waits for the picture's gate, and stops while it is
    // closed (`picture::gate`).
    let sound_gate = who.guest.is_some().then(crate::audio::Gate::default);
    let (audio_state, _audio) =
        crate::audio::start(&conn, wants_audio, &settings.audio, sound_gate.clone()).await;
    let sound_on = matches!(audio_state, Some(pace_protocol::audio::AudioState::On));

    // The picture: opened for the first device, joined by every other but
    // one opened as a second screen, which opens a picture of its own
    // (`Hub::join`). The viewer is told why, rather than seeing the
    // connection drop. A guest chooses nothing of what the picture shows.
    let is_guest = who.guest.is_some();
    // What the computer remembers comes before what this device does; a
    // person who chose just now, or a device opened as a second screen, is
    // taken at their word.
    use pace_protocol::monitor::{Join, Opens};
    let (show, privacy, join, join_soft, wanted, records) = if let Some(guest) = &who.guest {
        // A guest of one monitor opens the picture on it.
        let show = guest
            .of
            .seat
            .screens()
            .monitor()
            .map(|id| Shown::Monitor(id.to_owned()));
        (show, false, None, false, None, false)
    } else {
        match opens {
            // Beside the monitors, unless its person agreed to the main
            // screen: on a computer with no monitor of its own lit there
            // is no other way (`Monitors::only_screen`). Firmly beside: a
            // computer that has no room for one says so, and nothing of its
            // own monitors changes.
            Opens::SecondScreen => (
                Some(Shown::Fitted),
                false,
                Some(join.unwrap_or(Join::Beside)),
                false,
                None,
                false,
            ),
            Opens::Chosen => {
                settings.last.change(|last| {
                    last.show = show.clone().or(last.show.take());
                    last.join = join.or(last.join);
                    last.privacy = privacy;
                });
                (show, privacy, join, false, None, true)
            }
            Opens::Remembered => {
                let (show, privacy, join) = match settings.last.get() {
                    // An added screen comes back only for a device that
                    // chose one here: a new device opens on the computer's
                    // own monitors.
                    Some(last) => {
                        let mine = show == Some(Shown::Fitted);
                        let kept = last.show.filter(|s| *s != Shown::Fitted || mine);
                        (kept.or(show), last.privacy, last.join.or(join))
                    }
                    None => (show, privacy, join),
                };
                let wanted = show.clone();
                (show, privacy, join, true, wanted, true)
            }
        }
    };
    let (bitrate_kbps, delay_first) = asked_of(bitrate_kbps, gives_up, delay_first);
    // A device whose path this host knows nothing of has it probed at the
    // start rate while the picture opens, so a path slower than the start
    // is known before the first keyframe goes into it. Not a metered link,
    // which is sent nothing only to learn the network.
    let probe = (settings.adaptive && !metered && steer::last_kbps(session.peer).is_none())
        .then(|| steer::StartProbe::begin(conn.clone(), &session.rate, crate::rate::START_KBPS));
    if let Some([w, h]) = view {
        tracing::info!("the viewer draws the picture in {w}x{h}");
    }
    let asking = Asking {
        peer: session.peer,
        name: who.name.clone(),
        guest: who.guest.as_ref().map(|g| g.of.clone()),
        conn: conn.clone(),
        link: session.rate.clone(),
        offer: Offer {
            // An ask for a codec it does not list is no ask: nothing it
            // cannot decode is ever sent.
            asked: codec_asked.filter(|c| codecs.contains(c)),
            codecs,
            codecs_444,
            codecs_hw,
            scaled_hevc,
            h264_recovery,
            h264_baseline,
            max_fps,
            bitrate_kbps,
            gives_up,
            delay_first,
        },
        // Long side across from a device held upright, as `upright` has it. A
        // phone of 0.1.6 says both that and its size on end: read as it
        // stands, its picture opened at the size that fits its short side,
        // and was made again a moment later.
        display: display
            .map(|[w, h]| if upright && h > w { [h, w] } else { [w, h] })
            .map(|d| d.map(|side| side.max(SMALLEST_SCREEN))),
        scale,
        view: view.map(|v| v.map(|side| side.max(SMALLEST_SCREEN))),
        show,
        privacy,
        join,
        join_soft,
        upright,
        metered,
        audio_kbps: if sound_on {
            settings.audio.audio_bitrate
        } else {
            0
        },
        probed: probe.as_ref().map(steer::StartProbe::probed),
        second: !is_guest && opens == Opens::SecondScreen,
    };
    // Opening the picture can wait on the owner, in a dialog on this
    // screen: the viewer is told, so it waits too.
    let joined = {
        let join = hub.join(asking, &settings);
        tokio::pin!(join);
        let mut told = false;
        let mut look = tokio::time::interval(Duration::from_millis(500));
        loop {
            tokio::select! {
                joined = &mut join => break joined,
                _ = look.tick(), if !told => {
                    if let Some(reason) = owner_asked() {
                        told = true;
                        let asking = Control::AskingOwner {
                            reason: clip(&reason).to_owned(),
                        };
                        let _ = tokio::time::timeout(
                            Duration::from_millis(500),
                            send_control(&mut ctl_send, &asking),
                        )
                        .await;
                    }
                }
            }
        }
    };
    // The session reads the viewer's datagrams from here.
    if let Some(probe) = probe {
        probe.end().await;
    }
    let joined = match joined {
        Ok(joined) => joined,
        Err(e) => {
            let reason = if let Some(none) = e.downcast_ref::<NoCommonFormat>() {
                none.0.clone()
            } else if let Some(refused) = e.downcast_ref::<picture::Refused>() {
                refused.0.clone()
            } else {
                format!("it can't share its screen: {e:#}")
            };
            say_bye(&mut ctl_send, &reason).await;
            // A failure here, not a refusal: the viewer says the computer
            // could not, and offers to try again (code 4, as below).
            if e.downcast_ref::<picture::Refused>().is_none()
                && e.downcast_ref::<NoCommonFormat>().is_none()
            {
                conn.close(4u32.into(), clip(&reason).as_bytes());
            }
            return Err(e);
        }
    };
    let (picture, viewer) = (joined.picture.clone(), joined.viewer.clone());
    if let Some(gate) = &sound_gate {
        let _ = gate.set(picture.blind.clone());
    }
    let result = serve(
        &session,
        &settings,
        joined,
        Streams {
            ctl_send: &mut ctl_send,
            ctl_recv,
        },
        Asked {
            viewer_name,
            audio_state,
            gamepad_offer,
            // Where the computer's text fields are is the owner's to know.
            focus_hints: focus_hints && !is_guest,
            wanted,
            records,
            agent,
            draw_pointer,
        },
        &who,
    )
    .await;
    // Whatever this viewer held down is let go, and the picture closes
    // with its last viewer, or a moment later for it to come back to. A
    // viewer that said it was leaving closes with these words, and one
    // that connects again at once with the others; anything else is a
    // connection that dropped, and a screen made for it waits a moment
    // for it to come back.
    let how = match conn.close_reason() {
        // Closed here for the same device's new connection: it is back.
        Some(quinn::ConnectionError::LocallyClosed) if crate::viewing::was_replaced(&conn) => {
            Leaving::Back
        }
        None | Some(quinn::ConnectionError::LocallyClosed) => Leaving::Closed,
        Some(quinn::ConnectionError::ApplicationClosed(closed)) => match closed.reason.as_ref() {
            pace_protocol::control::VIEWER_CLOSED => Leaving::Closed,
            pace_protocol::control::VIEWER_BACK => Leaving::Back,
            _ => Leaving::Lost,
        },
        Some(_) => Leaving::Lost,
    };
    picture.note_leaving(&viewer, session.peer, how != Leaving::Closed);
    hub.leave(&picture, &viewer, session.peer, how).await;

    match result {
        // The encoder the picture was using stopped. No goodbye: a viewer
        // that is told goodbye stays away. Closed as a host that restarts
        // closes (code 0), it connects again by itself, and that
        // connection is given the next encoder that works.
        Ok(Some(Ended::EncoderGaveOut(reason))) => {
            conn.close(0u32.into(), clip(&reason).as_bytes());
            Ok(())
        }
        // Trouble on this machine: the viewer is told what, and the host
        // goes on listening for the next connection.
        Ok(Some(Ended::Failed { reason })) => {
            say_bye(&mut ctl_send, &reason).await;
            conn.close(4u32.into(), clip(&reason).as_bytes());
            bail!(reason)
        }
        // A viewer that simply disconnects is a normal end, not a failure.
        Err(e) if conn.close_reason().is_some() => {
            tracing::debug!("session ended: {e:#}");
            Ok(())
        }
        Err(e) => {
            let reason = format!("the computer stopped this session: {e:#}");
            say_bye(&mut ctl_send, &reason).await;
            match e
                .chain()
                .find_map(|c| c.downcast_ref::<pace_network::NetError>())
            {
                Some(other @ pace_network::NetError::OtherBuild { .. }) => {
                    close_if_other_build(&conn, other)
                }
                _ => conn.close(4u32.into(), clip(&reason).as_bytes()),
            }
            Err(e)
        }
        Ok(None) => {
            conn.close(0u32.into(), b"session over");
            Ok(())
        }
    }
}

/// The control stream, borrowed for sending so the session can still say
/// goodbye on it after its jobs end: a stream that is dropped is finished,
/// and the viewer would read that as a plain close.
struct Streams<'a> {
    ctl_send: &'a mut quinn::SendStream,
    ctl_recv: quinn::RecvStream,
}

/// What the viewer's `Hello` asked for that is the session's own.
struct Asked {
    viewer_name: String,
    audio_state: Option<pace_protocol::audio::AudioState>,
    gamepad_offer: Option<pace_protocol::gamepad::GamepadOffer>,
    focus_hints: bool,
    /// What the computer remembered and opened on, for this device to say.
    wanted: Option<Shown>,
    /// Whether this device's choices are the computer's to remember: not a
    /// guest's, and not a device used as a second screen.
    records: bool,
    /// The session is an AI agent's, by the name it gave (`Hello::agent`).
    agent: Option<String>,
    /// It shows the computer's own pointer (`Hello::draw_pointer`).
    draw_pointer: bool,
}

/// Says `Welcome` and runs the viewer's jobs until one ends. `Ok(Some)`
/// when the picture itself ended, with how.
async fn serve(
    session: &Viewing,
    settings: &StreamSettings,
    joined: picture::Joined,
    streams: Streams<'_>,
    asked: Asked,
    who: &Who,
) -> anyhow::Result<Option<Ended>> {
    let conn = &session.conn;
    let Streams {
        ctl_send,
        mut ctl_recv,
    } = streams;
    let picture::Joined {
        picture,
        viewer,
        steering: (steer_plan, controller, ladder),
        made,
        fps,
        bitrate_kbps,
        monitors,
        opened,
    } = joined;
    let records = asked.records;
    let (picture, viewer) = (&*picture, &*viewer);
    // Control messages to the viewer, from every job; game controllers
    // send rumble here, so the queue exists before `Welcome`.
    let (ctl_tx, mut ctl_rx) = mpsc::channel::<Control>(16);
    let guest = who.guest.as_ref();
    // Off this thread: plugging a controller in opens the system's
    // driver for it, which on some systems reads files or waits for a
    // service.
    let (gamepad_answer, gamepads) = {
        let (offer, args, control) = (asked.gamepad_offer, settings.gamepads, ctl_tx.clone());
        let guest = guest.map(|g| crate::gamepad::Guest {
            seat: g.of.seat.clone(),
            blind: picture.blind.clone(),
            unseen: viewer.unseen.clone(),
        });
        tokio::task::spawn_blocking(move || crate::gamepad::start(offer, args, control, guest))
            .await
            .context("starting game controllers")?
    };
    let (width, height) = made.sent;
    let format = made.format;

    // What the picture's viewers are told as it changes, from before the
    // welcome so nothing said in between is missed.
    let mut follow = picture.follow();
    follow.monitors.mark_unchanged();
    // Before the welcome, so a viewer has it with the first list it reads.
    if opened && let Some(wanted) = asked.wanted.clone() {
        let restored = crate::display::last::restored(wanted, &monitors);
        send_control(ctl_send, &Control::Restored(restored)).await?;
    }
    send_control(
        ctl_send,
        &Control::Welcome {
            version: VERSION,
            name: settings.name.clone(),
            codec: format.codec,
            chroma: format.chroma,
            width,
            height,
            fps,
            bitrate_kbps,
            encoder: made.encoder.clone(),
            audio: asked.audio_state,
            os: std::env::consts::OS.to_owned(),
            gamepads: gamepad_answer,
            // A single monitor, or a Wayland portal's choice, simply leaves
            // nothing to choose. A guest of one monitor hears of no other.
            monitors: picture.monitors_for(viewer, &monitors),
            // The messages that came after 0.1.0 it takes: a viewer sends
            // them to no host that leaves them out.
            takes: pace_protocol::control::Takes::ALL.to_vec(),
        },
    )
    .await?;
    tracing::info!(
        viewer = %asked.viewer_name,
        key = %session.peer,
        "streaming {width}x{height} at {fps} fps, {bitrate_kbps} kb/s, codec {format}, encoder {}",
        made.encoder
    );

    // Clipboard and files, on streams of their own; stopped when dropped.
    // Never for a guest: every stream it opens for them is refused.
    let press = Arc::new(crate::drag::Press::default());
    let app = conn.app().filter(|_| guest.is_none());
    let _sharing = app.map(|app| {
        crate::share::start(
            app.clone(),
            settings.share,
            settings.screen.clone(),
            settings.live.clone(),
            press.clone(),
        )
    });
    let no_sharing = async {
        if guest.is_none() {
            return std::future::pending::<()>().await;
        }
        while let Ok((mut send, mut recv)) = conn.accept_bi().await {
            tracing::debug!("refused a stream a guest opened: guests share nothing");
            let _ = send.reset(1u32.into());
            let _ = recv.stop(1u32.into());
        }
    };

    // The pointer in the picture, if this viewer asked: told after
    // `Welcome`, as the capture thread decides.
    if asked.draw_pointer {
        let _ = ctl_tx.try_send(picture.draw_pointer(viewer, true));
    }

    // Where text fields have the focus, for a phone's keyboard, only if
    // this viewer asked. Losing it costs the viewer nothing it had.
    let hints_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _hints = StopOnDrop(hints_stop.clone());
    if asked.focus_hints
        && let Err(e) = crate::focus::start(
            settings.screen.clone(),
            hints_stop,
            picture.shown_area.clone(),
            ctl_tx.clone(),
        )
    {
        tracing::info!("no focus hints: {e:#}");
    }

    // An agent's session: its mark on this computer's own screen, while
    // it lasts.
    let monitors_heard = follow.monitors.clone();
    let following = match (&asked.agent, &who.sign) {
        (Some(agent), Some(on)) => Some(crate::agents::Following::start(
            on,
            agent,
            &who.name,
            picture.shown_area.clone(),
            monitors_heard.clone(),
            settings.live.clone(),
        )),
        _ => None,
    };
    let following = following.as_ref();
    let marks_setting = async {
        let Some(following) = following else {
            return std::future::pending().await;
        };
        let mut live = settings.live.clone();
        let mut monitors = monitors_heard;
        loop {
            tokio::select! {
                changed = live.changed() => if changed.is_err() {
                    return std::future::pending().await;
                },
                changed = monitors.changed() => if changed.is_err() {
                    return std::future::pending().await;
                },
            }
            following.refresh();
        }
    };

    // Resend requests arrive as datagrams and go to the send task.
    let (resend_tx, mut resend_rx) = mpsc::channel::<ResendRequest>(64);
    // And so do the viewer's receiver reports, for the steering task.
    let (report_tx, report_rx) = mpsc::channel::<ReceiverReport>(64);
    // Input-stream tail repeats arrive as datagrams and merge with the
    // reliable input stream in `input_in`.
    let (input_repeat_tx, mut input_repeat_rx) = mpsc::channel::<InputRepeat>(64);

    // When the viewer was last heard from, in milliseconds since the
    // session started: its receiver reports come ten times a second and its
    // pings twice, so a second without either is a link in trouble.
    let session_start = Instant::now();
    let heard = AtomicU64::new(0);
    let hear = || {
        heard.store(
            session_start.elapsed().as_millis() as u64,
            Ordering::Relaxed,
        );
    };

    let knobs = &viewer.knobs;
    let send_video = {
        let heard = &heard;
        let ctl_tx = ctl_tx.clone();
        let rate = session.rate.clone();
        async move {
            let mut window = StatsWindow::new();
            let mut pacer = Pacer::new(rate.clone());
            // What a resend request asks for, looked up in the picture's
            // store and sent from here.
            let mut again = Vec::new();
            // Nothing acknowledged for longer than a live path ever leaves
            // it (`STALL`) means the link is down. The send task then
            // stops where it is and waits for the link (`steer::link_back`
            // probes it); the capture goes on for the other viewers, or
            // stops too when this is the only one. What was captured
            // before the link came back is stale: this viewer's queue is
            // dropped, with every frame until a keyframe captured since,
            // which the viewer shows at once (a whole keyframe ends its
            // wait for the missing frames). Sent, they would show the
            // screen as it was before the outage, and the present only
            // once they had drained.
            let mut link = LinkWatch::new(&rate, heard);
            // A short outage, too short for `STALL`: the link goes quiet
            // (`RateHandle::quiet`), QUIC's window fills with what was
            // sent into it, and what waits here waits for its end. Then
            // the rest of it is stale: the host asks its own encoder for a
            // recovery frame skipping from the first frame the outage may
            // have taken (`Viewer::stale_after_quiet`).
            let mut quiet = QuietWatch::default();
            // Deferred single parity packet for a tiny (1- or 2-data-packet)
            // frame so QUIC sends it in its own UDP packet 2 ms later.
            let mut deferred: Option<(Instant, pace_protocol::video::FrameMeta, Bytes)> = None;
            loop {
                let deferred_due = deferred.as_ref().map(|(at, _, _)| *at);
                let cut = tokio::select! {
                    biased;
                    Some(req) = resend_rx.recv() => {
                        window.resent +=
                            resend(conn, picture, viewer, &req, &mut pacer, &mut again).await?;
                        continue;
                    }
                    () = async {
                        match deferred_due {
                            Some(at) => tokio::time::sleep_until(at.into()).await,
                            None => std::future::pending().await,
                        }
                    } => {
                        if let Some((_, meta, packet)) = deferred.take() {
                            let down = || link.down(conn.rtt());
                            let stale = || viewer.recovering.stale(&meta);
                            if pacer.admit(conn, knobs, packet.len(), down, stale).await
                                == Admitted::Go
                            {
                                match conn.send_datagram_wait(packet.clone()).await {
                                    Ok(()) => {
                                        link.sent();
                                        knobs
                                            .sent_bytes
                                            .fetch_add(packet.len() as u64, Ordering::Relaxed);
                                    }
                                    Err(quinn::SendDatagramError::TooLarge) => {
                                        viewer.note_datagram_size();
                                    }
                                    Err(e) => return Err(e.into()),
                                }
                            }
                        }
                        continue;
                    }
                    cut = viewer.next(picture) => cut,
                    // The capture waits while the link is quiet, so after
                    // an outage no frame comes to look for its end with,
                    // and the first one made after it would be stale: the
                    // end is looked for while waiting too, while anything
                    // sent is unacknowledged, so the host's own recovery
                    // request comes first and that first frame answers it.
                    () = tokio::time::sleep(QUIET_LOOK), if rate.silent_for().is_some() => {
                        if let Some(from) = quiet.check(&rate) {
                            viewer.stale_after_quiet(picture, from);
                        }
                        continue;
                    }
                };
                // Flush any still-pending parity from the previous frame
                // before sending the new one (different frames, so coalescing
                // with the next frame's data does not pair data with its own
                // parity).
                if let Some((_, meta, packet)) = deferred.take()
                    && !viewer.recovering.stale(&meta)
                {
                    match conn.send_datagram_wait(packet.clone()).await {
                        Ok(()) => {
                            link.sent();
                            knobs
                                .sent_bytes
                                .fetch_add(packet.len() as u64, Ordering::Relaxed);
                        }
                        Err(quinn::SendDatagramError::TooLarge) => {
                            viewer.note_datagram_size();
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
                let started = Instant::now();
                // Time the frame spent waiting after it was cut: a backlog
                // in the host, which the steering task reads.
                knobs.waited_us.fetch_max(
                    now_micros()
                        .saturating_sub(cut.ready_us)
                        .min(u32::MAX as u64) as u32,
                    Ordering::Relaxed,
                );
                // Every data fragment, and this viewer's share of the
                // parity the frame was cut with. For tiny frames (1 or 2
                // data packets with 1 parity packet), defer the parity
                // fragment by `SMALL_PARITY_GAP` so QUIC never coalesces it
                // into the same UDP packet as the data.
                let parity = knobs.parity.load(Ordering::Relaxed).min(100) as u8;
                let parity_avail = cut.packets.len().saturating_sub(cut.count);
                let mine = pace_protocol::video::parity_count(cut.count, parity).min(parity_avail);
                let defer_parity = cut.count <= 2 && mine == 1;
                let mut whole = true;
                quiet.started(cut.meta.frame);
                for packet in cut.share(if defer_parity { 0 } else { parity }) {
                    if let Some(from) = quiet.check(&rate) {
                        viewer.stale_after_quiet(picture, from);
                    }
                    // Spread over time at the target, never as a burst
                    // that fills the path's queue.
                    let down = || link.down(conn.rtt());
                    // The viewer asked, as this frame went, for one that
                    // skips it: the rest of it would only hold that back.
                    let stale = || viewer.recovering.stale(&cut.meta);
                    let admitted = pacer.admit(conn, knobs, packet.len(), down, stale).await;
                    if admitted == Admitted::Stale {
                        whole = false;
                        break;
                    }
                    if admitted == Admitted::Down {
                        // The link is down: the rest of this frame is
                        // stale, and so is whatever the viewer asked to
                        // have sent again. Wait for the link, then owe the
                        // viewer the screen as it is now.
                        viewer.link_down(picture);
                        steer::link_back(conn, knobs, down).await;
                        // QUIC's window is still full of what was sent
                        // into the silence, until something new is
                        // acknowledged: make room for the present now.
                        rate.peer_heard();
                        tracing::info!(
                            "nothing got through for {:.1} s: sending the screen as it is now",
                            link.silence().as_secs_f32()
                        );
                        link.back();
                        viewer.start_again(picture);
                        while resend_rx.try_recv().is_ok() {}
                        whole = false;
                        break;
                    }
                    match conn.send_datagram_wait(packet.clone()).await {
                        Ok(()) => {}
                        // The connection takes smaller datagrams than it
                        // did when the frame was cut: this frame cannot
                        // reach this viewer, and the next are cut to fit.
                        Err(quinn::SendDatagramError::TooLarge) => {
                            viewer.note_datagram_size();
                            viewer.start_again(picture);
                            whole = false;
                            break;
                        }
                        Err(e) => return Err(e.into()),
                    }
                    link.sent();
                    knobs
                        .sent_bytes
                        .fetch_add(packet.len() as u64, Ordering::Relaxed);
                    // The viewer holds every later frame until a resend
                    // lands, so resends go ahead of the rest of this frame.
                    while let Ok(req) = resend_rx.try_recv() {
                        window.resent +=
                            resend(conn, picture, viewer, &req, &mut pacer, &mut again).await?;
                    }
                }
                if whole && defer_parity {
                    deferred = Some((
                        Instant::now() + SMALL_PARITY_GAP,
                        cut.meta,
                        cut.packets[cut.packets.len() - 1].clone(),
                    ));
                }
                if cut.meta.keyframe {
                    viewer.keys.left(whole.then(|| conn.rtt()));
                } else if cut.meta.recovers_from.is_some() {
                    viewer
                        .recovering
                        .left(cut.meta.frame, whole.then(|| conn.rtt()));
                }
                if !whole {
                    continue;
                }
                knobs.newest_frame.store(cut.meta.frame, Ordering::Relaxed);
                knobs
                    .newest_stream
                    .store(cut.meta.stream.into(), Ordering::Relaxed);
                window.add(&cut, started.elapsed());
                if let Some(stats) = window.take_if_due(picture, viewer) {
                    let _ = ctl_tx.try_send(stats);
                }
            }
            #[allow(unreachable_code)]
            anyhow::Ok(())
        }
    };

    // This viewer's microphone, while it has it on.
    let mic = Mutex::new(None::<crate::microphone::Mic>);
    let mic = &mic;

    // Datagrams from the viewer: resend requests, receiver reports, its
    // microphone, and input that is only worth having fresh (protocol
    // section 6.2).
    let resend_in = {
        let gamepads = gamepads.as_ref();
        let hear = &hear;
        let heard = &heard;
        async move {
            loop {
                let datagram = conn.read_datagram().await?;
                // An outage, and when the viewer was heard after it: it
                // sends its reports ten times a second.
                let gap = (session_start.elapsed().as_millis() as u64)
                    .saturating_sub(heard.load(Ordering::Relaxed));
                if gap >= 150 {
                    tracing::debug!(
                        "{}: heard again after {gap} ms",
                        picture::shown_name(&viewer.name)
                    );
                    // The link is back, though nothing new is acknowledged
                    // yet: the capture, which waits while it is quiet,
                    // starts again now rather than once QUIC's backed-off
                    // probe timer sends something to acknowledge.
                    session.rate.heard_again();
                }
                hear();
                // A full queue means the send task is far behind; the
                // viewer asks again if this one mattered.
                if let Some(req) = ResendRequest::parse(&datagram) {
                    let _ = resend_tx.try_send(req);
                } else if let Some(req) = RecoveryRequest::parse(&datagram) {
                    viewer.asked_to_recover(picture, req);
                } else if let Some(report) = ReceiverReport::parse(&datagram) {
                    if let Some(frame) = report.decoded {
                        viewer.note_decoded(report.stream, frame);
                    }
                    let _ = report_tx.try_send(report);
                } else if let Some(d) = MotionTotal::parse(&datagram) {
                    // Put together with the marks on the stream by the
                    // input thread, which sees both in order. (A guest
                    // without the mouse moves nothing: the injector drops
                    // it, and nobody is told the pointer moved.)
                    if viewer
                        .guest
                        .as_ref()
                        .is_none_or(|g| g.seat.keyboard_mouse())
                    {
                        viewer.moved();
                    }
                    let _ = picture.input(InputJob::Motion(viewer.id, d));
                } else if let Some(d) = GamepadDatagram::parse(&datagram)
                    && let Some(gamepads) = gamepads
                {
                    gamepads.datagram(d);
                } else if let Some(d) = SensorsDatagram::parse(&datagram)
                    && let Some(gamepads) = gamepads
                {
                    gamepads.sensors(d);
                } else if let Some(repeat) = InputRepeat::parse(&datagram) {
                    let _ = input_repeat_tx.try_send(repeat);
                } else if let Some(sound) = pace_protocol::audio::AudioPacket::parse(&datagram)
                    && let Some(mic) = mic.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
                {
                    mic.feed(&sound);
                }
            }
            #[allow(unreachable_code)]
            anyhow::Ok(())
        }
    };

    // Everything the viewer is told: what this session's jobs queue, and
    // what the picture says to all its viewers as it changes (the
    // pointer's shape, the screen the computer shows, its monitors, who
    // else is viewing). A viewer that just joined is told how each stands.
    let control_out = async {
        // A guest's seat and screens as they were last told, and where a
        // change is heard.
        let mut seat = guest.map(|g| (g.invites.watch(), (g.of.seat.seat(), g.of.seat.screens())));
        // The pointer's shape as this viewer was last sent it.
        let mut shape_told = (0, 0);
        // A guest's browser holds this computer to a certificate, and is
        // told of the one that takes its place before it does: looked at
        // now and then, far more often than it has time to change.
        let mut certificates = tokio::time::interval(Duration::from_secs(300));
        let mut certificate_told = None;
        // The change of its stream it was last told of ahead.
        let mut ahead_told = (0, 0);
        loop {
            let seat_changed = async {
                match &mut seat {
                    Some((changed, _)) => changed.changed().await.is_ok(),
                    None => std::future::pending().await,
                }
            };
            let message = tokio::select! {
                heard = seat_changed => {
                    let (Some((_, told)), Some(guest)) = (&mut seat, guest) else {
                        continue;
                    };
                    // The registry is gone with the host: nothing more to hear.
                    if !heard {
                        seat = None;
                        continue;
                    }
                    let now = (guest.of.seat.seat(), guest.of.seat.screens());
                    if now == *told {
                        continue;
                    }
                    // The keyboard and mouse taken back: what the guest
                    // holds down is let go, as the injector drops the rest.
                    if told.0.keyboard_mouse && !now.0.keyboard_mouse {
                        let _ = picture.input(InputJob::Release(viewer.id));
                    }
                    let (seat_was, screens_was) = std::mem::replace(told, now.clone());
                    // The owner's devices list what each guest may do.
                    picture.here_changed();
                    if screens_was != now.1 {
                        // Judged at once, still screen or not; the frames
                        // in flight were judged as they were handed out.
                        picture.judge_guests();
                        let list = follow.monitors.borrow().clone();
                        send_control(
                            ctl_send,
                            &Control::Monitors(picture.monitors_for(viewer, &list)),
                        )
                        .await?;
                    }
                    (seat_was != now.0).then_some(Control::Seat(now.0))
                }
                queued = ctl_rx.recv() => match queued {
                    Some(message) => Some(message),
                    None => break,
                },
                // At the scale of the rung this viewer rides, and only
                // when that is not what it has.
                Ok(()) = follow.cursor.changed() => {
                    let _ = *follow.cursor.borrow_and_update();
                    picture.cursor_for(viewer, &mut shape_told)
                }
                Ok(()) = follow.showing.changed() => follow.showing.borrow_and_update().clone(),
                Ok(()) = follow.monitors.changed() => {
                    let list = follow.monitors.borrow_and_update().clone();
                    Some(Control::Monitors(picture.monitors_for(viewer, &list)))
                }
                Ok(()) = follow.upcoming.changed() => {
                    let all = follow.upcoming.borrow_and_update().clone();
                    picture.upcoming_for(viewer, &all, &mut ahead_told)
                }
                Ok(()) = follow.here.changed() => {
                    let _ = *follow.here.borrow_and_update();
                    Some(picture.viewers_for(viewer))
                }
                Ok(()) = follow.pointer_drawn.changed() => {
                    let drawn = *follow.pointer_drawn.borrow_and_update();
                    viewer.draws_pointer().then_some(Control::PointerDrawn { drawn })
                }
                _ = certificates.tick(), if conn.certificate().is_some() => {
                    let next = conn.next_certificate(now_micros() / 1_000_000);
                    if next == certificate_told {
                        continue;
                    }
                    certificate_told = next;
                    next.map(|next| Control::GuestCertificate {
                        sha256: pace_protocol::guest::web::certificate_text(&next),
                    })
                }
            };
            if let Some(message) = message {
                send_control(ctl_send, &message).await?;
            }
        }
        anyhow::Ok(())
    };

    let control_in = {
        let ctl_tx = ctl_tx.clone();
        let hear = &hear;
        async move {
            while let Some(msg) = recv_control(&mut ctl_recv).await? {
                hear();
                match msg {
                    // A request sent before the last keyframe could have
                    // arrived is about that one: on a slow path a keyframe
                    // takes longer to arrive than the viewer waits between
                    // requests, and answering each with another fills the
                    // path with keyframes that are each lost behind the
                    // next. One that went missing is asked for again.
                    Control::RequestKeyframe if viewer.keys.on_the_way() => {
                        tracing::debug!("a keyframe request while one is on its way");
                    }
                    Control::RequestKeyframe => picture.needs_key(viewer),
                    Control::UpcomingReady { id } => {
                        viewer.warm.fetch_max(id, Ordering::Relaxed);
                    }
                    // What the picture shows and who views it are the
                    // owner's: a guest that asks is not heard.
                    Control::Privacy { .. }
                    | Control::OneScreen { .. }
                    | Control::Join { .. }
                    | Control::AskAtComputer
                    | Control::ChooseMonitor { .. }
                    | Control::RemoveViewer { .. }
                        if viewer.guest.is_some() =>
                    {
                        tracing::debug!("a guest asked for what is the owner's to decide");
                    }
                    Control::RemoveViewer { id } if picture.guest_numbered(id).is_some() => {
                        if let Some((invite, _)) = picture.guest_numbered(id) {
                            (who.guests)(AboutGuest::Remove { invite });
                        }
                    }
                    Control::Display {
                        width,
                        height,
                        scale,
                    } => picture.display_changed(
                        viewer,
                        ViewerScreen {
                            width: width.max(SMALLEST_SCREEN),
                            height: height.max(SMALLEST_SCREEN),
                            scale,
                        },
                    ),
                    Control::View { width, height } => picture.view_changed(
                        viewer,
                        [width, height].map(|side| side.max(SMALLEST_SCREEN)),
                    ),
                    Control::Privacy { on } => {
                        tracing::info!(
                            "{} turned the privacy screen {}",
                            picture::shown_name(&viewer.name),
                            if on { "on" } else { "off" }
                        );
                        picture.set_privacy(session.peer, on);
                        if records {
                            settings.last.change(|last| last.privacy = on);
                        }
                    }
                    Control::OneScreen { on, sized } => {
                        tracing::info!(
                            "{} turned One Screen {}{}",
                            picture::shown_name(&viewer.name),
                            if on { "on" } else { "off" },
                            if on && sized { ", sized to it" } else { "" }
                        );
                        picture.set_one_screen(viewer, session.peer, on, sized);
                    }
                    Control::AskAtComputer => {
                        let answer = picture.ask_someone_here();
                        let ctl_tx = ctl_tx.clone();
                        tokio::spawn(async move {
                            if let Ok(someone) = answer.await {
                                let _ = ctl_tx.send(Control::AtComputer { someone }).await;
                            }
                        });
                    }
                    Control::Join { how } => {
                        tracing::info!(
                            "{} chose how a made screen joins the desktop: {how:?}",
                            picture::shown_name(&viewer.name),
                        );
                        picture.set_join(how);
                        if records {
                            settings.last.change(|last| last.join = Some(how));
                        }
                    }
                    Control::ChooseMonitor { show } => {
                        tracing::info!(
                            "{} chose to show {}",
                            picture::shown_name(&viewer.name),
                            picture::frames::shown_words(&show)
                        );
                        if records {
                            settings.last.change(|last| last.show = Some(show.clone()));
                        }
                        picture.choose(viewer, session.peer, show);
                    }
                    Control::Metered { metered } => {
                        knobs.metered.store(metered, Ordering::Relaxed);
                    }
                    Control::Preset {
                        max_fps,
                        bitrate_kbps,
                        gives_up,
                        delay_first,
                    } => {
                        let (kbps, delay_first) = asked_of(bitrate_kbps, gives_up, delay_first);
                        picture.asked(viewer, max_fps, kbps, gives_up, delay_first);
                    }
                    Control::StreamHidden { hidden } => viewer.set_hidden(picture, hidden),
                    Control::Looking { part } => {
                        if let Some(following) = following {
                            following.looking(part);
                        }
                    }
                    Control::FollowPointer { on } => {
                        viewer.follows_pointer.store(on, Ordering::Relaxed);
                    }
                    Control::DrawPointer { on } => {
                        let _ = ctl_tx.send(picture.draw_pointer(viewer, on)).await;
                    }
                    Control::Microphone { on } => {
                        let answer =
                            switch_microphone(mic, on, viewer.guest.is_some(), &settings.audio)
                                .await;
                        let _ = ctl_tx.send(answer).await;
                    }
                    Control::RemoveViewer { id } => {
                        if let Some(other) = picture.disconnect(viewer, id) {
                            tracing::info!(
                                "{} disconnected {}",
                                picture::shown_name(&viewer.name),
                                picture::shown_name(&other)
                            );
                            (who.disconnected)(&other);
                        }
                    }
                    Control::Ping { t_us } => {
                        let _ = ctl_tx
                            .send(Control::Pong {
                                t_us,
                                peer_us: now_micros(),
                            })
                            .await;
                    }
                    Control::Bye { reason } => {
                        tracing::info!("the viewer left: {reason}");
                        break;
                    }
                    other => tracing::debug!(?other, "ignored control message"),
                }
            }
            anyhow::Ok(())
        }
    };

    // Events go to the picture's input thread in the batches they arrived
    // in, so injecting them, which can take a while (Windows paces typed
    // text), never holds up reading the next ones.
    let input_in = {
        let gamepads = gamepads.as_ref();
        async move {
            let mut stream = None;
            let mut merge = InputMerge::default();
            let mut buf = [0u8; 4096];
            loop {
                let mut batch = Vec::new();
                match &mut stream {
                    None => {
                        tokio::select! {
                            biased;
                            accepted = conn.accept_uni() => {
                                stream = Some(accepted?);
                                continue;
                            }
                            Some(repeat) = input_repeat_rx.recv() => {
                                merge.push_repeat(&repeat, &mut batch);
                                while let Ok(more) = input_repeat_rx.try_recv() {
                                    merge.push_repeat(&more, &mut batch);
                                }
                            }
                        }
                    }
                    Some(s) => {
                        tokio::select! {
                            biased;
                            read = s.read(&mut buf) => match read {
                                Ok(Some(n)) => {
                                    merge.push_stream(&buf[..n], &mut batch)?;
                                }
                                // A viewer that ends its input stream has no more
                                // input, and is still watching: only Bye or closing
                                // the connection ends a session (protocol section 6).
                                // What it held down is let go, as for a silent viewer.
                                Ok(None) | Err(quinn::ReadError::Reset(_)) => {
                                    picture.input(InputJob::Release(viewer.id));
                                    return std::future::pending().await;
                                }
                                Err(e) => return Err(e.into()),
                            },
                            Some(repeat) = input_repeat_rx.recv() => {
                                merge.push_repeat(&repeat, &mut batch);
                                while let Ok(more) = input_repeat_rx.try_recv() {
                                    merge.push_repeat(&more, &mut batch);
                                }
                            }
                        }
                    }
                }
                if batch.is_empty() {
                    continue;
                }
                // Controllers go to their own thread, or nowhere when this
                // session did not accept them.
                match gamepads {
                    Some(gamepads) => gamepads.take_from(&mut batch),
                    None => crate::gamepad::drop_from(&mut batch),
                }
                // This viewer is the one moving the pointer: it is not
                // told where the pointer is, and the others are.
                let mut put = None;
                for event in &batch {
                    match *event {
                        // What this viewer holds decides what it may drag
                        // out of the picture (`crate::drag`).
                        InputEvent::Button { button, down } => {
                            press.button(button, down);
                            if down && let Some(following) = following {
                                following.clicked();
                            }
                        }
                        InputEvent::PointerAbs { x, y } => {
                            put = Some(Some((x, y)));
                            if let Some(following) = following {
                                following.pointed(x, y);
                            }
                        }
                        InputEvent::PointerRel { .. } | InputEvent::MotionMark { .. } => {
                            put = put.or(Some(None));
                        }
                        _ => {}
                    }
                }
                // (Not a guest without the mouse: it moves nothing.)
                if let Some(at) = put
                    && viewer
                        .guest
                        .as_ref()
                        .is_none_or(|g| g.seat.keyboard_mouse())
                {
                    viewer.moved();
                    if let Some((x, y)) = at {
                        picture.hint.put(x, y);
                    }
                }
                // An agent's click on its own chip, which it cannot see,
                // would press Stop: it waits, a moment at most, for the
                // chip to move out of its way.
                if let Some(following) = following
                    && batch
                        .iter()
                        .any(|e| matches!(e, InputEvent::Button { down: true, .. }))
                {
                    for _ in 0..10 {
                        if !following.on_chip() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(60)).await;
                    }
                }
                if !batch.is_empty() && !picture.input(InputJob::Events(viewer.id, batch)) {
                    break; // the input thread has stopped
                }
            }
            anyhow::Ok(())
        }
    };

    // Says so when the host owes its viewers a picture and sends none.
    let watchdog = watch_picture(picture, viewer, ctl_tx.clone());

    // A viewer gone silent lets go of everything it held, and of nothing
    // another viewer holds. The connection may live on for the idle
    // timeout (30 s), and a key held down on the host for that long
    // repeats, and a held Ctrl changes every click made there meanwhile.
    // Key-ups that arrive after this for keys already let go are dropped
    // (`picture::hands::Held`).
    let silence = {
        let heard = &heard;
        async move {
            let mut tick = tokio::time::interval(SILENCE / 4);
            let mut released = false;
            loop {
                tick.tick().await;
                let quiet = session_start
                    .elapsed()
                    .saturating_sub(Duration::from_millis(heard.load(Ordering::Relaxed)));
                if quiet < SILENCE {
                    released = false;
                } else if !released {
                    released = true;
                    tracing::info!(
                        "nothing heard from {} for {:.1} s: let go of its keys and buttons",
                        picture::shown_name(&viewer.name),
                        quiet.as_secs_f32()
                    );
                    if !picture.input(InputJob::Release(viewer.id)) {
                        break;
                    }
                }
            }
        }
    };

    let steering = steer::run(
        conn.clone(),
        session.rate.clone(),
        knobs,
        &picture.wants,
        report_rx,
        steer_plan,
        controller,
        ladder,
        // This link's word is in: every viewer's are put together for the
        // encoder they share, and the next frames are cut to fit the
        // smallest datagram any connection takes.
        || {
            viewer.note_datagram_size();
            picture.merge();
            picture.made_for(viewer)
        },
    );

    // The session ends when any job ends: the viewer leaving closes the
    // streams, and a failure in one job makes the rest pointless.
    let result = tokio::select! {
        biased;
        r = send_video => r.context("sending video").map(|()| None),
        r = resend_in => r.context("reading resend requests").map(|()| None),
        r = input_in => r.context("reading input").map(|()| None),
        r = control_out => r.context("writing control").map(|()| None),
        r = control_in => r.context("reading control").map(|()| None),
        () = steering => Ok(None),
        () = watchdog => Ok(None),
        () = silence => Ok(None),
        ended = picture.ended() => Ok(Some(ended)),
        () = no_sharing => Ok(None),
        () = marks_setting => Ok(None),
        _ = conn.closed() => Ok(None),
    };
    // Every controller is put at rest and unplugged by its thread, which
    // nothing here waits for (`gamepad::Session`'s `Drop`); nor for the
    // microphone's.
    drop(gamepads);
    result
}

/// Sets a flag when dropped: the session's own threads stop then.
struct StopOnDrop(Arc<std::sync::atomic::AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Whether the link carries anything, as the send task can tell: video it
/// sent is acknowledged within a round trip on a live path, and a viewer is
/// heard from ten times a second (its reports). Video sent `STALL` ago (or
/// four round trips, if more) with no acknowledgment of anything since and
/// not a word from the viewer is an outage.
struct LinkWatch<'a> {
    rate: &'a RateHandle,
    /// `heard` in `run`: when the viewer was last heard from.
    heard: &'a AtomicU64,
    /// The first video datagram sent since the peer was last acknowledging
    /// or heard, and the marks of both then.
    waiting: Option<(Instant, u64, u64)>,
}

impl<'a> LinkWatch<'a> {
    fn new(rate: &'a RateHandle, heard: &'a AtomicU64) -> Self {
        Self {
            rate,
            heard,
            waiting: None,
        }
    }

    fn marks(&self) -> (u64, u64) {
        (self.rate.acked_mark(), self.heard.load(Ordering::Relaxed))
    }

    /// A video datagram was handed to QUIC.
    fn sent(&mut self) {
        let (acked, heard) = self.marks();
        if self
            .waiting
            .is_none_or(|(_, a, h)| (a, h) != (acked, heard))
        {
            self.waiting = Some((Instant::now(), acked, heard));
        }
    }

    fn down(&self, rtt: Duration) -> bool {
        self.waiting.is_some_and(|(since, acked, heard)| {
            since.elapsed() >= STALL.max(rtt * 4) && (acked, heard) == self.marks()
        })
    }

    /// How long nothing has come back.
    fn silence(&self) -> Duration {
        self.waiting
            .map_or(Duration::ZERO, |(since, ..)| since.elapsed())
    }

    /// The link is back: the next video sent starts the watch again.
    fn back(&mut self) {
        self.waiting = None;
    }
}

/// Tells the viewer why it is being turned away, before the connection
/// drops.
/// Turns this session's microphone on or off, and says how it stands.
async fn switch_microphone(
    mic: &Mutex<Option<crate::microphone::Mic>>,
    on: bool,
    guest: bool,
    args: &crate::audio::AudioArgs,
) -> Control {
    let off = |why: Option<String>| Control::MicrophoneState { on: false, why };
    if !on {
        // Closing waits for PipeWire's thread: off the session's task.
        let held = mic.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(held) = held {
            let _ = tokio::task::spawn_blocking(move || held.close()).await;
        }
        return off(None);
    }
    if guest {
        return off(Some("a guest's microphone is not carried".to_owned()));
    }
    if mic.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        return Control::MicrophoneState {
            on: true,
            why: None,
        };
    }
    let args = args.clone();
    match tokio::task::spawn_blocking(move || crate::microphone::Mic::open(&args)).await {
        Ok(Ok(opened)) => {
            *mic.lock().unwrap_or_else(|e| e.into_inner()) = Some(opened);
            Control::MicrophoneState {
                on: true,
                why: None,
            }
        }
        Ok(Err(why)) => off(Some(clip(&why).to_owned())),
        Err(_) => off(Some("the microphone's thread stopped".to_owned())),
    }
}

/// Closes a connection whose viewer this computer couldn't read (another
/// build, most often) with `CLOSE_OTHER_BUILD` and this computer's
/// version, so the viewer can say which of the two to update.
fn close_if_other_build(conn: &Conn, e: &pace_network::NetError) {
    if matches!(e, pace_network::NetError::OtherBuild { .. }) {
        conn.close(
            pace_protocol::control::CLOSE_OTHER_BUILD.into(),
            pace_update::VERSION.as_bytes(),
        );
    }
}

/// The words for a viewer while the computer's owner is being asked to
/// allow screen sharing; only a Wayland desktop's portal asks.
fn owner_asked() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        crate::wayland::sharing::owner_asked()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

async fn say_bye(ctl_send: &mut quinn::SendStream, reason: &str) {
    let bye = Control::Bye {
        reason: clip(reason).to_owned(),
    };
    let sent = async {
        let _ = send_control(ctl_send, &bye).await;
        let _ = ctl_send.finish();
    };
    // A viewer that stopped reading must not hold the host up.
    let _ = tokio::time::timeout(Duration::from_millis(500), sent).await;
    // Give the message a moment to leave before the connection drops.
    tokio::time::sleep(Duration::from_millis(100)).await;
}

/// A reason short enough for a close frame, cut at a character boundary.
fn clip(reason: &str) -> &str {
    const MAX: usize = 400;
    if reason.len() <= MAX {
        return reason;
    }
    let mut end = MAX;
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    &reason[..end]
}

/// Sends again the datagrams a viewer asked for, as far as the picture's
/// store still has them and they are of a frame this viewer was sent.
/// Returns how many went out. The store is read under its lock and let go
/// before anything is sent.
async fn resend(
    conn: &Conn,
    picture: &Picture,
    viewer: &Viewer,
    req: &ResendRequest,
    pacer: &mut Pacer,
    again: &mut Vec<Bytes>,
) -> anyhow::Result<u32> {
    picture.resend(viewer, req, again);
    let mut sent = 0;
    for packet in again.drain(..) {
        let len = packet.len();
        if !pacer.admit_resend(conn, &viewer.knobs, len).await {
            break;
        }
        match conn.send_datagram_wait(packet).await {
            Ok(()) => {}
            Err(quinn::SendDatagramError::TooLarge) => break,
            Err(e) => return Err(e.into()),
        }
        viewer
            .knobs
            .sent_bytes
            .fetch_add(len as u64, Ordering::Relaxed);
        sent += 1;
    }
    again.clear();
    Ok(sent)
}

/// A quiet spell at least this long, ended by an acknowledgment, makes
/// what waited through it stale (`QuietWatch`). Past `RateHandle::quiet`'s
/// own threshold, so a late acknowledgment on a live path is not taken
/// for an outage.
const QUIET_STALE: Duration = Duration::from_millis(30);

/// How often the send task, waiting for a frame while what it sent is
/// unacknowledged, looks for a quiet spell's end (`QuietWatch`).
const QUIET_LOOK: Duration = Duration::from_millis(5);

/// Frames whose sending began lately, to tell which one an outage may
/// have begun in.
const STARTS_KEPT: usize = 32;

/// Watches the send task's link for short outages: when a quiet spell
/// ends, which frame the outage may have taken first.
#[derive(Default)]
struct QuietWatch {
    /// When each recent frame's sending began, oldest first.
    starts: std::collections::VecDeque<(Instant, u32)>,
    /// While the link is quiet: since when, and when it was last
    /// acknowledged before.
    since: Option<(Instant, Instant)>,
}

impl QuietWatch {
    /// A frame's sending begins.
    fn started(&mut self, frame: u32) {
        if self.starts.len() == STARTS_KEPT {
            self.starts.pop_front();
        }
        self.starts.push_back((Instant::now(), frame));
    }

    /// Looked at before each datagram: the frame from which what was sent
    /// may have been lost, when a quiet spell of at least `QUIET_STALE`
    /// just ended. Anything sent a round trip before the last
    /// acknowledgment ahead of the spell got through, as far as the host
    /// can tell; from the frame then being sent on, it may not have.
    fn check(&mut self, rate: &RateHandle) -> Option<u32> {
        let now = Instant::now();
        if rate.quiet() {
            if self.since.is_none() {
                let acked = now
                    .checked_sub(rate.acked_ago().unwrap_or_default())
                    .unwrap_or(now);
                self.since = Some((now, acked));
            }
            return None;
        }
        let (since, acked) = self.since.take()?;
        if now - since < QUIET_STALE {
            return None;
        }
        let safe_until = acked.checked_sub(rate.srtt()).unwrap_or(acked);
        self.starts
            .iter()
            .rev()
            .find(|&&(at, _)| at <= safe_until)
            .or(self.starts.front())
            .map(|&(_, frame)| frame)
    }
}

/// How long the viewer may go unheard before the host lets go of what it
/// holds.
const SILENCE: Duration = Duration::from_secs(1);

/// One second of host-side timings, reported to the viewer.
struct StatsWindow {
    since: Instant,
    frames: u32,
    bytes: usize,
    capture_ms: f32,
    encode_ms: f32,
    send_ms: f32,
    /// Datagrams sent again at the viewer's request.
    resent: u32,
}

impl StatsWindow {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            frames: 0,
            bytes: 0,
            capture_ms: 0.0,
            encode_ms: 0.0,
            send_ms: 0.0,
            resent: 0,
        }
    }

    fn add(&mut self, f: &Cut, send: Duration) {
        self.frames += 1;
        self.bytes += f.len;
        self.capture_ms += f.capture_ms;
        self.encode_ms += f.encode_ms;
        self.send_ms += send.as_secs_f32() * 1000.0;
    }

    fn take_if_due(&mut self, picture: &Picture, viewer: &Viewer) -> Option<Control> {
        let elapsed = self.since.elapsed().as_secs_f32();
        if elapsed < 1.0 || self.frames == 0 {
            return None;
        }
        let n = self.frames as f32;
        if self.resent > 0 {
            tracing::debug!("resent {} datagrams the viewer lost", self.resent);
        }
        let (rate, held_by) = picture.state_for(viewer);
        let stats = Control::HostStats {
            fps: n / elapsed,
            capture_ms: self.capture_ms / n,
            encode_ms: self.encode_ms / n,
            send_ms: self.send_ms / n,
            bitrate_kbps: (self.bytes as f32 * 8.0 / 1000.0 / elapsed) as u32,
            rate,
            no_picture: None,
            held_by,
            codec_note: picture.codec_note(viewer),
        };
        *self = Self::new();
        Some(stats)
    }
}

/// Watches for a picture the host owes its viewers and does not send: from
/// an encoder that returns nothing, a capture that delivers nothing, or a
/// keyframe that never comes. After `NO_PICTURE` it says in the log what
/// is producing nothing, once, and tells the viewer about once a second,
/// so it can say so instead of showing black. Never returns.
async fn watch_picture(picture: &Picture, viewer: &Viewer, ctl: mpsc::Sender<Control>) {
    use pace_protocol::control::{NoPicture, Stage};
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The stall last said, by when it began.
    let mut told: Option<u64> = None;
    let mut sent: Option<Instant> = None;
    loop {
        tick.tick().await;
        // The rung this viewer rides.
        let w = picture.watch_of(viewer);
        let since = w.owed_since_us.load(Ordering::Relaxed);
        let owed_ms = if since == 0 {
            0
        } else {
            now_micros().saturating_sub(since) / 1000
        };
        if owed_ms < NO_PICTURE.as_millis() as u64 {
            if let Some(began) = told.take() {
                tracing::info!(
                    "a picture went to the viewer again, {:.1} s after it was owed",
                    now_micros().saturating_sub(began) as f64 / 1e6
                );
            }
            continue;
        }
        let (grabs, encodes, empty) = (
            w.grabs.load(Ordering::Relaxed),
            w.encodes.load(Ordering::Relaxed),
            w.empty.load(Ordering::Relaxed),
        );
        let packed = w.size.load(Ordering::Relaxed);
        let (width, height) = (packed >> 32, packed & 0xffff_ffff);
        let seconds = owed_ms / 1000;
        let (encoder, capture) = (picture.made().encoder, picture.capture_name());
        let (stage, reason) = if grabs == 0 {
            (
                Stage::Capture,
                format!("its screen capture ({capture}) delivered no picture in {seconds} s"),
            )
        } else if encodes == 0 {
            (
                Stage::Encoder,
                format!(
                    "its encoder ({encoder}) has not finished a frame in {seconds} s at {width}x{height}"
                ),
            )
        } else {
            (
                Stage::Encoder,
                format!(
                    "its encoder ({encoder}) returned nothing for {} {encodes} frames it was given at {width}x{height}",
                    if empty == encodes {
                        "all"
                    } else {
                        "most of the"
                    }
                ),
            )
        };
        if told != Some(since) {
            tracing::warn!(
                "no picture has gone to the viewer for {seconds} s: {reason} \
                 ({grabs} grabs, {encodes} encodes, {empty} empty)"
            );
            told = Some(since);
        }
        if sent.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            sent = Some(Instant::now());
            let (rate, held_by) = picture.state_for(viewer);
            let _ = ctl.try_send(Control::HostStats {
                fps: 0.0,
                capture_ms: 0.0,
                encode_ms: 0.0,
                send_ms: 0.0,
                bitrate_kbps: 0,
                rate,
                no_picture: Some(NoPicture {
                    stage,
                    owed_ms: owed_ms.min(u32::MAX as u64) as u32,
                    reason,
                }),
                held_by,
                codec_note: picture.codec_note(viewer),
            });
        }
    }
}
