//! The host's side of kept shells (see [`crate::kept`]): every decision
//! about them. Which device may start, attach to, list or end one, the
//! audit entry written before it does, and the check that ends the shells
//! whose device or fleet went away. The shells themselves, their screens
//! and what runs in them are held by a process of their own
//! ([`crate::hold`]), which this asks, so they outlive the host.

use crate::{
    hold::client::{Heard, Holder},
    hold::{Held, Size, Start},
    kept::{Limits, ListReply, Refusal, Verb, code, may_use, still_owned},
    server::{ProcessContext, Pty},
};
use pace_network::{
    Fingerprint,
    fleet::{FleetDir, Roster},
};
use portable_pty::PtySize;
use russh::{Channel, ChannelMsg, server::Msg};
use std::{
    sync::{Arc, Mutex, MutexGuard, OnceLock},
    time::Duration,
};

// ---------------------------------------------------------------------
// What the host knows of its kept shells.

struct Registry {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    limits: Limits,
    fleet: Option<FleetDir>,
    /// This host's name in the fleet, for messages.
    host: String,
    /// This host's own device key: a computer the fleet removed keeps no
    /// shell for anyone.
    own: Option<Fingerprint>,
    sweeping: bool,
    /// The hours the holder was last told.
    told_hours: Option<u64>,
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| Registry {
        inner: Mutex::new(Inner::default()),
    })
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What holds this host's shells, once it knows its fleet.
fn holder() -> Option<Arc<Holder>> {
    let dir = lock(&registry().inner).fleet.clone()?;
    Some(Holder::for_scope(dir.path()))
}

/// Tells kept shells which fleet the host is in, and starts the check
/// that ends shells whose device or fleet went away. Called when the SSH
/// server starts: the shells a holder kept while the host was away are
/// put to that check before the first of them can be asked for.
pub(crate) async fn serve(fleet: &FleetDir, host: &str, own: Fingerprint) {
    let start = {
        let mut inner = lock(&registry().inner);
        inner.fleet = Some(fleet.clone());
        inner.host = host.to_owned();
        inner.own = Some(own);
        !std::mem::replace(&mut inner.sweeping, true)
    };
    sweep().await;
    if start {
        tokio::spawn(async {
            let mut every = tokio::time::interval(Duration::from_secs(5));
            loop {
                every.tick().await;
                sweep().await;
            }
        });
    }
}

/// Ends every kept shell, saying why to any device attached: SSH was
/// turned off.
pub async fn end_all(reason: &str) {
    if let Some(holder) = holder() {
        holder.end_all(None, reason).await;
    }
}

/// Ends every kept shell of the fleet folder `fleet`, in a program that
/// serves no SSH itself: a host that starts with SSH turned off, where a
/// holder may still keep shells from before.
pub async fn end_all_in(fleet: &FleetDir, reason: &str) {
    Holder::for_scope(fleet.path()).end_all(None, reason).await;
}

/// The fleet as the host has it now: its id and roster.
fn current_fleet() -> Option<(String, Roster)> {
    let dir = lock(&registry().inner).fleet.clone()?;
    let fleet = dir.load().ok().flatten()?;
    Some((fleet.id(), fleet.roster))
}

/// Why the shells that must not go on have to end, by name: the ones
/// whose device, or whose fleet, the roster no longer has.
pub(crate) fn to_end(
    fleet: Option<(&str, &Roster)>,
    held: &[Held],
    own: &Fingerprint,
) -> Vec<(String, &'static str)> {
    held.iter()
        .filter_map(|shell| {
            let owned = match shell.owner.parse::<Fingerprint>() {
                Ok(owner) => still_owned(fleet, &shell.fleet, &owner, own),
                // Whoever held it wrote down no device: nobody's shell.
                Err(_) => Err("the device that opened it isn't known"),
            };
            owned.err().map(|why| (shell.listed.name.clone(), why))
        })
        .collect()
}

async fn sweep() {
    let Some(holder) = holder() else {
        return;
    };
    let held = match holder.list().await {
        Ok(held) => held,
        Err(e) => {
            tracing::warn!("SSH: the kept shells could not be listed: {e}");
            return;
        }
    };
    let (hours, own, told) = {
        let inner = lock(&registry().inner);
        (inner.limits.hours, inner.own, inner.told_hours)
    };
    if held.is_empty() {
        // No holder, or an empty one, which may exit: tell the next.
        lock(&registry().inner).told_hours = None;
        return;
    }
    // The holder ends a shell nobody attached to for the host's hours,
    // since it is there when the host is not.
    if told != Some(hours) {
        holder.hours(hours).await;
        lock(&registry().inner).told_hours = Some(hours);
    }
    let fleet = current_fleet();
    // Before the host's key is known, nothing is swept for its standing.
    let own = own.unwrap_or_else(|| Fingerprint::from_bytes([0; 32]));
    let as_ref = fleet.as_ref().map(|(id, r)| (id.as_str(), r));
    for (name, why) in to_end(as_ref, &held, &own) {
        tracing::info!("SSH: ending kept shell {name}: {why}");
        let _ = holder.end(&name, why).await;
    }
}

