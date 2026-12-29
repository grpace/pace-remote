//! `pace-host run`: serving the screen, SSH and the fleet until stopped,
//! following the network and the settings as they change.

use super::*;

/// What `run` keeps for the whole run, beside the settings.
pub(super) struct Base {
    pub(super) screen: Screen,
    pub(super) name: String,
    pub(super) data_dir: PathBuf,
    /// The flags `run` was given, as settings: they win over the file.
    pub(super) flags: crate::settings::Values,
    /// Sound's testing options (source, frame length), which are not
    /// settings.
    pub(super) audio: crate::audio::AudioArgs,
}

/// The stream settings a new session starts with, and the settings as
/// they change, for the few it follows during the session.
fn stream_settings(
    base: &Base,
    live: &tokio::sync::watch::Receiver<crate::settings::Resolved>,
) -> StreamSettings {
    let s = &live.borrow().clone();
    let max_fps = (s.number("fps").max(1)) as u32;
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut screen = base.screen.clone();
    #[cfg(target_os = "linux")]
    {
        screen.max_fps = Some(max_fps);
    }
    #[cfg(windows)]
    crate::display::windows::set_refresh(max_fps);
    StreamSettings {
        live: live.clone(),
        screen,
        max_fps,
        bitrate_kbps: s.number_or_auto("bitrate").map(|kbps| kbps.max(100) as u32),
        min_bitrate_kbps: (s.number("min-bitrate").max(100)) as u32,
        adaptive: s.bool("adaptive"),
        fec_percent: s.number("fec") as u8,
        name: base.name.clone(),
        encoder: s.choice("encoder"),
        preset: s.choice("encoder-preset"),
        codec: s.choice("codec"),
        chroma: s.choice("chroma"),
        share: crate::share::ShareArgs {
            no_clipboard: !s.bool("clipboard"),
            no_file_drop: !s.bool("file-drop"),
            file_drop_limit: Some(s.number("file-drop-limit")),
        },
        audio: crate::audio::AudioArgs {
            no_audio: !s.bool("audio"),
            no_microphone: !s.bool("microphone"),
            audio_bitrate: s.number("audio-bitrate") as u32,
            ..base.audio.clone()
        },
        gamepads: crate::gamepad::GamepadArgs {
            no_gamepads: !s.bool("gamepads"),
            as_themselves: s.bool("gamepads-as-themselves"),
        },
        last: crate::display::last::LastScreen::in_folder(&base.data_dir),
        most_pixels: None,
    }
}

fn ssh_args(s: &crate::settings::Resolved, listen: Option<SocketAddr>) -> pace_ssh::SshArgs {
    pace_ssh::SshArgs {
        ssh: s.bool("ssh"),
        ssh_port: Some(s.number("ssh-port") as u16),
        loopback: listen.map(|addr| addr.ip()),
        lan: s.bool("local-network"),
        open: s.bool("open-to-internet"),
    }
}

/// The audit log devices' sessions and logins go to, and its
/// witnesses.
pub(super) struct Audit {
    pub(super) record: Arc<crate::witness::Record>,
}

impl Audit {
    /// What the SSH server records each device's login with.
    pub(super) fn gate(&self, fleet: &FleetDir) -> Arc<dyn pace_ssh::gate::Recorder> {
        Arc::new(crate::ssh_gate::Gate {
            fleet: fleet.clone(),
            record: self.record.clone(),
        })
    }
}

pub(super) async fn serve(
    listen: Option<SocketAddr>,
    identity: Identity,
    fleet: FleetDir,
    base: Base,
    resolved: crate::settings::Resolved,
) -> anyhow::Result<()> {
    // A host started by launchd is asked for its own permissions. (A
    // system service reads no screen itself: its helpers are asked.)
    #[cfg(target_os = "macos")]
    if !crate::system::in_service() {
        crate::macos::ask_for_permissions(&base.data_dir);
    }
    // Which Tailscale this computer uses is its data folder's choice,
    // kept beside its fleet (`pace_network::tailnet`). A system service
    // named its own already.
    if !pace_network::node::is_service() {
        pace_network::tailnet::set_home(pace_network::tailnet::home_beside(fleet.path()));
    }
    // The settings file is read again whenever it changes.
    let (tx, rx) = tokio::sync::watch::channel(resolved);
    let (dir, flags) = (base.data_dir.clone(), base.flags.clone());
    tokio::spawn(async move {
        let mut seen = crate::settings::stamp(&dir);
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            if tx.is_closed() {
                break;
            }
            let now = crate::settings::stamp(&dir);
            if now == seen {
                continue;
            }
            seen = now;
            match crate::settings::load(&dir) {
                Ok(file) => {
                    let new = crate::settings::Resolved::new(&file, &flags);
                    tx.send_if_modified(|current| {
                        let changed = *current != new;
                        *current = new;
                        changed
                    });
                }
                Err(e) => tracing::warn!("{e:#}. The settings in force stay as they were"),
            }
        }
    });
    // The audit log, and the fleet's other hosts that keep each line
    // of it, for as long as the host runs.
    // This host's own key, which signs each line of the log: a copy
    // another computer keeps is then evidence of what this host wrote.
    let own_identity = Arc::new(identity.clone());
    let record = Arc::new(
        crate::witness::Record::open(&base.data_dir, own_identity.clone())
            .context("can't open the audit log")?,
    );
    record.hand_to_witnesses(fleet.clone());
    // Someone is at the computer as sharing starts, and may not be when
    // a device opens it: the desktop's consent is asked for now.
    #[cfg(target_os = "linux")]
    if !crate::system::in_service() && base.screen.backend() == crate::linux::Backend::Wayland {
        crate::wayland::consent::ask_once_in_background(base.data_dir.clone(), Vec::new);
    }
    let audit = Audit { record };
    // Who is connected, and the sign that says so on this computer.
    crate::connected::start(fleet.clone());
    // The invites this computer makes for guests, for as long as it
    // runs: they are memory, and gone with it.
    let guests = crate::guests::start(
        audit.record.clone(),
        &base.data_dir,
        fleet.clone(),
        identity.fingerprint(),
        base.screen.clone(),
        rx.clone(),
    );
    // The system service asks the owner's helper for everything that
    // is the owner's, and says how it is doing where every account
    // can read it.
    #[cfg(unix)]
    if let Some(service) = crate::system::service() {
        crate::system::remote::start(&identity, fleet.clone(), base.data_dir.clone())?;
        crate::system::say_status(service, identity.fingerprint().to_string());
    }
    // Listen, following this machine's place on the network from here
    // on: a host that started before Tailscale did, or outlived a
    // Tailscale update, is reachable without a restart.
    let served = serve_here(listen, &identity, &fleet, &base, rx, &audit, &guests).await;
    // However serving ended, the router lets go of the guest port.
    guests.router.stop().await;
    served
}

/// Starts SSH for the network as it is. SSH asked for by a flag that
/// cannot start stops the host; SSH from the settings file says why and
/// the host runs without it.
#[allow(clippy::too_many_arguments)]
async fn start_ssh_here(
    listen: Option<SocketAddr>,
    identity: &Identity,
    fleet: &FleetDir,
    base: &Base,
    current: &crate::settings::Resolved,
    audit: &Audit,
) -> anyhow::Result<Option<crate::ssh_host::Server>> {
    // SSH lives on the tailnet address too. A host that picks its own
    // address comes back here when Tailscale connects, so SSH may wait
    // for it; with `--listen`, nothing would start it later.
    let server = match crate::ssh_host::start(
        &ssh_args(current, listen),
        identity,
        fleet,
        listen.is_none(),
        Some(audit.gate(fleet)),
        &base.data_dir,
    )
    .await
    {
        Ok(server) => server,
        Err(e) if current.source("ssh") != crate::settings::Source::Flag => {
            tracing::warn!("SSH is on in the settings but cannot start: {e:#}");
            None
        }
        Err(e) => return Err(e),
    };
    // Kept shells are held apart from the host and outlive it. A host
    // that comes back with SSH turned off, or in no fleet, serves
    // none of them to anyone: they end here, not by their hours.
    if server.is_none() {
        let off = !ssh_args(current, listen).ssh;
        if off || fleet.load().ok().flatten().is_none() {
            crate::ssh_host::end_kept_shells(
                fleet,
                if off {
                    "SSH is turned off on this computer"
                } else {
                    "this computer left its fleet"
                },
            )
            .await;
        }
    }
    Ok(server)
}

