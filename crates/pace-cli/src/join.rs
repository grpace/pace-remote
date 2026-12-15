//! Joining with a code: the device that waits for it, and the admin
//! device that adds it.

use super::*;

/// Holds the one listener this device runs with one key: the lock on
/// `listen.lock` beside the key. A second listener with the same key at
/// the same time would answer the first one's connections with stateless
/// resets the caller accepts (both derive them from the key), as two hosts
/// on one key would. The lock is the operating system's, so it is let go
/// however the holder ends; `listen.open` beside it says who holds it,
/// for the refusal.
async fn hold_listening(key: &Path, addr: SocketAddr) -> anyhow::Result<std::fs::File> {
    let dir = key.parent().unwrap_or(Path::new("."));
    let lock_path = dir.join("listen.lock");
    let open_path = dir.join("listen.open");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("can't open {}", lock_path.display()))?;
    // One this same program just closed (the app starting again in its
    // place) lets go a moment later: wait that moment.
    let mut tries = 0;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if tries < 20 => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                let noted = std::fs::read_to_string(&open_path).unwrap_or_default();
                let mut lines = noted.lines();
                let pid = lines.next().and_then(|l| l.parse::<u32>().ok());
                let at = lines.next().and_then(|l| l.parse::<SocketAddr>().ok());
                bail!(
                    "this device is already waiting for another device{}{}: to join a fleet, or \
                     to hand over the fleet key. Stop that first (Ctrl+C where it runs, or in the \
                     app), or wait for it to end",
                    at.map_or_else(String::new, |a| format!(" at {a}")),
                    pid.map_or_else(String::new, |p| format!(" (process {p})")),
                );
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(e).with_context(|| format!("can't lock {}", lock_path.display()));
            }
        }
    }
    // Best effort: only the refusal reads it.
    let _ = std::fs::write(&open_path, format!("{}\n{addr}\n", std::process::id()));
    Ok(lock)
}

/// The Tailscale daemon and this device, to check each caller with.
pub(super) type Tailnet = (
    pace_network::tailscale::LocalApi,
    pace_network::tailscale::TailnetNode,
);

/// Where this device listens for another device to come to it: a machine
/// waiting to join, or an admin device offering the root key.
pub(super) struct Listening {
    pub(super) listener: pace_network::Listener,
    /// The Tailscale to ask who a caller is: `None` on loopback, on a
    /// local network, and on a phone that reaches its tailnet through the
    /// Tailscale app, which a phone's apps cannot ask.
    pub(super) tailnet: Option<Tailnet>,
    /// The way callers come. Where Tailscale cannot be asked, the code or
    /// the key the caller holds is the whole check.
    pub(super) way: pace_network::reach::Way,
    pub(super) held: std::fs::File,
}

/// Listens with `key` (kept at `key_path`) where another device reaches
/// this one: on its tailnet IPv4 address (through the Tailscale app or the
/// node built into Pace Remote), port [`pace_network::join::DEFAULT_PORT`],
/// and with no tailnet on its local network's address. `listen` names the
/// address instead: this device's tailnet address, one of its local
/// network, or loopback. `what` names what it is for, in the stand-in
/// guard's refusal.
pub(super) async fn listen_on(
    paths: &Paths,
    key: &Identity,
    key_path: &Path,
    listen: Option<SocketAddr>,
    what: &'static str,
) -> anyhow::Result<Listening> {
    use pace_network::{
        join::DEFAULT_PORT,
        reach::{self, Way},
        tailscale,
    };
    let chosen = pace_network::tailnet::choose().await;
    let tailnet = match &chosen {
        Some(chosen) => match chosen.api.status().await {
            Ok(status) if status.running => Some((chosen.clone(), status.me)),
            _ => None,
        },
        None => None,
    };
    let on_tailnet = |ip: std::net::IpAddr| {
        tailnet
            .as_ref()
            .is_some_and(|(_, me)| me.addresses.contains(&ip))
    };
    const HOW: &str = "Pass --listen with a loopback address and a port of your own, such as \
                       `--listen 127.0.0.1:47702`.";
    let (addr, way) = match (listen, &tailnet) {
        (Some(addr), Some((chosen, _))) if on_tailnet(addr.ip()) => (addr, chosen.way),
        (Some(addr), _) if addr.ip().is_loopback() => (addr, Way::Given),
        // A phone whose tailnet is the Tailscale app's: it listens on the
        // address it was told, and cannot ask Tailscale about a caller.
        (Some(addr), _) if !paths.tailscale && reach::is_tailnet(addr.ip()) => {
            (addr, Way::Tailscale)
        }
        (Some(addr), _) if reach::is_nearby(addr.ip()) => (addr, Way::Lan),
        (Some(addr), _) => bail!(
            "{} is neither this device's tailnet address, an address of its local network, \
             nor loopback: this device listens nowhere else",
            addr.ip()
        ),
        (None, Some((chosen, me))) => {
            // The built-in node's tailnet is its folder's own; the app's
            // is the person's, which a trial keeps off.
            if chosen.way != Way::BuiltIn {
                pace_network::standin::named(what, HOW)?;
            }
            let ip = me
                .addresses
                .iter()
                .find(|a| a.is_ipv4())
                .copied()
                .context("Tailscale gave this device no IPv4 address")?;
            (SocketAddr::new(ip, DEFAULT_PORT), chosen.way)
        }
        (None, None) => {
            pace_network::standin::named(what, HOW)?;
            match reach::lan_addresses().first() {
                Some(ip) => (SocketAddr::new((*ip).into(), DEFAULT_PORT), Way::Lan),
                None => bail!(
                    "this device has no tailnet and is on no local network, so no other \
                     device can reach it. Connect Tailscale (or sign in to the built-in one: \
                     `pace tailnet sign-in`), or join a network the other device is on"
                ),
            }
        }
    };
    let held = hold_listening(key_path, addr).await?;
    let policy: pace_network::ClientPolicy = Arc::new(|_| true);
    let listener = match (way, &tailnet) {
        (Way::BuiltIn, Some((chosen, _))) => {
            let node = chosen
                .node
                .as_ref()
                .context("the built-in Tailscale isn't running")?;
            let socket = node
                .udp(addr.port())
                .await
                .with_context(|| format!("can't listen on {addr}"))?;
            pace_network::Listener::bind_relay(socket, key, policy)
        }
        _ => {
            let device = (way == Way::Tailscale && paths.tailscale)
                .then(|| tailscale::interface_for(addr.ip()))
                .flatten();
            pace_network::Listener::bind_on(addr, device.as_deref(), key, policy)
        }
    }
    .with_context(|| format!("can't listen on {addr}"))?;
    // Tailscale is asked about a caller wherever there is one to ask and
    // the caller comes over it.
    let ask = (way.asks() == reach::Asks::Tailscale)
        .then_some(tailnet)
        .flatten()
        .map(|(chosen, me)| (chosen.api, me));
    Ok(Listening {
        listener,
        tailnet: ask,
        way,
        held,
    })
}

