//! Playing a viewer, against a host.

use crate::recv_control;
use crate::{Fragment, Report, WAIT, fragment, message, next_control, now_us, on_host};
use anyhow::{Context, Result, anyhow, bail, ensure};
use bytes::Bytes;
use pace_network::{Identity, ServerTrust, connect, send_control};
use pace_protocol::{
    audio::AudioState,
    control::{Codec, Control, FleetState},
    gamepad::GamepadAnswer,
    input::InputEvent,
    monitor::{Monitors, Shown},
    report::ReceiverReport,
    share::Share,
    video::{RecoveryRequest, ResendRequest},
};
use std::{
    collections::{BTreeSet, HashMap},
    net::SocketAddr,
    path::PathBuf,
    time::{Duration, Instant},
};
use tokio::{sync::mpsc, time::timeout};

/// What a run may do beyond watching.
pub struct Options {
    /// Run the steps that change the computer checked.
    pub changes: bool,
    /// A command that copies `$CONFORM_TEXT` to the host's clipboard.
    pub copy_on_host: Option<String>,
    /// An admin device's fleet folder, to sign changes with.
    pub admin_fleet: Option<PathBuf>,
    /// Open on a screen the host adds, and stop if it shows its own.
    pub added_screen: bool,
    /// Offer HEVC before H.264.
    pub hevc: bool,
    /// With `added_screen`: blank the host's monitors first, and check
    /// they stay blank through the turn.
    pub privacy: bool,
}

/// What `Welcome` said, for the steps that follow from it.
struct Opened {
    audio: Option<AudioState>,
    gamepads: Option<GamepadAnswer>,
    monitors: Monitors,
}