/// Opens the listener for one way in. `patient`: a port that is in use
/// is tried again for a while, for a host starting while the one before
/// it lets go. `Ok(None)` for a place whose failure stops nothing: an
/// address of the local network that is gone, or IPv6 turned off here.
#[allow(clippy::too_many_arguments)]
async fn open_way(
    way: Way,
    addr: SocketAddr,
    device: Option<&str>,
    network: &Network,
    identity: &Identity,
    admit: &pace_network::ClientPolicy,
    in_service: bool,
    patient: bool,
) -> anyhow::Result<Option<Listener>> {
    let listener = match way {
        // On the built-in node's tailnet address, which is the
        // node's socket and not the system's.
        Way::BuiltIn => {
            let node = network
                .node
                .as_ref()
                .context("the built-in Tailscale isn't running")?;
            // The port of the time before may still be closing.
            let mut tries = 0;
            let socket = loop {
                match node.udp(addr.port()).await {
                    Err(_) if patient && tries < 20 => {
                        tries += 1;
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    }
                    other => break other,
                }
            }
            .with_context(|| format!("can't listen on the tailnet at {addr}"))?;
            Listener::bind_relay(socket, identity, admit.clone())?
        }
        // Listening again after the network moved and moved back
        // (Tailscale starting after a restart), the old socket on
        // this address can outlive its listener for a moment,
        // while what it served ends: the address is tried again
        // for a while before the host gives up.
        _ => {
            let mut tries = 0;
            let bound = loop {
                match Listener::bind_on(addr, device, identity, admit.clone()) {
                    Err(NetError::Bind(_, e))
                        if e.kind() == std::io::ErrorKind::AddrInUse && patient && tries < 20 =>
                    {
                        tries += 1;
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    }
                    other => break other,
                }
            };
            match bound {
                Ok(listener) => listener,
                // One address of the local network that is gone
                // does not stop the others, and a machine with IPv6
                // turned off still has its IPv4 side.
                Err(e) if way == Way::Lan || (addr.is_ipv6() && addr.ip().is_unspecified()) => {
                    tracing::warn!("cannot listen at {addr}: {e}");
                    return Ok(None);
                }
                Err(e) => return Err(e.into()),
            }
        }
    };
    let listener = listener.with_knocks(pace_network::knocks::shared());
    Ok(Some(match (way.asks(), &network.tailnet) {
        // A system service answers before anyone has signed in: there
        // Tailscale is asked who a caller is before anything of its
        // handshake is read, and one it does not name as the owner's
        // device is not answered at all.
        (Asks::Tailscale, Some((api, me))) if in_service => {
            let (api, me) = (api.clone(), me.clone());
            listener.with_gate(Arc::new(move |from| {
                let (api, me) = (api.clone(), me.clone());
                Box::pin(async move {
                    match tokio::time::timeout(std::time::Duration::from_secs(2), api.whois(from))
                        .await
                    {
                        Ok(Ok(node)) => match tailscale::admit(&me, node.as_ref()) {
                            Admission::Allowed => Ok(()),
                            Admission::NotOnTailnet => {
                                Err("not a device on this tailnet".to_owned())
                            }
                            Admission::OtherUser { .. } => {
                                Err("not a device of this computer's owner".to_owned())
                            }
                        },
                        Ok(Err(e)) => Err(format!("Tailscale couldn't say who it is: {e}")),
                        Err(_) => Err("Tailscale didn't say who it is in time".to_owned()),
                    }
                })
            }))
        }
        // On the local network, a caller from beyond it has
        // nothing of its handshake read.
        (Asks::LocalAddress, _) => listener.with_gate(Arc::new(|from: SocketAddr| {
            Box::pin(async move {
                if pace_network::reach::is_nearby(from.ip()) {
                    Ok(())
                } else {
                    Err("not an address of a local network".to_owned())
                }
            })
        })),
        _ => listener,
    }))
}

/// Says on the local network that this computer is here, while it
/// listens there, by a tag only the fleet can work out. Taken back when
/// the result is dropped.
pub(super) fn announce(network: &Network) -> Option<(String, pace_network::lan::Announced)> {
    let (tag, port) = network.announce.as_ref()?;
    let at: Vec<IpAddr> = pace_network::reach::lan_addresses()
        .into_iter()
        .map(IpAddr::V4)
        .chain(
            pace_network::reach::lan_addresses_v6()
                .into_iter()
                .map(IpAddr::V6),
        )
        .collect();
    let said = format!("{tag}:{port}:{at:?}");
    pace_network::lan::announce(tag, *port, &at)
        .map_err(|e| {
            tracing::warn!(
                "cannot announce this computer on the local network, so the fleet's devices \
                     will not find it there by themselves: {e}"
            )
        })
        .ok()
        .map(|announced| (said, announced))
}

/// What `announce` would say now, to tell whether it needs saying again.
fn announcement(network: &Network) -> Option<String> {
    let (tag, port) = network.announce.as_ref()?;
    let at: Vec<IpAddr> = pace_network::reach::lan_addresses()
        .into_iter()
        .map(IpAddr::V4)
        .chain(
            pace_network::reach::lan_addresses_v6()
                .into_iter()
                .map(IpAddr::V6),
        )
        .collect();
    Some(format!("{tag}:{port}:{at:?}"))
}

/// Says where the host listens, in the log and on `pace doctor`'s
/// page, and on Windows whether the firewall lets each way through.
fn say_listening(
    listener: &Listeners,
    network: &Network,
    identity: &Identity,
    ssh_server: &Option<crate::ssh_host::Server>,
    data_dir: &std::path::Path,
    local_only: Option<SocketAddr>,
) {
    let external: Vec<(Way, SocketAddr)> = listener
        .places()
        .into_iter()
        .filter(|(_, at)| Some(*at) != local_only)
        .collect();
    #[cfg(windows)]
    for &(way, at) in &external {
        use crate::windows::firewall::{Proto, warn_if_closed};
        // The built-in node's port is not one of the system's.
        if at.ip().is_loopback() || way == Way::BuiltIn {
            continue;
        }
        warn_if_closed(at, Proto::Udp, way);
        if let Some(server) = ssh_server
            && !server.addr().ip().is_loopback()
        {
            warn_if_closed(
                SocketAddr::new(at.ip(), server.addr().port()),
                Proto::Tcp,
                way,
            );
        }
    }
    #[cfg(not(windows))]
    let _ = ssh_server;
    // Which program serves, so a log read later tells the one just built
    // from an older copy found first (an installed package, say).
    tracing::info!("{}", this_build());
    for &(way, at) in &external {
        match (way, &network.tailnet) {
            (Way::Tailscale | Way::BuiltIn, Some((_, me))) => tracing::info!(
                "listening on the tailnet at {at} ({}, {}) as {}",
                me.name,
                way.label(),
                identity.fingerprint()
            ),
            (Way::Lan, _) => tracing::info!(
                "listening on the local network at {at} as {}: a caller there is asked \
                     for a key the fleet lists, and Tailscale is not asked who it is",
                identity.fingerprint()
            ),
            (Way::Open, _) => tracing::warn!(
                "listening on every address at {at} as {}: this computer is open to the \
                     internet wherever its port is forwarded. Anyone can knock; only a key the \
                     fleet lists gets in, and Tailscale is not asked who is calling",
                identity.fingerprint()
            ),
            _ => tracing::info!("listening on {at} as {}", identity.fingerprint()),
        }
    }
    crate::reached::record(data_dir, &external);
}