/// How long Tailscale is given to say who a caller is.
const WHOIS: Duration = Duration::from_secs(4);

/// Whether the caller on `conn` may be heard: one of this tailnet user's
/// own devices (when Tailscale can be asked); where it cannot, any caller
/// that came the way this device listens (a tailnet address on a phone, a
/// local one on a local network, this machine on loopback), for whom the
/// code or the key it holds is the whole check. `Err` with the reason it
/// was turned away, after telling it. `Ok` with its tailnet address when
/// Tailscale vouched for it.
async fn admit_caller(
    conn: &pace_network::quinn::Connection,
    tailnet: &Option<Tailnet>,
    way: pace_network::reach::Way,
) -> Result<Option<std::net::IpAddr>, String> {
    use pace_network::{
        reach::{self, Way},
        tailscale::{Admission, admit},
    };
    let remote = conn.remote_address();
    if let Some((api, me)) = tailnet {
        let peer = match tokio::time::timeout(WHOIS, api.whois(remote)).await {
            Ok(peer) => peer.ok().flatten(),
            Err(_) => {
                let reason = "Tailscale didn't say in time whose device this is";
                conn.close(5u32.into(), reason.as_bytes());
                return Err(format!("{remote}: {reason}"));
            }
        };
        if let Admission::OtherUser { .. } | Admission::NotOnTailnet = admit(me, peer.as_ref()) {
            let reason = "only your own devices can reach this one";
            conn.close(5u32.into(), reason.as_bytes());
            return Err(format!("{remote}: {reason}"));
        }
        return Ok(peer.and_then(|p| tailnet_ip(&p.addresses)));
    }
    let came_that_way = match way {
        Way::Tailscale | Way::BuiltIn => {
            reach::is_tailnet(remote.ip()) || remote.ip().is_loopback()
        }
        Way::Lan => reach::is_nearby(remote.ip()),
        Way::Open | Way::Given => remote.ip().is_loopback(),
    };
    if came_that_way {
        return Ok(None);
    }
    conn.close(
        5u32.into(),
        b"this device doesn't listen for callers from there",
    );
    Err(format!("{remote}: not a caller this device listens for"))
}

/// This machine, waiting to join a fleet with its code ([`wait_to_join`]):
/// show [`Waiting::code`] (as a QR code too: [`qr_text`]), then
/// [`Waiting::wait`].
pub struct Waiting {
    pub(super) listening: Listening,
    pub(super) code: pace_network::join::JoinCode,
    /// The key it listens with: its host key when it shares, else its
    /// viewing key.
    pub(super) key: Identity,
    pub(super) viewer: Option<Identity>,
    /// A system service's word for the viewing key it listens with.
    pub(super) vouch: Option<pace_protocol::control::HostVouch>,
    pub(super) name: String,
    /// What the person typed, when it says more than `name`.
    pub(super) label: Option<String>,
    pub(super) host_at: Option<String>,
    pub(super) paths: Paths,
}

