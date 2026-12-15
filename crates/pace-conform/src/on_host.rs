//! The steps of a host's walk past the session's channels: sound (section
//! 8), monitors (5.6), controllers (6.1, 6.2), the clipboard and files (9),
//! guests (5.7, 10.10) and the fleet's changes (4.2, 10.2, 10.3).

use crate::{
    Report, WAIT, host::Options, host::pong_for, host::whole_keyframe, message, next_control,
    now_us,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use pace_network::{
    Identity, ServerTrust, connect,
    fleet::{FleetDir, Role, RootKey, Roster, SignedRemoval, claimed_root},
    guest, send_control, share,
};
use pace_protocol::{
    audio::AudioState,
    control::{Control, FleetState, InviteState, Purpose},
    gamepad::GamepadAnswer,
    guest::GuestLink,
    monitor::{Monitors, Shown},
    share::{ClipItem, ClipKind, Share},
};
use std::{
    collections::BTreeSet,
    net::SocketAddr,
    time::{Duration, Instant},
};
use tokio::{sync::mpsc, time::timeout};

/// A session in progress, for the steps that talk on its control stream.
pub struct Live<'a> {
    pub conn: &'a quinn::Connection,
    pub send: &'a mut quinn::SendStream,
    pub control: &'a mut mpsc::UnboundedReceiver<Control>,
}

impl Live<'_> {
    /// The session still answers: what a step ends on when what it did
    /// should have changed nothing.
    async fn alive(&mut self) -> Result<()> {
        let t_us = now_us();
        send_control(self.send, &Control::Ping { t_us }).await?;
        pong_for(self.control, t_us).await
    }

    /// Sends one message and waits for a `monitors` it brings.
    async fn monitors_after(
        &mut self,
        ask: String,
        until: impl Fn(&Monitors) -> bool,
    ) -> Result<Monitors> {
        while self.control.try_recv().is_ok() {}
        send_control(self.send, &message(ask)?).await?;
        let end = Instant::now() + Duration::from_secs(10);
        let mut last = None;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match timeout(left, self.control.recv()).await {
                Ok(Some(Control::Monitors(m))) => {
                    if until(&m) {
                        return Ok(m);
                    }
                    last = Some(m);
                }
                Ok(Some(_)) => {}
                Ok(None) => bail!("the control stream ended"),
                Err(_) => match last {
                    Some(m) => bail!("the last list said {:?}", m.shown),
                    None => bail!("no monitors message in time"),
                },
            }
        }
    }
}