/// Serves until the host is told to stop, following the network: a
/// change to one way in closes and opens that way's listeners, and the
/// sessions on the others carry on.
async fn serve_here(
    listen: Option<SocketAddr>,
    identity: &Identity,
    fleet: &FleetDir,
    base: &Base,
    mut settings: tokio::sync::watch::Receiver<crate::settings::Resolved>,
    audit: &Audit,
    guests: &Arc<crate::guests::Guests>,
) -> anyhow::Result<()> {
    let current = settings.borrow_and_update().clone();
    let mut network =
        choose_network(listen, &current, fleet, identity.fingerprint(), false).await?;
    let mut ssh_server = start_ssh_here(listen, identity, fleet, base, &current, audit).await?;
    // What a caller is, once through its handshake, is read from the
    // roster as it is then, in this loop and off the viewers' thread.
    let policy_fleet = fleet.clone();
    let admits_viewer = move |fp: &Fingerprint| match policy_fleet.load() {
        Ok(Some(f)) => f.roster.admits_viewer(fp),
        Ok(None) => false,
        Err(e) => {
            tracing::warn!("cannot read the fleet roster, so refusing everyone: {e}");
            false
        }
    };
    // A host-only computer's own key, which compares rosters here and is
    // told why it does nothing else (`exchange::host`).
    let held_fleet = fleet.clone();
    let holds_back = move |fp: &Fingerprint| {
        held_fleet
            .load()
            .ok()
            .flatten()
            .is_some_and(|f| f.roster.holds_back(fp))
    };
    // A key the roster removed gets through the handshake only to be
    // told so: with the root key's signed statement of its removal
    // when the roster keeps one, in words otherwise
    // (`exchange::refusal`).
    let removed_fleet = fleet.clone();
    let removed = Arc::new(move |fp: &Fingerprint| {
        removed_fleet
            .load()
            .ok()
            .flatten()
            .is_some_and(|f| f.roster.is_removed(fp))
    });
    // Another host of the fleet gets through with its host key, to
    // compare rosters and hand over its audit entries for this one to
    // keep, and for nothing else.
    let hosts_fleet = fleet.clone();
    let own_host = identity.fingerprint();
    let fleet_host = Arc::new(move |fp: &Fingerprint| {
        *fp != own_host
            && hosts_fleet
                .load()
                .ok()
                .flatten()
                .is_some_and(|f| f.roster.trusts_host(fp))
    });
    // Who may connect is decided at every handshake, so joining a fleet
    // or a newer roster takes effect without a restart. The roster
    // decides; outside a fleet, or with a roster that cannot be read,
    // nobody may connect. Five kinds of caller get through, to be told
    // apart afterwards (below, from the roster as it is then): a device
    // the roster admits; a host-only computer's key, to compare rosters;
    // a key it removed, which is told so; another
    // host of the fleet; and, in a fleet with a recovery code, a key the
    // roster does not list, which may prove the code and is told nothing
    // unless it does (`exchange::host_recover`).
    //
    // The handshake runs on the thread the viewers' connections are on,
    // so it reads no file: it asks the roster as a thread of its own
    // last read it (`pace_network::fleet::Watched`, which says how
    // current that is).
    let watched = fleet.watched();
    let admit: Arc<dyn Fn(&Fingerprint) -> bool + Send + Sync> = Arc::new(move |fp| {
        watched.decide(|f| {
            f.roster.admits_viewer(fp)
                || f.roster.holds_back(fp)
                || f.roster.is_removed(fp)
                || (*fp != own_host && f.roster.trusts_host(fp))
                || f.roster.recovery().is_some()
        })
    });
    #[cfg(windows)]
    let in_service = crate::windows::remote::in_service();
    #[cfg(unix)]
    let in_service = crate::system::in_service();
    // One listener for each way in, all with the same policy: the
    // roster's keys, judged in the handshake. No way has another.
    let listener = Listeners::new(Vec::new());
    // Each listener by what it is (`Network::place_id`), to tell which
    // of them a change of network leaves alone.
    let mut open_ways: Vec<(String, Way, SocketAddr)> = Vec::new();
    for (way, addr, device) in &network.places {
        let opened = open_way(
            *way,
            *addr,
            device.as_deref(),
            &network,
            identity,
            &admit,
            in_service,
            listen.is_none(),
        )
        .await?;
        if let Some(opened) = opened {
            let id = network.place_id(*way, *addr, device.as_deref());
            open_ways.push((id, *way, opened.local_addr()));
            listener.add(*way, opened);
        }
    }
    anyhow::ensure!(
        !listener.is_empty(),
        "this computer couldn't listen anywhere"
    );
    // A loopback-only listener with the exact same fleet key policy, so local
    // management (Invite a Guest, Recent Activity under a system service)
    // reaches this computer directly without hairpinning over Tailscale or LAN.
    let local_only = if let Some(at) = listen.filter(|a| a.ip().is_loopback()) {
        crate::reached::record_local(&base.data_dir, at);
        None
    } else {
        let local_addr = SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0));
        match Listener::bind_on(local_addr, None, identity, admit.clone()) {
            Ok(local) => {
                let bound = local.local_addr();
                listener.add(Way::Given, local);
                crate::reached::record_local(&base.data_dir, bound);
                Some(bound)
            }
            Err(e) => {
                tracing::debug!("could not bind local loopback listener: {e}");
                None
            }
        }
    };
    // Said on the local network while the host listens there, and
    // taken back when it stops.
    let mut announced = announce(&network);
    let own_key = identity.fingerprint();
    // Addresses that keep failing to prove anything are heard less
    // (`pace_network::knocks`), on every listener and on SSH.
    let knocks = pace_network::knocks::shared();
    let mut said_removed = false;
    match fleet.load()? {
        Some(f) => tracing::info!(
            "in fleet {} (roster version {}): viewers the roster lists may connect",
            f.id(),
            f.roster.version
        ),
        None => tracing::info!(
            "not in a fleet, so nobody may connect yet: `pace create` creates one, \
                 `pace join --share` joins one"
        ),
    }
    if let Some((_, me)) = &network.tailnet
        && me.key_expires.is_some()
    {
        tracing::warn!(
            "this machine's Tailscale key is set to expire, and the host will go \
                 offline when it does. Run `pace doctor` for how to turn that off"
        );
    }
    say_listening(
        &listener,
        &network,
        identity,
        &ssh_server,
        &base.data_dir,
        local_only,
    );

    // What waking this machine needs, read now and every so often (an
    // adapter's setting may change), signed and offered to every
    // viewing member so the fleet has it while this machine sleeps.
    let (facts_tx, mut facts_rx) = tokio::sync::watch::channel(None);
    let own = identity.fingerprint();
    let _refresher = AbortOnDrop(tokio::spawn(async move {
        loop {
            let read =
                tokio::task::spawn_blocking(move || pace_network::wake::own_facts(own)).await;
            if let Ok(facts) = read
                && facts_tx.send(Some(facts)).is_err()
            {
                return;
            }
            tokio::time::sleep(WAKE_FACTS_EVERY).await;
        }
    }));
    let mut wake_card: Option<pace_protocol::wake::WakeCard> = None;
    let wake_limiter = Arc::new(Mutex::new(pace_network::wake::Limiter::default()));
    // Every caller that gets a task of its own after the handshake
    // takes a place here first, by the kind of caller it is, and is
    // turned away when there is none (`brake::Places`).
    let places = crate::brake::Places::default();
    // Nothing in the loop below waits for a caller. Two things did,
    // after the handshakes were moved out of it: Tailscale's word on
    // who is calling, and the fleet exchange with a device the roster
    // admits, five seconds at most each time. One admitted caller
    // that finished its handshake and then said nothing held every
    // other caller, a settings change and a stop request for that
    // long, as often as it connected. Each now runs in a task of its
    // own and hands the session back here: `vetted` after Tailscale
    // has answered, `ready` after an exchange that goes on to a
    // viewing session. Both are bounded: at most `VETTING` callers
    // wait for Tailscale, and a member of the fleet has its own share
    // of the exchanges in progress (`brake::EXCHANGES_PER_KEY`).
    let (vetted_tx, mut vetted_rx) = tokio::sync::mpsc::channel::<pace_network::Session>(VETTING);
    let vetting = Arc::new(tokio::sync::Semaphore::new(VETTING));
    let (ready_tx, mut ready_rx) =
        tokio::sync::mpsc::channel::<(pace_network::Session, bool)>(VETTING);
    let mut whois = Arc::new(network.tailnet.clone());

    // The viewing sessions in progress, in the order they began: whose
    // each is, and its connection.
    let current: Arc<Mutex<Vec<crate::viewing::Open>>> = Arc::default();
    // The screen and the encoder, which every session shares: the
    // picture the first device opens and the others join
    // (`crate::picture`).
    let hub: Arc<crate::picture::Hub> = Arc::default();
    // Woken after every fleet exchange, when a newer roster may have
    // arrived, so a removal ends a session at once rather than at the
    // next five-second check.
    let roster_news = guests.roster_news.clone();
    // The guest port: open while this computer holds an invite, and
    // closed with the last. Asked for when an invite is made; opened
    // at once when invites outlived a change of network.
    let mut door_asks = guests.door_asks.lock().await;
    let mut door: Option<Door> = None;
    if guests.invites.count() > 0 {
        match open_door(
            &network,
            &settings.borrow().clone(),
            identity,
            &guests.router.gate,
            &guests.web,
            None,
        )
        .await
        {
            Ok(opened) => door = Some(opened),
            Err(e) => tracing::warn!("{e}: guests cannot come in until it can"),
        }
    }
    let mut invites_changed = guests.invites.watch();
    // When the port closes, once the last invite has ended: a moment
    // later, so the guest whose invite it was is told why its session
    // ended before the port it came by goes.
    let mut door_closes: Option<tokio::time::Instant> = None;
    let (guest_ready_tx, mut guest_ready_rx) =
        tokio::sync::mpsc::channel::<(session::Viewing, pace_network::guest::Admitted)>(VETTING);
    let moved = network_changed(
        listen,
        network.key(),
        settings.clone(),
        fleet.clone(),
        identity.fingerprint(),
    );
    tokio::pin!(moved);
    // Places that could not be opened, said once each.
    let mut said_failed: std::collections::HashSet<String> = Default::default();
    loop {
        // Whether this turn's session comes back from its fleet
        // exchange, ready for a viewing session, and if so whether its
        // person chose to take the screen over.
        let mut exchanged: Option<bool> = None;
        let accepted = tokio::select! {
                a = listener.accept() => match a {
                    // The key was judged in the handshake, whichever way
                    // the caller came. What else is asked depends on the
                    // way (`Way::asks`). On the local network: that it
                    // calls from a local address, which its listener's
                    // gate already held it to.
                    Some((way, Ok(session)))
                        if way.asks() == Asks::LocalAddress
                            && !pace_network::reach::is_nearby(
                                session.conn.remote_address().ip(),
                            ) =>
                    {
                        let reason = "this computer's local network port takes callers from a local network only";
                        tracing::warn!("refused a connection from {}: {reason}", session.conn.remote_address());
                        session.conn.close(3u32.into(), reason.as_bytes());
                        continue;
                    }
                    // On the tailnet, the device's key is not enough:
                    // Tailscale must also say the connection comes from a
                    // device that may be here. Asked off this loop.
                    Some((way, Ok(session))) if way.asks() == Asks::Tailscale => {
                        let Ok(room) = vetting.clone().try_acquire_owned() else {
                            let reason = "this computer is checking too many callers at once: try \
                                again";
                            tracing::warn!("refused a connection from {}: {reason}", session.conn.remote_address());
                            session.conn.close(3u32.into(), reason.as_bytes());
                            continue;
                        };
                        let (whois, vetted) = (whois.clone(), vetted_tx.clone());
                        tokio::spawn(async move {
                            let asked = tokio::time::timeout(
                                CALLER_CHECK,
                                check_caller(&whois, &session.conn),
                            )
                            .await;
                            let refusal = asked.unwrap_or_else(|_| {
                                Some("Tailscale didn't say in time whose device this is".to_owned())
                            });
                            if let Some(reason) = refusal {
                                let from = session.conn.remote_address();
                                tracing::warn!("refused a connection from {from}: {reason}");
                                session.conn.close(3u32.into(), reason.as_bytes());
                                return;
                            }
                            // Its place is held until the loop has it.
                            let _ = vetted.send(session).await;
                            drop(room);
                        });
                        continue;
                    }
                    other => other.map(|(_, result)| result),
                },
                Some(session) = vetted_rx.recv() => Some(Ok(session)),
                Some((session, take_over)) = ready_rx.recv() => {
                    exchanged = Some(take_over);
                    Some(Ok(session))
                }
                // An invite is being made: the guest port opens for it,
                // and the invite's link names where.
                Some(reply) = door_asks.recv() => {
                    door_closes = None;
                    if door.is_none() {
                        let now = settings.borrow().clone();
                        match open_door(&network, &now, identity, &guests.router.gate, &guests.web, None).await {
                            Ok(opened) => door = Some(opened),
                            Err(e) => {
                                let _ = reply.send(Err(e));
                                continue;
                            }
                        }
                    }
                    let at = door.as_ref().map(Door::said).unwrap_or_default();
                    let at_v6 = door.as_ref().map(Door::public_v6).unwrap_or_default();
                    let by_hand = settings.borrow().place("guest-public");
                    let _ = reply.send(Ok(crate::guests::DoorPlaces { at, at_v6, by_hand }));
                    continue;
                }
                // The last invite ended: the guest port closes with it.
                Ok(()) = invites_changed.changed() => {
                    if guests.invites.count() == 0 && door.is_some() && door_closes.is_none() {
                        door_closes =
                            Some(tokio::time::Instant::now() + std::time::Duration::from_secs(3));
                    }
                    continue;
                }
                () = async {
                    match door_closes {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => {
                    door_closes = None;
                    if guests.invites.count() == 0
                        && let Some(closing) = door.take()
                    {
                        closing.listeners.close();
                        tracing::info!("no invite is left: the guest port is closed");
                    }
                    continue;
                }
                // A caller at the guest port: any key at all. It proves
                // an invite in a task of its own, a few at a time, and
                // comes back here only once it is let in.
                Some(caller) = async {
                    let Some(door) = &door else {
                        return std::future::pending().await;
                    };
                    tokio::select! {
                        heard = door.listeners.accept() => {
                            heard.map(|(_, heard)| heard.map(GuestCaller::App))
                        }
                        browser = door.listeners.accept_browser() => {
                            Some(Ok(GuestCaller::Browser(browser)))
                        }
                    }
                } => {
                    match caller {
                        Ok(caller) => {
                            let (key, conn) = caller.counted();
                            let from = conn.remote_address().ip();
                            match places.hold(Kind::Guest, key, from) {
                                Some(held) => {
                                    let (guests, ready) = (guests.clone(), guest_ready_tx.clone());
                                    // The name its owner gave it ("Family PC"), as
                                    // the owner's devices show it.
                                    let own = identity.fingerprint();
                                    let name = fleet
                                        .load()
                                        .ok()
                                        .flatten()
                                        .and_then(|f| f.roster.member_with(&own).map(|m| m.shown().to_owned()))
                                        .unwrap_or_else(|| base.name.clone());
                                    tokio::spawn(async move {
                                        guest_caller(caller, guests, own, name, ready).await;
                                        drop(held);
                                    });
                                }
                                None => {
                                    tracing::debug!("refused a caller at the guest port: too many from {from} at once");
                                    conn.close(5u32.into(), TOO_MANY.as_bytes());
                                }
                            }
                        }
                        Err(e) => tracing::debug!("a handshake at the guest port failed: {e}"),
                    }
                    continue;
                }
                // A guest that was let in: its session, beside the
                // owner's devices.
                Some((session, admitted)) = guest_ready_rx.recv() => {
                    let peer = session.peer;
                    let invite = admitted.invite;
                    // Its invite may have ended on the way here.
                    let now = pace_protocol::now_micros() / 1_000_000;
                    if !guests.invites.admits(invite, &peer, now) {
                        session.conn.close(
                            pace_protocol::control::CLOSE_INVITE_ENDED.into(),
                            b"this invite is over",
                        );
                        continue;
                    }
                    // It counts among the devices a computer shows at
                    // once, and coming back takes its own place.
                    let ending = {
                        let mut open = current.lock().unwrap();
                        match crate::viewing::admit(&open, peer, false) {
                            crate::viewing::Admit::Full => None,
                            crate::viewing::Admit::Join { ending } => {
                                open.retain(|o| {
                                    !ending.iter().any(|(id, _)| *id == o.conn.stable_id())
                                });
                                open.push(crate::viewing::Open {
                                    key: peer,
                                    conn: session.conn.clone(),
                                    guest: true,
                                });
                                Some(ending)
                            }
                        }
                    };
                    let Some(ending) = ending else {
                        // Told nothing of who has the screen.
                        tracing::info!(%peer, "turned a guest away: as many devices have the screen open as may");
                        session
                            .conn
                            .close(pace_protocol::control::CLOSE_FULL.into(), b"");
                        continue;
                    };
                    for (_, old) in ending {
                        old.conn.close(
                            2u32.into(),
                            b"replaced by a new connection from the same device",
                        );
                    }
                    tokio::spawn(guests.clone().watch(
                        session.conn.clone(),
                        invite,
                        peer,
                    ));
                    let who = session::Who {
                        name: admitted.name.clone(),
                        disconnected: Box::new(|_| {}),
                        guest: Some(session::GuestSession {
                            of: crate::picture::GuestOf {
                                invite,
                                seat: admitted.seat.clone(),
                            },
                            invites: guests.invites.clone(),
                        }),
                        guests: Box::new(|_| {}),
                        sign: None,
                    };
                    let (current, hub, guests) = (current.clone(), hub.clone(), guests.clone());
                    let settings = stream_settings(base, &settings);
                    // Beside its connection, as below.
                    session.thread.clone().spawn(async move {
                        let (id, conn) = (session.conn.stable_id(), session.conn.clone());
                        // On the sign, and ended with its invite, for as
                        // long as this task runs.
                        let _here = guests.session(invite, session.conn.clone());
                        let name = crate::guests::guest_name(&admitted.name);
                        match session::run(session, settings, hub, who).await {
                            Ok(()) => tracing::info!(%peer, "{name}'s session ended"),
                            // A device that asked to be let in and then
                            // closed, to come back for its session: what
                            // an app does once its person is let in.
                            Err(e) if conn.close_reason().is_some() => {
                                tracing::debug!(%peer, "{name} left before its session began: {e:#}")
                            }
                            Err(e) => tracing::error!(%peer, "{name}'s session failed: {e:#}"),
                        }
                        current
                            .lock()
                            .unwrap()
                            .retain(|open| open.conn.stable_id() != id);
                    });
                    continue;
                }
                changed = settings.changed() => {
                    if changed.is_ok() {
                        let new = settings.borrow_and_update().clone();
                        ssh_server = apply_ssh(
                            ssh_server,
                            base,
                            &new,
                            identity,
                            fleet,
                            listen,
                            audit.gate(fleet),
                        )
                        .await;
                        tracing::info!(
                            "settings changed: the clipboard applies now, where this computer \
                             listens within a few seconds, stream settings from the next session"
                        );
                    }
                    continue;
                }
                _ = &mut moved => {
                    let now = settings.borrow().clone();
                    let new = match choose_network(listen, &now, fleet, own_key, true).await {
                        Ok(new) => new,
                        Err(e) => {
                            tracing::warn!("cannot work out where to listen: {e:#}");
                            moved.set(network_changed(
                                listen,
                                network.key(),
                                settings.clone(),
                                fleet.clone(),
                                own_key,
                            ));
                            continue;
                        }
                    };
                    // Back only for a place that could not be opened
                    // last time: nothing else is touched.
                    let ways_changed = new.ids() != network.ids();
                    if ways_changed {
                        tracing::info!("the ways into this computer changed");
                    }
                    // Only what changed. Closed first: a way that moved
                    // may want the same port. Its sessions end with it,
                    // and their viewers reconnect by a way that is open.
                    let wanted = new.ids();
                    open_ways.retain(|(id, way, at)| {
                        let keep = wanted.contains(id);
                        if !keep {
                            tracing::info!("no longer listening on {} at {at}", way.label());
                            listener.close_at(*way, *at, b"the host is listening again");
                        }
                        keep
                    });
                    for (way, addr, device) in &new.places {
                        let id = new.place_id(*way, *addr, device.as_deref());
                        if open_ways.iter().any(|(have, ..)| *have == id) {
                            continue;
                        }
                        // Not waited for here: the socket of the time
                        // before may still be closing, and the next check
                        // tries again, a few seconds from now.
                        match open_way(
                            *way,
                            *addr,
                            device.as_deref(),
                            &new,
                            identity,
                            &admit,
                            in_service,
                            false,
                        )
                        .await
                        {
                            Ok(Some(opened)) => {
                                said_failed.remove(&id);
                                open_ways.push((id, *way, opened.local_addr()));
                                listener.add(*way, opened);
                            }
                            Ok(None) => {}
                            Err(e) => {
                                if said_failed.insert(id) {
                                    tracing::warn!(
                                        "cannot listen on {} at {addr} yet, and will keep \
                                         trying: {e:#}",
                                        way.label()
                                    );
                                }
                            }
                        }
                    }
                    whois = Arc::new(new.tailnet.clone());
                    // A place that could not be opened is left out, so the
                    // next check comes back for it.
                    let bound = format!(
                        "{:?}{:?}",
                        new.ids()
                            .iter()
                            .filter(|id| !said_failed.contains(*id))
                            .collect::<Vec<_>>(),
                        new.announce
                    );
                    network = new;
                    // SSH follows, its open sessions carrying on.
                    if ways_changed {
                        if let Some(server) = ssh_server.take() {
                            server.stop().await;
                        }
                        ssh_server =
                            match start_ssh_here(listen, identity, fleet, base, &now, audit).await
                            {
                                Ok(server) => server,
                                Err(e) => {
                                    tracing::warn!("SSH cannot start: {e:#}");
                                    None
                                }
                            };
                    }
                    if announcement(&network) != announced.as_ref().map(|(said, _)| said.clone()) {
                        // The old one goes first: the two share a name.
                        drop(announced.take());
                        announced = announce(&network);
                    }
                    if ways_changed && (door.is_some() || guests.invites.count() > 0) {
                        match open_door(&network, &now, identity, &guests.router.gate, &guests.web, door.take())
                            .await
                        {
                            Ok(opened) => door = Some(opened),
                            Err(e) => tracing::warn!("{e}: guests cannot come in until it can"),
                        }
                    }
                    if ways_changed {
                        say_listening(
            &listener,
            &network,
            identity,
            &ssh_server,
            &base.data_dir,
            local_only,
        );
                    }
                    moved.set(network_changed(
                        listen,
                        bound,
                        settings.clone(),
                        fleet.clone(),
                        own_key,
                    ));
                    continue;
                }
                _ = crate::stop_requested() => {
                    tracing::info!("stopping");
                    crate::update::end_run(&base.data_dir);
                    // A desktop portal's dialog waited on (KDE's, GNOME's
                    // Share Screen) is withdrawn, and the wait ends.
                    #[cfg(target_os = "linux")]
                    crate::wayland::portal::stop_waiting();
                    // A system service's threads that wait on the owner's
                    // helper stop waiting, so the stop is not held up by
                    // a helper that does not answer.
                    #[cfg(unix)]
                    if crate::system::in_service() {
                        crate::system::remote::stopping();
                    }
                    // A screen kept for a viewer goes with the host.
                    crate::display::kept::clear();
                    // The viewer is told, and reconnects as soon as the
                    // host is back, rather than at its idle timeout.
                    if let Some(closing) = door.take() {
                        closing.listeners.close_and_wait(b"host stopping").await;
                    }
                    listener.close_and_wait(b"host stopping").await;
                    // Then every picture, viewed or kept, lets go of its
                    // screen and encoder before the process ends.
                    if !hub.stop().await {
                        tracing::warn!(
                            "a screen or an encoder did not let go within {} s: the host \
                             stops without waiting for it",
                            crate::picture::STOP_WAIT.as_secs()
                        );
                    }
                    return Ok(());
                }
            };
        let session = match accepted {
            None => return Ok(()),
            Some(Ok(session)) => session,
            Some(Err(NetError::KeyRefused(fp))) => {
                let roster = fleet.load().ok().flatten().map(|f| f.roster);
                if roster.as_ref().is_some_and(|r| r.is_removed(&fp)) {
                    tracing::warn!("refused a viewer removed from the fleet ({fp})");
                } else if roster.is_some() {
                    tracing::warn!(
                        "refused a key the fleet roster does not list ({fp}). To add a \
                             viewer, run `pace join` on it and `pace add` on an admin device"
                    );
                } else {
                    tracing::warn!(
                        "refused a viewer ({fp}): this host is in no fleet. Create one \
                             (`pace create`) or join one (`pace join --share`)"
                    );
                }
                continue;
            }
            Some(Err(e)) => {
                tracing::debug!("handshake failed: {e}");
                continue;
            }
        };

        // Tailscale has vouched for the caller by here (above, off this
        // loop). What follows is read from the roster as it is now,
        // for a caller that just arrived and again for one coming
        // back from its fleet exchange, which may have brought a
        // roster that changes the answer.

        // A removed device is told so, with proof, and turned away: a
        // few at a time, so one that connects without end cannot start
        // task after task.
        if removed(&session.peer) {
            match places.hold(
                Kind::Removed,
                session.peer,
                session.conn.remote_address().ip(),
            ) {
                Some(held) => {
                    tracing::warn!(peer = %session.peer, "a device removed from the fleet called: it is told so, unless it proves the recovery code");
                    let (dir, own) = (fleet.clone(), identity.fingerprint());
                    let news = roster_news.clone();
                    tokio::spawn(async move {
                        exchange::refuse_removed(&session.conn, &dir, own, session.peer).await;
                        // One that proved the recovery code may have left
                        // a roster here: whoever is connected is judged
                        // by it now, not at the next look.
                        news.notify_waiters();
                        drop(held);
                    });
                }
                None => {
                    tracing::debug!(peer = %session.peer, "refused a device removed from the fleet, untold: too many at once");
                    session
                        .conn
                        .close(4u32.into(), exchange::REMOVED_REASON.as_bytes());
                }
            }
            continue;
        }

        // This computer itself removed from the fleet: it shares
        // nothing, and says why to whoever still tries.
        if let Some(why) = removed_here(fleet, own_key) {
            if !std::mem::replace(&mut said_removed, true) && !crate::hostkey::changing_key() {
                tracing::error!(
                    "{why}. Every connection is turned away. Join again as a new member \
                         (`pace leave`, then `pace join --share`), or stop this host"
                );
            }
            match places.hold(
                Kind::AtARemovedHost,
                session.peer,
                session.conn.remote_address().ip(),
            ) {
                Some(held) => {
                    tokio::spawn(async move {
                        let (conn, peer) = (&session.conn, session.peer);
                        let served = tokio::time::timeout(
                            EXCHANGE_TIMEOUT,
                            exchange::host_removed_here(conn, peer, &why),
                        )
                        .await;
                        match served {
                            Ok(Ok(())) => {
                                let _ = tokio::time::timeout(
                                    std::time::Duration::from_secs(2),
                                    conn.closed(),
                                )
                                .await;
                            }
                            Ok(Err(_)) => conn.close(4u32.into(), why.as_bytes()),
                            Err(_) => {
                                conn.close(5u32.into(), b"the fleet exchange took too long");
                            }
                        }
                        drop(held);
                    });
                }
                None => {
                    tracing::debug!(
                        peer = %session.peer,
                        "turned a caller away untold: too many short answers at once"
                    );
                    session.conn.close(4u32.into(), why.as_bytes());
                }
            }
            continue;
        }
        // Back in the fleet: the roster that said so arrived.
        if std::mem::replace(&mut said_removed, false)
            && let Some(f) = fleet.load().ok().flatten()
        {
            tracing::warn!(
                "this computer is in fleet {} again (roster version {}): it shares its \
                     screen with the devices the roster lists, as before",
                f.id(),
                f.roster.version
            );
        }

        // Another host of the fleet: rosters, and its audit entries
        // for this one to keep. Its key never reaches a session, a
        // shell.
        if fleet_host(&session.peer) {
            let (conn, dir, own, peer) = (
                session.conn.clone(),
                fleet.clone(),
                identity.fingerprint(),
                session.peer,
            );
            let (store, news) = (audit.record.store.clone(), roster_news.clone());
            // Its share of the exchanges in progress, as for every
            // member; and, below, of the streams of audit entries one
            // computer may keep open here, each of which is a
            // connection and a timer for as long as it lasts.
            let from = conn.remote_address().ip();
            knocks.vouch(from);
            let Some(held) = places.hold(Kind::Host, peer, from) else {
                tracing::warn!(%peer, "refused a connection: too many from this computer at once");
                conn.close(5u32.into(), TOO_MANY.as_bytes());
                continue;
            };
            let places = places.clone();
            tokio::spawn(async move {
                let exchanged = tokio::time::timeout(
                    EXCHANGE_TIMEOUT,
                    exchange::host_for_host(&conn, &dir, own, peer),
                )
                .await;
                news.notify_waiters();
                // The exchange is over; what follows is a stream, with
                // a place of its own, or a moment for the caller to
                // read the end.
                let stream = match &exchanged {
                    Ok(Ok(Next::Witness)) => {
                        drop(held);
                        let Some(stream) = places.hold(Kind::KeepingEntries, peer, from) else {
                            tracing::warn!(
                                %peer,
                                "refused a stream of audit entries: this computer has as \
                                 many open here as one computer may"
                            );
                            conn.close(
                                5u32.into(),
                                b"this computer already has as many streams of audit entries \
                                      open here as one computer may",
                            );
                            return;
                        };
                        stream
                    }
                    _ => held,
                };
                // Held to the end of this task.
                let _stream = stream;
                match exchanged {
                    Ok(Ok(Next::Witness)) => {
                        // The key it proved in the handshake, which
                        // its lines must each be signed by: a witness
                        // keeps only what the host it keeps for
                        // signed.
                        match pace_network::peer_public(&conn) {
                            Some(signer) if signer.fingerprint() == peer => {
                                // Kept for only as long as both are
                                // hosts of this fleet.
                                let still = || match dir.load() {
                                    Ok(Some(f)) => match exchange::removed_here(&f, &own) {
                                        Some(why) => Err(why),
                                        None if f.roster.trusts_host(&peer) => Ok(()),
                                        None => Err("that computer was removed from the \
                                                         fleet"
                                            .to_owned()),
                                    },
                                    Ok(None) => Err("this computer left its fleet".to_owned()),
                                    // Nothing is kept for a host this
                                    // computer cannot check, as nobody is
                                    // admitted on a roster it cannot read
                                    // (`viewing::not_admitted`). The other
                                    // host keeps its entries and hands
                                    // them over when it next can.
                                    Err(e) => {
                                        tracing::warn!(
                                            %peer,
                                            "cannot read the fleet roster, so keeping no more \
                                             audit entries for now: {e}"
                                        );
                                        Err("this computer cannot read its fleet roster, so it \
                                             keeps nothing for another until it can"
                                            .to_owned())
                                    }
                                };
                                pace_network::witness::serve(&conn, &store, &signer, still).await;
                            }
                            _ => conn.close(
                                5u32.into(),
                                b"the caller's key can't be read, so its audit lines can't be \
                                      checked",
                            ),
                        }
                    }
                    Ok(Ok(_)) => {
                        let _ =
                            tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed())
                                .await;
                    }
                    Ok(Err(e)) => {
                        tracing::warn!(%peer, "refused another host of the fleet: {e}");
                        conn.close(5u32.into(), e.to_string().as_bytes());
                    }
                    Err(_) => conn.close(5u32.into(), b"the fleet exchange took too long"),
                }
            });
            continue;
        }

        // A key that is not a viewer's got through because the fleet
        // has a recovery code: a device proving it, or nobody's. Only
        // the recovery code is listened for, a few callers at a time,
        // counted by address as well as by key so that a stranger
        // cannot hold the owner's own device out of it.
        let host_only = holds_back(&session.peer);
        if host_only && exchanged.is_some() {
            // Made host only while its exchange was going on.
            session
                .conn
                .close(6u32.into(), exchange::HOST_ONLY_REASON.as_bytes());
            continue;
        }
        if !host_only && !admits_viewer(&session.peer) {
            match places.hold(
                Kind::Unlisted,
                session.peer,
                session.conn.remote_address().ip(),
            ) {
                Some(held) => {
                    let (dir, own) = (fleet.clone(), identity.fingerprint());
                    let (knocks, news) = (knocks.clone(), roster_news.clone());
                    tokio::spawn(async move {
                        let (conn, peer) = (&session.conn, session.peer);
                        let from = conn.remote_address().ip();
                        let served = tokio::time::timeout(
                            EXCHANGE_TIMEOUT,
                            exchange::host_unlisted(conn, &dir, own, peer),
                        )
                        .await;
                        // The holder of the recovery code may have left a
                        // roster here, as after any fleet exchange.
                        news.notify_waiters();
                        match served {
                            // It proved the fleet's recovery code.
                            Ok(Ok(())) => {
                                knocks.vouch(from);
                                let _ = tokio::time::timeout(
                                    std::time::Duration::from_secs(2),
                                    conn.closed(),
                                )
                                .await;
                            }
                            Ok(Err(e)) => {
                                knocks.strike(from);
                                tracing::warn!(%peer, "refused a key the fleet roster does not list: {e}");
                                conn.close(5u32.into(), e.to_string().as_bytes());
                            }
                            Err(_) => {
                                knocks.strike(from);
                                conn.close(5u32.into(), b"the fleet exchange took too long");
                            }
                        }
                        drop(held);
                    });
                }
                None => session
                    .conn
                    .close(4u32.into(), b"this device's key isn't in the fleet list"),
            }
            continue;
        }

        // The fleet exchange comes first: compare rosters and pass the
        // newer one on. A device that came only to sync or promote
        // leaves there, before it could take over a session. It runs
        // off this loop, and a session that goes on to view comes
        // back through `ready`.
        if exchanged.is_none() {
            let peer = session.peer;
            knocks.vouch(session.conn.remote_address().ip());
            let services = pace_protocol::control::HostServices {
                ssh: ssh_server.as_ref().map(|s| s.addr().port()),
                version: pace_update::VERSION.to_owned(),
                // Who has the screen open now, by the roster's names,
                // so every device's card can say so without opening
                // it. The lock is held only to copy the keys out.
                viewers: Vec::new(),
                // Its guests watching, by the names they gave, so a card
                // can say a stranger has it open.
                guests: crate::guests::get()
                    .map(|g| g.invites.watching(pace_protocol::now_micros() / 1_000_000))
                    .unwrap_or_default(),
                // Who is knocking, so every device that checks on this
                // computer hears it, not only the one holding the invite.
                asking: crate::guests::get()
                    .map(|g| g.invites.asking(pace_protocol::now_micros() / 1_000_000))
                    .unwrap_or_default(),
                ssh_shared: true,
            };
            let open: Vec<Fingerprint> = current.lock().unwrap().iter().map(|o| o.key).collect();
            let mut services = services;
            services.viewers = crate::viewing::names_of(fleet, &open);
            if facts_rx.has_changed().unwrap_or(false)
                && let Some(facts) = facts_rx.borrow_and_update().clone()
            {
                match pace_network::wake::sign(identity, &facts) {
                    Ok(card) => {
                        // This machine's own programs (the app, `pace`,
                        // the doctor) read it from the same directory.
                        let _ = pace_network::wake::remember(fleet, std::slice::from_ref(&card));
                        wake_card = Some(card);
                    }
                    Err(e) => tracing::warn!("cannot sign this host's wake card: {e}"),
                }
            }
            let Some(held) = places.hold(Kind::Viewer, peer, session.conn.remote_address().ip())
            else {
                tracing::warn!(%peer, "refused a connection: too many from this device at once");
                session.conn.close(5u32.into(), TOO_MANY.as_bytes());
                continue;
            };
            let (dir, own, card) = (fleet.clone(), identity.fingerprint(), wake_card.clone());
            let own_public = identity.public();
            let (news, ready) = (roster_news.clone(), ready_tx.clone());
            let (data_dir, store) = (base.data_dir.clone(), audit.record.store.clone());
            let limiter = wake_limiter.clone();
            let guests = guests.clone();
            tokio::spawn(async move {
                let exchanged = tokio::time::timeout(
                    EXCHANGE_TIMEOUT,
                    exchange::host(&session.conn, &dir, own, peer, services, card.as_ref()),
                )
                .await;
                news.notify_waiters();
                // Its place is held until the loop has a session that
                // goes on to the screen, and to the end of anything
                // else it came for (the audit log, a
                // wake, a moment to read the end): each is a task and
                // a connection, and a device that opened them without
                // end had them without number.
                let _held = held;
                match exchanged {
                    // A viewing session, and whether its person chose
                    // to take the screen over: the loop decides.
                    Ok(Ok(next @ (Next::View | Next::TakeOver))) => {
                        let take_over = matches!(next, Next::TakeOver);
                        let _ = ready.send((session, take_over)).await;
                    }
                    Ok(Ok(Next::Audit)) => {
                        crate::audit::serve_read(
                            session.conn.clone(),
                            dir,
                            own,
                            own_public,
                            data_dir,
                            store,
                        )
                        .await;
                    }
                    Ok(Ok(Next::Wake)) => {
                        let conn = &session.conn;
                        let served = tokio::time::timeout(
                            std::time::Duration::from_secs(10),
                            pace_network::wake::serve(conn, &dir, own, peer, &limiter),
                        )
                        .await;
                        match served {
                            Ok(Ok(())) => {}
                            Ok(Err(e)) => tracing::warn!(%peer, "refused a wake request: {e}"),
                            Err(_) => tracing::warn!(%peer, "a wake request took too long"),
                        }
                        let _ =
                            tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed())
                                .await;
                    }
                    Ok(Ok(Next::Guests)) => {
                        // One of the owner's devices looks after this
                        // computer's guests, for as long as it likes.
                        let by = crate::guests::By {
                            name: crate::viewing::name_of(&dir, &peer),
                            key: Some(peer),
                            node: session.conn.remote_address().ip().to_string(),
                        };
                        // Only while the roster admits it: cut off
                        // when it is removed, and asked again before
                        // each thing it asks for.
                        tokio::spawn(watch_admission(
                            session.conn.clone(),
                            peer,
                            own,
                            dir.clone(),
                            news.clone(),
                            crate::viewing::not_looking_after,
                        ));
                        // Its links name the computer as its owner does.
                        guests
                            .invites
                            .name_as(&crate::viewing::shown_self(&dir, &own));
                        let still = move || crate::viewing::not_looking_after(&dir, &peer, &own);
                        if let Err(e) = guests.manage(&session.conn, by, still).await {
                            tracing::debug!(%peer, "looking after guests ended: {e:#}");
                        }
                        session.conn.close(0u32.into(), b"done");
                    }
                    Ok(Ok(Next::Close | Next::Witness)) => {
                        // Let the client read the end of the exchange
                        // and close.
                        let _ = tokio::time::timeout(
                            std::time::Duration::from_secs(2),
                            session.conn.closed(),
                        )
                        .await;
                    }
                    // It couldn't be read: the caller is told this
                    // computer's version, to say which to update.
                    Ok(Err(e @ pace_network::NetError::OtherBuild { .. })) => {
                        tracing::warn!(%peer, "fleet exchange failed: {e}");
                        session.conn.close(
                            pace_protocol::control::CLOSE_OTHER_BUILD.into(),
                            pace_update::VERSION.as_bytes(),
                        );
                    }
                    Ok(Err(e)) => {
                        tracing::warn!(%peer, "fleet exchange failed: {e}");
                        session.conn.close(5u32.into(), e.to_string().as_bytes());
                    }
                    Err(_) => {
                        tracing::warn!(%peer, "fleet exchange took too long");
                        session
                            .conn
                            .close(5u32.into(), b"the fleet exchange took too long");
                    }
                }
            });
            continue;
        }

        // Back from its exchange: whether its person chose Disconnect
        // Others.
        let disconnect_others = exchanged == Some(true);

        // Every device the roster admits may view at once: a device
        // that opens a computer others have open joins them. The same
        // device connecting again is a reconnect (its network changed,
        // or its viewer restarted) and takes its own place; one that
        // asked to (`Purpose::TakeOver`, Disconnect Others) ends every
        // other session; and past the most a computer shows at once
        // the caller is told who has it (`viewing`).
        let by = crate::viewing::name_of(fleet, &session.peer);
        let admitted = {
            let mut open = current.lock().unwrap();
            let admitted = crate::viewing::admit(&open, session.peer, disconnect_others);
            if let crate::viewing::Admit::Join { ending } = &admitted {
                open.retain(|o| !ending.iter().any(|(id, _)| *id == o.conn.stable_id()));
            }
            admitted
        };
        let ending = match admitted {
            crate::viewing::Admit::Full => {
                let open: Vec<Fingerprint> =
                    current.lock().unwrap().iter().map(|o| o.key).collect();
                let names = crate::viewing::names_of(fleet, &open);
                tracing::info!(
                    peer = %session.peer,
                    "turned a device away: {} devices have the screen open, as many as may",
                    open.len()
                );
                session.conn.close(
                    pace_protocol::control::CLOSE_FULL.into(),
                    crate::picture::names(names.iter().map(String::as_str)).as_bytes(),
                );
                continue;
            }
            crate::viewing::Admit::Join { ending } => ending,
        };
        let mut disconnected = Vec::new();
        for (_, old) in ending {
            if old.key == session.peer {
                crate::viewing::replace(&old.conn);
            } else {
                let from = crate::viewing::name_of(fleet, &old.key);
                old.conn.close(
                    pace_protocol::control::CLOSE_TAKEN_OVER.into(),
                    by.as_bytes(),
                );
                disconnected.push(if from.is_empty() {
                    old.key.to_string()
                } else {
                    from
                });
            }
        }
        if !disconnected.is_empty() {
            tracing::info!(
                peer = %session.peer,
                "{} joined and disconnected the others: {}",
                if by.is_empty() { "a device" } else { &by },
                disconnected.join(", ")
            );
            if fleet.load().ok().flatten().is_some() {
                audit.record.device(
                    fleet,
                    session.peer,
                    &session.conn.remote_address().ip().to_string(),
                    pace_network::witness::device_action::TAKE_OVER,
                    // The devices whose sessions it ended.
                    &disconnected.join(", "),
                );
            }
        }
        current.lock().unwrap().push(crate::viewing::Open {
            key: session.peer,
            conn: session.conn.clone().into(),
            guest: false,
        });
        // A device opening the screen is in the record too, in a
        // fleet: outside one there is nobody to read it.
        if fleet.load().ok().flatten().is_some() {
            audit.record.device(
                fleet,
                session.peer,
                &session.conn.remote_address().ip().to_string(),
                pace_network::witness::device_action::VIEW,
                "",
            );
        }

        tokio::spawn(watch_admission(
            session.conn.clone(),
            session.peer,
            own_key,
            fleet.clone(),
            roster_news.clone(),
            crate::viewing::not_admitted,
        ));
        let current = current.clone();
        let settings = stream_settings(base, &settings);
        let hub = hub.clone();
        let who = session::Who {
            name: by,
            // One of the person's devices ending another's session
            // while it views is in the record as it is when it joins
            // to do so.
            disconnected: {
                let (record, fleet) = (audit.record.clone(), fleet.clone());
                let (peer, from) = (session.peer, session.conn.remote_address().ip());
                Box::new(move |other: &str| {
                    // Written off the session's thread: the record is
                    // a file, synced to the disk at every line.
                    let (record, fleet, other) = (record.clone(), fleet.clone(), other.to_owned());
                    pace_network::elsewhere(move || {
                        if fleet.load().ok().flatten().is_some() {
                            record.device(
                                &fleet,
                                peer,
                                &from.to_string(),
                                pace_network::witness::device_action::TAKE_OVER,
                                &other,
                            );
                        }
                    });
                })
            },
            guest: None,
            // What this device's Session Bar asks about a guest is
            // done in its name.
            guests: {
                let guests = guests.clone();
                let by = crate::guests::By {
                    name: crate::viewing::name_of(fleet, &session.peer),
                    key: Some(session.peer),
                    node: session.conn.remote_address().ip().to_string(),
                };
                Box::new(move |about| match about {
                    // Off the session's thread: ending an invite writes
                    // it down and goes into the record.
                    session::AboutGuest::Remove { invite } => {
                        let (guests, by) = (guests.clone(), by.clone());
                        pace_network::elsewhere(move || {
                            guests.end(&by, invite);
                        });
                    }
                })
            },
            sign: None,
        };
        // A session runs on the thread its connection does, so a frame's
        // packets go from one to the other without waking another thread
        // (`pace_network::QuicThread`).
        session.thread.clone().spawn(async move {
            let (peer, id) = (session.peer, session.conn.stable_id());
            // On the connected sign for as long as this task runs.
            let mut who = who;
            who.sign = Some(crate::connected::screen(peer, session.conn.clone().into()));
            if let Err(e) = session::run(session.into(), settings, hub, who).await {
                tracing::error!(%peer, "session failed: {e:#}");
            } else {
                tracing::info!(%peer, "session ended");
            }
            current
                .lock()
                .unwrap()
                .retain(|open| open.conn.stable_id() != id);
        });
    }
}