/// Where this computer's host is found by default: its tailnet name (or
/// its host name), at the host's default port.
pub async fn own_host_address() -> String {
    let name = match pace_network::tailscale::here() {
        Some(api) => match api.status().await {
            Ok(status) if status.running => Some(status.me.name),
            _ => None,
        },
        None => None,
    };
    let name = name
        .map(|n| n.split('.').next().unwrap_or(&n).to_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(hostname);
    with_port(&name)
}

/// What signing this device's own host key into its fleet is, as the
/// person is told it before the root key signs.
pub const SHARING_THIS: &str = "add this computer to your fleet";

/// What adding a device is, as the person is told it before the root
/// key signs: by its name where the name is known before it joins.
pub fn adding(name: Option<&str>) -> String {
    match name {
        Some(name) => format!("add {name} to your fleet"),
        None => "add a device to your fleet".to_owned(),
    }
}

/// Makes this device, an admin device of its fleet, a computer the fleet
/// can open: it signs its own host key in, at `address`, beside its viewing
/// key, as Share This Computer does in the app. `None` when there is
/// nothing to do: it is in no fleet, holds no root key, is a computer of the
/// fleet already, or has a system service that holds the key.
pub fn share_this_device(paths: &Paths, address: &str) -> anyhow::Result<Option<Fleet>> {
    if paths.system_service().is_some() || !paths.holds_root_key() {
        return Ok(None);
    }
    let Some(fleet) = paths.fleet.load()? else {
        return Ok(None);
    };
    let viewer = paths.viewer()?.fingerprint();
    let Some(member) = fleet.roster.member_with(&viewer) else {
        return Ok(None);
    };
    if member.host.is_some() {
        return Ok(None);
    }
    let name = member.name.clone();
    let key = paths.host_key_for_change()?;
    let address = with_port(address);
    let signed = resign(paths, SHARING_THIS, |roster| {
        roster.enroll(&name, Role::Host, key, Some(address), now_secs())?;
        Ok(())
    })?;
    Ok(Some(signed))
}

/// Starts waiting to join a fleet as `name` (by default this machine's).
/// With `share`, where this computer's host is found (`desk:47600`,
/// [`own_host_address`]): it then joins as a computer the fleet can open,
/// and views with the same pairing. Without it, as a device that opens the
/// fleet's computers, which the admin device adding it makes an admin
/// device too, by default.
///
/// A device already in a fleet waits only to start sharing its screen:
/// the admin device signs its host key in beside its viewing key.
pub async fn wait_to_join(
    paths: &Paths,
    name: Option<String>,
    share: Option<String>,
    listen: Option<SocketAddr>,
) -> anyhow::Result<Waiting> {
    let viewer = paths.viewer()?;
    // A system service listens with nothing of this account's: the pairing
    // runs on the viewing key, with the service's word for it.
    let vouch = match (&share, paths.system_service()) {
        (Some(_), Some(_)) => {
            let (paths, viewer) = (paths.clone(), viewer.fingerprint());
            Some(tokio::task::spawn_blocking(move || paths.service_vouch(&viewer)).await??)
        }
        _ => None,
    };
    let host = match (&share, &vouch) {
        (Some(_), None) => Some(Identity::load_or_create_for(
            &paths.host_key,
            pace_network::KeyUse::Host,
        )?),
        _ => None,
    };
    let host_key = match &vouch {
        Some(vouch) => pace_network::rekey::vouched_key(vouch),
        None => host.as_ref().map(Identity::fingerprint),
    };
    let mut keys = vec![viewer.fingerprint()];
    keys.extend(host_key);
    if let Some(fleet) = paths.fleet.load()? {
        if let pace_network::fleet::Standing::Removed(_) = fleet.standing(&keys) {
            bail!(
                "this device was removed from fleet {} and still holds its files. Set them aside \
                 with `pace leave` (Leave the Fleet in the app), then join again",
                fleet.id()
            );
        }
        let Some(host_key) = host_key else {
            bail!(
                "this device is in fleet {} already. To join another, leave this one first \
                 (`pace leave`)",
                fleet.id()
            );
        };
        anyhow::ensure!(
            !(fleet.roster.trusts_host(&host_key)
                && fleet.roster.admits_viewer(&viewer.fingerprint())),
            "this computer is in fleet {} already, and shares its screen there",
            fleet.id()
        );
        anyhow::ensure!(
            !paths.holds_root_key(),
            "this device is an admin device: it signs its own screen in and needs no code. \
             Run `pace share on`, or Share This Computer in the app"
        );
    }
    let (name, label) = match name {
        Some(typed) => crate::named(Some(typed))?,
        // A device in the fleet keeps its name.
        None => match paths.fleet.load()?.and_then(|f| {
            f.roster
                .member_with(&viewer.fingerprint())
                .map(|m| (m.name.clone(), m.label.clone()))
        }) {
            Some(named) => named,
            None => (member_name(None)?, None),
        },
    };
    anyhow::ensure!(
        valid_name(&name),
        "{name:?} can't name a device: use up to 32 letters, digits, '.', '-' or '_'"
    );
    let (key, key_path, viewer) = match host {
        Some(host) => (host, paths.host_key.clone(), Some(viewer)),
        None => (viewer, paths.viewer_key.clone(), None),
    };
    let listening = listen_on(
        paths,
        &key,
        &key_path,
        listen,
        "wait to join a fleet on this device's tailnet address",
    )
    .await?;
    let code = pace_network::join::JoinCode::new(listening.listener.local_addr())?;
    Ok(Waiting {
        listening,
        code,
        key,
        viewer,
        vouch,
        name,
        label,
        host_at: share,
        paths: paths.clone(),
    })
}

/// A machine that joined a fleet with its code.
#[derive(Debug)]
pub struct Joined {
    /// The fleet it is in now.
    pub fleet: Fleet,
    /// Its name in the fleet, which the admin device may have chosen.
    pub name: String,
    /// The name it asked for.
    pub asked: String,
    /// It shares its screen in the fleet.
    pub shares: bool,
    /// It can open the fleet's computers.
    pub views: bool,
    /// It holds the root key now: an admin device.
    pub admin: bool,
    /// The roster makes it an admin device and it was handed the root key,
    /// which it could not keep: why. Make Admin (`pace admin add`) on an
    /// admin device offers it again.
    pub key_not_kept: Option<String>,
}

/// What a device waiting with its join code hears meanwhile
/// ([`Waiting::wait`]'s `heard`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitNews {
    /// A caller's code checked out and the fleet's list came: the device
    /// is joining, and what is left is its own yes to keeping the fleet
    /// key, where its system asks.
    CodeAccepted,
    /// The device couldn't keep the fleet key it was handed (its person
    /// declined the system's prompt), and why: nothing was joined, and it
    /// keeps waiting with the same code.
    KeyNotKept(String),
    /// Someone typed a wrong code; this many tries are left.
    WrongCode {
        /// Tries left before the code stops working.
        left: u32,
    },
    /// A caller couldn't be heard, in words for a log.
    Note(String),
}

impl std::fmt::Display for WaitNews {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CodeAccepted => write!(f, "the code was accepted"),
            Self::KeyNotKept(why) => write!(
                f,
                "{}: {}",
                pace_network::join::KEY_NOT_KEPT,
                pace_protocol::text::shown(why)
            ),
            Self::WrongCode { left } => write!(
                f,
                "a wrong code; {left} more {}",
                if *left == 1 { "try" } else { "tries" }
            ),
            Self::Note(note) => write!(f, "{}", pace_protocol::text::shown(note)),
        }
    }
}

