//! Names into addresses: a computer of the fleet, a tailnet name, or an
//! address given as is.

use super::*;

/// A host as the user named it, and where it is.
#[derive(Debug, Clone)]
pub struct Target {
    /// `host:port`, lowercased: what the roster records.
    pub name: String,
    /// The address it is reached at.
    pub addr: SocketAddr,
}

/// `input` with the default port added when it has none, lowercased.
pub fn with_port(input: &str) -> String {
    let input = input.trim().to_ascii_lowercase();
    if input.parse::<SocketAddr>().is_ok()
        || (input.parse::<std::net::IpAddr>().is_err()
            && input
                .rsplit_once(':')
                .is_some_and(|(_, p)| p.parse::<u16>().is_ok()))
    {
        input
    } else if input.contains(':') {
        format!("[{input}]:{}", pace_protocol::DEFAULT_PORT)
    } else {
        format!("{input}:{}", pace_protocol::DEFAULT_PORT)
    }
}

/// Whether `addr` is one a fleet's devices go to without being told to by
/// their person: this machine, a tailnet address, or one of a local
/// network (`pace_network::reach`).
pub(super) fn is_private(addr: SocketAddr) -> bool {
    pace_network::reach::may_dial(addr.ip(), false)
}

/// Finds a host the way pace-viewer does: a tailnet device's name first,
/// then ordinary DNS. A name leads only to this machine, a tailnet
/// address or one of a local network; an address the person wrote out
/// is taken as written, wherever it is (a computer opened to the
/// internet). The computer found must prove the roster's key either way.
pub async fn resolve(input: &str) -> anyhow::Result<Target> {
    use std::net::ToSocketAddrs;
    let name = with_port(input);
    let mut written = false;
    let addr = if let Ok(addr) = name.parse::<SocketAddr>() {
        written = true;
        addr
    } else {
        let (host, port) = name
            .rsplit_once(':')
            .and_then(|(h, p)| Some((h.to_owned(), p.parse::<u16>().ok()?)))
            .with_context(|| format!("{name} isn't a valid computer name"))?;
        let on_tailnet = match pace_network::tailscale::here() {
            Some(api) => api.resolve(&host).await.ok().flatten(),
            None => None,
        };
        anyhow::ensure!(
            !host.trim().is_empty(),
            "no computer was named to connect to"
        );
        // The system resolver's own words ("failed to lookup address
        // information") say nothing to a person: what failed is the name.
        let not_found = || {
            anyhow::anyhow!(
                "Couldn't find a computer named {host}. Check the name, and that this device is \
                 on the same network or Tailscale"
            )
        };
        match on_tailnet {
            Some(ip) => SocketAddr::new(ip, port),
            None => {
                let mut found: Vec<SocketAddr> =
                    name.to_socket_addrs().map_err(|_| not_found())?.collect();
                found.sort_by_key(|a| a.is_ipv6());
                found.into_iter().next().ok_or_else(not_found)?
            }
        }
    };
    anyhow::ensure!(
        written || is_private(addr),
        "{name} resolves to {}, which is neither a tailnet address nor one of a local network. \
         A computer opened to the internet is reached by its address, written out",
        addr.ip()
    );
    Ok(Target { name, addr })
}

/// [`resolve`], and for a computer of this device's fleet that no name
/// leads to, where it was seen on the local network (`pace_network::lan`).
async fn resolve_in_fleet(paths: &Paths, input: &str) -> anyhow::Result<Target> {
    let failed = match resolve(input).await {
        Ok(target) => return Ok(target),
        Err(e) => e,
    };
    let name = with_port(input);
    let host = name.rsplit_once(':').map_or(name.as_str(), |(h, _)| h);
    let Ok(Some(fleet)) = paths.fleet.load() else {
        return Err(failed);
    };
    let Some(key) = fleet
        .roster
        .members
        .iter()
        .find(|m| {
            m.name.eq_ignore_ascii_case(host)
                || m.address
                    .as_deref()
                    .is_some_and(|a| with_port(a).eq_ignore_ascii_case(&name))
        })
        .and_then(|m| m.host)
    else {
        return Err(failed);
    };
    match on_lan(&fleet.id(), &key).await {
        Some(addr) => Ok(Target { name, addr }),
        None => Err(failed),
    }
}