fn shown_json(shown: &Shown) -> String {
    match shown {
        Shown::All => r#""all""#.to_owned(),
        Shown::Fitted => r#""fitted""#.to_owned(),
        Shown::Monitor(id) => format!(r#"{{"monitor":{id:?}}}"#),
    }
}

fn choose(shown: &Shown) -> String {
    format!(
        r#"{{"type":"choose_monitor","show":{}}}"#,
        shown_json(shown)
    )
}

// --- Sound (section 8) ------------------------------------------------------

/// One sound datagram, read by its offsets. `None` when section 8 says a
/// receiver must drop it.
fn sound_frame(packet: &[u8]) -> Option<u32> {
    if packet.len() < 20 || packet[0] != 3 {
        return None;
    }
    let samples = u16::from_le_bytes([packet[2], packet[3]]);
    let seq = u32::from_le_bytes([packet[4], packet[5], packet[6], packet[7]]);
    let len = u16::from_le_bytes([packet[16], packet[17]]) as usize;
    let prev = u16::from_le_bytes([packet[18], packet[19]]) as usize;
    (samples > 0 && len > 0 && packet.len() == 20 + len + prev).then_some(seq)
}

pub async fn sound(report: &mut Report, conn: &quinn::Connection, answer: Option<&AudioState>) {
    const NAME: &str = "sound: datagrams are as section 8 lays them out";
    match answer {
        None => {
            report.step::<()>(
                "sound: welcome answers the viewer's ask",
                Err(anyhow!("hello asked for sound and welcome has no `audio`")),
            );
        }
        Some(AudioState::Off(why)) => {
            report.step("sound: welcome answers the viewer's ask", Ok(()));
            report.skip(NAME, &format!("the host says it has none: {why}"));
        }
        Some(AudioState::On) => {
            report.step("sound: welcome answers the viewer's ask", Ok(()));
            let until = Instant::now() + Duration::from_secs(3);
            let mut first = None;
            let mut bad = 0u32;
            let outcome: Result<Option<()>> = async {
                loop {
                    let left = until.saturating_duration_since(Instant::now());
                    let Ok(packet) = timeout(left, conn.read_datagram()).await else {
                        return Ok(None);
                    };
                    let packet = packet?;
                    crate::kept_datagram(&packet);
                    if packet.first() != Some(&3) {
                        continue;
                    }
                    let Some(seq) = sound_frame(&packet) else {
                        bad += 1;
                        continue;
                    };
                    match first {
                        None => first = Some(seq),
                        Some(was) if seq.wrapping_sub(was) < u32::MAX / 2 && seq != was => {
                            ensure!(bad == 0, "{bad} sound datagrams were malformed");
                            return Ok(Some(()));
                        }
                        Some(_) => {}
                    }
                }
            }
            .await;
            match outcome {
                Ok(Some(())) => {
                    report.step(NAME, Ok(()));
                }
                Ok(None) if first.is_none() => {
                    report.skip(NAME, "nothing is playing on the host (it then sends none)")
                }
                Ok(None) => {
                    report.step::<()>(NAME, Err(anyhow!("one frame came, and no later one")));
                }
                Err(e) => {
                    report.step::<()>(NAME, Err(e));
                }
            }
        }
    }
}

// --- Monitors (section 5.6) -------------------------------------------------

fn check_list(list: &Monitors) -> Result<()> {
    let ids: BTreeSet<&str> = list.monitors.iter().map(|m| m.id.as_str()).collect();
    ensure!(ids.len() == list.monitors.len(), "two monitors share an id");
    ensure!(
        list.monitors.iter().all(|m| m.width > 0 && m.height > 0),
        "a monitor has no size"
    );
    match &list.shown {
        Shown::Monitor(id) => ensure!(ids.contains(id.as_str()), "it shows {id}, not listed"),
        Shown::All => ensure!(list.all, "it shows every monitor and says it cannot"),
        Shown::Fitted => {}
    }
    Ok(())
}

/// A screen the host added for this session, turned on its side and back,
/// as a tablet would be (section 5.6, "A made screen is never stood in
/// for"): the host makes it again at the new size, or says why not and
/// sends black, and no list it sends meanwhile shows one of its own
/// monitors. Stops at the first that does.
pub async fn added_screen_turns(report: &mut Report, live: &mut Live<'_>, privacy: bool) -> bool {
    // The privacy screen first, where asked: a screen that cannot be made
    // again must not light the monitors (section 5.6).
    let mut blank = false;
    if privacy {
        let on = live
            .monitors_after(r#"{"type":"privacy","on":true}"#.to_owned(), |m| {
                m.privacy.is_some()
            })
            .await
            .map(|m| m.privacy_on());
        match report.step("added screen: the host's monitors blanked", on) {
            Some(true) => blank = true,
            Some(false) => println!("      the host cannot blank its monitors here"),
            None => return false,
        }
    }
    for (width, height) in [(720u32, 1280u32), (1280, 720)] {
        let step = async {
            while live.control.try_recv().is_ok() {}
            let ask =
                format!(r#"{{"type":"display","width":{width},"height":{height},"scale":100}}"#);
            send_control(live.send, &message(ask)?).await?;
            whole_keyframe(live.conn, None, Duration::from_secs(20))
                .await
                .context("no keyframe followed the turn")?;
            // What the host says of it comes with the restart, or soon
            // after.
            let end = Instant::now() + Duration::from_secs(2);
            let mut said = None;
            loop {
                let left = end.saturating_duration_since(Instant::now());
                match timeout(left, live.control.recv()).await {
                    Ok(Some(Control::Monitors(m))) => {
                        ensure!(
                            m.shown == Shown::Fitted,
                            "turned, the host shows {:?}: stopping",
                            m.shown
                        );
                        ensure!(
                            !blank || m.privacy_on(),
                            "turned, the host's monitors are no longer blank"
                        );
                        said = Some(m.withheld);
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => bail!("the control stream ended"),
                    Err(_) => break,
                }
            }
            match said {
                Some(Some(why)) => {
                    println!("      the host sends black at {width}x{height}: {why}")
                }
                Some(None) => println!("      the added screen is {width}x{height}"),
                None => println!("      the host said nothing new of its screens"),
            }
            Ok(())
        };
        let name =
            format!("added screen: turned to {width}x{height}, it stays the added screen or black");
        if report.step(&name, step.await).is_none() {
            return false;
        }
    }
    true
}

pub async fn monitors(report: &mut Report, live: &mut Live<'_>, first: &Monitors, changes: bool) {
    report.step("monitors: welcome's list is well formed", check_list(first));
    let same = first.shown.clone();
    let answered = live.monitors_after(choose(&same), |_| true).await;
    report.step(
        "monitors: a choice that changes nothing is answered",
        answered.and_then(|m| check_list(&m)),
    );
    const CHANGING: &str = "monitors: choosing what the picture shows";
    if !changes {
        report.skip(CHANGING, "changes the computer: run with --changes");
        return;
    }
    let unknown = async {
        let wanted = Shown::Monitor("no-such-monitor".to_owned());
        let m = live.monitors_after(choose(&wanted), |_| true).await?;
        ensure!(m.shown == same, "it now shows {:?}", m.shown);
        Ok(())
    };
    report.step(
        "monitors: a monitor it does not have leaves the picture",
        unknown.await,
    );

    let mut choices: Vec<Shown> = first
        .monitors
        .iter()
        .map(|m| Shown::Monitor(m.id.clone()))
        .filter(|s| *s != same)
        .collect();
    if first.all && same != Shown::All {
        choices.push(Shown::All);
    }
    if choices.is_empty() {
        report.skip(CHANGING, "one monitor, and nothing else to show");
    } else {
        for wanted in &choices {
            let step = async {
                let w = wanted.clone();
                let m = live
                    .monitors_after(choose(wanted), move |m| m.shown == w)
                    .await?;
                check_list(&m)?;
                whole_keyframe(live.conn, None, Duration::from_secs(5))
                    .await
                    .context("no keyframe followed the choice")?;
                Ok(())
            };
            let name = format!(
                "monitors: showing {} brings it and a keyframe",
                shown_json(wanted)
            );
            report.step(&name, step.await);
        }
        let back = same.clone();
        let restored = live
            .monitors_after(choose(&same), move |m| m.shown == back)
            .await
            .map(|_| ());
        report.step("monitors: back to what it showed first", restored);
    }

    let privacy = async {
        let on = live
            .monitors_after(r#"{"type":"privacy","on":true}"#.to_owned(), |m| {
                m.privacy.is_some()
            })
            .await?;
        let state = on
            .privacy
            .as_ref()
            .ok_or_else(|| anyhow!("no privacy state"))?;
        if state.can.is_yes() {
            ensure!(state.on, "the host can blank its monitors and did not");
        } else {
            ensure!(!state.on, "the host says it cannot and that it did");
        }
        let off = live
            .monitors_after(r#"{"type":"privacy","on":false}"#.to_owned(), |m| {
                m.privacy.as_ref().is_some_and(|p| !p.on)
            })
            .await?;
        check_list(&off)
    };
    report.step(
        "monitors: the privacy screen is answered, and goes off",
        privacy.await,
    );
}