/// Callers a machine waiting to join hears at the same time, each from
/// another address: one that stalls holds its own place and nobody else's.
const JOIN_CALLERS: usize = 8;

/// Longest one caller's pairing may take.
const JOIN_EXCHANGE: Duration = Duration::from_secs(15);

impl Waiting {
    /// The code to show.
    pub fn code(&self) -> &pace_network::join::JoinCode {
        &self.code
    }

    /// The name it asks for.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Waits for an admin device to type the code, until `stop` ends.
    /// `heard` hears each caller turned away, and each wrong code, in
    /// words. Ends with the fleet joined, `None` when stopped, or an error
    /// after [`pace_network::pairing::ATTEMPTS`] wrong codes: a new wait has
    /// a new code.
    pub async fn wait(
        self,
        stop: impl std::future::Future<Output = ()>,
        mut heard: impl FnMut(WaitNews),
    ) -> anyhow::Result<Option<Joined>> {
        use pace_network::join::{Heard, Offer};
        let Self {
            listening,
            code,
            key,
            viewer,
            vouch,
            name,
            label,
            host_at,
            paths,
        } = self;
        let own = key.fingerprint();
        // The key its host shows: a system service's, or the one it
        // listens with.
        let host_key = vouch
            .as_ref()
            .and_then(pace_network::rekey::vouched_key)
            .unwrap_or(own);
        let attempts = Arc::new(std::sync::Mutex::new(pace_network::pairing::Attempts::new()));
        let shared = Arc::new((
            viewer,
            (name.clone(), label),
            host_at.clone(),
            code,
            paths.fleet.clone(),
            vouch,
        ));
        let mut callers = tokio::task::JoinSet::new();
        let mut hearing: std::collections::HashSet<std::net::IpAddr> = Default::default();
        // A caller's code checked out and a phone's store is about to ask
        // the person to keep the fleet key: said here, where `heard` is.
        let (accepted_tx, mut accepted_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        // Callers whose fleet key a phone's store is keeping now: a stop
        // meanwhile (the app covered by the system's own prompt) waits for
        // them, so a key kept joins its fleet.
        let keeping = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut stopping = false;
        tokio::pin!(stop);
        loop {
            let session = tokio::select! {
                incoming = listening.listener.accept() => match incoming {
                    Some(Ok(session)) => session,
                    Some(Err(e)) => {
                        tracing::debug!("a handshake failed: {e}");
                        continue;
                    }
                    None => bail!("stopped listening"),
                },
                Some(()) = accepted_rx.recv() => {
                    heard(WaitNews::CodeAccepted);
                    continue;
                }
                Some(ended) = callers.join_next() => {
                    let (from, ended, kept_apart): (
                        std::net::IpAddr,
                        Result<Heard, WaitNews>,
                        bool,
                    ) = match ended {
                        Ok(ended) => ended,
                        Err(e) => {
                            hearing.clear();
                            heard(WaitNews::Note(format!("a caller couldn't be heard: {e}")));
                            continue;
                        }
                    };
                    hearing.remove(&from);
                    match ended {
                        Ok(Heard::Joined(fleet, root)) => {
                            listening.listener.close();
                            // A phone kept the key before it joined (and
                            // only noting it is left); anything else keeps
                            // it now. Said before, which may ask the person:
                            // the code itself is done.
                            if root.is_some() && !kept_apart {
                                heard(WaitNews::CodeAccepted);
                            }
                            // In the fleet now, whatever comes of the key on
                            // a computer: one that could not keep it is
                            // named an admin device holding none, which is
                            // said.
                            let key_not_kept = root.as_ref().and_then(|root| {
                                let kept = if kept_apart {
                                    paths
                                        .fleet
                                        .note_kept_root(&root.public())
                                        .map_err(anyhow::Error::from)
                                } else {
                                    paths.save_root_key(root)
                                };
                                paths.done_with_root_key();
                                kept.err().map(|e| format!("{e:#}"))
                            });
                            let viewing = shared.0.as_ref().map_or(own, Identity::fingerprint);
                            let given = fleet
                                .roster
                                .member_holding(&viewing)
                                .or_else(|| fleet.roster.member_holding(&own))
                                .map_or_else(|| name.clone(), |m| m.name.clone());
                            return Ok(Some(Joined {
                                name: given,
                                asked: name,
                                shares: host_at.is_some() && fleet.roster.trusts_host(&host_key),
                                views: fleet.roster.admits_viewer(&viewing),
                                admin: root.is_some() && key_not_kept.is_none(),
                                key_not_kept,
                                fleet: *fleet,
                            }));
                        }
                        Ok(Heard::WrongCode(0)) => {
                            listening.listener.close();
                            bail!(
                                "too many wrong codes (the last from {from}). Start again for a \
                                 new code"
                            );
                        }
                        Ok(Heard::WrongCode(left)) => heard(WaitNews::WrongCode { left }),
                        Ok(Heard::NotJoining) => {}
                        Err(news) => heard(news),
                    }
                    if stopping && keeping.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                        listening.listener.close();
                        return Ok(None);
                    }
                    continue;
                }
                () = &mut stop, if !stopping => {
                    if keeping.load(std::sync::atomic::Ordering::SeqCst) > 0 {
                        stopping = true;
                        continue;
                    }
                    listening.listener.close();
                    return Ok(None);
                }
            };
            let from = session.conn.remote_address().ip();
            if hearing.contains(&from) || callers.len() >= JOIN_CALLERS {
                session.conn.close(
                    5u32.into(),
                    b"this device is hearing another caller from this address: try again in a \
                      moment",
                );
                continue;
            }
            hearing.insert(from);
            let (tailnet, way) = (listening.tailnet.clone(), listening.way);
            let (attempts, shared) = (attempts.clone(), shared.clone());
            let root_store = paths.root_store.clone();
            let accepted = accepted_tx.clone();
            let keeping = keeping.clone();
            callers.spawn(async move {
                if let Err(why) = admit_caller(&session.conn, &tailnet, way).await {
                    return (from, Err(WaitNews::Note(why)), false);
                }
                let (viewer, (name, label), host_at, code, fleet, vouch) = &*shared;
                let offer = Offer {
                    name: name.clone(),
                    label: label.clone(),
                    host_at: host_at.clone(),
                    viewer: viewer.as_ref(),
                    vouch: vouch.clone(),
                };
                // A phone keeps the fleet key in its store before its fleet's
                // files are written and the admin device is told it joined:
                // one whose person declines (or whose app is closed while
                // the system asks) joins nothing, here or there.
                let saving = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let saved = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let save = {
                    let (store, saving, saved, keeping) = (
                        root_store.clone(),
                        saving.clone(),
                        saved.clone(),
                        keeping.clone(),
                    );
                    move |key: &pace_network::fleet::RootKey| {
                        let pkcs8 = pace_network::keystore::SecretBytes::new(key.pkcs8().to_vec());
                        async move {
                            let Some(store) = store else { return Ok(()) };
                            saving.store(true, std::sync::atomic::Ordering::SeqCst);
                            keeping.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            let _ = accepted.send(());
                            let kept =
                                tokio::task::spawn_blocking(move || store.0.save(pkcs8.as_slice()))
                                    .await;
                            saving.store(false, std::sync::atomic::Ordering::SeqCst);
                            keeping.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                            match kept {
                                Ok(Ok(())) => {
                                    saved.store(true, std::sync::atomic::Ordering::SeqCst);
                                    Ok(())
                                }
                                Ok(Err(e)) => Err(format!("{e:#}")),
                                Err(e) => Err(format!("{e}")),
                            }
                        }
                    }
                };
                let exchange = pace_network::join::wait_saving(
                    &session.conn,
                    fleet,
                    own,
                    session.peer,
                    &offer,
                    code,
                    &attempts,
                    save,
                );
                let waited = within_unless(JOIN_EXCHANGE, &saving, exchange).await;
                let kept_apart = saved.load(std::sync::atomic::Ordering::SeqCst);
                // Kept, and then the join failed after all: a key for no
                // fleet only waits to be stolen.
                if kept_apart
                    && !matches!(waited, Some(Ok(Heard::Joined(..))))
                    && let Some(store) = &root_store
                {
                    store.0.delete();
                }
                let ended = match waited {
                    Some(Ok(heard)) => {
                        if let Heard::Joined(..) = heard {
                            // Let the device that added it read the end.
                            let _ =
                                tokio::time::timeout(Duration::from_secs(2), session.conn.closed())
                                    .await;
                        }
                        Ok(heard)
                    }
                    Some(Err(pace_network::NetError::JoinRefused(
                        pace_protocol::control::JoinRefusal::KeyNotKept,
                        why,
                    ))) => Err(WaitNews::KeyNotKept(why)),
                    Some(Err(e)) => Err(WaitNews::Note(format!("{from}: {e}"))),
                    None => {
                        session.conn.close(
                            5u32.into(),
                            b"this device waited for the code and gave up: try again",
                        );
                        Err(WaitNews::Note(format!("{from}: took too long")))
                    }
                };
                (from, ended, kept_apart)
            });
        }
    }
}

