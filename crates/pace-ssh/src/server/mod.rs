//! The host's SSH server: shells, commands and SFTP for the devices in its
//! fleet, wherever the host's screen is served: on its tailnet address, and
//! on the local network or a port opened to the internet where its owner
//! turned those on (`pace_network::reach`).
//!
//! Its host key is the host's device key, and a client is admitted when the
//! key it proves is a viewing device in the current roster: no
//! `authorized_keys`, no passwords. A caller on the tailnet is also checked
//! with Tailscale, as the stream's are. Sessions run as the user
//! `pace-host` runs as.

use crate::{
    gate::{Caller, Recorder},
    key::{self, Refusal},
};
use anyhow::Context;
use pace_network::lock::Locked;
use pace_network::{
    Fingerprint, Identity,
    fleet::FleetDir,
    reach::{Asks, Way},
    tailscale::{self, Admission, LocalApi, TailnetNode},
};
use russh::{
    Channel, ChannelId, Disconnect,
    keys::ssh_key::public::{EcdsaPublicKey, KeyData},
    server::{Auth, Msg, PublicKeyOffer, Session, VerifiedPublicKey},
};
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::net::{TcpListener, TcpStream};

mod places;
mod process;

use places::{
    DEVICE_LOGINS, LoginSlot, Logins, Place, Pool, UNPROVEN, UNPROVEN_PER_SOURCE, Unproven,
};
pub(crate) use process::{ProcessContext, Pty};
use process::{accepted_env, caller_of, run_channel};
pub(crate) use process::{pty_size, start_dir, too_big};

/// The host's SSH switches, for `pace-host run`.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct SshArgs {
    /// Also serve SSH and SFTP to the devices in this host's fleet, on this
    /// machine's tailnet address. Sessions run as the user pace-host runs
    /// as.
    #[arg(long)]
    pub ssh: bool,
    /// TCP port for SSH (47601 unless the host's settings say otherwise).
    #[arg(long, value_name = "PORT")]
    pub ssh_port: Option<u16>,
    /// The loopback address the host itself listens on, when it was
    /// told to (`--listen 127.0.0.2:…`): SSH is served there too, beside
    /// it, instead of on the tailnet address, so a test host on one
    /// machine, or several, can be reached. Set by the program, not a
    /// flag.
    #[arg(skip)]
    pub loopback: Option<IpAddr>,
    /// Also serve SSH on this machine's local network addresses, as the
    /// host does its screen (the host's `local-network` setting). Set by
    /// the program.
    #[arg(skip)]
    pub lan: bool,
    /// Serve SSH on every address of this machine, for a port its owner
    /// opened to the internet (the host's `open-to-internet` setting).
    /// Set by the program.
    #[arg(skip)]
    pub open: bool,
}

/// One place SSH listens.
struct Door {
    way: Way,
    listener: TcpListener,
    /// On the built-in node's tailnet address: the node hands each
    /// connection to `listener`, on loopback, behind a line that names
    /// the caller and carries this token (`pace_network::node`).
    relay: Option<(String, pace_network::node::Opened)>,
}

/// What every connection needs.
struct Shared {
    config: Arc<russh::server::Config>,
    fleet: FleetDir,
    /// This host's own device key, which is also its SSH host key: a
    /// computer the fleet removed serves nothing, so every login is
    /// judged against the roster's standing for this key too, and an
    /// open one ends at the next roster check.
    own: Fingerprint,
    /// This host's name in the fleet, for messages.
    name: String,
    tailnet: Option<(LocalApi, TailnetNode)>,
    home: PathBuf,
    local: SocketAddr,
    /// Turns true when SSH is turned off, to end the open sessions.
    closing: tokio::sync::watch::Receiver<bool>,
    /// Where each login is recorded; `None` records nothing.
    gate: Option<Arc<dyn Recorder>>,
    /// How many SSH logins each key holds open now.
    logins: Logins,
    /// Addresses that keep failing to log in (`pace_network::knocks`), the
    /// count the host's screen port keeps too.
    knocks: Arc<pace_network::knocks::Knocks>,
}

/// The running SSH server. Dropping it stops taking new connections;
/// sessions already open carry on until they end.
pub struct Server {
    /// Where it listens.
    pub addr: SocketAddr,
    accept: tokio::task::JoinHandle<()>,
    closing: tokio::sync::watch::Sender<bool>,
}

impl Server {
    /// Stops taking connections and waits until the port is free again, so
    /// the host can listen on it afresh. Open sessions carry on.
    pub async fn stop(mut self) {
        self.accept.abort();
        let _ = (&mut self.accept).await;
    }