// --- Controllers (sections 6.1 and 6.2) -------------------------------------

/// A controller state datagram (kind 8), at rest but for `buttons`.
fn pad_state(slot: u8, edges: u16, seq: u32, buttons: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(36);
    out.push(8);
    out.push(slot);
    out.extend_from_slice(&edges.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&buttons.to_le_bytes());
    // Four axes and two triggers at rest, then three earlier states.
    out.resize(36, 0);
    out
}

pub async fn controllers(
    report: &mut Report,
    live: &mut Live<'_>,
    input: Option<&mut quinn::SendStream>,
    answer: Option<&GamepadAnswer>,
) {
    let answered = "controllers: welcome answers the viewer's offer";
    let Some(answer) = answer else {
        report.step::<()>(
            answered,
            Err(anyhow!(
                "hello offered controllers and welcome has no `gamepads`"
            )),
        );
        return;
    };
    report.step(answered, Ok(()));
    let Some(input) = input else {
        report.skip("controllers", "the input stream did not open");
        return;
    };
    match answer {
        GamepadAnswer::Off(why) => {
            let refused = async {
                // Never sent by a viewer told `off`; a host must drop it.
                live.conn
                    .send_datagram(pad_state(0, 1, 1, 1).into())
                    .context("sending a state")?;
                live.alive().await
            };
            report.step(
                "controllers: a state from a viewer told off is dropped",
                refused.await,
            );
            report.skip(
                "controllers: a controller's life",
                &format!("the host offers none: {why}"),
            );
        }
        GamepadAnswer::On { slots, .. } => {
            let slots = *slots;
            let life = async {
                // Arrived: slot 0, Xbox-style, with rumble.
                input.write_all(&[7, 0, 1, 1, 0]).await?;
                // A press of south on the stream (type 10), then its state
                // by datagram, as a viewer sends them.
                input.write_all(&[10, 0, 1, 0, 1, 0, 0, 0]).await?;
                live.conn.send_datagram(pad_state(0, 1, 1, 1).into())?;
                // The release, by datagram alone: the next one heals it.
                live.conn.send_datagram(pad_state(0, 2, 2, 0).into())?;
                tokio::time::sleep(Duration::from_millis(30)).await;
                // Left.
                input.write_all(&[8, 0]).await?;
                live.alive().await
            };
            report.step("controllers: arrives, is pressed, leaves", life.await);
            let bad = async {
                // A slot it did not offer, a state for a slot with no
                // controller, and a datagram of the wrong length.
                input.write_all(&[7, slots.max(4), 1, 0, 0]).await?;
                live.conn.send_datagram(pad_state(1, 1, 1, 1).into())?;
                live.conn.send_datagram(vec![8u8, 0, 1, 0].into())?;
                live.alive().await
            };
            report.step(
                "controllers: what it must ignore does not end the session",
                bad.await,
            );
        }
    }
}

/// Section 6: a viewer that finishes its input stream is still watching.
pub async fn input_ends(
    report: &mut Report,
    live: &mut Live<'_>,
    input: Option<quinn::SendStream>,
) {
    let name = "input: finishing the stream leaves the session open";
    let Some(mut stream) = input else {
        report.skip(name, "the input stream did not open");
        return;
    };
    let ended = async {
        stream.finish()?;
        tokio::time::sleep(Duration::from_millis(400)).await;
        ensure!(
            live.conn.close_reason().is_none(),
            "the host closed the session: {:?}",
            live.conn.close_reason()
        );
        live.alive().await
    };
    report.step(name, ended.await);
}

// --- The clipboard (sections 9.1 and 9.2) -----------------------------------

const CLIP_TEXT: &str = "pace-conform clipboard check";