/// `exchange`, given `limit`, and longer while `asking` (the system's
/// prompt to keep the fleet key is up: the person's time, not the
/// caller's). `None` when it took too long.
async fn within_unless<T>(
    limit: Duration,
    asking: &std::sync::atomic::AtomicBool,
    exchange: impl std::future::Future<Output = T>,
) -> Option<T> {
    tokio::pin!(exchange);
    let mut until = tokio::time::Instant::now() + limit;
    loop {
        tokio::select! {
            out = &mut exchange => return Some(out),
            () = tokio::time::sleep_until(until) => {
                if !asking.load(std::sync::atomic::Ordering::SeqCst) {
                    return None;
                }
                until = tokio::time::Instant::now() + Duration::from_millis(250);
            }
        }
    }
}

/// Why adding a machine failed, for a caller that wants to say it its own
/// way.
#[derive(Debug, thiserror::Error)]
pub enum AddError {
    #[error(
        "Couldn't reach the device at {0}: is it still showing that code? A code works only while \
         its device waits"
    )]
    /// Nothing answered at the address: the device is not waiting with a
    /// code there.
    Unreachable(SocketAddr, #[source] pace_network::NetError),
    #[error(
        "Tailscale says the device at {0} isn't one of your own devices. Only your own devices \
         can join your fleet"
    )]
    /// Tailscale says the device at the address is not one of the owner's
    /// own.
    NotYours(SocketAddr),
    /// Tailscale could not be asked whose the device at the address is.
    #[error("Couldn't check the device at {0} with Tailscale: {1}")]
    NoTailscale(SocketAddr, pace_network::tailscale::TailscaleError),
    /// The device answered, and the pairing did not complete: a wrong code,
    /// or a connection that broke.
    #[error("Couldn't add it: {0}")]
    Pairing(pace_network::NetError),
    /// The join code this device showed was spent: three wrong codes were
    /// tried against it.
    #[error(
        "three wrong codes were typed for this join code, so it stopped working: make a new one"
    )]
    CodeSpent,
}