/// Why a shell of this name is not here.
async fn gone_reason(holder: &Holder, name: &str) -> String {
    let host = lock(&registry().inner).host.clone();
    match holder.gone(name).await {
        Some(why) => format!("the kept shell {name} on {host} ended: {why}"),
        None => format!(
            "no kept shell called {name} is running on {host}. A kept shell outlives Pace \
             Remote's host there (an update, a restart of its service), and ends when its shell \
             exits, the computer restarts or its user signs out, as one may have since"
        ),
    }
}

// ---------------------------------------------------------------------
// Serving a request.

fn size_of(size: PtySize) -> Size {
    Size {
        cols: size.cols,
        rows: size.rows,
        px_w: size.pixel_width,
        px_h: size.pixel_height,
    }
}

/// Answers a kept-shell request on `channel`.
pub(crate) async fn serve_request(
    channel: Channel<Msg>,
    verb: Result<Verb, String>,
    pty: Option<Pty>,
    mut env: Vec<(String, String)>,
    context: ProcessContext,
) {
    let (input, output) = channel.split();
    let out = &output;
    let fail = |code: u32, why: String| async move {
        let _ = out
            .extended_data_bytes(1, format!("kept-shell: {why}\r\n"))
            .await;
        let _ = out.exit_status(code).await;
        let _ = out.eof().await;
        let _ = out.close().await;
    };
    let verb = match verb {
        Ok(verb) => verb,
        Err(why) => return fail(code::USAGE, why).await,
    };
    let fleet = current_fleet();
    let as_ref = fleet.as_ref().map(|(id, r)| (id.as_str(), r));
    let (host, own, limits) = {
        let inner = lock(&registry().inner);
        (inner.host.clone(), inner.own, inner.limits)
    };
    let Some(holder) = holder() else {
        return fail(
            code::REFUSED,
            format!("kept shells need a fleet, and {host} is in none"),
        )
        .await;
    };
    // What is held now. A holder that cannot be asked is not "no such
    // shell": the device hears that, and tries again.
    let held = match holder.list().await {
        Ok(held) => held,
        Err(why) => {
            tracing::warn!("SSH: the kept shells could not be listed: {why}");
            return fail(
                code::FAILED,
                format!("{host} couldn't reach its kept shells: {why}"),
            )
            .await;
        }
    };
    let existing = match &verb {
        Verb::New(n) | Verb::Attach(n) | Verb::Open(n) | Verb::End(n) | Verb::Rename(n, _) => {
            held.iter().find(|h| &h.listed.name == n)
        }
        Verb::List => None,
    };
    if let Err(refusal) = may_use(
        as_ref,
        existing.map(|h| h.fleet.as_str()),
        context.device.as_ref(),
        own.as_ref(),
    ) {
        let why = match refusal {
            Refusal::NotADevice => {
                format!(
                    "kept shells on {host} are for the fleet's devices, signed in with a device key"
                )
            }
            Refusal::NoFleet => format!("kept shells need a fleet, and {host} is in none"),
            Refusal::Removed => format!("this device was removed from {host}'s fleet"),
            Refusal::NotListed => format!("this device isn't in {host}'s fleet"),
            Refusal::OtherFleet => format!("that shell belongs to a fleet {host} has left"),
            Refusal::HostRemoved => {
                format!("{host} was removed from the fleet, and serves nothing")
            }
        };
        return fail(code::REFUSED, why).await;
    }
    // A kept shell's screen is held cell by cell: a size past the limit
    // is refused before any shell starts, not cut down, so the device
    // knows why. (A resize past it is cut down: it has no answer to
    // carry.)
    if let Some((cols, rows)) = pty.as_ref().and_then(|p| p.oversized) {
        return fail(code::USAGE, crate::server::too_big(cols, rows)).await;
    }
    let device = context.device.expect("may_use checked it");
    let device_name = fleet
        .as_ref()
        .and_then(|(_, r)| r.member_with(&device))
        .map_or_else(|| device.to_string(), |m| m.name.clone());
    // What the device does with a kept shell goes into the host's audit
    // log before it happens: opening one, attaching to one that runs
    // (another device's, perhaps), ending one.
    use pace_network::witness::device_action;
    let noted = match (&verb, existing.is_some()) {
        (Verb::Attach(n) | Verb::Open(n), true) => Some((device_action::KEPT_ATTACH, n)),
        (Verb::New(n) | Verb::Open(n), false) => Some((device_action::KEPT_NEW, n)),
        (Verb::End(n), true) => Some((device_action::KEPT_END, n)),
        (Verb::Rename(_, new), true) => Some((device_action::KEPT_RENAME, new)),
        _ => None,
    };
    if let (Some((action, name)), Some((gate, caller))) = (noted, &context.notes) {
        gate.device(device, caller, action, name);
    }

    let name = match verb {
        Verb::List => {
            let fleet_id = fleet.as_ref().map(|(id, _)| id.as_str());
            let reply = ListReply {
                shells: held
                    .into_iter()
                    .filter(|h| Some(h.fleet.as_str()) == fleet_id)
                    .map(|h| h.listed)
                    .collect(),
                max: limits.max,
                hours: limits.hours,
                outlive_host: !holder.in_host().await,
            };
            let mut json = serde_json::to_vec(&reply).unwrap_or_default();
            json.push(b'\n');
            let _ = output.data_bytes(json).await;
            let _ = output.exit_status(0).await;
            let _ = output.eof().await;
            let _ = output.close().await;
            return;
        }
        Verb::End(name) => {
            let ended = existing.is_some()
                && holder
                    .end(&name, &format!("it was ended from {device_name}"))
                    .await
                    .unwrap_or(false);
            if !ended {
                return fail(code::GONE, gone_reason(&holder, &name).await).await;
            }
            tracing::info!("SSH: {device_name} ended kept shell {name}");
            let _ = output.exit_status(0).await;
            let _ = output.eof().await;
            let _ = output.close().await;
            return;
        }
        Verb::Rename(name, new) => {
            if existing.is_none() {
                return fail(code::GONE, gone_reason(&holder, &name).await).await;
            }
            if let Err((c, why)) = holder.rename(&name, &new).await {
                return fail(c, why).await;
            }
            tracing::info!("SSH: {device_name} renamed kept shell {name} to {new}");
            let _ = output.exit_status(0).await;
            let _ = output.eof().await;
            let _ = output.close().await;
            return;
        }
        Verb::Attach(name) if existing.is_some() => name,
        Verb::Attach(name) => return fail(code::GONE, gone_reason(&holder, &name).await).await,
        Verb::New(name) if existing.is_some() => {
            return fail(
                code::TAKEN,
                format!("a kept shell called {name} already runs on {host}"),
            )
            .await;
        }
        Verb::Open(name) if existing.is_some() => name,
        Verb::New(name) | Verb::Open(name) => {
            let Some(pty) = &pty else {
                return fail(
                    code::NO_TERMINAL,
                    "a kept shell needs a terminal (ssh -t)".into(),
                )
                .await;
            };
            let cwd = crate::server::start_dir(&context.home, &mut env);
            // The shell's environment: this host's own, as a shell
            // started here always had, and what the device asked for.
            let mut whole: Vec<(String, String)> = std::env::vars_os()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.to_string_lossy().into_owned(),
                    )
                })
                .collect();
            whole.push(("SSH_CONNECTION".to_owned(), context.connection.clone()));
            whole.extend(env.iter().cloned());
            let start = Start {
                name: name.clone(),
                term: pty.term.clone(),
                size: size_of(pty.size),
                cwd: crate::names::from_os(cwd.as_os_str()),
                env: whole,
                fleet: fleet.as_ref().map(|(id, _)| id.clone()).unwrap_or_default(),
                owner: device.to_string(),
                owner_name: device_name.clone(),
                max: limits.max,
                host: host.clone(),
            };
            if let Err((c, why)) = holder.start(start).await {
                return fail(c, why).await;
            }
            // A holder started for this shell is told the host's hours
            // at the next check.
            lock(&registry().inner).told_hours = None;
            tracing::info!("SSH: {device_name} started kept shell {name}");
            name
        }
    };
    let Some(pty) = pty else {
        return fail(
            code::NO_TERMINAL,
            "attaching to a kept shell needs a terminal (ssh -t)".into(),
        )
        .await;
    };
    let attachment = match holder.attach(&name, size_of(pty.size), &device_name).await {
        Ok(Some(attachment)) => attachment,
        Ok(None) => return fail(code::GONE, gone_reason(&holder, &name).await).await,
        Err(why) => {
            return fail(
                code::FAILED,
                format!("{host} couldn't reach its kept shells: {why}"),
            )
            .await;
        }
    };
    tracing::info!("SSH: {device_name} attached to kept shell {name}");
    attached(input, &output, attachment, context.ended.clone()).await;
    tracing::info!("SSH: {device_name} left kept shell {name}");
}