pub async fn check(at: SocketAddr, identity: &Identity, options: &Options) -> Result<()> {
    let mut report = Report::default();

    // Section 4.2: a version the host does not speak gets Bye, and the
    // close says it couldn't read the caller, with its own version
    // (section 4.5, code 11).
    let refused = async {
        let session = connect(at, identity, ServerTrust::FirstUse).await?;
        let (mut send, mut recv) = session.conn.open_bi().await?;
        let hello = format!(
            r#"{{"type":"fleet_hello","version":{},"purpose":"view"}}"#,
            pace_protocol::VERSION + 100
        );
        send_control(&mut send, &message(hello)?).await?;
        let answer = next_control(&mut recv, WAIT).await;
        let closed = tokio::time::timeout(WAIT, session.conn.closed()).await;
        session.conn.close(0u32.into(), b"done");
        match answer {
            // A host may close at once, with the reason, instead.
            Ok(Control::Bye { .. }) | Err(_) => {}
            Ok(other) => bail!("expected bye, got {other:?}"),
        }
        match closed {
            Ok(pace_network::quinn::ConnectionError::ApplicationClosed(close))
                if close.error_code == pace_protocol::control::CLOSE_OTHER_BUILD.into()
                    && !close.reason.is_empty() =>
            {
                Ok(())
            }
            Ok(other) => bail!("expected close code 11 with the host's version, got {other}"),
            Err(_) => bail!("the host didn't close the connection"),
        }
    };
    report.step(
        "exchange: another protocol version is refused",
        refused.await,
    );

    let Some(session) = report.step(
        "handshake: QUIC, TLS 1.3 and both keys, ALPN paceremote/0",
        connect(at, identity, ServerTrust::FirstUse)
            .await
            .map_err(anyhow::Error::from),
    ) else {
        return report.finish();
    };
    let conn = session.conn.clone();

    let exchange = async {
        let (mut send, mut recv) = conn.open_bi().await?;
        let hello = format!(
            r#"{{"type":"fleet_hello","version":{},"purpose":"view"}}"#,
            pace_protocol::VERSION
        );
        send_control(&mut send, &message(hello)?).await?;
        let fleet = match next_control(&mut recv, WAIT).await? {
            Control::FleetWelcome { fleet, .. } => fleet,
            other => bail!("expected fleet_welcome, got {other:?}"),
        };
        send.finish()?;
        match next_control(&mut recv, WAIT).await? {
            Control::FleetDone { .. } => Ok::<Option<FleetState>, anyhow::Error>(fleet),
            other => bail!("expected fleet_done, got {other:?}"),
        }
    };
    let Some(fleet) = report.step("exchange: welcome, then done", exchange.await) else {
        return report.finish();
    };

    let session_open = async {
        let (mut send, mut recv) = conn.open_bi().await?;
        // An added screen is asked for as a second screen, which sits
        // beside the monitors and moves nothing on them.
        let opens = if options.added_screen {
            r#","opens":"second_screen""#
        } else {
            ""
        };
        let codecs = if options.hevc {
            r#"["hevc","h264"]"#
        } else {
            r#"["h264"]"#
        };
        // It decodes nothing, so it may say it takes H.264 recovery frames:
        // a host that makes them answers its recovery request with one.
        let hello = format!(
            r#"{{"type":"hello","version":{},"name":"pace-conform","codecs":{codecs},"max_fps":30,"bitrate_kbps":4000,"display":[1280,720],"audio":true,"gamepads":{{"rumble":true}},"h264_recovery":true,"h264_baseline":true{opens}}}"#,
            pace_protocol::VERSION
        );
        send_control(&mut send, &message(hello)?).await?;
        loop {
            match next_control(&mut recv, Duration::from_secs(130)).await? {
                Control::AskingOwner { .. } | Control::Restored(_) => {}
                Control::Welcome {
                    codec,
                    width,
                    height,
                    audio,
                    gamepads,
                    monitors,
                    ..
                } => {
                    ensure!(
                        codec == Codec::H264 || (options.hevc && codec == Codec::Hevc),
                        "welcome names a codec not offered"
                    );
                    ensure!(width > 0 && height > 0, "welcome has no size");
                    // A computer showing only a screen added for this
                    // session may have none of its own lit: a closed
                    // laptop, whose panel goes off when another display
                    // appears.
                    ensure!(
                        !monitors.monitors.is_empty()
                            || (options.added_screen && monitors.shown == Shown::Fitted),
                        "welcome lists no monitor"
                    );
                    ensure!(
                        !options.added_screen || monitors.shown == Shown::Fitted,
                        "asked for an added screen and the host shows {:?}: stopping",
                        monitors.shown
                    );
                    let opened = Opened {
                        audio,
                        gamepads,
                        monitors,
                    };
                    return Ok((send, recv, opened));
                }
                other => bail!("expected welcome, got {other:?}"),
            }
        }
    };
    let Some((mut send, mut recv, opened)) =
        report.step("hello: welcome names what was offered", session_open.await)
    else {
        return report.finish();
    };

    // Everything after Welcome: what the host says on control is read
    // beside the video, so neither stream is left waiting.
    let (control_tx, mut control) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok(Some(message)) = recv_control(&mut recv).await {
            if control_tx.send(message).is_err() {
                break;
            }
        }
    });

    let first = report.step(
        "video: a whole keyframe arrives",
        whole_keyframe(&conn, None, Duration::from_secs(10)).await,
    );

    let t_us = now_us();
    let pong = async {
        send_control(&mut send, &Control::Ping { t_us }).await?;
        pong_for(&mut control, t_us).await
    };
    report.step("control: ping is answered with its time", pong.await);

    if let Some(first) = first {
        // A host may take a request that comes while a keyframe is still
        // on its way as asking for that one (docs/protocol.md), so ask
        // again until a newer one comes, as a viewer would.
        let again = async {
            let mut last = Err(anyhow!("no keyframe came after the request"));
            for _ in 0..5 {
                send_control(&mut send, &Control::RequestKeyframe).await?;
                match whole_keyframe(&conn, Some(first.frame), Duration::from_secs(2)).await {
                    Ok(f) => return Ok(f),
                    Err(e) => last = Err(e),
                }
            }
            last
        };
        let newest = report
            .step(
                "recovery: a keyframe request brings a new keyframe",
                again.await,
            )
            .unwrap_or(first);
        let resent = async {
            let ask = ResendRequest {
                stream: newest.stream,
                frame: newest.frame,
                indices: vec![0],
            };
            conn.send_datagram(ask.encode())?;
            let until = Instant::now() + WAIT;
            loop {
                let packet = datagram_until(&conn, until).await?;
                if let Some(f) = fragment(&packet)
                    && f.frame == newest.frame
                    && f.index == 0
                {
                    return Ok(());
                }
            }
        };
        report.step(
            "recovery: a resend request brings the fragment",
            resent.await,
        );

        // A viewer that decoded the newest keyframe, says so, and then
        // lost everything after it: the answer is a recovery frame that
        // skips from there, or a keyframe.
        let recovered = async {
            let decoded = ReceiverReport {
                stream: newest.stream,
                seq: 0,
                interval_us: 100_000,
                bytes: 0,
                packets: 0,
                samples: 0,
                train_kbps: 0,
                delay_us: 0,
                decoded: Some(newest.frame),
                ..ReceiverReport::default()
            };
            for _ in 0..3 {
                conn.send_datagram(decoded.encode())?;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let from = newest.frame.wrapping_add(1);
            let ask = RecoveryRequest {
                stream: newest.stream,
                from,
                resending: false,
            };
            let until = Instant::now() + WAIT;
            let mut next_ask = Instant::now();
            loop {
                if Instant::now() >= next_ask {
                    conn.send_datagram(ask.encode())?;
                    next_ask = Instant::now() + Duration::from_millis(50);
                }
                let packet = datagram_until(&conn, until.min(next_ask)).await;
                let Ok(packet) = packet else {
                    ensure!(Instant::now() < until, "no answer came");
                    continue;
                };
                if let Some(f) = fragment(&packet)
                    && f.stream == newest.stream
                    && f.frame.wrapping_sub(from) < u32::MAX / 2
                    && (f.keyframe
                        || f.recovers_from
                            .is_some_and(|skip| from.wrapping_sub(skip) < u32::MAX / 2))
                {
                    match f.recovers_from {
                        Some(skip) => println!(
                            "  answered with frame {}, a recovery frame skipping from frame {skip}",
                            f.frame
                        ),
                        None => println!("  answered with frame {}, a keyframe", f.frame),
                    }
                    return Ok(());
                }
            }
        };
        report.step(
            "recovery: a recovery request brings a recovery frame or a keyframe",
            recovered.await,
        );

        let reported = async {
            let receiver = ReceiverReport {
                stream: newest.stream,
                seq: 1,
                interval_us: 100_000,
                bytes: 1000,
                packets: 1,
                samples: 0,
                train_kbps: 0,
                delay_us: 0,
                decoded: Some(newest.frame),
                ..ReceiverReport::default()
            };
            conn.send_datagram(receiver.encode())?;
            let t_us = now_us();
            send_control(&mut send, &Control::Ping { t_us }).await?;
            pong_for(&mut control, t_us).await
        };
        report.step("reports: a receiver report is taken", reported.await);
    }

    let input = async {
        let mut stream = conn.open_uni().await?;
        let mut event = Vec::new();
        // No movement at all: a plain run changes nothing on the computer,
        // and the pointer is someone's.
        InputEvent::PointerRel { dx: 0, dy: 0 }.encode(&mut event);
        stream.write_all(&event).await?;
        let t_us = now_us();
        send_control(&mut send, &Control::Ping { t_us }).await?;
        pong_for(&mut control, t_us).await?;
        // Kept for the session (section 6): the steps below use it.
        Ok::<_, anyhow::Error>(stream)
    };
    let mut input_stream = report.step("input: a stream of events is taken", input.await);

    let sharing = async {
        let (mut out, mut back) = conn.open_bi().await?;
        // The host's clipboard stays out of a run that changes nothing.
        out.write_all(
            &Share::Hello {
                clipboard: options.changes,
            }
            .encode(),
        )
        .await?;
        let mut prefix = [0u8; 4];
        timeout(WAIT, back.read_exact(&mut prefix))
            .await
            .context("no answer in time")??;
        let mut body = vec![0u8; Share::body_len(prefix)?];
        back.read_exact(&mut body).await?;
        crate::kept_share(&body);
        match Share::decode_body(&body)? {
            Share::Allowed { clipboard, files } => Ok((out, back, clipboard, files)),
            other => bail!("expected allowed, got {other:?}"),
        }
    };
    let channel = report.step(
        "sharing: hello is answered with what it allows",
        sharing.await,
    );

    {
        let mut live = on_host::Live {
            conn: &conn,
            send: &mut send,
            control: &mut control,
        };
        on_host::sound(&mut report, &conn, opened.audio.as_ref()).await;
        if options.added_screen
            && !on_host::added_screen_turns(&mut report, &mut live, options.privacy).await
        {
            conn.close(0u32.into(), b"stopped");
            return report.finish();
        }
        on_host::monitors(&mut report, &mut live, &opened.monitors, options.changes).await;
        on_host::controllers(
            &mut report,
            &mut live,
            input_stream.as_mut(),
            opened.gamepads.as_ref(),
        )
        .await;
        if options.changes {
            if let Some((out, back, clipboard, files)) = channel {
                on_host::clipboard(&mut report, &conn, out, back, clipboard, options).await;
                on_host::files(&mut report, &conn, files).await;
            }
        } else {
            let why = "changes the computer: run with --changes";
            report.skip("clipboard", why);
            report.skip("files", why);
        }
        on_host::input_ends(&mut report, &mut live, input_stream.take()).await;
    }
    if options.changes {
        on_host::guests(&mut report, at, identity, fleet.as_ref()).await;
        on_host::fleet_changes(&mut report, at, identity, fleet.as_ref(), options).await;
    } else {
        let why = "changes the computer: run with --changes";
        report.skip("guests", why);
        on_host::fleet_read(&mut report, at, identity, fleet.as_ref()).await;
    }

    let _ = send_control(
        &mut send,
        &Control::Bye {
            reason: "pace-conform is done".to_owned(),
        },
    )
    .await;
    conn.close(0u32.into(), b"done");
    report.finish()
}