/// Adds the machine waiting with `code`, as `choices` say. Does not pass
/// the new roster to the other hosts: call [`sync_hosts`] with the new
/// host's key as `skip` for that.
///
/// A member already called the same name keeps its keys: adding is refused
/// ([`pace_network::NetError::NameTaken`], inside [`AddError::Pairing`])
/// unless `choices.replace`, which takes that member's keys and refuses its
/// old ones from now on. The machine keeps waiting with the same code.
pub async fn add(
    paths: &Paths,
    code: &pace_network::join::JoinCode,
    choices: &pace_network::join::Choices,
) -> anyhow::Result<pace_network::join::Added> {
    paths.fleet()?;
    if let Some(name) = &choices.name {
        anyhow::ensure!(valid_name(name), "{name:?} can't name a device");
    }
    let addr = code.addr();
    anyhow::ensure!(
        is_private(addr),
        "this code points at {}, which is neither a tailnet address nor one of a local \
         network: check it against the one shown",
        addr.ip()
    );
    // Said in the roster the new machine gets: where to ask this device
    // for the next one, while the fleet has no computer to ask.
    let mut choices = choices.clone();
    if choices.door.is_none() {
        choices.door = own_door_address().await;
    }
    let choices = &choices;
    let impact = if !choices.no_admin || choices.replace {
        pace_network::keystore::KeyImpact::Sensitive
    } else {
        pace_network::keystore::KeyImpact::Routine
    };
    let root = paths.root_key_with_impact(&adding(choices.name.as_deref()), impact)?;
    let viewer = paths.viewer()?;
    let connected = tokio::time::timeout(
        Duration::from_secs(10),
        pace_network::connect(addr, &viewer, pace_network::ServerTrust::FirstUse),
    )
    .await
    .unwrap_or(Err(pace_network::NetError::Unreachable(addr)));
    let session = match connected {
        Ok(session) => session,
        Err(e) => {
            paths.done_with_root_key();
            return Err(AddError::Unreachable(addr, e).into());
        }
    };
    // The machine must be one of your own devices, as Tailscale sees it,
    // where it can be asked: a machine reached over the tailnet, from a
    // device that has a Tailscale to ask. A phone using the Tailscale app
    // cannot ask, and a machine on the local network is not Tailscale's to
    // vouch for: there the code is the whole check (docs/security.md).
    let can_ask = paths.tailscale || pace_network::tailnet::built_in().is_some();
    let asked = if can_ask && pace_network::reach::is_tailnet(addr.ip()) {
        pace_network::tailscale::is_own_device(addr).await
    } else {
        Ok(true)
    };
    let refused = match asked {
        Ok(true) => None,
        Ok(false) => Some(AddError::NotYours(addr)),
        Err(e) => Some(AddError::NoTailscale(addr, e)),
    };
    if let Some(refused) = refused {
        paths.done_with_root_key();
        session.conn.close(0u32.into(), b"not yours");
        return Err(refused.into());
    }
    let tailnet = (can_ask && pace_network::reach::is_tailnet(addr.ip())).then_some(addr.ip());
    let added = pace_network::join::add(
        &session.conn,
        &paths.fleet,
        &root,
        viewer.fingerprint(),
        session.peer,
        code,
        choices,
        tailnet,
        now_secs(),
    )
    .await
    // A machine that closes the connection with a reason is telling the
    // person something: that is shown, not "the connection was lost".
    .map_err(|e| match e {
        pace_network::NetError::Lost(e) => pace_network::explain(e, viewer.fingerprint()),
        e => e,
    });
    paths.done_with_root_key();
    session.conn.close(0u32.into(), b"done");
    Ok(added.map_err(AddError::Pairing)?)
}

/// How long an admin device's pairing QR code remains valid (5 minutes).
pub const PAIR_INVITE_TTL: Duration = Duration::from_secs(300);

/// How long a device's own join code works by default (`pace join`, Join a
/// Fleet in the apps): long enough to walk to the admin device, short
/// enough that a code nobody watches doesn't stay open.
pub const JOIN_CODE_LIFETIME: Duration = Duration::from_secs(15 * 60);

/// An admin device waiting with a single-use pairing QR code (`host_invite`).
pub struct HostingInvite {
    listening: Listening,
    code: pace_network::join::JoinCode,
    viewer: Identity,
    paths: Paths,
    expires: std::time::Instant,
}

impl HostingInvite {
    /// Human-readable pairing code (fallback to type if the camera isn't used).
    pub fn code(&self) -> String {
        self.code.to_string()
    }

    /// Full `paceremote://pair/…` URI for the QR code.
    pub fn uri(&self) -> String {
        self.code.invite_uri()
    }

    /// When this invite expires.
    pub fn expires(&self) -> std::time::Instant {
        self.expires
    }