/// The next message on the sharing channel that `want` picks.
async fn on_channel<T>(
    back: &mut quinn::RecvStream,
    wait: Duration,
    want: impl Fn(Share) -> Option<T>,
) -> Result<T> {
    let until = Instant::now() + wait;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let msg = timeout(left, share::recv(back))
            .await
            .context("nothing in time")??
            .ok_or_else(|| anyhow!("the channel ended"))?;
        if let Some(found) = want(msg) {
            return Ok(found);
        }
    }
}

pub async fn clipboard(
    report: &mut Report,
    conn: &quinn::Connection,
    mut out: quinn::SendStream,
    mut back: quinn::RecvStream,
    allowed: bool,
    options: &Options,
) {
    if !allowed {
        report.skip("clipboard", "the host says it does not share its clipboard");
        return;
    }
    // Section 9.2: the host fetches an offer and says when it is in place.
    let given = async {
        let offer = Share::ClipboardOffer {
            serial: 1,
            items: vec![ClipItem {
                kind: ClipKind::Text,
                size: CLIP_TEXT.len() as u64,
            }],
        };
        share::send(&mut out, &offer).await?;
        let (mut send, mut recv) = timeout(WAIT, conn.accept_bi())
            .await
            .context("the host did not fetch the offer")??;
        match timeout(WAIT, share::recv(&mut recv))
            .await
            .context("no fetch")??
        {
            Some(Share::ClipboardFetch { serial: 1, kinds }) => {
                ensure!(kinds == [ClipKind::Text], "it asked for {kinds:?}");
            }
            other => bail!("expected a fetch of offer 1, got {other:?}"),
        }
        share::send(
            &mut send,
            &Share::ClipboardData {
                kind: ClipKind::Text,
                size: CLIP_TEXT.len() as u64,
            },
        )
        .await?;
        send.write_all(CLIP_TEXT.as_bytes()).await?;
        send.finish()?;
        let in_place = on_channel(&mut back, Duration::from_secs(10), |m| match m {
            Share::ClipboardSet {
                serial: 1,
                in_place,
            } => Some(in_place),
            _ => None,
        })
        .await?;
        ensure!(
            in_place,
            "the host says it could not put it on its clipboard"
        );
        Ok(())
    };
    report.step(
        "clipboard: an offer is fetched and put in place",
        given.await,
    );

    const OFFERED: &str = "clipboard: what the host copies is offered and fetched";
    let Some(command) = &options.copy_on_host else {
        report.skip(OFFERED, "give --copy-on-host to copy something there");
        return;
    };
    let text = format!("pace-conform from the host {}", now_us());
    let taken = async {
        let status = crate::shell(command)
            .env("CONFORM_TEXT", &text)
            .status()
            .context("cannot run --copy-on-host")?;
        ensure!(status.success(), "--copy-on-host failed: {status}");
        let (serial, items) = on_channel(&mut back, Duration::from_secs(10), |m| match m {
            Share::ClipboardOffer { serial, items } => Some((serial, items)),
            _ => None,
        })
        .await?;
        ensure!(
            items.iter().any(|i| i.kind == ClipKind::Text),
            "the offer holds no text: {items:?}"
        );
        let (mut send, mut recv) = share::open(conn).await?;
        share::send(
            &mut send,
            &Share::ClipboardFetch {
                serial,
                kinds: vec![ClipKind::Text],
            },
        )
        .await?;
        send.finish()?;
        let size = match timeout(WAIT, share::recv(&mut recv))
            .await
            .context("no answer")??
        {
            Some(Share::ClipboardData {
                kind: ClipKind::Text,
                size,
            }) => size,
            other => bail!("expected the text, got {other:?}"),
        };
        ensure!(size == text.len() as u64, "it holds {size} bytes");
        let bytes = timeout(WAIT, share::recv_bytes(&mut recv, size))
            .await
            .context("the bytes did not come")??;
        ensure!(bytes == text.as_bytes(), "it sent other text");
        Ok(serial)
    };
    let Some(serial) = report.step(OFFERED, taken.await) else {
        return;
    };
    let stale = async {
        let (mut send, mut recv) = share::open(conn).await?;
        share::send(
            &mut send,
            &Share::ClipboardFetch {
                serial: serial + 100,
                kinds: vec![ClipKind::Text],
            },
        )
        .await?;
        send.finish()?;
        match timeout(WAIT, share::recv(&mut recv))
            .await
            .context("no answer")??
        {
            Some(Share::ClipboardGone) => Ok(()),
            other => bail!("expected clipboard_gone, got {other:?}"),
        }
    };
    report.step(
        "clipboard: a fetch of an offer it no longer holds is gone",
        stale.await,
    );
}

// --- Files (section 9.3) ----------------------------------------------------

/// Sends one file's message and `body`; returns the host's answer.
async fn send_file(conn: &quinn::Connection, first: Share, body: &[u8]) -> Result<Share> {
    let (mut send, mut recv) = share::open(conn).await?;
    share::send(&mut send, &first).await?;
    // A refusal stops the stream: what is left to write no longer matters.
    let _ = send.write_all(body).await;
    let _ = send.finish();
    timeout(WAIT, share::recv(&mut recv))
        .await
        .context("no answer in time")??
        .ok_or_else(|| anyhow!("the stream ended with no answer"))
}

fn file(name: &str, size: u64) -> Share {
    Share::File {
        name: name.to_owned(),
        size,
        folder: Vec::new(),
    }
}

