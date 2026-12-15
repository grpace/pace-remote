//! The ways in a host listens on, and who it lets through each: the
//! tailnet, the local network, a port open to the internet, and guests.

use super::*;

/// Where a host listens now, and what it checks callers with.
pub(super) struct Network {
    /// Each way that is open, where, and (the Tailscale app's) the
    /// interface its socket is tied to.
    pub(super) places: Vec<(Way, SocketAddr, Option<String>)>,
    /// The Tailscale in use and this machine on it, to ask who a
    /// caller on the tailnet is.
    pub(super) tailnet: Option<(LocalApi, TailnetNode)>,
    /// The built-in node, when that is the Tailscale in use.
    pub(super) node: Option<Arc<pace_network::node::Node>>,
    /// What this host announces itself as on the local network, while
    /// it listens there and is in a fleet.
    pub(super) announce: Option<(String, u16)>,
}

impl Network {
    /// What has to stay the same for one way's listener to stay as it
    /// is: where it is, which device carries the tailnet's (it is made
    /// again, under the same name, when Tailscale restarts), whose
    /// tailnet, and for the built-in node, the node as this program
    /// holds it: one started again (an update replaced it) has the same
    /// address and none of the old one's ports.
    pub(super) fn place_id(&self, way: Way, addr: SocketAddr, device: Option<&str>) -> String {
        let index = device.and_then(tailscale::interface_index);
        let whose = matches!(way, Way::Tailscale | Way::BuiltIn)
            .then(|| {
                self.tailnet
                    .as_ref()
                    .map(|(_, me)| (&me.stable_id, me.user_id))
            })
            .flatten();
        let node = (way == Way::BuiltIn).then(|| self.node.as_ref().map(Arc::as_ptr));
        format!("{}@{addr}#{index:?}/{whose:?}/{node:?}", way.id())
    }

    /// Each way's [`Network::place_id`].
    pub(super) fn ids(&self) -> Vec<String> {
        self.places
            .iter()
            .map(|(way, addr, device)| self.place_id(*way, *addr, device.as_deref()))
            .collect()
    }

    /// What has to stay the same for nothing to need doing.
    pub(super) fn key(&self) -> String {
        format!("{:?}{:?}", self.ids(), self.announce)
    }
}