    /// Listens for a joining device to scan the QR code, verifies its SPAKE2
    /// proof, asks `on_pending` for explicit approval (`Some(Choices)` to
    /// approve or `None` to decline), signs and sends the roster, and returns
    /// the added member. Returns `Ok(None)` if `stop` fires or the invite
    /// expires. When the user approves but root-key authentication fails or
    /// is canceled, `on_auth_error` receives the message and the QR code
    /// stays active for another scan.
    pub async fn wait(
        self,
        stop: impl std::future::Future<Output = ()>,
        on_pending: impl Fn(
            pace_network::join::PendingJoin,
            tokio::sync::oneshot::Sender<Option<pace_network::join::Choices>>,
        ) + Send
        + Sync
        + 'static,
        on_auth_error: impl Fn(String) + Send + Sync + 'static,
    ) -> anyhow::Result<Option<pace_network::join::Added>> {
        use pace_network::join::InviteHeard;

        struct RootDone<'a>(&'a Paths);
        impl Drop for RootDone<'_> {
            fn drop(&mut self) {
                self.0.done_with_root_key();
            }
        }

        let Self {
            listening,
            code,
            viewer,
            paths,
            expires,
        } = self;
        let _root_done = RootDone(&paths);
        let own = viewer.fingerprint();
        let attempts = Arc::new(std::sync::Mutex::new(pace_network::pairing::Attempts::new()));
        let on_pending = Arc::new(on_pending);
        let door = own_door_address().await;
        let deadline = tokio::time::Instant::from_std(expires);
        tokio::pin!(stop);

        loop {
            let session = tokio::select! {
                incoming = listening.listener.accept() => match incoming {
                    Some(Ok(session)) => session,
                    Some(Err(e)) => {
                        tracing::debug!("pairing invite handshake failed: {e}");
                        continue;
                    }
                    None => bail!("stopped listening"),
                },
                () = tokio::time::sleep_until(deadline) => {
                    listening.listener.close();
                    return Ok(None);
                }
                () = &mut stop => {
                    listening.listener.close();
                    return Ok(None);
                }
            };
            let tailnet = match admit_caller(&session.conn, &listening.tailnet, listening.way).await
            {
                Ok(ip) => ip,
                Err(_) => continue,
            };
            let on_pending_call = on_pending.clone();
            let paths_call = paths.clone();
            let door_call = door;
            let auth_error: Arc<std::sync::Mutex<Option<String>>> =
                Arc::new(std::sync::Mutex::new(None));
            let auth_error_call = auth_error.clone();
            let approved_once = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let approved_once_call = approved_once.clone();
            let result = tokio::select! {
                res = pace_network::join::accept_invite(
                    &session.conn,
                    &paths.fleet,
                    own,
                    session.peer,
                    &code,
                    &attempts,
                    tailnet,
                    now_secs(),
                    move |pending| async move {
                        let (tx, rx) = tokio::sync::oneshot::channel();
                        let asked_name = pending.name.clone();
                        on_pending_call(pending, tx);
                        let Some(mut choices) = rx.await.ok().flatten() else {
                            return pace_network::join::InviteDecision::Decline;
                        };
                        approved_once_call.store(true, std::sync::atomic::Ordering::Relaxed);
                        if choices.door.is_none() {
                            choices.door = door_call;
                        }
                        let reason = adding(choices.name.as_deref().or(Some(&asked_name)));
                        let impact = if !choices.no_admin || choices.replace {
                            pace_network::keystore::KeyImpact::Sensitive
                        } else {
                            pace_network::keystore::KeyImpact::Routine
                        };
                        let fetched = tokio::task::spawn_blocking(move || {
                            paths_call.root_key_with_impact(&reason, impact)
                        })
                        .await;
                        match fetched {
                            Ok(Ok(root)) => pace_network::join::InviteDecision::Approve(
                                Box::new(root),
                                choices,
                            ),
                            Ok(Err(e)) => {
                                *auth_error_call.lock().unwrap_or_else(|p| p.into_inner()) =
                                    Some(format!("{e:#}"));
                                pace_network::join::InviteDecision::AuthFailed
                            }
                            Err(e) => {
                                *auth_error_call.lock().unwrap_or_else(|p| p.into_inner()) =
                                    Some(format!("couldn't unlock the fleet key: {e}"));
                                pace_network::join::InviteDecision::AuthFailed
                            }
                        }
                    },
                ) => res,
                () = tokio::time::sleep_until(deadline) => {
                    session.conn.close(5u32.into(), b"the pairing QR code expired");
                    listening.listener.close();
                    return Ok(None);
                }
                () = &mut stop => {
                    session.conn.close(5u32.into(), b"pairing canceled on admin device");
                    listening.listener.close();
                    return Ok(None);
                }
            };
            paths.done_with_root_key();
            match result {
                Ok(InviteHeard::Added(added)) => {
                    let _ =
                        tokio::time::timeout(Duration::from_secs(2), session.conn.closed()).await;
                    listening.listener.close();
                    return Ok(Some(*added));
                }
                Ok(InviteHeard::Declined) => {
                    session.conn.close(0u32.into(), b"declined");
                    if let Some(err) = auth_error.lock().unwrap_or_else(|p| p.into_inner()).take() {
                        on_auth_error(err);
                    }
                }
                Ok(InviteHeard::WrongCode(0)) => {
                    listening.listener.close();
                    return Err(AddError::CodeSpent.into());
                }
                Ok(InviteHeard::WrongCode(_)) | Ok(InviteHeard::NotInvite) => {
                    session.conn.close(0u32.into(), b"done");
                }
                Err(e) if !approved_once.load(std::sync::atomic::Ordering::Relaxed) => {
                    tracing::debug!("pre-approval pairing invite probe failed: {e}");
                    session.conn.close(0u32.into(), b"error");
                }
                Err(e) => {
                    session.conn.close(0u32.into(), b"error");
                    return Err(AddError::Pairing(e).into());
                }
            }
        }
    }
}

/// Starts a single-use, 5-minute admin device pairing invite so a phone or tablet
/// can scan this device's QR code to join the fleet.
pub async fn host_invite(
    paths: &Paths,
    listen: Option<SocketAddr>,
) -> anyhow::Result<HostingInvite> {
    paths.fleet()?;
    anyhow::ensure!(
        paths.holds_root_key(),
        "only an admin device can invite another device to the fleet"
    );
    let viewer = paths.viewer()?;
    let listening = listen_on(
        paths,
        &viewer,
        &paths.viewer_key,
        listen,
        "show a pairing QR code on this device's tailnet address",
    )
    .await?;
    let code = pace_network::join::JoinCode::new(listening.listener.local_addr())?;
    Ok(HostingInvite {
        listening,
        code,
        viewer,
        paths: paths.clone(),
        expires: std::time::Instant::now() + PAIR_INVITE_TTL,
    })
}