pub async fn files(report: &mut Report, conn: &quinn::Connection, allowed: bool) {
    if !allowed {
        report.skip("files", "the host says it does not take files");
        return;
    }
    let body = b"pace-conform checked this host's file transfers.\n";

    let saved = async {
        match send_file(
            conn,
            file("pace-conform-check.txt", body.len() as u64),
            body,
        )
        .await?
        {
            Share::FileSaved { name } => {
                ensure!(!name.is_empty(), "saved under no name");
                Ok(())
            }
            other => bail!("expected file_saved, got {other:?}"),
        }
    };
    report.step("files: a file is saved", saved.await);

    let hostile = async {
        let name = "../../pace-conform-escape.txt";
        match send_file(conn, file(name, body.len() as u64), body).await? {
            Share::FileSaved { name } => {
                ensure!(
                    !name.contains('/') && !name.contains('\\') && !name.contains(".."),
                    "saved as {name:?}"
                );
                Ok(())
            }
            // Refusing it is as good.
            Share::FileRefused { .. } => Ok(()),
            other => bail!("expected an answer, got {other:?}"),
        }
    };
    report.step(
        "files: a name with a path stays in Downloads",
        hostile.await,
    );

    let short = async {
        match send_file(conn, file("pace-conform-short.txt", 1000), body).await? {
            Share::FileRefused { .. } => Ok(()),
            other => bail!("expected file_refused, got {other:?}"),
        }
    };
    report.step("files: fewer bytes than announced is refused", short.await);

    let long = async {
        let size = body.len() as u64 - 4;
        match send_file(conn, file("pace-conform-long.txt", size), body).await? {
            Share::FileRefused { .. } => Ok(()),
            other => bail!("expected file_refused, got {other:?}"),
        }
    };
    report.step("files: more bytes than announced is refused", long.await);

    let huge = async {
        match send_file(conn, file("pace-conform-huge.bin", u64::MAX), b"").await? {
            Share::FileRefused { .. } => Ok(()),
            other => bail!("expected file_refused, got {other:?}"),
        }
    };
    report.step("files: a size past its limit is refused", huge.await);

    let folder = async {
        let first = Share::Folder {
            folder: vec!["pace-conform-folder".to_owned()],
        };
        match send_file(conn, first, b"").await? {
            Share::FileSaved { .. } => Ok(()),
            other => bail!("expected file_saved, got {other:?}"),
        }
    };
    report.step("files: an empty folder is made", folder.await);
}

// --- Guests (sections 5.7 and 10.10) ----------------------------------------

/// An exchange with `purpose`, up to `FleetDone`.
async fn exchange(
    conn: &quinn::Connection,
    purpose: Purpose,
    fleet: Option<&FleetState>,
) -> Result<()> {
    let (mut send, mut recv) = conn.open_bi().await?;
    let hello = Control::FleetHello {
        version: pace_protocol::VERSION,
        purpose,
        fleet: fleet.cloned(),
        invite: None,
    };
    send_control(&mut send, &hello).await?;
    match next_control(&mut recv, WAIT).await? {
        Control::FleetWelcome { .. } => {}
        other => bail!("expected fleet_welcome, got {other:?}"),
    }
    send.finish()?;
    match next_control(&mut recv, WAIT).await? {
        Control::FleetDone { .. } => Ok(()),
        other => bail!("expected fleet_done, got {other:?}"),
    }
}

/// A connection to the first of a link's places that answers.
async fn reach(link: &GuestLink, identity: &Identity) -> Result<pace_network::Session> {
    let mut last = anyhow!("the link names no place");
    for at in &link.at {
        match timeout(WAIT, connect(*at, identity, ServerTrust::FirstUse)).await {
            Ok(Ok(session)) => return Ok(session),
            Ok(Err(e)) => last = e.into(),
            Err(_) => last = anyhow!("{at} did not answer"),
        }
    }
    Err(last)
}

/// Opens a guest's session, up to `Welcome`.
async fn guest_session(
    session: &pace_network::Session,
) -> Result<(quinn::SendStream, quinn::RecvStream, Option<GamepadAnswer>)> {
    let (mut send, mut recv) = session.conn.open_bi().await?;
    let hello = format!(
        r#"{{"type":"hello","version":{},"name":"pace-conform-guest","codecs":["h264"],"max_fps":30,"bitrate_kbps":2000,"display":[1280,720],"gamepads":{{"rumble":false}}}}"#,
        pace_protocol::VERSION
    );
    send_control(&mut send, &message(hello)?).await?;
    loop {
        match next_control(&mut recv, Duration::from_secs(15)).await? {
            Control::AskingOwner { .. } | Control::Restored(_) => {}
            Control::Welcome { gamepads, .. } => return Ok((send, recv, gamepads)),
            other => bail!("expected welcome, got {other:?}"),
        }
    }
}

async fn next_guests(recv: &mut quinn::RecvStream) -> Result<(Vec<InviteState>, Option<u32>)> {
    match next_control(recv, WAIT).await? {
        Control::Guests {
            invites,
            made,
            refused,
            ..
        } => {
            if let Some(why) = refused {
                bail!("the host refused: {why}");
            }
            Ok((invites, made))
        }
        other => bail!("expected guests, got {other:?}"),
    }
}

