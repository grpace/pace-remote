//! Playing a host, for a viewer.

use crate::recv_control;
use crate::{Report, WAIT, message, next_control, now_us, on_viewer};
use anyhow::{Context, Result, anyhow, bail, ensure};
use bytes::Bytes;
use pace_network::{Identity, Listener, send_control};
use pace_protocol::{
    control::{Codec, Control, FleetState, Format, Purpose},
    share::Share,
    video::{FrameMeta, HEADER_LEN, Packetizer, RecoveryRequest, ResendRequest},
};
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{sync::mpsc, time::timeout};

/// A real keyframe, so that a real viewer has a picture to decode.
pub(crate) const PICTURE: &[u8] = include_bytes!("../../pace-viewer/probe/h264.264");
pub(crate) const PICTURE_SIZE: u32 = 256;

/// Small enough that the picture always takes several fragments.
const SMALL_DATAGRAM: usize = HEADER_LEN + 240;

/// Close code 9 (section 4.5): final, so a viewer does not try again.
pub(crate) const CLOSE_FINAL: u32 = 9;

pub async fn check(
    listen: SocketAddr,
    identity: &Identity,
    wait: Duration,
    read_clipboard: Option<&str>,
    expect_files: bool,
) -> Result<()> {
    let mut report = Report::default();
    let listener = Listener::bind(listen, identity, Arc::new(|_| true))?;
    println!("listening on {listen}: open this computer from the viewer");

    let deadline = Instant::now() + wait;
    let found = async {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let session = timeout(left, listener.accept())
                .await
                .context("no viewer came")?
                .ok_or_else(|| anyhow!("the listener closed"))??;
            if let Some(found) = viewing_exchange(session.conn, true).await? {
                return Ok::<_, anyhow::Error>(found);
            }
        }
    };
    let Some((conn, purpose, held)) =
        report.step("exchange: fleet_hello, welcome, done", found.await)
    else {
        return report.finish();
    };
    report.step(
        "exchange: the viewer's purpose is a viewing one",
        if matches!(purpose, Purpose::View | Purpose::TakeOver) {
            Ok(())
        } else {
            Err(anyhow!("purpose {purpose:?}"))
        },
    );

    let opened = async {
        let (mut send, mut recv) = timeout(WAIT, conn.accept_bi())
            .await
            .context("no control stream")??;
        let (wants_sound, offers_pads) = match next_control(&mut recv, WAIT).await? {
            Control::Hello {
                codecs,
                max_fps,
                audio,
                gamepads,
                ..
            } => {
                ensure!(max_fps > 0, "hello asks for no frames");
                ensure!(
                    codecs.contains(&Codec::H264),
                    "this script sends H.264, and the viewer did not offer it"
                );
                (audio, gamepads.is_some())
            }
            other => bail!("expected hello, got {other:?}"),
        };
        let sound = if wants_sound { r#","audio":"on""# } else { "" };
        let pads = if offers_pads {
            r#","gamepads":{"on":{"slots":4,"rumble":true}}"#
        } else {
            ""
        };
        let welcome = format!(
            r#"{{"type":"welcome","version":{},"name":"pace-conform","codec":"h264","chroma":"420","width":{PICTURE_SIZE},"height":{PICTURE_SIZE},"fps":30,"bitrate_kbps":4000,"encoder":"scripted","os":"linux"{sound}{pads},"monitors":{{"monitors":[{{"id":"M1","name":"Scripted","x":0,"y":0,"width":{PICTURE_SIZE},"height":{PICTURE_SIZE},"primary":true}}],"shown":{{"monitor":"M1"}}}}}}"#,
            pace_protocol::VERSION
        );
        send_control(&mut send, &message(welcome)?).await?;
        Ok::<_, anyhow::Error>((send, recv, wants_sound, offers_pads))
    };
    let Some((mut send, mut recv, wants_sound, offers_pads)) =
        report.step("hello: required fields, welcome sent", opened.await)
    else {
        return report.finish();
    };

    // What the viewer sends from here on, as it comes. Its pings are
    // answered here, as a host answers them.
    let pings = Arc::new(AtomicU32::new(0));
    let (asks_tx, mut asks) = mpsc::unbounded_channel();
    let (answers, mut to_send) = mpsc::unbounded_channel::<Control>();
    let to_viewer = answers.clone();
    {
        let pings = pings.clone();
        let asks_tx = asks_tx.clone();
        tokio::spawn(async move {
            while let Ok(Some(message)) = recv_control(&mut recv).await {
                match message {
                    Control::Ping { t_us } => {
                        pings.fetch_add(1, Ordering::Relaxed);
                        let _ = answers.send(Control::Pong {
                            t_us,
                            peer_us: now_us(),
                        });
                    }
                    Control::RequestKeyframe => {
                        let _ = asks_tx.send(Heard::Keyframe);
                    }
                    _ => {}
                }
            }
        });
    }
    let writer = tokio::spawn(async move {
        while let Some(message) = to_send.recv().await {
            if send_control(&mut send, &message).await.is_err() {
                break;
            }
        }
        send
    });
    let reports = Arc::new(AtomicU32::new(0));
    {
        let (conn, reports, asks_tx) = (conn.clone(), reports.clone(), asks_tx);
        tokio::spawn(async move {
            while let Ok(packet) = conn.read_datagram().await {
                crate::kept_datagram(&packet);
                match packet.first() {
                    Some(2) => {
                        if let Some(ask) = ResendRequest::parse(&packet) {
                            let _ = asks_tx.send(Heard::Resend(ask));
                        }
                    }
                    Some(4) => {
                        reports.fetch_add(1, Ordering::Relaxed);
                    }
                    Some(11) => {
                        if let Some(ask) = RecoveryRequest::parse(&packet) {
                            let _ = asks_tx.send(Heard::Recover(ask));
                        }
                    }
                    _ => {}
                }
            }
        });
    }

    let mut frames = Frames::default();
    let shown = frames.send(&conn, true, 0, None).await;
    report.step("video: a whole keyframe is sent", shown);
    tokio::time::sleep(Duration::from_millis(200)).await;

    let resend = async {
        let (frame, packets) = frames.send_held_back(&conn).await?;
        let until = Instant::now() + WAIT;
        loop {
            match heard(&mut asks, until).await? {
                Heard::Resend(ask) if ask.frame == frame => {
                    ensure!(
                        ask.indices.is_empty() || ask.indices.contains(&1),
                        "it asked for {:?}, and fragment 1 is the one missing",
                        ask.indices
                    );
                    conn.send_datagram(packets[1].clone())?;
                    return Ok(());
                }
                _ => {}
            }
        }
    };
    report.step(
        "recovery: a missing fragment is asked for by its index",
        resend.await,
    );
    tokio::time::sleep(Duration::from_millis(200)).await;

    let parity = async {
        let frame = frames.send_with_parity(&conn).await?;
        let until = Instant::now() + Duration::from_millis(300);
        loop {
            match heard(&mut asks, until).await {
                Ok(Heard::Resend(ask)) if ask.frame == frame => {
                    bail!("it asked for a fragment parity can rebuild")
                }
                Ok(_) => {}
                Err(_) => return Ok(()),
            }
        }
    };
    report.step("recovery: parity rebuilds a fragment unasked", parity.await);

    let keyframe = async {
        let missing = frames.skip_one();
        frames.send(&conn, false, 0, None).await?;
        let until = Instant::now() + WAIT;
        loop {
            match heard(&mut asks, until).await? {
                Heard::Keyframe => return Ok(()),
                Heard::Recover(ask) if !ask.resending => {
                    ensure!(
                        ask.from == missing,
                        "it said it has nothing from frame {}, and frame {missing} is the one missing",
                        ask.from
                    );
                    return Ok(());
                }
                _ => {}
            }
        }
    };
    report.step(
        "recovery: a gap in the frames asks for a recovery frame or a keyframe",
        keyframe.await,
    );
    let _ = frames.send(&conn, true, 0, None).await;

    let until = Instant::now() + Duration::from_secs(3);
    let reported = async {
        while reports.load(Ordering::Relaxed) == 0 {
            ensure!(Instant::now() < until, "no receiver report in 3 s");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    };
    report.step("reports: receiver reports arrive", reported.await);

    let until = Instant::now() + Duration::from_secs(3);
    let pinged = async {
        while pings.load(Ordering::Relaxed) == 0 {
            ensure!(Instant::now() < until, "no ping in 3 s");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    };
    report.step("control: the viewer pings", pinged.await);

    // A stream shows only once something is written on it, so this is
    // seen only if a key is pressed or the pointer moves in the viewer.
    println!("      press a key in the viewer to check its input stream");
    match timeout(WAIT, conn.accept_uni()).await {
        Ok(stream) => {
            let input = async {
                let mut stream = stream?;
                let mut first = [0u8; 1];
                timeout(WAIT, stream.read_exact(&mut first))
                    .await
                    .context("nothing on the stream")??;
                crate::kept_input(&first);
                // Kept and read for the session (section 6): dropping it
                // would tell the viewer to stop sending input.
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    while let Ok(Some(n)) = stream.read(&mut buf).await {
                        crate::kept_input(&buf[..n]);
                    }
                });
                Ok(())
            };
            report.step("input: the viewer's stream carries events", input.await);
        }
        Err(_) => println!("skip  input: nothing was pressed in the viewer"),
    }

    let sharing = async {
        let (mut out, mut back) = timeout(WAIT, conn.accept_bi())
            .await
            .context("no sharing channel in time")??;
        let mut prefix = [0u8; 4];
        timeout(WAIT, back.read_exact(&mut prefix))
            .await
            .context("nothing on the sharing channel")??;
        let mut body = vec![0u8; Share::body_len(prefix)?];
        back.read_exact(&mut body).await?;
        crate::kept_share(&body);
        let clipboard = match Share::decode_body(&body)? {
            Share::Hello { clipboard } => clipboard,
            other => bail!("expected hello, got {other:?}"),
        };
        let allowed = Share::Allowed {
            clipboard,
            files: expect_files,
        };
        out.write_all(&allowed.encode()).await?;
        Ok((out, back, clipboard))
    };
    let channel = report.step("sharing: hello on its own channel", sharing.await);

    let live = on_viewer::Live {
        conn: conn.clone(),
        to_viewer,
        pings: pings.clone(),
    };
    on_viewer::sound(&mut report, &live, wants_sound).await;
    on_viewer::monitors(&mut report, &live).await;
    on_viewer::controllers(&mut report, &live, offers_pads).await;
    let mut streams = on_viewer::route_streams(conn.clone());
    on_viewer::clipboard(&mut report, &mut streams, channel, read_clipboard).await;
    on_viewer::files(&mut report, &live, &mut streams, expect_files).await;

    match &held {
        Some(state) => on_viewer::came_back_unchanged(&mut report, &listener, &conn, state).await,
        None => {
            report.skip("fleet", "the viewer is in no fleet");
            conn.close(CLOSE_FINAL.into(), b"pace-conform is done");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    writer.abort();
    report.finish()
}

enum Heard {
    Resend(ResendRequest),
    Recover(RecoveryRequest),
    Keyframe,
}

async fn heard(asks: &mut mpsc::UnboundedReceiver<Heard>, until: Instant) -> Result<Heard> {
    let left = until.saturating_duration_since(Instant::now());
    timeout(left, asks.recv())
        .await
        .context("nothing asked in time")?
        .ok_or_else(|| anyhow!("the connection ended"))
}

/// The scripted video: the same real picture as a run of frames.
#[derive(Default)]
pub(crate) struct Frames {
    next: u32,
}

impl Frames {
    fn meta(&mut self, keyframe: bool) -> FrameMeta {
        let frame = self.next;
        self.next += 1;
        FrameMeta {
            stream: 0,
            frame,
            keyframe,
            reduced: false,
            format: Format::H264_420,
            capture_us: now_us(),
            host_us: 1000,
            recovers_from: None,
        }
    }

    /// Leaves a frame out; its number.
    fn skip_one(&mut self) -> u32 {
        self.next += 1;
        self.next - 1
    }

    fn cut(&mut self, keyframe: bool, parity: u8) -> (u32, Vec<Bytes>) {
        let meta = self.meta(keyframe);
        let frame = meta.frame;
        let mut out = Vec::new();
        Packetizer::new(parity).packetize(meta, PICTURE, SMALL_DATAGRAM, &mut out);
        (frame, out)
    }

    pub(crate) async fn send(
        &mut self,
        conn: &quinn::Connection,
        keyframe: bool,
        parity: u8,
        leave_out: Option<usize>,
    ) -> Result<(u32, Vec<Bytes>)> {
        let (frame, packets) = self.cut(keyframe, parity);
        for (i, packet) in packets.iter().enumerate() {
            if Some(i) != leave_out {
                conn.send_datagram(packet.clone())?;
                // Paced, as a host's are: a burst overflows the path.
                tokio::time::sleep(Duration::from_micros(300)).await;
            }
        }
        Ok((frame, packets))
    }

    /// A keyframe with no parity and its second fragment left out.
    async fn send_held_back(&mut self, conn: &quinn::Connection) -> Result<(u32, Vec<Bytes>)> {
        let (frame, packets) = self.send(conn, true, 0, Some(1)).await?;
        ensure!(packets.len() > 2, "the picture took too few fragments");
        // A later frame shows the gap is not just reordering.
        self.send(conn, true, 0, None).await?;
        Ok((frame, packets))
    }

    /// A keyframe with parity and its second fragment left out.
    async fn send_with_parity(&mut self, conn: &quinn::Connection) -> Result<u32> {
        let (frame, _) = self.send(conn, true, 50, Some(1)).await?;
        Ok(frame)
    }
}

/// One connection's fleet exchange. A viewing purpose returns the
/// connection, ready for the control stream; any other is answered and
/// closed, and the viewer's next connection is awaited.
///
/// With `forge`, a viewer in a fleet is also offered a roster its root key
/// never signed: `on_viewer::came_back_unchanged` looks at what became of it.
async fn viewing_exchange(
    conn: quinn::Connection,
    forge: bool,
) -> Result<Option<(quinn::Connection, Purpose, Option<FleetState>)>> {
    let (mut send, mut recv) = timeout(WAIT, conn.accept_bi())
        .await
        .context("no exchange stream")??;
    let Control::FleetHello {
        version,
        purpose,
        fleet,
        ..
    } = next_control(&mut recv, WAIT).await?
    else {
        bail!("the first message is not fleet_hello");
    };
    ensure!(
        version == pace_protocol::VERSION,
        "fleet_hello says version {version}"
    );
    let done = fleet.as_ref().map_or(0, |state| state.roster_version);
    let fleet_id = fleet.as_ref().map(|state| state.id.clone());
    let held = fleet.clone();
    let forged = match (&fleet, forge) {
        (Some(state), true) => Some(on_viewer::forged_roster(state)?),
        _ => None,
    };
    let welcome = Control::FleetWelcome {
        fleet,
        roster: forged,
        rivals: Vec::new(),
        services: Some(pace_protocol::control::HostServices {
            ssh: None,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            viewers: Vec::new(),
            guests: Vec::new(),
            asking: Vec::new(),
            ssh_shared: false,
        }),
        wake: Vec::new(),
        key_change: None,
    };
    send_control(&mut send, &welcome).await?;
    // Whatever the viewer passes on, until it finishes its side.
    while let Some(message) = timeout(WAIT, recv_control(&mut recv))
        .await
        .context("the exchange did not finish")??
    {
        ensure!(
            matches!(message, Control::Roster { .. } | Control::Removed { .. }),
            "unexpected message in the exchange: {message:?}"
        );
    }
    // A viewing client does not wait for this (section 4.2), and may
    // already have stopped reading the stream.
    let _ = send_control(
        &mut send,
        &Control::FleetDone {
            roster_version: done,
            fleet: fleet_id,
        },
    )
    .await;
    let _ = send.finish();
    if matches!(purpose, Purpose::View | Purpose::TakeOver) {
        return Ok(Some((conn, purpose, held)));
    }
    conn.closed().await;
    Ok(None)
}