/// Where the host with `key` is on the local network, waiting a moment
/// for it to be seen: a command that just started has not looked yet.
pub async fn on_lan(fleet: &str, key: &Fingerprint) -> Option<SocketAddr> {
    pace_network::lan::look();
    for _ in 0..15 {
        if let Some(addr) = pace_network::lan::host_at(fleet, key) {
            return Some(addr);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    None
}

/// `tailnet_resolver`, which also finds this fleet's computers on the
/// local network.
pub fn fleet_resolver(paths: &Paths) -> Resolver {
    let paths = paths.clone();
    Arc::new(move |name| {
        let paths = paths.clone();
        Box::pin(async move { resolve_in_fleet(&paths, &name).await })
    })
}

/// How names become addresses. The command uses [`resolve`]; the app can
/// put its own lookup in front.
pub type Resolver = Arc<
    dyn Fn(String) -> Pin<Box<dyn Future<Output = anyhow::Result<Target>> + Send>> + Send + Sync,
>;

/// An address this device was told to reach one of the fleet's computers
/// at: Set Address in the apps, kept in `hosts.json` beside the fleet's
/// folder (`pace_client::SavedHost`). The roster still decides which key
/// the computer there must prove.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SetAddress {
    /// What the list shows for it.
    #[serde(default)]
    pub name: String,
    /// Where to reach it, as `host:port`.
    pub address: String,
    /// The computer's name in the roster when it was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    /// The computer's host key: the address stays with the computer
    /// whatever it is called (a rename keeps it). Written since names
    /// change; an entry without one is found by its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_key: Option<Fingerprint>,
}

impl SetAddress {
    /// Whether this is the address set for `member`: its host key's, or,
    /// with no entry for that key, its name's (an entry written without
    /// one, or a computer that took a new key).
    pub fn is_for(&self, member: &Member, all: &[SetAddress]) -> bool {
        if self.member.is_none() {
            return false;
        }
        let by_key = |s: &SetAddress| s.host_key.is_some() && s.host_key == member.host;
        if by_key(self) {
            return true;
        }
        !all.iter().any(by_key)
            && self
                .member
                .as_deref()
                .is_some_and(|n| n.eq_ignore_ascii_case(&member.name))
    }
}

fn hosts_file(paths: &Paths) -> std::path::PathBuf {
    paths.beside_fleet().join("hosts.json")
}

/// Every entry of `hosts.json`: the addresses set for the fleet's
/// computers, and computers added by hand.
pub fn saved_hosts(paths: &Paths) -> Vec<SetAddress> {
    saved_hosts_in(&hosts_file(paths))
}

/// [`saved_hosts`], from the file at `path`.
pub fn saved_hosts_in(path: &std::path::Path) -> Vec<SetAddress> {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<SetAddress>>(&bytes).ok())
        .unwrap_or_default()
}

/// The addresses this device was told to reach the fleet's computers at.
pub fn set_addresses(paths: &Paths) -> Vec<SetAddress> {
    saved_hosts(paths)
        .into_iter()
        .filter(|s| s.member.is_some())
        .collect()
}

/// The address set for `member`, of `set`.
pub fn set_address_for<'a>(set: &'a [SetAddress], member: &Member) -> Option<&'a str> {
    set.iter()
        .find(|s| s.is_for(member, set))
        .map(|s| s.address.as_str())
}

/// `fleet` with each computer this device set an address for at that
/// address, for whatever reaches it from here: a screen, a terminal,
/// `ssh <name>`.
pub fn with_set_addresses(paths: &Paths, fleet: &mut pace_network::fleet::Fleet) {
    let set = set_addresses(paths);
    for m in fleet.roster.members.iter_mut() {
        if let Some(address) = set_address_for(&set, m) {
            m.address = Some(address.to_owned());
        }
    }
}

/// After the member `was` became `to`: the address set for it follows it,
/// and carries its host key from now on.
pub fn renamed_set_address(paths: &Paths, fleet: &pace_network::fleet::Fleet, was: &str, to: &str) {
    let Some(member) = fleet.roster.member(to) else {
        return;
    };
    let mut saved = saved_hosts(paths);
    let mut changed = false;
    for s in saved.iter_mut() {
        let named_was = s
            .member
            .as_deref()
            .is_some_and(|n| n.eq_ignore_ascii_case(was));
        let keyed = s.host_key.is_some() && s.host_key == member.host;
        if named_was || keyed {
            s.member = Some(to.to_owned());
            s.name = to.to_owned();
            s.host_key = member.host.or(s.host_key);
            changed = true;
        }
    }
    if changed
        && let Ok(text) = serde_json::to_vec_pretty(&saved)
        && let Err(e) = std::fs::write(hosts_file(paths), text)
    {
        tracing::warn!("couldn't keep the address set for {to}: {e}");
    }
}