    /// Stops taking connections and ends every open session, telling each
    /// client why: SSH was turned off.
    pub async fn stop_all(self) {
        let _ = self.closing.send(true);
        // Let the sessions send their goodbye.
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.stop().await;
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

/// Starts the SSH server when `args` turn it on. Refuses to start on a
/// host that is not in a fleet. With no tailnet to listen on it also
/// refuses, unless `wait_for_tailnet` says the caller will try again when
/// Tailscale connects: then it starts nothing and says so.
pub async fn start(
    args: &SshArgs,
    identity: &Identity,
    fleet: &FleetDir,
    wait_for_tailnet: bool,
    gate: Option<Arc<dyn Recorder>>,
) -> anyhow::Result<Option<Server>> {
    start_for(args, identity, None, fleet, wait_for_tailnet, gate).await
}

/// Whose shells a server serves when it does not hold that host's device
/// key: the host's key in the roster, and the certificate that host's key
/// signed for the key this server does hold
/// ([`crate::key::sign_host_certificate`]).
pub struct Behalf {
    /// The host's key, as the roster lists it.
    pub host: Fingerprint,
    /// The certificate in SSH's wire encoding.
    pub certificate: Vec<u8>,
}

/// [`start`], for a server that serves a host's shells with a key of its
/// own: the owner's helper of a host that is a system service, which
/// holds the device key apart. `identity` is then this server's key, and
/// `behalf` says which host it stands for and proves it.
pub async fn start_for(
    args: &SshArgs,
    identity: &Identity,
    behalf: Option<Behalf>,
    fleet: &FleetDir,
    wait_for_tailnet: bool,
    gate: Option<Arc<dyn Recorder>>,
) -> anyhow::Result<Option<Server>> {
    if !args.ssh {
        return Ok(None);
    }
    let own = behalf
        .as_ref()
        .map_or_else(|| identity.fingerprint(), |b| b.host);
    let Some(current) = fleet.load()? else {
        anyhow::bail!(
            "SSH is turned on, but this computer isn't in a fleet, so no list says which devices \
             may log in. Join one with `pace join --share` first, or turn SSH off"
        );
    };
    let name = current
        .roster
        .member_with(&own)
        .map_or_else(|| "this computer".to_owned(), |m| m.name.clone());

    // SSH is served the ways the host's screen is (`pace_network::reach`):
    // on the tailnet through the Tailscale app or the built-in node, on
    // the local network, and on a port opened to the internet. Every one
    // of them ends in the same login, by a key the roster lists.
    let port = args.ssh_port.unwrap_or(crate::DEFAULT_PORT);
    let given = args.loopback.filter(IpAddr::is_loopback);
    let mut tailnet = None;
    let mut node = None;
    let mut on_tailnet = None;
    if let Some(chosen) = pace_network::tailnet::choose().await
        && let Ok(status) = chosen.api.status().await
        && status.running
        // A host put on an address of its own (a trial) keeps off the
        // Tailscale app's; the built-in node is its folder's own.
        && (chosen.way == Way::BuiltIn || given.is_none())
    {
        let ip = status
            .me
            .addresses
            .iter()
            .find(|a| a.is_ipv4())
            .or(status.me.addresses.first())
            .copied()
            .context("Tailscale reports no address for this device")?;
        on_tailnet = Some((chosen.way, ip));
        tailnet = Some((chosen.api, status.me));
        node = chosen.node;
    }
    let lan = if args.lan || args.open {
        pace_network::reach::local_networks()
    } else {
        pace_network::reach::LocalNetworks::default()
    };
    let mut places = pace_network::reach::places(given, on_tailnet, &lan, args.open);
    // Every address takes in the one that was named: one port is bound
    // once.
    if args.open {
        places.retain(|(way, _)| *way != Way::Given);
    }
    if places.is_empty() {
        if wait_for_tailnet {
            tracing::warn!(
                "SSH has nowhere to listen: Tailscale is not connected, and neither the local \
                 network nor the open port is turned on. SSH starts when one is"
            );
            return Ok(None);
        }
        anyhow::bail!(
            "SSH has nowhere to listen: Tailscale isn't running here, and neither the local \
             network nor the open port is turned on. Start Tailscale, sign in to the built-in one \
             (`pace tailnet sign-in`), or turn one of the others on (`pace share set \
             local-network on`)"
        );
    }
    let mut doors = Vec::new();
    for (way, ip) in places {
        let at = SocketAddr::new(ip, port);
        let opened = async {
            if way == Way::BuiltIn {
                let node = node
                    .as_ref()
                    .context("the built-in Tailscale isn't running")?;
                let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
                let token = pace_network::node::relay_token();
                let (_, relay) = node.tcp(port, listener.local_addr()?, &token).await?;
                return anyhow::Ok(Door {
                    way,
                    listener,
                    relay: Some((token, relay)),
                });
            }
            let socket = match ip {
                IpAddr::V4(_) => tokio::net::TcpSocket::new_v4()?,
                IpAddr::V6(_) => {
                    let socket = tokio::net::TcpSocket::new_v6()?;
                    // IPv6 alone: the IPv4 side has its own listener.
                    socket2::SockRef::from(&socket).set_only_v6(true)?;
                    socket
                }
            };
            #[cfg(any(target_os = "linux", target_os = "android"))]
            if way == Way::Tailscale
                && let Some(device) = tailscale::interface_for(ip)
            {
                socket.bind_device(Some(device.as_bytes()))?;
            }
            socket.set_reuseaddr(true)?;
            socket.bind(at)?;
            Ok(Door {
                way,
                listener: socket.listen(16)?,
                relay: None,
            })
        };
        match opened.await {
            Ok(door) => {
                tracing::info!("SSH on TCP {at}, over {}", way.words());
                doors.push((at, door));
            }
            // One address of several that is gone (a network that went
            // away) does not stop the rest, nor does IPv6 turned off on
            // this machine.
            Err(e) if way == Way::Lan || (ip.is_ipv6() && ip.is_unspecified()) => {
                tracing::warn!("SSH cannot listen at {at}: {e:#}");
            }
            Err(e) => {
                return Err(e).with_context(|| format!("can't listen for SSH on TCP {at}"));
            }
        }
    }
    let addr = doors
        .first()
        .map(|(at, _)| *at)
        .context("SSH couldn't listen anywhere")?;
    let doors: Vec<Door> = doors.into_iter().map(|(_, door)| door).collect();

    let host_key = crate::host_key(identity).map_err(anyhow::Error::msg)?;
    let certificates = match &behalf {
        Some(behalf) => vec![
            russh::keys::Certificate::from_bytes(&behalf.certificate).map_err(|e| {
                anyhow::anyhow!(
                    "the computer's certificate for this server's key can't be read: \
                    {e}"
                )
            })?,
        ],
        None => Vec::new(),
    };
    let mut config = russh::server::Config::default();
    config.server_id = russh::SshId::Standard("SSH-2.0-PaceRemote".into());
    config.methods = russh::MethodSet::from(&[russh::MethodKind::PublicKey][..]);
    config.keys = vec![host_key];
    config.certificates = certificates;
    config.auth_rejection_time = Duration::from_millis(500);
    config.auth_rejection_time_initial = Some(Duration::ZERO);
    // An idle shell is not a dead connection; keep-alives find those.
    config.inactivity_timeout = None;
    config.keepalive_interval = Some(Duration::from_secs(30));
    config.keepalive_max = 3;
    config.nodelay = true;
    let (closing, closing_rx) = tokio::sync::watch::channel(false);
    let shared = Arc::new(Shared {
        config: Arc::new(config),
        fleet: fleet.clone(),
        own,
        name,
        tailnet,
        home: dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")),
        local: addr,
        closing: closing_rx,
        gate,
        logins: Arc::default(),
        knocks: pace_network::knocks::shared(),
    });
    tracing::info!(
        "SSH on TCP {addr} for the fleet's devices, as {} (host key {}{})",
        whoami(),
        identity.fingerprint(),
        if behalf.is_some() {
            format!(", with a certificate from the computer's device key {own}")
        } else {
            String::new()
        }
    );
    crate::kept::host::serve(fleet, &shared.name, shared.own).await;
    let accept = tokio::spawn(accept_loop(doors, shared));
    Ok(Some(Server {
        addr,
        accept,
        closing,
    }))
}

/// Why a device's login past [`DEVICE_LOGINS`] is refused.
fn device_full(host: &str) -> String {
    format!(
        "this device has {DEVICE_LOGINS} SSH connections open to {host} already, the most one \
         device may: close a terminal or Files tab, or an ssh session, first"
    )
}

fn whoami() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "this user".to_owned())
}