/// How often the host reads what waking it needs again.
const WAKE_FACTS_EVERY: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Stops a background task when its owner goes.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How often an open viewing session's device is checked against the
/// roster again, as SSH does.
const ADMISSION_RECHECK: std::time::Duration = std::time::Duration::from_secs(5);

/// Why this host shares nothing, when the fleet's roster removed its
/// own key: "the computer was removed from its fleet". `None` while it
/// is a member, or outside a fleet.
fn removed_here(fleet: &FleetDir, own: Fingerprint) -> Option<String> {
    let f = fleet.load().ok().flatten()?;
    exchange::removed_here(&f, &own)
}

/// Ends a device's connection as soon as it is no longer admitted, for
/// a viewing session or the stream that looks after guests: checked
/// every few seconds, and at once after a fleet exchange that may have
/// brought a newer roster. The device is told why (code 6).
async fn watch_admission(
    conn: quinn::Connection,
    peer: Fingerprint,
    own: Fingerprint,
    fleet: FleetDir,
    news: Arc<tokio::sync::Notify>,
    refused: fn(&FleetDir, &Fingerprint, &Fingerprint) -> Option<String>,
) {
    loop {
        tokio::select! {
            _ = conn.closed() => return,
            _ = tokio::time::sleep(ADMISSION_RECHECK) => {}
            _ = news.notified() => {}
        }
        if let Some(why) = refused(&fleet, &peer, &own) {
            tracing::warn!(%peer, "ending a session: {why}");
            conn.close(6u32.into(), why.as_bytes());
            return;
        }
    }
}

