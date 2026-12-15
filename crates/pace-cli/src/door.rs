//! The door: where this device can be found by its fleet's other devices
//! when it is not a host, so an admin device can reach it.

use super::*;

/// How long an admin device is given to answer for the roster.
const DOOR_WAIT: Duration = Duration::from_secs(4);

/// Where this device answers for the fleet's roster, by default: its
/// tailnet address, else its first on the local network. A stand-in machine
/// names one (`pace add --door`), and is never given its real address.
pub(super) async fn own_door_address() -> Option<SocketAddr> {
    use pace_network::door::PORT;
    if pace_network::standin::only() {
        return None;
    }
    if let Some(chosen) = pace_network::tailnet::choose().await
        && let Ok(status) = chosen.api.status().await
        && status.running
        && let Some(ip) = status.me.addresses.iter().find(|a| a.is_ipv4())
    {
        return Some(SocketAddr::new(*ip, PORT));
    }
    let ip = *pace_network::reach::lan_addresses().first()?;
    Some(SocketAddr::new(ip.into(), PORT))
}

/// A device whose roster names no computer to ask (it was added before
/// the fleet had one) asks the admin devices the roster names. What they
/// give is checked like any roster ([`pace_network::door`]).
pub(super) async fn ask_admin_devices(paths: &Paths) {
    let Ok(Some(fleet)) = paths.fleet.load() else {
        return;
    };
    let own_host = paths.host_fingerprint().ok().flatten();
    let has_computer = fleet
        .roster
        .members
        .iter()
        .any(|m| m.host.is_some() && m.address.is_some() && m.host != own_host);
    if has_computer {
        return;
    }
    let Ok(viewer) = paths.viewer() else {
        return;
    };
    let own = viewer.fingerprint();
    for member in &fleet.roster.members {
        let Some(door) = member.door.filter(|_| member.viewer != Some(own)) else {
            continue;
        };
        let asked = tokio::time::timeout(
            DOOR_WAIT,
            pace_network::door::fetch(door, &viewer, &paths.fleet),
        )
        .await;
        match asked {
            Ok(Ok(taken)) => {
                tracing::debug!("{} at {door} gave {taken} new roster(s)", member.name);
            }
            Ok(Err(e)) => tracing::debug!("{} at {door} did not answer: {e}", member.name),
            Err(_) => tracing::debug!("{} at {door} did not answer in time", member.name),
        }
    }
}

/// Where this device answers for the fleet's roster, if it is an admin
/// device that has said so in the roster.
/// Where this device answers for the roster, if it is an admin device the
/// roster gives an address.
pub fn door_here(paths: &Paths) -> Option<SocketAddr> {
    if !paths.holds_root_key() {
        return None;
    }
    let own = Identity::fingerprint_at(&paths.viewer_key)?;
    let fleet = paths.fleet.load().ok()??;
    fleet.roster.member_with(&own)?.door
}

async fn door_listener(
    paths: &Paths,
    key: &Identity,
    addr: SocketAddr,
) -> anyhow::Result<pace_network::Listener> {
    use pace_network::{reach::Way, tailscale};
    // Whoever calls is judged by the roster, for each request.
    let policy: pace_network::ClientPolicy = Arc::new(|_| true);
    if !addr.ip().is_loopback()
        && let Some(chosen) = pace_network::tailnet::choose().await
        && chosen.way == Way::BuiltIn
        && let Some(node) = &chosen.node
        && chosen
            .api
            .status()
            .await
            .is_ok_and(|s| s.me.addresses.contains(&addr.ip()))
    {
        let socket = node.udp(addr.port()).await?;
        return Ok(pace_network::Listener::bind_relay(socket, key, policy)?);
    }
    let device = (paths.tailscale && pace_network::reach::is_tailnet(addr.ip()))
        .then(|| tailscale::interface_for(addr.ip()))
        .flatten();
    Ok(pace_network::Listener::bind_on(
        addr,
        device.as_deref(),
        key,
        policy,
    )?)
}

/// Keeps this device's door open for as long as its program runs, on a
/// thread of its own: where the roster says it answers, while it is an
/// admin device. `paths` gives this device's places, `None` once it is
/// gone. Two programs of one machine may both ask; one gets the port.
pub fn keep_door(paths: impl Fn() -> Option<Paths> + Send + 'static) {
    const LOOK_EVERY: Duration = Duration::from_secs(30);
    let spawned = std::thread::Builder::new()
        .name("roster-door".into())
        .spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            runtime.block_on(async move {
                let mut open: Option<(SocketAddr, pace_network::Listener)> = None;
                loop {
                    let Some(here) = paths() else { return };
                    let wanted = door_here(&here);
                    if open.as_ref().map(|(at, _)| *at) != wanted {
                        open = None;
                        if let Some(at) = wanted
                            && let Ok(key) = here.viewer()
                        {
                            match door_listener(&here, &key, at).await {
                                Ok(listener) => open = Some((at, listener)),
                                Err(e) => tracing::debug!("cannot answer at {at}: {e:#}"),
                            }
                        }
                    }
                    match &open {
                        Some((_, listener)) => {
                            let _ = tokio::time::timeout(
                                LOOK_EVERY,
                                pace_network::door::serve(listener, &here.fleet),
                            )
                            .await;
                        }
                        None => tokio::time::sleep(LOOK_EVERY).await,
                    }
                }
            });
        });
    if let Err(e) = spawned {
        tracing::debug!("cannot start the roster door: {e}");
    }
}

/// `pace door`: answers for the fleet's roster until stopped, for an admin
/// device with no other program running. Returns where, through `opened`.
pub async fn serve_door(paths: &Paths, opened: impl FnOnce(SocketAddr)) -> anyhow::Result<()> {
    let at = door_here(paths).context(
        "this device has no door to open: only an admin device that has added a device has one",
    )?;
    let key = paths.viewer()?;
    let listener = door_listener(paths, &key, at)
        .await
        .with_context(|| format!("can't answer at {at}"))?;
    opened(at);
    pace_network::door::serve(&listener, &paths.fleet).await;
    Ok(())
}

/// What this machine's host lets other devices do here that runs commands
/// as its user: `SSH`, when its settings (or the flags of the host running
/// now) turn it on. Read from the host's own files, as `pace-host
/// settings` shows them (SSH is on by default on a machine that has run a
/// host); a host started with `--ssh` and no longer running is not
/// counted.
pub fn host_runs_commands(paths: &Paths) -> Vec<&'static str> {
    let Some(dir) = paths.host_key.parent() else {
        return Vec::new();
    };
    let read = |name: &str| -> serde_json::Value {
        std::fs::read(dir.join(name))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    };
    let (file, running) = (read("host-settings.json"), read("settings-running.json"));
    // SSH is on unless turned off, on a machine that shares itself.
    let shares = paths.host_fingerprint().ok().flatten().is_some();
    let on = |key: &str| {
        running["flags"][key]
            .as_bool()
            .or_else(|| file[key].as_bool())
            .unwrap_or(key == "ssh" && shares)
    };
    [("SSH", "ssh")]
        .into_iter()
        .filter(|(_, key)| on(key))
        .map(|(name, _)| name)
        .collect()
}