pub async fn guests(
    report: &mut Report,
    at: SocketAddr,
    identity: &Identity,
    fleet: Option<&FleetState>,
) {
    if fleet.is_none() {
        report.skip("guests", "the host is in no fleet");
        return;
    }
    let made = async {
        let owner = connect(at, identity, ServerTrust::FirstUse).await?;
        exchange(&owner.conn, Purpose::Invite, fleet).await?;
        let (mut send, mut recv) = owner.conn.open_bi().await?;
        send_control(&mut send, &message(r#"{"type":"guests"}"#.to_owned())?).await?;
        next_guests(&mut recv).await?;
        let ask = r#"{"type":"guest_invite","ask":false}"#;
        send_control(&mut send, &message(ask.to_owned())?).await?;
        loop {
            let (invites, made) = next_guests(&mut recv).await?;
            if let Some(number) = made {
                let invite = invites
                    .iter()
                    .find(|i| i.invite == number)
                    .ok_or_else(|| anyhow!("the list leaves out invite {number}"))?;
                let link = GuestLink::parse(&invite.link)
                    .map_err(|e| anyhow!("its link does not read: {e}"))?;
                ensure!(link.invite == number, "the link names another invite");
                return Ok((owner, send, recv, link));
            }
        }
    };
    let Some((owner, mut owner_send, mut owner_recv, link)) =
        report.step("guests: an owner's device makes an invite", made.await)
    else {
        return;
    };

    let wrong = async {
        let stranger = Identity::generate()?;
        let session = reach(&link, &stranger).await?;
        let mut guessed = link.clone();
        guessed.secret[0] ^= 1;
        let knocked = guest::knock(
            &session.conn,
            &guessed,
            stranger.fingerprint(),
            session.peer,
            "pace-conform",
            || {},
        )
        .await;
        session.conn.close(0u32.into(), b"done");
        ensure!(knocked.is_err(), "a wrong secret was let in");
        Ok(())
    };
    report.step("guests: a wrong secret is turned away", wrong.await);

    let guest_key = match Identity::generate() {
        Ok(key) => key,
        Err(e) => {
            report.step::<()>("guests: a guest is let in", Err(e.into()));
            return;
        }
    };
    let opened = async {
        let session = reach(&link, &guest_key).await?;
        let welcome = guest::knock(
            &session.conn,
            &link,
            guest_key.fingerprint(),
            session.peer,
            "pace-conform",
            || {},
        )
        .await?;
        let (send, recv, gamepads) = guest_session(&session).await?;
        Ok::<_, anyhow::Error>((session, welcome, send, recv, gamepads))
    };
    let Some((session, welcome, _send, _recv, gamepads)) =
        report.step("guests: the right secret opens a session", opened.await)
    else {
        return;
    };
    report.step(
        "guests: its seat starts with a controller, without keyboard or mouse",
        if welcome.seat.controller && !welcome.seat.keyboard_mouse {
            Ok(())
        } else {
            Err(anyhow!("seat {:?}", welcome.seat))
        },
    );
    match gamepads {
        Some(GamepadAnswer::On { slots, .. }) => {
            report.step(
                "guests: one controller slot",
                if slots == 1 {
                    Ok(())
                } else {
                    Err(anyhow!("{slots} slots"))
                },
            );
        }
        _ => report.skip("guests: one controller slot", "the host offers none"),
    }
    let shut_out = async {
        let (mut out, mut back) = session.conn.open_bi().await?;
        out.write_all(&Share::Hello { clipboard: true }.encode())
            .await?;
        let mut byte = [0u8; 1];
        match timeout(WAIT, back.read(&mut byte))
            .await
            .context("the sharing channel was neither answered nor refused")?
        {
            Err(quinn::ReadError::Reset(code)) => {
                ensure!(code.into_inner() == 1, "reset with code {code}");
                Ok(())
            }
            other => bail!("expected a stream refused with code 1, got {other:?}"),
        }
    };
    report.step("guests: the sharing channel is refused", shut_out.await);

    let ended = async {
        let end = format!(r#"{{"type":"guest_end","invite":{}}}"#, link.invite);
        send_control(&mut owner_send, &message(end)?).await?;
        let _ = next_guests(&mut owner_recv).await?;
        let reason = timeout(WAIT, session.conn.closed())
            .await
            .context("the guest's session stayed open")?;
        match reason {
            quinn::ConnectionError::ApplicationClosed(closed) => {
                let code = closed.error_code.into_inner();
                ensure!(code == 10, "closed with code {code}");
                Ok(())
            }
            other => bail!("closed by {other}"),
        }
    };
    report.step("guests: ending the invite closes with code 10", ended.await);

    let gone = async {
        let session = reach(&link, &guest_key).await?;
        let knocked = guest::knock(
            &session.conn,
            &link,
            guest_key.fingerprint(),
            session.peer,
            "pace-conform",
            || {},
        )
        .await;
        session.conn.close(0u32.into(), b"done");
        ensure!(knocked.is_err(), "an ended invite let the guest in");
        Ok(())
    };
    report.step("guests: the link opens nothing afterward", gone.await);
    owner.conn.close(0u32.into(), b"done");
}

// --- The fleet's changes (sections 4.2, 10.2, 10.3) -------------------------

/// A sync that passes on `rosters`; the host's roster, if it sent one,
/// and the version it holds at the end.
async fn sync(
    at: SocketAddr,
    identity: &Identity,
    state: &FleetState,
    rosters: &[String],
) -> Result<(Option<String>, u64)> {
    let session = connect(at, identity, ServerTrust::FirstUse).await?;
    let (mut send, mut recv) = session.conn.open_bi().await?;
    let hello = Control::FleetHello {
        version: pace_protocol::VERSION,
        purpose: Purpose::Sync,
        fleet: Some(state.clone()),
        invite: None,
    };
    send_control(&mut send, &hello).await?;
    let roster = match next_control(&mut recv, WAIT).await? {
        Control::FleetWelcome { roster, .. } => roster,
        other => bail!("expected fleet_welcome, got {other:?}"),
    };
    for signed in rosters {
        send_control(
            &mut send,
            &Control::Roster {
                signed: signed.clone(),
            },
        )
        .await?;
    }
    send.finish()?;
    let done = match next_control(&mut recv, WAIT).await? {
        Control::FleetDone { roster_version, .. } => roster_version,
        other => bail!("expected fleet_done, got {other:?}"),
    };
    session.conn.close(0u32.into(), b"done");
    Ok((roster, done))
}

/// Asks for the host's roster as a device holding none of it, and checks
/// its signature: returns the roster and the version the host holds.
async fn read_roster(
    at: SocketAddr,
    identity: &Identity,
    fleet: &FleetState,
) -> Result<(String, Roster, u64)> {
    let behind = FleetState {
        id: fleet.id.clone(),
        roster_version: 0,
        digest: String::new(),
    };
    let (signed, done) = sync(at, identity, &behind, &[]).await?;
    let signed = signed.ok_or_else(|| anyhow!("a device behind was sent no roster"))?;
    let root = claimed_root(&signed)?;
    ensure!(root.fleet_id() == fleet.id, "the roster is another fleet's");
    let roster = root.verify(&signed)?;
    ensure!(
        roster.version == done,
        "fleet_done says {done}, the roster {}",
        roster.version
    );
    Ok((signed, roster, done))
}

/// The same signed document with its version changed, signature and all.
fn tampered(signed: &str, version: u64) -> Result<String> {
    let mut envelope: serde_json::Value = serde_json::from_str(signed)?;
    let body = envelope["roster"]
        .as_str()
        .ok_or_else(|| anyhow!("the envelope has no roster"))?;
    let changed = body.replacen(
        &format!("\"version\": {version}"),
        &format!("\"version\": {}", version + 1),
        1,
    );
    ensure!(changed != body, "cannot find the version in the document");
    envelope["roster"] = changed.into();
    Ok(serde_json::to_string(&envelope)?)
}

/// What needs no admin device: a device behind is brought up to date, and a
/// roster the root key did not sign changes nothing.
async fn forged_changes_nothing(
    report: &mut Report,
    at: SocketAddr,
    identity: &Identity,
    fleet: &FleetState,
) -> Option<(String, Roster)> {
    let (signed, roster, version) = report.step(
        "fleet: a device behind gets the roster, signed by the root key",
        read_roster(at, identity, fleet).await,
    )?;
    let state = FleetState {
        id: fleet.id.clone(),
        roster_version: version,
        digest: String::new(),
    };
    let forged = async {
        let other = RootKey::generate()?;
        let mut theirs = roster.clone();
        theirs.version += 10;
        let forged = other.sign(&theirs)?;
        let (_, done) = sync(at, identity, &state, &[forged]).await?;
        ensure!(done == version, "the host moved to version {done}");
        Ok(())
    };
    report.step(
        "fleet: a roster signed by another key is not taken",
        forged.await,
    );
    let altered = async {
        let changed = tampered(&signed, version)?;
        let (_, done) = sync(at, identity, &state, &[changed]).await?;
        ensure!(done == version, "the host moved to version {done}");
        Ok(())
    };
    report.step(
        "fleet: a roster changed after signing is not taken",
        altered.await,
    );
    Some((signed, roster))
}

/// The exchange, without changing anything: what a run with no `--changes`
/// may check, since a host drops what it refuses.
pub async fn fleet_read(
    report: &mut Report,
    at: SocketAddr,
    identity: &Identity,
    fleet: Option<&FleetState>,
) {
    let Some(fleet) = fleet else {
        report.skip("fleet", "the host is in no fleet");
        return;
    };
    forged_changes_nothing(report, at, identity, fleet).await;
    report.skip(
        "fleet: a member signed in and removed",
        "changes the fleet: run with --changes and --admin-fleet",
    );
}

pub async fn fleet_changes(
    report: &mut Report,
    at: SocketAddr,
    identity: &Identity,
    fleet: Option<&FleetState>,
    options: &Options,
) {
    let Some(fleet) = fleet else {
        report.skip("fleet", "the host is in no fleet");
        return;
    };
    let Some((first_signed, base)) = forged_changes_nothing(report, at, identity, fleet).await
    else {
        return;
    };
    let Some(admin) = &options.admin_fleet else {
        report.skip(
            "fleet: a member signed in and removed",
            "give --admin-fleet, an admin device's fleet folder",
        );
        return;
    };
    let dir = FleetDir::new(admin);
    let root = match dir.root_key("check a host against the protocol") {
        Ok(Some(root)) if root.public().fleet_id() == fleet.id => root,
        Ok(Some(_)) => {
            report.step::<()>(
                "fleet: the admin folder holds the root key",
                Err(anyhow!("that folder is another fleet's")),
            );
            return;
        }
        Ok(None) => {
            report.step::<()>(
                "fleet: the admin folder holds the root key",
                Err(anyhow!("that folder holds no root key")),
            );
            return;
        }
        Err(e) => {
            report.step::<()>("fleet: the admin folder holds the root key", Err(e.into()));
            return;
        }
    };
    let Ok(newcomer) = Identity::generate() else {
        report.step::<()>("fleet: a new key", Err(anyhow!("cannot make a key")));
        return;
    };
    let name = format!("conform-{:08x}", now_us() as u32);
    let state = FleetState {
        id: fleet.id.clone(),
        roster_version: base.version,
        digest: String::new(),
    };

    let added = async {
        let mut next = base.clone();
        next.enroll(
            &name,
            Role::Viewer,
            newcomer.fingerprint(),
            None,
            now_us() / 1_000_000,
        )?;
        next.advance(&base, &identity.fingerprint());
        let signed = root.sign(&next)?;
        let (_, done) = sync(at, identity, &state, std::slice::from_ref(&signed)).await?;
        ensure!(
            done == next.version,
            "the host holds version {done}, not {}",
            next.version
        );
        Ok::<_, anyhow::Error>((signed, next))
    };
    let Some((added_signed, added)) =
        report.step("fleet: the root key's new roster is taken", added.await)
    else {
        return;
    };

    let admitted = async {
        let session = connect(at, &newcomer, ServerTrust::FirstUse).await?;
        let newest = FleetState {
            id: fleet.id.clone(),
            roster_version: added.version,
            digest: String::new(),
        };
        exchange(&session.conn, Purpose::View, Some(&newest)).await?;
        let (send, recv, _) = guest_session(&session).await?;
        Ok::<_, anyhow::Error>((session, send, recv))
    };
    let Some((session, _send, _recv)) =
        report.step("fleet: a member it adds is admitted", admitted.await)
    else {
        return;
    };

    let removed = async {
        let mut next = added.clone();
        next.remove(&name)
            .ok_or_else(|| anyhow!("the member is not in the roster"))?;
        next.advance(&added, &identity.fingerprint());
        let signed = root.sign(&next)?;
        let (_, done) = sync(at, identity, &state, std::slice::from_ref(&signed)).await?;
        ensure!(
            done == next.version,
            "the host holds version {done}, not {}",
            next.version
        );
        Ok::<_, anyhow::Error>(next)
    };
    let Some(removed) = report.step("fleet: a roster that removes it is taken", removed.await)
    else {
        return;
    };

    let closed = async {
        let reason = timeout(Duration::from_secs(10), session.conn.closed())
            .await
            .context("its open session was not closed")?;
        match reason {
            quinn::ConnectionError::ApplicationClosed(closed) => {
                let code = closed.error_code.into_inner();
                ensure!(code == 6, "closed with code {code}");
                Ok(())
            }
            other => bail!("closed by {other}"),
        }
    };
    report.step(
        "fleet: its open session is closed with code 6",
        closed.await,
    );

    let told = async {
        let session = connect(at, &newcomer, ServerTrust::FirstUse).await?;
        let (mut send, mut recv) = session.conn.open_bi().await?;
        let hello = Control::FleetHello {
            version: pace_protocol::VERSION,
            purpose: Purpose::View,
            fleet: Some(FleetState {
                id: fleet.id.clone(),
                roster_version: added.version,
                digest: String::new(),
            }),
            invite: None,
        };
        send_control(&mut send, &hello).await?;
        let signed = match next_control(&mut recv, WAIT).await? {
            Control::Removed { signed } => signed,
            other => bail!("expected removed, got {other:?}"),
        };
        let statement = SignedRemoval::from_text(&signed)?.verify(&root.public())?;
        ensure!(
            statement.keys.contains(&newcomer.fingerprint()),
            "the statement does not name this key"
        );
        let reason = timeout(WAIT, session.conn.closed())
            .await
            .context("the connection stayed open")?;
        match reason {
            quinn::ConnectionError::ApplicationClosed(closed) => {
                let code = closed.error_code.into_inner();
                ensure!(code == 4, "closed with code {code}");
                Ok(())
            }
            other => bail!("closed by {other}"),
        }
    };
    report.step(
        "fleet: the removed key is told, with the root key's statement",
        told.await,
    );

    let older = async {
        let newest = FleetState {
            id: fleet.id.clone(),
            roster_version: removed.version,
            digest: String::new(),
        };
        let (_, done) = sync(at, identity, &newest, &[first_signed, added_signed]).await?;
        ensure!(
            done == removed.version,
            "the host went back to version {done}"
        );
        Ok(())
    };
    report.step("fleet: an older roster does not undo it", older.await);
}
