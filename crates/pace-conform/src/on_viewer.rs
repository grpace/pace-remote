//! The steps of a viewer's walk past the session's channels: sound, a
//! changed monitor list, rumble, the clipboard, the fleet's changes, and a
//! viewer that opens this peer as its guest.

use crate::recv_control;
use crate::{
    Report, WAIT, message, next_control, now_us,
    viewer::{CLOSE_FINAL, Frames, PICTURE_SIZE},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use pace_network::{
    Identity, Listener,
    fleet::{RootKey, Roster},
    guest, send_control, share,
};
use pace_protocol::{
    control::{Codec, Control, FleetState},
    guest::GuestLink,
    share::{ClipItem, ClipKind, Share},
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

/// A session in progress, as the steps here reach it.
pub struct Live {
    pub conn: quinn::Connection,
    pub to_viewer: mpsc::UnboundedSender<Control>,
    pub pings: Arc<AtomicU32>,
}

impl Live {
    /// The viewer is still there, pinging: what a step ends on when what it
    /// was sent should have changed nothing.
    async fn alive(&self) -> Result<()> {
        let was = self.pings.load(Ordering::Relaxed);
        let until = Instant::now() + Duration::from_secs(3);
        while self.pings.load(Ordering::Relaxed) == was {
            if let Some(reason) = self.conn.close_reason() {
                bail!("the viewer closed: {reason}");
            }
            ensure!(Instant::now() < until, "no ping in 3 s");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Ok(())
    }

    fn say(&self, json: String) -> Result<()> {
        self.to_viewer
            .send(message(json)?)
            .map_err(|_| anyhow!("the control stream ended"))
    }
}

/// One sound datagram (section 8): 240 samples, one Opus packet of a single
/// byte, a stereo CELT frame of 5 ms with nothing in it, which decodes to
/// silence.
fn sound_frame(seq: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(21);
    out.push(3);
    out.push(0);
    out.extend_from_slice(&240u16.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&now_us().to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.push(0xEC);
    out
}

pub async fn sound(report: &mut Report, live: &Live, asked: bool) {
    const NAME: &str = "sound: frames, and ones it must drop, leave the session up";
    if !asked {
        report.skip(NAME, "the viewer did not ask for sound");
        return;
    }
    let sent = async {
        for seq in 0..40 {
            live.conn.send_datagram(sound_frame(seq).into())?;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // Section 8: no samples, and a length that does not add up.
        let mut none = sound_frame(40);
        none[2] = 0;
        none[3] = 0;
        live.conn.send_datagram(none.into())?;
        let mut short = sound_frame(41);
        short[16] = 9;
        live.conn.send_datagram(short.into())?;
        live.alive().await
    };
    report.step(NAME, sent.await);
}

pub async fn monitors(report: &mut Report, live: &Live) {
    let list = |shown: &str| {
        format!(
            r#"{{"type":"monitors","monitors":[{{"id":"M1","name":"Scripted","x":0,"y":0,"width":{PICTURE_SIZE},"height":{PICTURE_SIZE},"primary":true}},{{"id":"M2","name":"Scripted Too","x":{PICTURE_SIZE},"y":0,"width":{PICTURE_SIZE},"height":{PICTURE_SIZE}}}],"shown":{shown},"all":true}}"#
        )
    };
    let changed = async {
        live.say(list(r#"{"monitor":"M1"}"#))?;
        live.alive().await?;
        live.say(list(r#""all""#))?;
        live.alive().await?;
        live.say(list(r#"{"monitor":"M1"}"#))?;
        live.alive().await
    };
    report.step(
        "monitors: a list that changes in the session is taken",
        changed.await,
    );
}

pub async fn controllers(report: &mut Report, live: &Live, offered: bool) {
    const NAME: &str = "controllers: rumble for a slot it did not announce is ignored";
    if !offered {
        report.skip(NAME, "the viewer offered none");
        return;
    }
    let rumble = async {
        live.say(r#"{"type":"rumble","slot":3,"low":0,"high":0,"ms":1}"#.to_owned())?;
        live.alive().await
    };
    report.step(NAME, rumble.await);
}

/// A stream the viewer opened after the sharing channel, with its first
/// message read.
type Opened = (quinn::SendStream, quinn::RecvStream, Share);

/// The viewer's streams after the sharing channel, told apart by their
/// first message (section 9.1), since its fetches and its files can come
/// in any order.
pub struct Streams {
    fetches: mpsc::UnboundedReceiver<Opened>,
    files: mpsc::UnboundedReceiver<Opened>,
}

pub fn route_streams(conn: quinn::Connection) -> Streams {
    let (fetch_tx, fetches) = mpsc::unbounded_channel();
    let (file_tx, files) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((send, mut recv)) = conn.accept_bi().await {
            let (fetch_tx, file_tx) = (fetch_tx.clone(), file_tx.clone());
            tokio::spawn(async move {
                if let Ok(Some(first)) = share::recv(&mut recv).await {
                    let to = match first {
                        Share::ClipboardFetch { .. } => &fetch_tx,
                        _ => &file_tx,
                    };
                    let _ = to.send((send, recv, first));
                }
            });
        }
    });
    Streams { fetches, files }
}

/// Files from the viewer (section 9.3): the first is taken and the second
/// refused, and neither ends the session. The viewer sends them only when
/// a person drops them, or when it was started with its test switch.
pub async fn files(report: &mut Report, live: &Live, streams: &mut Streams, expected: bool) {
    const NAME: &str = "files: a dropped file arrives whole";
    if !expected {
        report.skip(
            NAME,
            "a viewer sends one when a person drops it: give --expect-files and start it with \
             --send-files A B",
        );
        return;
    }
    let taken = async {
        let (mut send, mut recv, first) = timeout(Duration::from_secs(10), streams.files.recv())
            .await
            .context("no file came")?
            .ok_or_else(|| anyhow!("the connection ended"))?;
        let Share::File { name, size, .. } = first else {
            bail!("expected a file, got {first:?}");
        };
        ensure!(
            !name.is_empty() && !name.contains(['/', '\\']),
            "it sent the name {name:?}, with a path in it"
        );
        let bytes = timeout(WAIT, share::recv_bytes(&mut recv, size))
            .await
            .context("the bytes did not come")??;
        ensure!(
            bytes.len() as u64 == size,
            "{} bytes of {size}",
            bytes.len()
        );
        let mut past = [0u8; 1];
        let end = timeout(WAIT, recv.read(&mut past))
            .await
            .context("it did not finish its side")??;
        ensure!(end.is_none(), "it sent more than the size it announced");
        share::send(&mut send, &Share::FileSaved { name }).await?;
        send.finish()?;
        Ok(())
    };
    report.step(NAME, taken.await);
    let refused = async {
        let (mut send, mut recv, first) = timeout(Duration::from_secs(10), streams.files.recv())
            .await
            .context("no second file came")?
            .ok_or_else(|| anyhow!("the connection ended"))?;
        ensure!(matches!(first, Share::File { .. }), "got {first:?}");
        let answer = Share::FileRefused {
            reason: "pace-conform refuses this one".to_owned(),
        };
        share::send(&mut send, &answer).await?;
        send.finish()?;
        let _ = recv.stop(1u32.into());
        live.alive().await
    };
    report.step("files: a refused file leaves the session up", refused.await);
}

/// The clipboard from the host's side (section 9.2).
pub async fn clipboard(
    report: &mut Report,
    streams: &mut Streams,
    channel: Option<(quinn::SendStream, quinn::RecvStream, bool)>,
    read_clipboard: Option<&str>,
) {
    const NAME: &str = "clipboard: what the host offers is fetched";
    let Some((mut out, _back, true)) = channel else {
        report.skip(NAME, "the viewer does not share its clipboard");
        return;
    };
    let text = format!("pace-conform for the viewer {}", now_us());
    let fetched = async {
        let offer = Share::ClipboardOffer {
            serial: 1,
            items: vec![ClipItem {
                kind: ClipKind::Text,
                size: text.len() as u64,
            }],
        };
        share::send(&mut out, &offer).await?;
        let (mut send, _recv, first) = timeout(WAIT, streams.fetches.recv())
            .await
            .context("the viewer did not fetch the offer")?
            .ok_or_else(|| anyhow!("the connection ended"))?;
        match first {
            Share::ClipboardFetch { serial: 1, kinds } => {
                ensure!(kinds.contains(&ClipKind::Text), "it asked for {kinds:?}");
            }
            other => bail!("expected a fetch of offer 1, got {other:?}"),
        }
        share::send(
            &mut send,
            &Share::ClipboardData {
                kind: ClipKind::Text,
                size: text.len() as u64,
            },
        )
        .await?;
        send.write_all(text.as_bytes()).await?;
        send.finish()?;
        Ok(())
    };
    if report.step(NAME, fetched.await).is_none() {
        return;
    }
    const THERE: &str = "clipboard: what was fetched is on the viewer's clipboard";
    let Some(command) = read_clipboard else {
        report.skip(THERE, "give --read-clipboard to look");
        return;
    };
    let there = async {
        let until = Instant::now() + WAIT;
        loop {
            let output = crate::shell(command)
                .output()
                .context("cannot run --read-clipboard")?;
            if String::from_utf8_lossy(&output.stdout).trim_end() == text {
                return Ok(());
            }
            ensure!(Instant::now() < until, "the clipboard does not hold it");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    report.step(THERE, there.await);
}

/// A roster the viewer's root key never signed, for a fleet it is in: a
/// high version, so that only the signature keeps it out.
pub fn forged_roster(state: &FleetState) -> Result<String> {
    let other = RootKey::generate()?;
    let mut roster = Roster::new();
    roster.version = state.roster_version + 10;
    Ok(other.sign(&roster)?)
}

/// Closes as a host that went away, and reads what the viewer holds when it
/// comes back: a forged roster sent in the first exchange changed nothing.
pub async fn came_back_unchanged(
    report: &mut Report,
    listener: &Listener,
    conn: &quinn::Connection,
    first: &FleetState,
) {
    conn.close(0u32.into(), b"host stopping");
    let back = async {
        let session = timeout(Duration::from_secs(20), listener.accept())
            .await
            .context("the viewer did not come back")?
            .ok_or_else(|| anyhow!("the listener closed"))??;
        let (_send, mut recv) = timeout(WAIT, session.conn.accept_bi())
            .await
            .context("no exchange stream")??;
        let hello = next_control(&mut recv, WAIT).await?;
        session
            .conn
            .close(CLOSE_FINAL.into(), b"pace-conform is done");
        match hello {
            Control::FleetHello {
                fleet: Some(state), ..
            } => {
                ensure!(
                    state.id == first.id && state.roster_version == first.roster_version,
                    "it holds {state:?}, and held {first:?}"
                );
                ensure!(
                    state.digest == first.digest,
                    "what it holds changed: digest {} was {}",
                    state.digest,
                    first.digest
                );
                Ok(())
            }
            other => bail!("expected fleet_hello with its fleet, got {other:?}"),
        }
    };
    report.step(
        "fleet: a roster signed by another key is not taken",
        back.await,
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
}

/// Plays a computer that invited the viewer: the guest's exchange of
/// section 10.10, its session, and the end of its invite.
pub async fn check_guest(listen: SocketAddr, identity: &Identity, wait: Duration) -> Result<()> {
    let mut report = Report::default();
    let listener = Listener::bind(listen, identity, Arc::new(|_| true))?;
    let invites = guest::Invites::default();
    let now = || now_us() / 1_000_000;
    let made = invites
        .make(
            now(),
            false,
            pace_protocol::control::GuestScreens::All,
            vec![listen],
            identity.fingerprint(),
        )
        .map_err(|e| anyhow!("cannot make an invite: {e}"))?;
    let link = GuestLink::parse(&made.link).map_err(|e| anyhow!("{e}"))?;
    println!("listening on {listen}: open this link as a guest");
    println!("      {}", link.to_text());

    // A client may ask to be let in on a connection of its own and open
    // the picture on the next (section 10.10: each runs the whole exchange).
    let proved = async {
        let until = Instant::now() + wait;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let session = timeout(left, listener.accept())
                .await
                .context("no viewer came")?
                .ok_or_else(|| anyhow!("the listener closed"))??;
            let conn = pace_network::Conn::from(session.conn.clone());
            let calling = guest::Calling::App {
                own: identity.fingerprint(),
                peer: session.peer,
            };
            let (mut proven, _) = timeout(
                guest::PROOFS_WITHIN,
                guest::host_proofs(&conn, &invites, calling, now()),
            )
            .await
            .context("the proofs took too long")?
            .map_err(|_| anyhow!("the viewer did not prove the invite's secret"))?;
            let admitted = guest::host_decide(
                &conn,
                &invites,
                &mut proven,
                session.peer,
                "pace-conform",
                now,
            )
            .await
            .map_err(|r| anyhow!("{}", r.words()))?;
            guest::host_welcome(&mut proven, "pace-conform", &admitted).await?;
            match timeout(Duration::from_secs(15), session.conn.accept_bi()).await {
                Ok(Ok(streams)) => return Ok::<_, anyhow::Error>((session.conn, streams)),
                // It only asked: its picture comes on the next connection.
                Ok(Err(_)) => continue,
                Err(_) => bail!("it was let in and opened no control stream"),
            }
        }
    };
    let Some((conn, (mut send, mut recv))) =
        report.step("guests: the viewer proves the invite", proved.await)
    else {
        return report.finish();
    };

    let opened = async {
        let offered = match next_control(&mut recv, WAIT).await? {
            Control::Hello {
                codecs, gamepads, ..
            } => {
                ensure!(
                    codecs.contains(&Codec::H264),
                    "this script sends H.264, and the viewer did not offer it"
                );
                gamepads.is_some()
            }
            other => bail!("expected hello, got {other:?}"),
        };
        let gamepads = if offered {
            r#","gamepads":{"on":{"slots":1,"rumble":false}}"#
        } else {
            ""
        };
        let welcome = format!(
            r#"{{"type":"welcome","version":{},"name":"pace-conform","codec":"h264","chroma":"420","width":{PICTURE_SIZE},"height":{PICTURE_SIZE},"fps":30,"bitrate_kbps":2000,"encoder":"scripted","os":"linux"{gamepads},"monitors":{{"monitors":[{{"id":"M1","name":"Scripted","x":0,"y":0,"width":{PICTURE_SIZE},"height":{PICTURE_SIZE},"primary":true}}],"shown":{{"monitor":"M1"}}}}}}"#,
            pace_protocol::VERSION
        );
        send_control(&mut send, &message(welcome)?).await?;
        Ok::<_, anyhow::Error>(())
    };
    if report
        .step("guests: its hello is welcomed", opened.await)
        .is_none()
    {
        return report.finish();
    }

    let mut frames = Frames::default();
    report.step(
        "guests: it is sent a picture",
        frames.send(&conn, true, 0, None).await.map(|_| ()),
    );

    let pinged = async {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match timeout(left, recv_control(&mut recv))
                .await
                .context("no ping in 3 s")??
            {
                Some(Control::Ping { t_us }) => {
                    let pong = Control::Pong {
                        t_us,
                        peer_us: now_us(),
                    };
                    send_control(&mut send, &pong).await?;
                    return Ok(());
                }
                Some(_) => {}
                None => bail!("the control stream ended"),
            }
        }
    };
    report.step("guests: the viewer pings", pinged.await);

    // Section 10.10: anything else a guest opens is refused, with code 1.
    // A viewer may try its sharing channel, and must take the refusal.
    match timeout(Duration::from_secs(1), conn.accept_bi()).await {
        Ok(Ok((mut out, mut back))) => {
            let _ = out.reset(1u32.into());
            let _ = back.stop(1u32.into());
            let survived = async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                match conn.close_reason() {
                    None => Ok(()),
                    Some(reason) => Err(anyhow!("the viewer closed: {reason}")),
                }
            };
            report.step("guests: a refused sharing channel is taken", survived.await);
        }
        _ => report.skip(
            "guests: a refused sharing channel is taken",
            "the viewer opened none",
        ),
    }

    // Close code 10: the invite ended, and the link opens nothing again.
    conn.close(10u32.into(), b"this invite ended");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let stayed_away = async {
        match timeout(Duration::from_secs(3), listener.accept()).await {
            Err(_) => Ok(()),
            Ok(_) => Err(anyhow!("it connected again after code 10, which is final")),
        }
    };
    report.step("guests: code 10 is final", stayed_away.await);
    report.finish()
}
