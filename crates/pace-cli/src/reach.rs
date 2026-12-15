//! Reaching a fleet host's SSH port, over the tailnet or the local network,
//! with an error that says why not: `pace ssh-proxy` (for OpenSSH) and the
//! desktop app's terminal and files all start here.

use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

/// Why a host's SSH port could not be reached.
#[derive(Debug)]
pub enum Unreachable {
    /// Not a host in the fleet, or not one with an address. The words.
    NotAHost(String),
    /// The machine answers, but nothing listens on its SSH port.
    SshOff {
        /// The host's name in the roster.
        name: String,
        /// The address and port that refused.
        addr: SocketAddr,
    },
    /// The machine does not answer at all.
    Offline {
        /// The host's name in the roster.
        name: String,
        /// Its address.
        ip: IpAddr,
        /// What the attempt said.
        why: String,
    },
    /// Its name could not be looked up. The words.
    NotFound(String),
}

impl std::fmt::Display for Unreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAHost(why) | Self::NotFound(why) => f.write_str(why),
            Self::SshOff { name, addr } => write!(
                f,
                "nothing answers on TCP {addr}: {name} has SSH turned off, or serves it on \
                 another port. Turn it on there (This Computer in the app, or `pace share set \
                 ssh on`). `pace share` there shows its `ssh-port`; \
                 `--port` here names it"
            ),
            Self::Offline { name, ip, why } => write!(
                f,
                "{name} ({ip}) isn't reachable: {why}. Check that it is on, and that this device \
                 and that computer share a way to each other: Tailscale connected on both (`pace \
                 tailnet`), or the same local network"
            ),
        }
    }
}

impl std::error::Error for Unreachable {}

/// How long the roster's address has to answer before the local network
/// is tried beside it. A tailnet path that goes straight to the computer
/// answers in a few milliseconds; one relayed through Tailscale's servers
/// takes longer, and then the local network is the better way anyway.
const LAN_AFTER: Duration = Duration::from_millis(200);

/// Connects to the fleet host `name`'s SSH port, at the address `resolver`
/// finds for it and where it says it is on the local network, whichever
/// answers. A name nothing resolves is no failure while the local network
/// may still answer. Returns the roster's name for it and the connection.
pub async fn reach(
    fleet: &pace_network::fleet::Fleet,
    name: &str,
    port: u16,
    resolver: &crate::Resolver,
) -> Result<(String, tokio::net::TcpStream), Unreachable> {
    let member = fleet.roster.member(name).ok_or_else(|| {
        Unreachable::NotAHost(format!(
            "no device called {name} is in your fleet; see `pace status`"
        ))
    })?;
    let name = member.name.clone();
    if member.host.is_none() {
        return Err(Unreachable::NotAHost(format!(
            "{name} is in your fleet as a viewing device, not a computer to open"
        )));
    }
    let address = member.address.clone().ok_or_else(|| {
        Unreachable::NotAHost(format!(
            "the fleet's list has no address for {name}; add it again with `pace add <address>`"
        ))
    })?;
    let named = resolver(address)
        .await
        .map(|t| SocketAddr::new(t.addr.ip(), port));
    // Where the computer says it is on this local network, if it does
    // (`pace_network::lan`). Either way it must log this device in with the
    // host key the roster lists.
    let started = tokio::time::Instant::now();
    let on_lan = async {
        let key = member.host?;
        let lan = crate::on_lan(&fleet.id(), &key).await?;
        let lan = SocketAddr::new(lan.ip(), port);
        if named.as_ref().is_ok_and(|addr| *addr == lan) {
            return None;
        }
        // Beside the roster's address, the local network waits a moment,
        // so that a tailnet that answers at once makes one connection and
        // not two. The one that loses a race is dropped before it logs
        // in, and the computer counts that against its address when it
        // came from off the tailnet (`pace_ssh::server`, `knocks`).
        if named.is_ok() {
            tokio::time::sleep_until(started + LAN_AFTER).await;
        }
        let answer =
            tokio::time::timeout(Duration::from_secs(6), tokio::net::TcpStream::connect(lan)).await;
        Some((lan, answer))
    };
    let addr = match &named {
        Ok(addr) => *addr,
        // No name to try: the local network is the only place left.
        Err(e) => {
            return match on_lan.await {
                Some((_, Ok(Ok(stream)))) => Ok((name, stream)),
                Some((addr, Ok(Err(e)))) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    Err(Unreachable::SshOff { name, addr })
                }
                Some((addr, Ok(Err(e)))) => Err(Unreachable::Offline {
                    name,
                    ip: addr.ip(),
                    why: e.to_string(),
                }),
                Some((addr, Err(_))) => Err(Unreachable::Offline {
                    name,
                    ip: addr.ip(),
                    why: "no answer in 6 seconds".to_owned(),
                }),
                None => Err(Unreachable::NotFound(format!("{e:#}"))),
            };
        }
    };
    let ip = addr.ip();
    let on_lan = async {
        match on_lan.await {
            Some((_, Ok(Ok(stream)))) => Some(stream),
            _ => None,
        }
    };
    let named = tokio::time::timeout(
        Duration::from_secs(6),
        pace_network::tailnet::tcp_connect(addr),
    );
    tokio::pin!(on_lan, named);
    // Each is polled only until it is done: the local network often has
    // nothing to add (the name led to the same address).
    let mut lan_over = false;
    let first = loop {
        tokio::select! {
            answered = &mut named => break match answered {
                Ok(Ok(stream)) => Ok(Ok(stream)),
                other if lan_over => other,
                // Nothing at the roster's address: the local network's
                // answer, if one comes, stands in for it.
                other => match (&mut on_lan).await {
                    Some(stream) => Ok(Ok(stream)),
                    None => other,
                },
            },
            lan = &mut on_lan, if !lan_over => match lan {
                Some(stream) => break Ok(Ok(stream)),
                None => lan_over = true,
            },
        }
    };
    match first {
        Ok(Ok(stream)) => Ok((name, stream)),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
            Err(Unreachable::SshOff { name, addr })
        }
        Ok(Err(e)) => Err(Unreachable::Offline {
            name,
            ip,
            why: e.to_string(),
        }),
        Err(_) => Err(Unreachable::Offline {
            name,
            ip,
            why: "no answer in 6 seconds".to_owned(),
        }),
    }
}