/// Picks where to listen (`pace_network::reach::places`): the address
/// named with `--listen`; this machine's tailnet address, through the
/// Tailscale app or the node built into Pace Remote; and the local
/// network or every address, where the settings turn those on.
pub(super) async fn choose_network(
    listen: Option<SocketAddr>,
    settings: &crate::settings::Resolved,
    fleet: &FleetDir,
    own: Fingerprint,
    quiet: bool,
) -> anyhow::Result<Network> {
    let (lan_on, open) = (
        settings.bool("local-network"),
        settings.bool("open-to-internet"),
    );
    let port = settings.number("port") as u16;
    let mut tailnet = None;
    let mut node = None;
    let mut on_tailnet = None;
    // The address named with `--listen`, unless it is this machine's
    // tailnet address: then it is the tailnet's way, with its check.
    let mut given = listen;
    if let Some(chosen) = pace_network::tailnet::choose().await {
        match chosen.api.status().await {
            // A host put on an address of its own (a trial) keeps off
            // the Tailscale app's; the built-in node is its folder's.
            Ok(status) if status.running => {
                let named = listen.filter(|a| status.me.addresses.contains(&a.ip()));
                if chosen.way == Way::BuiltIn || listen.is_none() || named.is_some() {
                    on_tailnet = match named {
                        Some(addr) => Some((chosen.way, addr.ip())),
                        None => status
                            .me
                            .addresses
                            .iter()
                            .find(|a| a.is_ipv4())
                            .map(|ip| (chosen.way, *ip)),
                    };
                    if named.is_some() {
                        given = None;
                    }
                    tailnet = Some((chosen.api, status.me));
                    node = chosen.node;
                }
            }
            Ok(status) if !quiet => tracing::info!(
                "{} is here but not connected ({})",
                chosen.way.label(),
                status.state
            ),
            Err(e) if !quiet => tracing::info!("Tailscale is not available: {e}"),
            _ => {}
        }
    }
    if listen.is_none() && !matches!(on_tailnet, Some((Way::BuiltIn, _))) {
        pace_network::standin::named(
            "listen on this device's tailnet address",
            "Pass --listen with a loopback address and a port of your own, such as \
                 `--listen 127.0.0.1:47700`.",
        )?;
    }
    if (lan_on || open) && settings.source("port") == crate::settings::Source::Default {
        pace_network::standin::named(
            "listen on this device's local network at the default port",
            "Name a port of your own with --port.",
        )?;
    }
    let lan = if lan_on || open {
        pace_network::reach::local_networks()
    } else {
        pace_network::reach::LocalNetworks::default()
    };
    let mut places: Vec<(Way, SocketAddr, Option<String>)> =
        pace_network::reach::places(given.map(|a| a.ip()), on_tailnet, &lan, open)
            .into_iter()
            .map(|(way, ip)| {
                let port = match (way, listen) {
                    // The port that was named, with the address that was.
                    (Way::Given, Some(addr)) => addr.port(),
                    (Way::Tailscale | Way::BuiltIn, Some(addr)) if addr.ip() == ip => addr.port(),
                    _ => port,
                };
                if way == Way::Given && !ip.is_loopback() && !quiet {
                    tracing::warn!(
                        "listening on {ip}, which is neither loopback nor this computer's tailnet \
                     address. Callers there cannot be checked with Tailscale: only the device \
                     key protects it. Never expose this port publicly this way"
                    );
                }
                let device = (way == Way::Tailscale)
                    .then(|| tailscale::interface_for(ip))
                    .flatten();
                (way, SocketAddr::new(ip, port), device)
            })
            .collect();
    if places.is_empty() {
        if !quiet {
            tracing::warn!(
                "Tailscale isn't running on this computer, and neither the local network \
                     nor the open port is turned on, so the host is reachable from this \
                     machine only. For your local network: `pace share set local-network on`"
            );
        }
        places.push((Way::Given, SocketAddr::from(([127, 0, 0, 1], port)), None));
    }
    // Found on the local network by the fleet's devices, by a tag
    // only they can work out (`pace_network::lan`).
    let announce = (lan_on || open)
        .then(|| fleet.load().ok().flatten())
        .flatten()
        .filter(|f| f.roster.trusts_host(&own))
        .map(|f| (pace_network::lan::tag(&f.id(), &own), port));
    Ok(Network {
        places,
        tailnet,
        node,
        announce,
    })
}

/// The guest port, while it is open.
pub(super) struct Door {
    pub(super) listeners: Listeners,
    /// Each listener: what it is, and what an invite's link says of it,
    /// with the order a guest should try it in.
    pub(super) places: Vec<DoorPlace>,
}

pub(super) struct DoorPlace {
    pub(super) id: String,
    pub(super) way: Way,
    pub(super) at: SocketAddr,
    pub(super) said: Vec<(u8, SocketAddr)>,
}

impl Door {
    /// The addresses an invite's link names, in the order a guest
    /// should try them: the local network, the tailnet, then any other.
    pub(super) fn said(&self) -> Vec<SocketAddr> {
        let mut said: Vec<(u8, SocketAddr)> = self
            .places
            .iter()
            .flat_map(|place| place.said.iter().copied())
            .collect();
        said.sort_by_key(|(order, _)| *order);
        said.into_iter().map(|(_, at)| at).collect()
    }