/// Follows the SSH settings: starts, stops or moves the SSH server.
/// Turning SSH off ends the open sessions, telling each why.
async fn apply_ssh(
    server: Option<crate::ssh_host::Server>,
    base: &Base,
    settings: &crate::settings::Resolved,
    identity: &Identity,
    fleet: &FleetDir,
    listen: Option<SocketAddr>,
    gate: Arc<dyn pace_ssh::gate::Recorder>,
) -> Option<crate::ssh_host::Server> {
    let args = ssh_args(settings, listen);
    let port = args.ssh_port.unwrap_or(pace_ssh::DEFAULT_PORT);
    let have = server.as_ref().map(|s| s.addr().port());
    let unchanged = if args.ssh {
        have == Some(port)
    } else {
        have.is_none()
    };
    if unchanged {
        return server;
    }
    const OFF: &str = "SSH was turned off on this computer";
    match server {
        Some(old) if args.ssh => old.stop_all().await,
        Some(old) => {
            old.turn_off(OFF).await;
            tracing::info!("SSH turned off: open SSH sessions and kept shells were ended");
        }
        None if !args.ssh => crate::ssh_host::end_kept_shells(fleet, OFF).await,
        None => {}
    }
    if !args.ssh {
        return None;
    }
    match crate::ssh_host::start(
        &args,
        identity,
        fleet,
        listen.is_none(),
        Some(gate),
        &base.data_dir,
    )
    .await
    {
        Ok(server) => server,
        Err(e) => {
            tracing::warn!("SSH was turned on but cannot start: {e:#}");
            None
        }
    }
}

/// This program in a few words: its version, where its build came from,
/// and the file it runs from.
fn this_build() -> String {
    let from = match (pace_update::PACKAGE, pace_update::COMMIT) {
        (Some(package), _) => format!("installed by {package}"),
        (None, Some(commit)) => format!("commit {commit}"),
        (None, None) => "built from source".to_owned(),
    };
    let file = std::env::current_exe().map_or_else(
        |_| "an unknown file".to_owned(),
        |p| p.display().to_string(),
    );
    format!(
        "pace-host {} ({}, {from}), running from {file}",
        pace_update::VERSION,
        pace_update::BUILD_CHANNEL
    )
}