pub(crate) async fn pong_for(
    control: &mut mpsc::UnboundedReceiver<Control>,
    sent: u64,
) -> Result<()> {
    let until = Instant::now() + WAIT;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        match timeout(left, control.recv()).await {
            Ok(Some(Control::Pong { t_us, .. })) if t_us == sent => return Ok(()),
            Ok(Some(_)) => {}
            Ok(None) => bail!("the control stream ended"),
            Err(_) => bail!("no pong in time"),
        }
    }
}

async fn datagram_until(conn: &quinn::Connection, until: Instant) -> Result<Bytes> {
    let left = until.saturating_duration_since(Instant::now());
    let packet = timeout(left, conn.read_datagram())
        .await
        .context("nothing arrived in time")??;
    crate::kept_datagram(&packet);
    Ok(packet)
}

/// Waits for every data fragment of a keyframe after frame `after`, for
/// up to `wait`.
pub(crate) async fn whole_keyframe(
    conn: &quinn::Connection,
    after: Option<u32>,
    wait: Duration,
) -> Result<Fragment> {
    let until = Instant::now() + wait;
    let mut held: HashMap<(u16, u32), BTreeSet<u16>> = HashMap::new();
    loop {
        let packet = datagram_until(conn, until).await?;
        let Some(f) = fragment(&packet) else { continue };
        if !f.keyframe || after.is_some_and(|a| f.frame <= a) || f.index >= f.count {
            continue;
        }
        let seen = held.entry((f.stream, f.frame)).or_default();
        seen.insert(f.index);
        if seen.len() == f.count as usize {
            return Ok(f);
        }
    }
}