    /// Where it is open on a public IPv6 address: named in a link only
    /// for someone elsewhere, once the router's firewall was asked.
    pub(super) fn public_v6(&self) -> Vec<SocketAddr> {
        self.places
                .iter()
                .filter(|place| {
                    place.way == Way::Lan
                        && matches!(place.at.ip(), IpAddr::V6(ip) if pace_network::reach::is_public_v6(ip))
                })
                .map(|place| place.at)
                .collect()
    }
}

/// Opens the guest port: a listener of its own on each address this
/// computer has, where any key finishes the handshake and only a guest
/// with an invite is heard (`pace_network::guest`). Given the door as it
/// is (`have`), it closes only what is no longer wanted and opens only
/// what is missing, so a guest on a way that did not change stays.
///
/// It listens where the host does, and on the local network whether
/// or not the fleet's own devices are heard there: a guest in the
/// house needs nothing else. It also listens on this computer's public
/// IPv6 address, which a link names only for someone elsewhere. A caller
/// from beyond a local network is not answered on either, unless `gate`
/// says that very address is open for an invite to someone elsewhere.
/// A stand-in machine opens it only where it was told to listen, and on
/// IPv6 only with a test gateway named.
pub(super) async fn open_door(
    network: &Network,
    settings: &crate::settings::Resolved,
    identity: &Identity,
    gate: &Arc<pace_network::portmap::DoorGate>,
    web: &Arc<pace_network::web::Door>,
    have: Option<Door>,
) -> Result<Door, String> {
    let port = settings.number("guest-port") as u16;
    let named = settings.source("guest-port") != crate::settings::Source::Default;
    let stand_in = pace_network::standin::only();
    let any: Arc<dyn Fn(&Fingerprint) -> bool + Send + Sync> = Arc::new(|_| true);
    let mut places: Vec<(Way, IpAddr, Option<String>)> = network
        .places
        .iter()
        .filter(|(_, addr, _)| !(addr.is_ipv6() && addr.ip().is_unspecified()))
        .map(|(way, addr, device)| (*way, addr.ip(), device.clone()))
        .collect();
    let everywhere = places.iter().any(|(way, ..)| *way == Way::Open);
    if !stand_in && !everywhere {
        for ip in pace_network::reach::lan_addresses() {
            if !places.iter().any(|(_, at, _)| *at == IpAddr::V4(ip)) {
                places.push((Way::Lan, IpAddr::V4(ip), None));
            }
        }
    }
    let public_v6 = pace_network::portmap::six::door_addresses(gate.open_v6_at());
    for ip in &public_v6 {
        if !places.iter().any(|(_, at, _)| *at == IpAddr::V6(*ip)) {
            places.push((Way::Lan, IpAddr::V6(*ip), None));
        }
    }
    let is_public_v6 = |ip: &IpAddr| matches!(ip, IpAddr::V6(v6) if public_v6.contains(v6));
    // With no other address at all, a plain invite has only this to name.
    let only_v6 = places.iter().all(|(_, ip, _)| is_public_v6(ip));
    let wanted: Vec<String> = places
        .iter()
        .map(|(way, ip, device)| {
            network.place_id(*way, SocketAddr::new(*ip, port), device.as_deref())
        })
        .collect();
    let mut door = have.unwrap_or_else(|| Door {
        listeners: Listeners::new(Vec::new()),
        places: Vec::new(),
    });
    // Closed first: a way that moved may want the same port.
    door.places.retain(|place| {
        let keep = wanted.contains(&place.id);
        if !keep {
            door.listeners
                .close_at(place.way, place.at, b"the guest port moved");
        }
        keep
    });
    let mut failed = Vec::new();
    for ((way, ip, device), id) in places.into_iter().zip(wanted) {
        if door.places.iter().any(|place| place.id == id) {
            continue;
        }
        // A trial never puts a default port on a real network.
        if stand_in && !ip.is_loopback() && !ip.is_unspecified() && !named {
            failed.push(format!(
                "{ip}: {} is set, so the guest port isn't opened there without a port of your \
                     own (--guest-port)",
                pace_network::standin::VARIABLE
            ));
            continue;
        }
        let at = SocketAddr::new(ip, port);
        let bound = match way {
            Way::BuiltIn => match &network.node {
                Some(node) => match node.udp(port).await {
                    Ok(socket) => Listener::bind_relay(socket, identity, any.clone())
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                },
                None => Err("the built-in Tailscale isn't running".to_owned()),
            },
            _ => Listener::bind_on(at, device.as_deref(), identity, any.clone())
                .map_err(|e| e.to_string()),
        };
        let listener = match bound {
            Ok(listener) => listener
                .with_knocks(pace_network::knocks::shared())
                .with_guests(web.clone()),
            Err(e) => {
                failed.push(format!("{at}: {e}"));
                continue;
            }
        };
        // On a local network, a caller from beyond it has nothing of
        // its handshake read, unless the router holds this port for
        // an invite to someone elsewhere.
        let listener = if way == Way::Lan {
            let gate = gate.clone();
            listener.with_gate(Arc::new(move |from: SocketAddr| {
                let hears = gate.hears(from.ip(), ip);
                Box::pin(async move {
                    if hears {
                        Ok(())
                    } else {
                        Err("not an address of a local network".to_owned())
                    }
                })
            }))
        } else {
            listener
        };
        let said = match way {
            // Every address: the link names the ones a guest can use.
            Way::Open => pace_network::reach::lan_addresses()
                .into_iter()
                .map(|ip| (0, SocketAddr::new(IpAddr::V4(ip), port)))
                .collect(),
            Way::Lan if is_public_v6(&ip) => {
                if only_v6 {
                    vec![(3, at)]
                } else {
                    Vec::new()
                }
            }
            Way::Lan => vec![(0, at)],
            Way::Tailscale | Way::BuiltIn => vec![(1, at)],
            Way::Given => vec![(2, at)],
        };
        #[cfg(windows)]
        if !ip.is_loopback() && way != Way::BuiltIn {
            crate::windows::firewall::warn_guest_if_closed(at);
        }
        let bound_at = listener.local_addr();
        door.listeners.add(way, listener);
        door.places.push(DoorPlace {
            id,
            way,
            at: bound_at,
            said,
        });
    }
    for failure in &failed {
        tracing::warn!("the guest port could not be opened at {failure}");
    }
    let said = door.said();
    if door.places.is_empty() || said.is_empty() {
        door.listeners.close();
        return Err(format!(
            "this computer couldn't open its guest port ({port}){}",
            match failed.first() {
                Some(why) => format!(": {why}"),
                None => String::new(),
            }
        ));
    }
    tracing::info!(
        "the guest port is open at {}: any device may knock, and only one with an invite is \
             heard",
        said.iter()
            .map(SocketAddr::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(door)
}

/// A caller at the guest port, by what it came with.
pub(super) enum GuestCaller {
    /// The app: it proved a key in TLS.
    App(pace_network::Session),
    /// A browser: it proved nothing yet.
    Browser(pace_network::web::Browser),
}

impl GuestCaller {
    /// The key it is counted under while it proves an invite
    /// (`brake::Places`), and its connection. A browser has none yet, so
    /// each counts as a key of its own: its address's share and the whole
    /// count hold it, as they hold a stranger with a new key every time.
    pub(super) fn counted(&self) -> (Fingerprint, pace_network::Conn) {
        match self {
            Self::App(session) => (session.peer, session.conn.clone().into()),
            Self::Browser(browser) => {
                let mut key = [0u8; 32];
                key[..8].copy_from_slice(&(browser.conn.stable_id() as u64).to_le_bytes());
                (Fingerprint::from_bytes(key), browser.conn.clone())
            }
        }
    }
}

/// One caller at the guest port, in a task of its own: its proofs,
/// the wait for a person where the invite asks, and the answer. One
/// that is let in goes back to the host's loop for its session.
///
/// A browser's is the same from the proofs on, which are of its own kind
/// (`guest::Calling`): nothing here treats it better, and it has a key,
/// to be bound to the invite by, only once it proved one.
pub(super) async fn guest_caller(
    caller: GuestCaller,
    guests: Arc<crate::guests::Guests>,
    own: Fingerprint,
    name: String,
    ready: tokio::sync::mpsc::Sender<(session::Viewing, pace_network::guest::Admitted)>,
) {
    use pace_network::guest::{self, Calling, NotProven};
    let (conn, rate, thread, calling) = match caller {
        GuestCaller::App(session) => {
            let calling = Calling::App {
                own,
                peer: session.peer,
            };
            (session.conn.into(), session.rate, session.thread, calling)
        }
        GuestCaller::Browser(browser) => {
            let Some(certificate) = browser.conn.certificate() else {
                return;
            };
            let calling = Calling::Browser { certificate };
            (browser.conn, browser.rate, browser.thread, calling)
        }
    };
    let conn: pace_network::Conn = conn;
    let from = conn.remote_address().ip().to_string();
    let clock = || pace_protocol::now_micros() / 1_000_000;
    // The caller reads why and closes; given a moment, then closed.
    let turned_away = |conn: pace_network::Conn, reason: String| async move {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
        conn.close(5u32.into(), reason.as_bytes());
    };
    let proved = tokio::time::timeout(
        guest::PROOFS_WITHIN,
        guest::host_proofs(&conn, &guests.invites, calling, clock()),
    )
    .await;
    // A caller that failed to prove anything, after it answered this
    // computer's packets, counts against its address, leaving alone an
    // address the owner's devices came from. A wrong proof needed the link
    // to make, and counts where the fleet's own port reads it (`shared`);
    // what needs no invite to do (silence, an invite that is over, garbage)
    // counts at the guest port alone (`guest_port`), so a stranger sharing
    // a guest's public address can't get it barred from the fleet. One
    // turned away for a reason an honest guest meets (the owner said no,
    // nobody answered, no room) counts nowhere.
    let ip = conn.remote_address().ip();
    let strike = || {
        pace_network::knocks::guest_port().strike(ip);
    };
    let guest_port = pace_network::knocks::guest_port();
    if conn.app().is_some() && guest_port.barred(ip) && !guest_port.wicket(ip) {
        conn.close(5u32.into(), b"this address is turned away here for now");
        return;
    }
    let (mut proven, peer) = match proved {
        Ok(Ok(proven)) => proven,
        Ok(Err(NotProven::Wrong { invite, noted })) => {
            pace_network::knocks::shared().strike(ip);
            tracing::info!("a caller from {from} offered a wrong proof for invite {invite}");
            if noted {
                guests.refused(invite, &from);
            }
            return turned_away(conn, guest::Refusal::Wrong.words().to_owned()).await;
        }
        Ok(Err(NotProven::Refused(refusal))) => {
            if matches!(refusal, guest::Refusal::Over | guest::Refusal::OtherDevice) {
                strike();
            }
            tracing::info!(
                "turned a caller from {from} away at the guest port: {}",
                refusal.words()
            );
            return turned_away(conn, refusal.words().to_owned()).await;
        }
        Ok(Err(NotProven::Other(e))) => {
            strike();
            tracing::debug!("a caller from {from} at the guest port: {e}");
            return turned_away(conn, e.to_string()).await;
        }
        Err(_) => {
            strike();
            conn.close(5u32.into(), b"the invite's proof took too long");
            return;
        }
    };
    // From here on what it sends is a guest's, held to no stranger's count.
    conn.proved();
    // Browsers turned off while this one proved its invite.
    if conn.certificate().is_some() && !guests.take_browsers() {
        return turned_away(conn, guest::Refusal::Over.words().to_owned()).await;
    }
    let decided = guest::host_decide(&conn, &guests.invites, &mut proven, peer, &from, clock).await;
    match decided {
        Ok(admitted) => {
            // In the record before the device is told it is in.
            if admitted.first {
                guests.joined(admitted.invite, &admitted.name, peer, &from);
            }
            if let Err(e) = guest::host_welcome(&mut proven, &name, &admitted).await {
                tracing::debug!(%peer, "a guest left before it was welcomed: {e}");
                return;
            }
            // Its session's control stream waits to be read until the
            // loop has it.
            drop(proven);
            let viewing = session::Viewing {
                conn,
                peer,
                rate,
                thread,
            };
            let _ = ready.send((viewing, admitted)).await;
        }
        Err(refusal) => {
            tracing::info!(%peer, "a device from {from} that proved invite {} was not let in: {}", proven.invite, refusal.words());
            guest::host_refuse(&mut proven, refusal).await;
            turned_away(conn, refusal.words().to_owned()).await;
        }
    }
}

/// Asks Tailscale whether the caller may be here: a device of this
/// host's user. The reason to refuse it, if not. If Tailscale cannot be
/// asked, the answer is no.
pub(super) async fn check_caller(
    tailnet: &Option<(LocalApi, TailnetNode)>,
    conn: &quinn::Connection,
) -> Option<String> {
    // Asked only of a caller that came over the tailnet, where there
    // is a Tailscale to ask. Should there be none, nobody is let in.
    let Some((api, me)) = tailnet.as_ref() else {
        return Some("Tailscale couldn't be asked whose device this is".to_owned());
    };
    let from = conn.remote_address();
    match api.whois(from).await {
        Ok(peer) => match tailscale::admit(me, peer.as_ref()) {
            Admission::Allowed => {
                if let Some(peer) = peer {
                    tracing::info!(
                        "caller is {} ({})",
                        peer.name,
                        peer.login.as_deref().unwrap_or("a tagged device")
                    );
                }
                None
            }
            Admission::NotOnTailnet => Some("not a device on this tailnet".to_owned()),
            Admission::OtherUser { login } => Some(format!(
                "this computer only accepts its owner's devices, not {}",
                login.as_deref().unwrap_or("another user's")
            )),
        },
        Err(e) => Some(format!("couldn't check the caller with Tailscale: {e}")),
    }
}

/// Longest a fleet exchange or a pairing may take.
pub(super) const EXCHANGE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Longest Tailscale is given to say whose device a caller is. It is
/// asked on this machine, and answers in milliseconds when it is well.
pub(super) const CALLER_CHECK: std::time::Duration = std::time::Duration::from_secs(4);

/// Most callers waiting at once for Tailscale's word, and most
/// sessions waiting for the host's loop to take them.
pub(super) const VETTING: usize = 32;

/// What a member of the fleet is told when it has as many connections
/// in progress here as one may (`brake::Places`).
pub(super) const TOO_MANY: &str =
    "too many connections from this device at once: try again in a moment";

/// How often a host that chose its own address checks that the choice
/// still holds.
const NETWORK_CHECK: std::time::Duration = std::time::Duration::from_secs(5);

/// Returns once the host is listening in the wrong place: Tailscale
/// connected after the host started (a service at sign-in often beats
/// it), went away, changed address, or restarted (which makes its
/// network device again under the same name, and a socket tied to the
/// old one hears nothing); the built-in node was signed in or out;
/// the local network or the open port was turned on or off, or this
/// machine's addresses there changed.
pub(super) async fn network_changed(
    listen: Option<SocketAddr>,
    bound: String,
    settings: tokio::sync::watch::Receiver<crate::settings::Resolved>,
    fleet: FleetDir,
    own: Fingerprint,
) {
    loop {
        tokio::time::sleep(NETWORK_CHECK).await;
        let current = settings.borrow().clone();
        match choose_network(listen, &current, &fleet, own, true).await {
            Ok(now) if now.key() != bound => return,
            _ => {}
        }
    }
}