/// Joins a fleet by dialing an admin device's pairing invite QR code or short code.
/// `on_waiting` is called with the exact device-key fingerprint presented on
/// this connection once the pairing code is verified and approval is pending.
pub async fn dial_invite(
    paths: &Paths,
    code: &pace_network::join::JoinCode,
    name: Option<String>,
    share: Option<String>,
    mut on_waiting: impl FnMut(pace_network::Fingerprint) + Send,
) -> anyhow::Result<Joined> {
    use pace_network::join::Offer;

    let addr = code.addr();
    anyhow::ensure!(
        is_private(addr),
        "this code points at {}, which is neither a tailnet address nor one of a local \
         network: check it against the one shown",
        addr.ip()
    );
    let viewer = paths.viewer()?;
    let vouch = match (&share, paths.system_service()) {
        (Some(_), Some(_)) => {
            let (paths, viewer_fp) = (paths.clone(), viewer.fingerprint());
            Some(tokio::task::spawn_blocking(move || paths.service_vouch(&viewer_fp)).await??)
        }
        _ => None,
    };
    let host = match (&share, &vouch) {
        (Some(_), None) => Some(Identity::load_or_create_for(
            &paths.host_key,
            pace_network::KeyUse::Host,
        )?),
        _ => None,
    };
    let host_key = match &vouch {
        Some(vouch) => pace_network::rekey::vouched_key(vouch),
        None => host.as_ref().map(Identity::fingerprint),
    };
    let mut keys = vec![viewer.fingerprint()];
    keys.extend(host_key);
    if let Some(fleet) = paths.fleet.load()? {
        if let pace_network::fleet::Standing::Removed(_) = fleet.standing(&keys) {
            bail!(
                "this device was removed from fleet {} and still holds its files. Leave the \
                 fleet first, then join again",
                fleet.id()
            );
        }
        anyhow::ensure!(
            host_key.is_some(),
            "this device is in fleet {} already. Leave it first to join another",
            fleet.id()
        );
    }
    let (name, label) = crate::named(name)?;
    anyhow::ensure!(
        valid_name(&name),
        "{name:?} can't name a device: use up to 32 letters, digits, '.', '-' or '_'"
    );
    let (key, extra_viewer) = match host {
        Some(host) => (host, Some(viewer)),
        None => (viewer, None),
    };
    let own = key.fingerprint();
    let viewing = extra_viewer.as_ref().map_or(own, Identity::fingerprint);

    let connected = tokio::time::timeout(
        Duration::from_secs(10),
        pace_network::connect(addr, &key, pace_network::ServerTrust::FirstUse),
    )
    .await
    .unwrap_or(Err(pace_network::NetError::Unreachable(addr)));
    let session = connected.map_err(|e| AddError::Unreachable(addr, e))?;

    let can_ask = paths.tailscale || pace_network::tailnet::built_in().is_some();
    let asked = if can_ask && pace_network::reach::is_tailnet(addr.ip()) {
        pace_network::tailscale::is_own_device(addr).await
    } else {
        Ok(true)
    };
    match asked {
        Ok(true) => {}
        Ok(false) => {
            session.conn.close(0u32.into(), b"not yours");
            return Err(AddError::NotYours(addr).into());
        }
        Err(e) => {
            session.conn.close(0u32.into(), b"no tailscale");
            return Err(AddError::NoTailscale(addr, e).into());
        }
    }

    let offer = Offer {
        name: name.clone(),
        label: label.clone(),
        host_at: share.clone(),
        viewer: extra_viewer.as_ref(),
        vouch,
    };
    // Save any external-store (iOS Keychain / Android Keystore) root key
    // BEFORE `dir.create` and `FleetDone`, so an aborted or failed save never
    // leaves an orphaned fleet roster on disk without its key.
    let external_saved = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let saved_flag = external_saved.clone();
    let root_store = paths.root_store.clone();
    let joined = pace_network::join::join_via_invite_saving(
        &session.conn,
        &paths.fleet,
        own,
        session.peer,
        &offer,
        code,
        || on_waiting(own),
        move |key| {
            let pkcs8 = pace_network::keystore::SecretBytes::new(key.pkcs8().to_vec());
            async move {
                if let Some(store) = root_store {
                    let saved = tokio::task::spawn_blocking(move || store.0.save(pkcs8.as_slice()))
                        .await
                        .map_err(|e| format!("couldn't save the fleet key: {e}"))?;
                    saved.map_err(|e| format!("{e:#}"))?;
                    saved_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                Ok(())
            }
        },
    )
    .await;
    let (fleet, root) = match joined {
        Ok(pair) => pair,
        Err(e) => {
            if external_saved.load(std::sync::atomic::Ordering::SeqCst)
                && let Some(store) = &paths.root_store
            {
                store.0.delete();
            }
            session.conn.close(0u32.into(), b"error");
            let e = match e {
                pace_network::NetError::Lost(e) => pace_network::explain(e, own),
                e => e,
            };
            return Err(AddError::Pairing(e).into());
        }
    };
    session.conn.close(0u32.into(), b"done");

    let key_not_kept = root.as_ref().and_then(|root| {
        let kept = if external_saved.load(std::sync::atomic::Ordering::SeqCst) {
            paths
                .fleet
                .note_kept_root(&fleet.root)
                .map_err(anyhow::Error::from)
        } else {
            paths.save_root_key(root)
        };
        paths.done_with_root_key();
        kept.err().map(|e| format!("{e:#}"))
    });
    let given = fleet
        .roster
        .member_holding(&viewing)
        .or_else(|| fleet.roster.member_holding(&own))
        .map_or_else(|| name.clone(), |m| m.name.clone());
    let resolved_host = host_key.unwrap_or(own);
    Ok(Joined {
        name: given,
        asked: name,
        shares: share.is_some() && fleet.roster.trusts_host(&resolved_host),
        views: fleet.roster.admits_viewer(&viewing),
        admin: root.is_some() && key_not_kept.is_none(),
        key_not_kept,
        fleet: *fleet,
    })
}