/// How long a connection has to log in. Logins are by key and take no
/// typing, so a caller that has not logged in by then is saying nothing.
/// A login that succeeded is not timed at all: an idle shell is not a
/// dead connection.
pub const LOGIN_WITHIN: Duration = Duration::from_secs(10);

/// How long a caller Tailscale does not vouch for is given to read why.
const REFUSED_WITHIN: Duration = Duration::from_secs(3);

/// How long Tailscale is given to say whose device a caller is.
const WHOIS_WITHIN: Duration = Duration::from_secs(2);

/// How long a login the host ended is given to send its goodbye before
/// its connection is cut, whatever the other end does with it.
const GOODBYE_WITHIN: Duration = Duration::from_millis(750);

/// Connections the built-in node handed over whose first line, naming
/// the caller, has not been read yet: at most this many at once.
const UNNAMED: usize = 64;

async fn accept_loop(doors: Vec<Door>, shared: Arc<Shared>) {
    let unproven: Arc<Mutex<Unproven>> = Arc::default();
    let unnamed = Arc::new(tokio::sync::Semaphore::new(UNNAMED));
    // Said once a minute at most, however many are turned away.
    let mut said = None::<std::time::Instant>;
    loop {
        // Whichever door has a caller. One task waits at all of them, so
        // stopping it frees every port at once.
        let (door, accepted) = std::future::poll_fn(|cx| {
            for door in &doors {
                if let std::task::Poll::Ready(accepted) = door.listener.poll_accept(cx) {
                    return std::task::Poll::Ready((door, accepted));
                }
            }
            std::task::Poll::Pending
        })
        .await;
        let way = door.way;
        match accepted {
            // From the built-in node: who is calling is on the first
            // line, believed only with the token this server gave the
            // node. Read off this loop, and then counted like any other.
            Ok((mut stream, _)) if door.relay.is_some() => {
                let Ok(room) = unnamed.clone().try_acquire_owned() else {
                    continue;
                };
                let token = door
                    .relay
                    .as_ref()
                    .map(|(t, _)| t.clone())
                    .unwrap_or_default();
                let (shared, unproven) = (shared.clone(), unproven.clone());
                tokio::spawn(async move {
                    let Some(peer) = pace_network::node::relayed_caller(&mut stream, &token).await
                    else {
                        tracing::debug!("SSH: closed a relayed connection that named no caller");
                        return;
                    };
                    drop(room);
                    if turned_away(&shared, peer.ip()) {
                        return;
                    }
                    let Some(place) = Place::hold(&unproven, Pool::Tailnet, peer.ip()) else {
                        return;
                    };
                    connection(stream, peer, shared, place, way).await;
                });
            }
            Ok((stream, peer)) => {
                if turned_away(&shared, peer.ip()) {
                    tracing::debug!("SSH: closed a connection from {peer}, barred for now");
                    drop(stream);
                    continue;
                }
                let pool = Pool::of(way, peer.ip(), stream.local_addr().ok().map(|a| a.ip()));
                let Some(place) = Place::hold(&unproven, pool, peer.ip()) else {
                    // Closed here, with nothing of it read.
                    drop(stream);
                    if said.is_none_or(|at| at.elapsed() >= Duration::from_secs(60)) {
                        said = Some(std::time::Instant::now());
                        tracing::warn!(
                            "SSH: closed a connection from {peer} unread: as many are waiting \
                             to log in as there may be ({UNPROVEN_PER_SOURCE} from one address, \
                             {UNPROVEN} in all from {})",
                            match pool {
                                Pool::Tailnet => "the tailnet",
                                Pool::Nearby => "the local network",
                                Pool::Internet => "the internet",
                            }
                        );
                    }
                    continue;
                };
                tokio::spawn(connection(stream, peer, shared.clone(), place, way));
            }
            Err(e) => {
                tracing::warn!("SSH accept failed: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

/// Whether a connection from `ip` is closed unread: the address kept
/// failing to log in, and this is not its turn to try again. TCP's own
/// handshake has shown the address is really the caller's.
fn turned_away(shared: &Shared, ip: IpAddr) -> bool {
    shared.knocks.barred(ip) && !shared.knocks.wicket(ip)
}

/// Counts one failed login against its address when a connection ends:
/// one that proved a key the fleet does not list and never logged in,
/// or one from off the tailnet that ended before logging in without
/// proving any key, however it ended: closed early, held its place until
/// [`LOGIN_WITHIN`], or offered a key and never signed with it. A device
/// the fleet knows and removed proved its key, is told why and has no
/// reason to go on, and is not counted. An occasional look at the port
/// costs nothing: it takes several strikes close together to bar an
/// address, and none count against an address a listed key logged in
/// from (`pace_network::knocks`).
struct FailedLogin {
    knocks: Arc<pace_network::knocks::Knocks>,
    source: IpAddr,
    stranger: Arc<AtomicBool>,
}

impl Drop for FailedLogin {
    fn drop(&mut self) {
        if self.stranger.load(Ordering::Relaxed) {
            self.knocks.strike(self.source);
        }
    }
}

/// What the way a caller came by asks about it, beside the key it will
/// log in with (`pace_network::reach`): Tailscale, whether it is one of the
/// owner's devices; on the local network, that its address is a local
/// one; on a port opened to the internet, and on an address someone
/// named for a trial, nothing. The reason to refuse it, if any.
async fn check_caller(shared: &Shared, peer: SocketAddr, way: Way) -> Option<String> {
    match way.asks() {
        Asks::Nothing => return None,
        Asks::LocalAddress => {
            return (!pace_network::reach::is_nearby(peer.ip())).then(|| {
                format!(
                    "{} accepts SSH on its local network only from addresses of a local network",
                    shared.name
                )
            });
        }
        Asks::Tailscale => {}
    }
    let Some((api, me)) = shared.tailnet.as_ref() else {
        return Some(format!(
            "{} couldn't check this connection with Tailscale",
            shared.name
        ));
    };
    let Ok(asked) = tokio::time::timeout(WHOIS_WITHIN, api.whois(peer)).await else {
        return Some(format!(
            "{} couldn't check this connection with Tailscale in time",
            shared.name
        ));
    };
    match asked {
        Ok(node) => match tailscale::admit(me, node.as_ref()) {
            Admission::Allowed => None,
            Admission::NotOnTailnet => Some(format!(
                "{} accepts SSH only from devices on its tailnet",
                shared.name
            )),
            Admission::OtherUser { login } => Some(format!(
                "{} accepts SSH only from its owner's devices, not {}'s",
                shared.name,
                login.as_deref().unwrap_or("another user")
            )),
        },
        Err(e) => Some(format!(
            "{} couldn't check this connection with Tailscale: {e}",
            shared.name
        )),
    }
}

/// One TCP connection: the SSH session, plus a watch on the roster so a
/// device removed from the fleet is cut off. `place` is its place among
/// the connections that have not logged in: it has [`LOGIN_WITHIN`] to
/// log in, and is dropped if it has not.
///
/// However a login ends here (the roster, SSH turned off, the person at
/// this computer, no login in time), it ends whatever the other end does:
/// what the login runs is ended at once ([`ProcessContext::ended`]), and
/// the connection is cut [`GOODBYE_WITHIN`] later ([`Cut`]), which ends
/// russh's session, its channels and the login's places, even for a
/// client that never closes its side.
async fn connection(
    stream: TcpStream,
    peer: SocketAddr,
    shared: Arc<Shared>,
    place: Place,
    way: Way,
) {
    // `run_stream` does not apply the config's `nodelay`: without it a
    // reply that follows a small one waits for the client's delayed
    // acknowledgement (40 ms on Linux), which stalled a folder's listing
    // and a shell's echo.
    let _ = stream.set_nodelay(true);
    // Set when this function returns, which is when the login ends.
    let (end, ended) = tokio::sync::watch::channel(false);
    let _end = EndLogin(end);
    let stream = Cut::new(stream, ended.clone(), GOODBYE_WITHIN);
    let arrived = tokio::time::Instant::now();
    let refusal = check_caller(&shared, peer, way).await;
    if let Some(reason) = &refusal {
        tracing::warn!("SSH: refused a connection from {peer}: {reason}");
    }
    // A caller off the tailnet that ends without proving a key is a
    // failed login, whenever and however it ends: TCP's handshake has
    // shown its address is its own. Leaving early, or offering a key and
    // never signing, is the same as holding the place silently, at a
    // faster pace.
    let strike_silence = refusal.is_none() && place.pool != Pool::Tailnet;
    // A caller that is refused is still told why, in the login banner,
    // so that the owner's own device says what to fix; it is given a few
    // seconds to read it and no more.
    let deadline = arrived
        + match refusal {
            Some(_) => REFUSED_WITHIN,
            None => LOGIN_WITHIN,
        };
    let admitted: Arc<Mutex<Option<Fingerprint>>> = Arc::default();
    let stranger = Arc::new(AtomicBool::new(false));
    let proved = Arc::new(AtomicBool::new(false));
    let _failed = FailedLogin {
        knocks: shared.knocks.clone(),
        source: peer.ip(),
        stranger: stranger.clone(),
    };
    let silent = || {
        if strike_silence && !proved.load(Ordering::Relaxed) {
            stranger.store(true, Ordering::Relaxed);
        }
    };
    // Woken when the person at this computer ends this login.
    let ender = Arc::new(tokio::sync::Notify::new());
    let listening = Listening::default();
    let caller = match (&refusal, &shared.gate) {
        (None, Some(_)) => caller_of(&shared, peer).await,
        _ => Caller::default(),
    };
    let handler = Connection {
        shared: shared.clone(),
        peer,
        refusal,
        key_refusal: None,
        admitted: admitted.clone(),
        stranger: stranger.clone(),
        proved: proved.clone(),
        caller,
        slot: None,
        ender: ender.clone(),
        open: None,
        ended,
        closing: HashMap::new(),
        listening: listening.clone(),
    };
    // A caller that connects and says nothing waits here, in the
    // handshake, for as long as it likes unless it is timed.
    let starting = russh::server::run_stream(shared.config.clone(), stream, handler);
    let session = match tokio::time::timeout_at(deadline, starting).await {
        Ok(Ok(session)) => session,
        Ok(Err(e)) => {
            tracing::debug!("SSH handshake with {peer} failed: {e}");
            silent();
            return;
        }
        Err(_) => {
            tracing::debug!("SSH: dropped a connection from {peer} that said nothing");
            silent();
            return;
        }
    };
    let handle = session.handle();
    tokio::pin!(session);
    // Its place among those that have not logged in, until it has.
    let mut place = Some(place);
    let mut login_check = tokio::time::interval(Duration::from_millis(250));
    let mut roster_check = tokio::time::interval(Duration::from_secs(5));
    let mut closing = shared.closing.clone();
    // Dropping the server without stop_all (the tailnet moved) leaves the
    // sessions be: then the channel just closes.
    let mut watching = true;
    // Each arm that ends the login says why and leaves the loop; leaving
    // it ends the login (`_end`).
    loop {
        tokio::select! {
            changed = closing.changed(), if watching => {
                if changed.is_err() {
                    watching = false;
                    continue;
                }
                if !*closing.borrow() {
                    continue;
                }
                tracing::info!("SSH: SSH was turned off; ending the session from {peer}");
                _end.now();
                goodbye(&handle, &listening, format!("SSH was turned off on {}", shared.name)).await;
                break;
            }
            () = ender.notified() => {
                tracing::info!("SSH: the person at this computer ended the session from {peer}");
                _end.now();
                goodbye(&handle, &listening, crate::DISCONNECTED_HERE.to_owned()).await;
                break;
            }
            ended = &mut session => {
                if let Err(e) = ended {
                    tracing::debug!("SSH session from {peer} ended: {e}");
                }
                if admitted.locked().is_none() {
                    silent();
                }
                break;
            }
            _ = login_check.tick(), if place.is_some() => {
                if admitted.locked().is_some() {
                    // From here it is timed by nothing but its keep-alives.
                    place = None;
                } else if tokio::time::Instant::now() >= deadline {
                    tracing::debug!("SSH: dropped a connection from {peer} that did not log in");
                    silent();
                    _end.now();
                    goodbye(&handle, &listening,
                        format!("no login within {} seconds", arrived.elapsed().as_secs()),
                    )
                    .await;
                    break;
                }
            }
            _ = roster_check.tick() => {
                let fp = *admitted.locked();
                if let Some(fp) = fp {
                    let roster = shared.fleet.load().ok().flatten().map(|f| f.roster);
                    // This device removed, or this computer itself: a
                    // computer the fleet took out serves nothing, and
                    // ends what it was serving the way it ends the
                    // session of a device that was taken out.
                    let here = roster.as_ref().is_some_and(|r| r.trusts_host(&shared.own));
                    let still = roster.as_ref().map(|r| r.admits(&fp));
                    if !here || !matches!(still, Some(Ok(()))) {
                        let why = if here {
                            match still {
                                Some(Err(why)) => why,
                                _ => format!("this device was removed from {}'s fleet", shared.name),
                            }
                        } else {
                            format!(
                                "{} was removed from the fleet, so it shares nothing until it \
                                 is brought back",
                                shared.name
                            )
                        };
                        tracing::warn!("SSH: ending the session from {peer}: {why}");
                        *admitted.locked() = None;
                        _end.now();
                        goodbye(&handle, &listening, why).await;
                        break;
                    }
                }
            }
        }
    }
}

/// The channels whose standard error a person reads: those of ssh, not of
/// Pace Remote's own client, which shows the disconnect's reason itself.
type Listening = Arc<Mutex<HashSet<ChannelId>>>;

/// Tells the client why its login ended, waiting no longer than the
/// connection has left: a client that reads nothing must not hold up
/// the ending.
///
/// Said on each open channel too: an ssh whose connection is shared shows
/// nobody the reason a disconnect gives.
async fn goodbye(handle: &russh::server::Handle, listening: &Listening, why: String) {
    let channels: Vec<ChannelId> = listening.locked().drain().collect();
    let line = bytes::Bytes::from(format!("\r\n{why}\r\n"));
    let _ = tokio::time::timeout(GOODBYE_WITHIN, async {
        for channel in &channels {
            let _ = handle.extended_data(*channel, 1, line.clone()).await;
        }
        if !channels.is_empty() {
            // ssh drops what it has not printed when the disconnect comes.
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        handle
            .disconnect(Disconnect::ByApplication, why, "en".into())
            .await
    })
    .await;
}

/// Gives a device the roster refuses the reason, on the one thing it asked
/// for, and ends the connection. Nothing it asks is run.
async fn refuse_channel(mut channel: Channel<Msg>, handle: russh::server::Handle, why: String) {
    use russh::ChannelMsg::{Exec, RequestShell, RequestSubsystem};
    while let Some(msg) = channel.wait().await {
        if matches!(
            msg,
            Exec { .. } | RequestShell { .. } | RequestSubsystem { .. }
        ) {
            let _ = channel.extended_data_bytes(1, format!("{why}\r\n")).await;
            let _ = channel.exit_status(255).await;
            let _ = channel.eof().await;
            let _ = channel.close().await;
            break;
        }
    }
    // Time for ssh to read it and leave by itself.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let _ = handle
        .disconnect(Disconnect::NoMoreAuthMethodsAvailable, why, "en".into())
        .await;
}

/// Ends a login when dropped, or at [`EndLogin::now`]: what it runs is
/// ended, and its connection cut ([`Cut`]).
struct EndLogin(tokio::sync::watch::Sender<bool>);

impl EndLogin {
    fn now(&self) {
        self.0.send_replace(true);
    }
}

impl Drop for EndLogin {
    fn drop(&mut self) {
        self.now();
    }
}

/// Waits until the login `ended` watches has ended.
pub(crate) async fn login_ended(ended: &mut tokio::sync::watch::Receiver<bool>) {
    if ended.wait_for(|ended| *ended).await.is_err() {
        // Never ended: what owned the login is gone without a word, and
        // the channel's own end says when to stop.
        std::future::pending::<()>().await;
    }
}

/// The connection under one SSH session, cut a short while after its login
/// ends: from then on reading it finds its end and writing it fails. Russh
/// runs a session in a task of its own that waits, once it has sent its
/// goodbye, for the client to close its side, and holds the session's
/// channels and handler until then; this ends that wait whatever the
/// client does.
struct Cut<S> {
    inner: S,
    /// One for each direction: reads and writes may be waited on apart.
    reading: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
    writing: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
    cut: bool,
}

impl<S> Cut<S> {
    fn new(inner: S, ended: tokio::sync::watch::Receiver<bool>, grace: Duration) -> Self {
        let after = |mut ended: tokio::sync::watch::Receiver<bool>| {
            Box::pin(async move {
                login_ended(&mut ended).await;
                tokio::time::sleep(grace).await;
            }) as std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        };
        Self {
            inner,
            reading: after(ended.clone()),
            writing: after(ended),
            cut: false,
        }
    }

    /// Whether the connection is cut, checked for one direction.
    fn is_cut(&mut self, cx: &mut std::task::Context<'_>, writing: bool) -> bool {
        if !self.cut {
            let due = if writing {
                &mut self.writing
            } else {
                &mut self.reading
            };
            self.cut = due.as_mut().poll(cx).is_ready();
        }
        self.cut
    }
}

fn cut_error() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::ConnectionAborted,
        "the login ended and its connection was cut",
    )
}

impl<S: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for Cut<S> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.is_cut(cx, false) {
            // The end of the stream: nothing more is read.
            return std::task::Poll::Ready(Ok(()));
        }
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for Cut<S> {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        if self.is_cut(cx, true) {
            return std::task::Poll::Ready(Err(cut_error()));
        }
        std::pin::Pin::new(&mut self.inner).poll_write(cx, data)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.is_cut(cx, true) {
            return std::task::Poll::Ready(Err(cut_error()));
        }
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.is_cut(cx, true) {
            return std::task::Poll::Ready(Ok(()));
        }
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

struct Connection {
    shared: Arc<Shared>,
    peer: SocketAddr,
    /// Why Tailscale said no, if it did. Sent as the login banner, and
    /// every login is refused.
    refusal: Option<String>,
    /// Why the roster refused the key the client proved, if it did.
    key_refusal: Option<String>,
    admitted: Arc<Mutex<Option<Fingerprint>>>,
    /// It offered a key the fleet does not list and has not logged in
    /// with one it does: a failed login, when the connection ends.
    stranger: Arc<AtomicBool>,
    /// It signed with a key, any key: whatever the roster says of it, the
    /// caller holds that key, so it is not a silent one.
    proved: Arc<AtomicBool>,
    /// The caller's tailnet node, for the audit log.
    caller: Caller,
    /// The login's place among its key's [`DEVICE_LOGINS`], held for as
    /// long as the connection.
    slot: Option<LoginSlot>,
    /// What ends this login from the connected sign.
    ender: Arc<tokio::sync::Notify>,
    /// Its line on the list of who is connected, from its login on.
    open: Option<crate::gate::Open>,
    /// Turns true when the login ends.
    ended: tokio::sync::watch::Receiver<bool>,
    /// Told when the client closes a channel. A command that takes no more
    /// input leaves the channel's own queue unread, where the closing is
    /// the last thing in it.
    closing: HashMap<ChannelId, tokio::sync::watch::Sender<bool>>,
    /// The open channels that are told why the login ends.
    listening: Listening,
}

/// Whether the other end is Pace Remote's own client.
fn own_client(session: &Session) -> bool {
    session.remote_sshid().starts_with(b"SSH-2.0-PaceRemote")
}

impl Connection {
    /// The roster's verdict on `key`, with the message for a refusal.
    fn judge(&self, key: &russh::keys::PublicKey) -> Result<Fingerprint, (Refusal, String)> {
        let point = match key.key_data() {
            KeyData::Ecdsa(e @ EcdsaPublicKey::NistP256(_)) => e.as_sec1_bytes(),
            _ => &[][..],
        };
        let roster = self.shared.fleet.load().ok().flatten().map(|f| f.roster);
        let name = &self.shared.name;
        key::admit(roster.as_ref(), &self.shared.own, point).map_err(|refusal| {
            let message = match &refusal {
                Refusal::NotADeviceKey => {
                    format!("{name} admits only fleet device keys ({})", key::KEY_TYPE)
                }
                Refusal::NoFleet => format!("{name} isn't in a fleet, so it admits no one"),
                Refusal::HostRemoved => format!(
                    "{name} was removed from the fleet, so it shares nothing: no shell, no \
                     files, no kept shell. It joins again to come back (`pace leave`, \
                     then `pace join --share`)"
                ),
                Refusal::Removed(fp) => {
                    format!("this device ({fp}) was removed from {name}'s fleet")
                }
                Refusal::HostOnly(_) => pace_network::exchange::HOST_ONLY_REASON.to_owned(),
                Refusal::NotListed(fp) => format!(
                    "this device ({fp}) isn't in {name}'s fleet. Add it: `pace join` here, then \
                     `pace add` on an admin device; if it was added, sync (`pace status --sync`) so \
                     {name} hears of it"
                ),
            };
            (refusal, message)
        })
    }

    /// Whether a request to run something is taken: to run it, or to say on
    /// its channel why this device is refused ([`refuse_channel`]).
    fn answers(&self) -> bool {
        self.key_refusal.is_some() || self.serving()
    }

    fn refused(&self) -> bool {
        self.refusal.is_some() || self.key_refusal.is_some()
    }

    /// Whether this login may be served now: logged in with a key the
    /// roster admits, and not ended since (the roster checks again).
    fn serving(&self) -> bool {
        !self.refused() && self.admitted.locked().is_some() && !*self.ended.borrow()
    }
}

// How a refusal reaches the person. A login failure carries no message in
// SSH, and OpenSSH gives up on the failure before it reads anything sent
// after it. So a device key the roster refuses is let through the
// signature check. Pace Remote's own client then has its session ended in
// `auth_succeeded` with the reason, before the server reads another packet.
// OpenSSH shows nobody that reason once its connection is shared, so it may
// open a channel, which carries the reason and nothing else
// (`refuse_channel`); `connection` ends the login of one that opens none.
// Nothing is served either way (see `refused`). Keys that are not device
// keys get a
// plain failure, so ssh can try its next key.
impl russh::server::Handler for Connection {
    type Error = anyhow::Error;

    async fn authentication_banner(&mut self) -> Result<Option<String>, Self::Error> {
        Ok(self.refusal.as_ref().map(|r| format!("{r}\n")))
    }

    async fn auth_publickey_offered(
        &mut self,
        _user: &str,
        offer: PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        if self.refusal.is_some() {
            return Ok(Auth::reject());
        }
        Ok(match self.judge(offer.public_key) {
            Err((Refusal::NotADeviceKey, _)) => {
                self.stranger.store(true, Ordering::Relaxed);
                Auth::reject()
            }
            // Admitted or not, a device key goes on to prove itself.
            _ => Auth::Accept,
        })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        if self.refusal.is_some() {
            return Ok(Auth::reject());
        }
        // russh calls this only once the signature has checked out.
        self.proved.store(true, Ordering::Relaxed);
        Ok(match self.judge(key.public_key) {
            Ok(fp) => {
                // A key the fleet lists: nothing stands against this
                // address anymore.
                self.stranger.store(false, Ordering::Relaxed);
                self.shared.knocks.vouch(self.peer.ip());
                let roster = self.shared.fleet.load().ok().flatten();
                let who = roster
                    .as_ref()
                    .and_then(|f| f.roster.member_with(&fp))
                    .map_or_else(|| fp.to_string(), |m| m.name.clone());
                let Some(slot) = LoginSlot::take(&self.shared.logins, fp, DEVICE_LOGINS) else {
                    let why = device_full(&self.shared.name);
                    tracing::warn!("SSH: refused {who} from {}: {why}", self.peer);
                    self.key_refusal = Some(why);
                    return Ok(Auth::Accept);
                };
                self.slot = Some(slot);
                tracing::info!(
                    "SSH: {who} logged in from {} (asked for user {user:?}; sessions run as {})",
                    self.peer,
                    whoami()
                );
                if let Some(gate) = &self.shared.gate {
                    gate.device(
                        fp,
                        &self.caller,
                        pace_network::witness::device_action::SSH_LOGIN,
                        "",
                    );
                }
                self.open = Some(crate::gate::Open::new(fp, self.ender.clone()));
                *self.admitted.locked() = Some(fp);
                Auth::Accept
            }
            Err((Refusal::NotADeviceKey, _)) => {
                self.stranger.store(true, Ordering::Relaxed);
                Auth::reject()
            }
            Err((refusal, reason)) => {
                if matches!(refusal, Refusal::NotListed(_)) {
                    self.stranger.store(true, Ordering::Relaxed);
                }
                tracing::warn!("SSH: refused {}: {reason}", self.peer);
                self.key_refusal = Some(reason);
                Auth::Accept
            }
        })
    }

    async fn auth_succeeded(&mut self, session: &mut Session) -> Result<(), Self::Error> {
        if let Some(reason) = &self.key_refusal
            && own_client(session)
        {
            session.disconnect(Disconnect::NoMoreAuthMethodsAvailable, reason, "en")?;
        }
        Ok(())
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: russh::server::ChannelOpenHandle,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if let Some(why) = self.key_refusal.clone() {
            reply.accept().await;
            tokio::spawn(refuse_channel(channel, session.handle(), why));
            return Ok(());
        }
        if !self.serving() {
            return Ok(()); // dropping `reply` refuses the channel
        }
        reply.accept().await;
        if !own_client(session) {
            self.listening.locked().insert(channel.id());
        }
        let (close, closed) = tokio::sync::watch::channel(false);
        self.closing.insert(channel.id(), close);
        let context = ProcessContext {
            device: *self.admitted.locked(),
            notes: self
                .shared
                .gate
                .clone()
                .map(|gate| (gate, self.caller.clone())),
            home: self.shared.home.clone(),
            connection: format!(
                "{} {} {} {}",
                self.peer.ip(),
                self.peer.port(),
                self.shared.local.ip(),
                self.shared.local.port()
            ),
            ended: self.ended.clone(),
            closed,
            uses: self.open.as_ref().map(crate::gate::Open::uses),
        };
        tokio::spawn(run_channel(channel, context));
        Ok(())
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.listening.locked().remove(&channel);
        if let Some(close) = self.closing.remove(&channel) {
            close.send_replace(true);
        }
        Ok(())
    }

    // The channel's own task acts on these requests; the handler only
    // answers them.
    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _col_width: u32,
        _row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        Ok(())
    }

    async fn env_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        _value: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if accepted_env(name) {
            session.channel_success(channel)?;
        } else {
            session.channel_failure(channel)?;
        }
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if !self.answers() {
            session.channel_failure(channel)?;
            return Ok(());
        }
        session.channel_success(channel)?;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        _data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if !self.answers() {
            session.channel_failure(channel)?;
            return Ok(());
        }
        session.channel_success(channel)?;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if !self.answers() {
            session.channel_failure(channel)?;
        } else if name == "sftp" || crate::kept::parse(name).is_some() {
            session.channel_success(channel)?;
        } else {
            session.channel_failure(channel)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Fingerprint {
        Fingerprint::from_bytes([n; 32])
    }

    /// A device holds at most [`DEVICE_LOGINS`] at once; each key is
    /// counted apart, and a login that ends gives its place back.
    #[test]
    fn logins_are_bounded_per_key() {
        let logins = Logins::default();
        let device: Vec<_> = (0..DEVICE_LOGINS)
            .map(|_| LoginSlot::take(&logins, key(1), DEVICE_LOGINS).expect("within the bound"))
            .collect();
        assert!(LoginSlot::take(&logins, key(1), DEVICE_LOGINS).is_none());
        // Another device is not held up by this one.
        let other = LoginSlot::take(&logins, key(2), DEVICE_LOGINS).expect("another device");
        // One ends: one more may log in, and no more than that.
        let mut device = device;
        device.pop();
        let again = LoginSlot::take(&logins, key(1), DEVICE_LOGINS).expect("a place freed");
        assert!(LoginSlot::take(&logins, key(1), DEVICE_LOGINS).is_none());
        // All end: nothing is left counted.
        drop((device, again, other));
        assert!(logins.locked().is_empty());
    }

    struct AnyHost;

    impl russh::client::Handler for AnyHost {
        type Error = russh::Error;
        async fn check_server_key(
            &mut self,
            _: &russh::keys::PublicKeyOrCertificate,
        ) -> Result<bool, Self::Error> {
            Ok(true)
        }
    }

    /// Asked to sign after the server accepted the offer, and leaves.
    struct NeverSigns(Arc<AtomicBool>);

    #[derive(Debug)]
    struct Left;

    impl From<russh::SendError> for Left {
        fn from(_: russh::SendError) -> Self {
            Self
        }
    }

    impl russh::Signer for NeverSigns {
        type Error = Left;
        async fn auth_sign(
            &mut self,
            _: &russh::keys::agent::AgentIdentity,
            _: Option<russh::keys::HashAlg>,
            _: Vec<u8>,
        ) -> Result<Vec<u8>, Left> {
            self.0.store(true, Ordering::Relaxed);
            Err(Left)
        }
    }

    fn client_key(identity: &pace_network::Identity) -> russh::keys::PrivateKey {
        let pem = pace_network::keystore::pem_of(identity.pkcs8_der().unwrap());
        russh::keys::decode_secret_key(&pem, None).unwrap()
    }

    /// Whether a connection from off the tailnet counts against its address
    /// is an admission decision: one that ends without proving a key is
    /// struck however it ends (closed at once, or offered a key and never
    /// signed with it), and one that proves a key the fleet knows is not,
    /// even a removed device's. Nothing from the tailnet is struck.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn leaving_without_proving_a_key_is_struck() {
        use pace_network::{
            Identity,
            fleet::{Role, RootKey, Roster},
            knocks::{Knocks, Rules},
        };
        use russh::keys::PrivateKeyWithHashAlg;

        let base = std::env::temp_dir().join(format!("pace-ssh-strikes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let root = RootKey::generate().unwrap();
        let host = Identity::generate().unwrap();
        let device = Identity::generate().unwrap();
        let removed = Identity::generate().unwrap();
        let stranger = Identity::generate().unwrap();
        let mut roster = Roster::new();
        roster.version = 1;
        roster
            .enroll("host", Role::Host, host.fingerprint(), None, 1)
            .unwrap();
        roster
            .enroll("device", Role::Viewer, device.fingerprint(), None, 1)
            .unwrap();
        roster
            .enroll("old", Role::Viewer, removed.fingerprint(), None, 1)
            .unwrap();
        roster.remove("old");
        let fleet = FleetDir::new(base.join("fleet"));
        fleet
            .create(&root.public(), &root.sign(&roster).unwrap())
            .unwrap();

        let mut config = russh::server::Config::default();
        config.methods = russh::MethodSet::from(&[russh::MethodKind::PublicKey][..]);
        config.keys = vec![crate::host_key(&host).unwrap()];
        config.auth_rejection_time = Duration::ZERO;
        config.auth_rejection_time_initial = Some(Duration::ZERO);
        let (_closing, closing) = tokio::sync::watch::channel(false);
        let shared = Arc::new(Shared {
            config: Arc::new(config),
            fleet,
            own: host.fingerprint(),
            name: "host".into(),
            tailnet: None,
            home: base.clone(),
            local: "127.0.0.1:22".parse().unwrap(),
            closing,
            gate: None,
            logins: Arc::default(),
            // One strike bars, so each case shows whether it was struck.
            knocks: Arc::new(Knocks::with(Rules {
                strikes: 1,
                ..Rules::default()
            })),
        });
        let unproven: Arc<Mutex<Unproven>> = Arc::default();

        // Serves one connection as though it came from `peer` (each case
        // its own address) in `pool`, by the open port; `client` is the
        // other end. True when `peer` is barred after it ends.
        let case = async |peer: [u8; 4], pool: Pool, client: &dyn Fn(TcpStream) -> _| {
            let peer = SocketAddr::from((peer, 40000));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = listener.local_addr().unwrap();
            let serving = tokio::spawn({
                let (shared, unproven) = (shared.clone(), unproven.clone());
                async move {
                    let (stream, _) = listener.accept().await.unwrap();
                    let place = Place::hold(&unproven, pool, peer.ip()).unwrap();
                    connection(stream, peer, shared, place, Way::Open).await;
                }
            });
            let ran: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> =
                client(TcpStream::connect(at).await.unwrap());
            tokio::time::timeout(Duration::from_secs(5), ran)
                .await
                .expect("the client finished");
            tokio::time::timeout(Duration::from_secs(5), serving)
                .await
                .expect("the connection ended before its deadline")
                .unwrap();
            shared.knocks.barred(peer.ip())
        };

        // Closed at once, saying nothing.
        let closed =
            |stream: TcpStream| -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
                Box::pin(async move { drop(stream) })
            };
        assert!(case([192, 168, 50, 1], Pool::Nearby, &closed).await);
        assert!(case([203, 0, 113, 1], Pool::Internet, &closed).await);
        // Nothing from the tailnet counts: it is the owner's.
        assert!(!case([100, 64, 0, 1], Pool::Tailnet, &closed).await);

        // Offered a key the fleet does not list, was told to sign with it,
        // and left instead.
        let public = client_key(&stranger).public_key().clone();
        let offered =
            |stream: TcpStream| -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
                let public = public.clone();
                Box::pin(async move {
                    let mut session = russh::client::connect_stream(
                        Arc::new(russh::client::Config::default()),
                        stream,
                        AnyHost,
                    )
                    .await
                    .unwrap();
                    let asked = Arc::new(AtomicBool::new(false));
                    let _ = session
                        .authenticate_publickey_with(
                            "pace",
                            public,
                            None,
                            &mut NeverSigns(asked.clone()),
                        )
                        .await;
                    assert!(
                        asked.load(Ordering::Relaxed),
                        "the server accepted the offer"
                    );
                })
            };
        assert!(case([192, 168, 50, 2], Pool::Nearby, &offered).await);

        // Signed with a key: the fleet's own device, and a device it
        // removed, which is told why and has no reason to go on.
        let signs = |identity: &Identity| {
            let key = PrivateKeyWithHashAlg::new(Arc::new(client_key(identity)), None);
            move |stream: TcpStream| -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
                let key = key.clone();
                Box::pin(async move {
                    let mut session = russh::client::connect_stream(
                        Arc::new(russh::client::Config::default()),
                        stream,
                        AnyHost,
                    )
                    .await
                    .unwrap();
                    let _ = session.authenticate_publickey("pace", key).await;
                    let _ = session
                        .disconnect(russh::Disconnect::ByApplication, "", "en")
                        .await;
                })
            }
        };
        assert!(!case([192, 168, 50, 3], Pool::Nearby, &signs(&device)).await);
        assert!(!case([192, 168, 50, 4], Pool::Nearby, &signs(&removed)).await);
        // A stranger's key that signs is struck as it always was.
        assert!(case([192, 168, 50, 5], Pool::Nearby, &signs(&stranger)).await);

        let _ = std::fs::remove_dir_all(&base);
    }
}