/// Carries one attached device: its keys and size to the shell, the
/// shell's output to it, until it leaves or the shell ends.
async fn attached(
    mut input: russh::ChannelReadHalf,
    output: &russh::ChannelWriteHalf<Msg>,
    mut attachment: crate::hold::client::Attachment,
    mut ended: tokio::sync::watch::Receiver<bool>,
) {
    let replay = std::mem::take(&mut attachment.replay);
    if output.data_bytes(replay).await.is_err() {
        return;
    }
    let (mut heard, mut typing) = attachment.split();
    loop {
        tokio::select! {
            msg = input.wait() => match msg {
                Some(ChannelMsg::Data { data }) => {
                    if !typing.typed(&data).await {
                        break;
                    }
                }
                Some(ChannelMsg::WindowChange { col_width, row_height, pix_width, pix_height }) => {
                    let size = crate::server::pty_size(col_width, row_height, pix_width, pix_height);
                    if !typing.resized(size_of(size)).await {
                        break;
                    }
                }
                // The device left (closed the tab, the app, or the
                // connection dropped): the shell carries on.
                Some(ChannelMsg::Close) | None => return,
                _ => {}
            },
            // The login ended (the device removed, SSH turned off, the
            // person here disconnected it): the device is let go, and
            // the shell carries on, as when it leaves.
            () = crate::server::login_ended(&mut ended) => return,
            out = heard.recv() => match out {
                Some(Heard::Data(data)) => {
                    if output.data_bytes(data).await.is_err() {
                        return;
                    }
                }
                Some(Heard::Note(note)) => {
                    if let Ok(words) = serde_json::to_vec(&note) {
                        let _ = output.extended_data_bytes(crate::kept::NOTE_STREAM, words).await;
                    }
                }
                Some(Heard::Ended(status, why)) => {
                    if let Some(why) = why {
                        let _ = output
                            .extended_data_bytes(1, format!("\r\nkept-shell: {why}\r\n"))
                            .await;
                    }
                    let _ = output.exit_status(status).await;
                    let _ = output.eof().await;
                    let _ = output.close().await;
                    return;
                }
                // Let go for falling behind, or whatever held the shell
                // is gone: closed without an exit status, so the device
                // attaches again and hears which.
                None => break,
            },
        }
    }
    let _ = output.close().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kept::Listed;
    use pace_network::{Identity, fleet::Role};

    fn held(name: &str, fleet: &str, owner: &str) -> Held {
        Held {
            listed: Listed {
                name: name.to_owned(),
                opened_by: "a device".to_owned(),
                opened: 0,
                attached: 0,
                detached: None,
                ends: None,
                running: None,
                job: None,
                cwd: None,
                cols: 80,
                rows: 24,
            },
            fleet: fleet.to_owned(),
            owner: owner.to_owned(),
        }
    }

    /// The shells a holder kept while the host was away are the host's to
    /// judge when it is back, from nothing but what the holder wrote
    /// down: a shell goes on only for a device the roster still lists, in
    /// the fleet the host is still in, on a host the roster still has.
    /// The holder's words are not trusted to keep a shell: one whose
    /// owner cannot be read ends too.
    #[test]
    fn a_returning_host_ends_the_shells_whose_device_or_fleet_went_away() {
        let key = || Identity::generate().unwrap().fingerprint();
        let (laptop, tablet, host) = (key(), key(), key());
        let mut roster = Roster::new();
        roster
            .enroll("laptop", Role::Viewer, laptop, None, 0)
            .unwrap();
        roster
            .enroll("tablet", Role::Viewer, tablet, None, 0)
            .unwrap();
        roster.enroll("studio", Role::Host, host, None, 0).unwrap();
        let shells = [
            held("build", "f1", &laptop.to_string()),
            held("evening-build", "f1", &tablet.to_string()),
            held("old", "f0", &laptop.to_string()),
            held("nobody", "f1", "not a key"),
        ];
        let ended = |roster: &Roster| -> Vec<String> {
            to_end(Some(("f1", roster)), &shells, &host)
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        };
        // Both devices still there: only the other fleet's shell and the
        // one with no owner end.
        assert_eq!(ended(&roster), ["old", "nobody"]);
        // The tablet was removed while the host was down.
        roster.remove("tablet");
        assert_eq!(ended(&roster), ["evening-build", "old", "nobody"]);
        // The computer itself was removed, or left its fleet: all end.
        roster.remove("studio");
        assert_eq!(ended(&roster).len(), 4);
        assert_eq!(to_end(None, &shells, &host).len(), 4);
    }
}
