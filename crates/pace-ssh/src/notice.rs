//! An SSH server that admits nobody and says why: what a host serves on
//! its SSH port while it cannot serve SSH itself. On Windows, a host
//! installed as a service runs shells and SFTP as the account it was
//! installed for, so while nobody is signed in, or someone else is, a
//! client gets this instead of a refused connection: the host's real key,
//! then the reason as the login banner, which `ssh` prints and the app
//! shows.
//!
//! It runs inside the service, as SYSTEM, so it reads not one byte of SSH
//! from a caller before Tailscale says the caller is one of the owner's own
//! devices: anything else has its connection closed unread. At most a few
//! callers are served at once, and the log says what it turned away at
//! most once a minute.

use anyhow::Context;
use pace_network::{
    Identity,
    tailscale::{self, Admission, LocalApi, TailnetNode},
};
use russh::server::{Auth, PublicKeyOffer};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Callers served at once; more are closed unread.
const AT_ONCE: usize = 4;
/// How long Tailscale may take to say who a caller is.
const WHOIS_WITHIN: Duration = Duration::from_secs(2);
/// The log says what it did at most this often.
const LOG_EVERY: Duration = Duration::from_secs(60);

/// The running notice. Dropping it stops it.
pub struct Notice {
    /// Where it listens.
    pub addr: SocketAddr,
    accept: tokio::task::JoinHandle<()>,
    /// The port on the built-in node's tailnet address, when it is there.
    relay: Option<pace_network::node::Opened>,
}

impl Notice {
    /// Stops it and waits until the port is free again.
    pub async fn stop(mut self) {
        self.accept.abort();
        let _ = (&mut self.accept).await;
        if let Some(relay) = self.relay.take() {
            relay.close().await;
        }
    }
}

impl Drop for Notice {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

struct Refuser(Arc<str>);

impl russh::server::Handler for Refuser {
    type Error = anyhow::Error;

    async fn authentication_banner(&mut self) -> Result<Option<String>, Self::Error> {
        Ok(Some(format!("{}\n", self.0)))
    }

    async fn auth_publickey_offered(
        &mut self,
        _user: &str,
        _offer: PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        Ok(Auth::reject())
    }
}

/// What the notice did since it last said, said at most once a minute.
#[derive(Default)]
struct Tally {
    told: u32,
    unknown: u32,
    busy: u32,
    said: Option<Instant>,
}

impl Tally {
    fn note(&mut self, text: &str) {
        if self.said.is_some_and(|at| at.elapsed() < LOG_EVERY) {
            return;
        }
        if self.told + self.unknown + self.busy > 0 {
            tracing::info!(
                "SSH: told {} why there is no shell ({text}); closed {} unread that \
                 Tailscale did not name as this computer's owner's devices, and {} unread while \
                 {AT_ONCE} were being told",
                pace_protocol::text::count(self.told, "caller"),
                self.unknown,
                self.busy
            );
        }
        *self = Tally {
            said: Some(Instant::now()),
            ..Tally::default()
        };
    }
}

/// Whether Tailscale says `peer` is one of the owner's devices. With no
/// tailnet (`tailnet` is `None`: a test on loopback), every local caller
/// is.
async fn own_device(tailnet: Option<&(LocalApi, TailnetNode)>, peer: SocketAddr) -> bool {
    let Some((api, me)) = tailnet else {
        return peer.ip().is_loopback();
    };
    matches!(
        tokio::time::timeout(WHOIS_WITHIN, api.whois(peer)).await,
        Ok(Ok(node)) if tailscale::admit(me, node.as_ref()) == Admission::Allowed
    )
}

/// Serves `text` as the login banner to every caller at `addr` that
/// Tailscale names as one of the owner's devices (`tailnet`), with the
/// host's own key so a client's check of the host still passes, and
/// refuses every login.
pub async fn serve(
    addr: SocketAddr,
    identity: &Identity,
    text: &str,
    tailnet: Option<(LocalApi, TailnetNode)>,
) -> anyhow::Result<Notice> {
    // The built-in node's tailnet address is not the system's: the node
    // holds the port and hands each caller to a listener on loopback.
    let on_node =
        pace_network::tailnet::built_in().filter(|_| pace_network::reach::is_tailnet(addr.ip()));
    let (listener, token, relay) = match on_node {
        Some(node) => {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
            let token = pace_network::node::relay_token();
            let (_, opened) = node
                .tcp(addr.port(), listener.local_addr()?, &token)
                .await
                .with_context(|| format!("can't listen for SSH on TCP {addr}"))?;
            (listener, Some(token), Some(opened))
        }
        None => {
            let socket = match addr {
                SocketAddr::V4(_) => tokio::net::TcpSocket::new_v4()?,
                SocketAddr::V6(_) => tokio::net::TcpSocket::new_v6()?,
            };
            socket.set_reuseaddr(true)?;
            socket
                .bind(addr)
                .with_context(|| format!("can't listen for SSH on TCP {addr}"))?;
            (socket.listen(16)?, None, None)
        }
    };
    let host_key = crate::host_key(identity).map_err(anyhow::Error::msg)?;
    let mut config = russh::server::Config::default();
    config.server_id = russh::SshId::Standard("SSH-2.0-PaceRemote".into());
    config.methods = russh::MethodSet::from(&[russh::MethodKind::PublicKey][..]);
    config.keys = vec![host_key];
    config.auth_rejection_time = Duration::from_millis(500);
    config.auth_rejection_time_initial = Some(Duration::ZERO);
    config.inactivity_timeout = Some(Duration::from_secs(20));
    let config = Arc::new(config);
    let text: Arc<str> = text.into();
    let tailnet = Arc::new(tailnet);
    let slots = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
    let tally = Arc::new(Mutex::new(Tally::default()));
    let accept = tokio::spawn(async move {
        loop {
            let Ok((mut stream, mut peer)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            };
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                let mut tally = tally.lock().unwrap_or_else(|e| e.into_inner());
                tally.busy += 1;
                tally.note(&text);
                continue;
            };
            let (config, text, tailnet, tally, token) = (
                config.clone(),
                text.clone(),
                tailnet.clone(),
                tally.clone(),
                token.clone(),
            );
            tokio::spawn(async move {
                let _slot = slot;
                // From the node: the caller is on the first line, believed
                // only with the token this gave the node.
                if let Some(token) = &token {
                    match pace_network::node::relayed_caller(&mut stream, token).await {
                        Some(caller) => peer = caller,
                        None => return,
                    }
                }
                let own = own_device(tailnet.as_ref().as_ref(), peer).await;
                {
                    let mut tally = tally.lock().unwrap_or_else(|e| e.into_inner());
                    if own {
                        tally.told += 1;
                    } else {
                        tally.unknown += 1;
                    }
                    tally.note(&text);
                }
                if !own {
                    // Closed with nothing of it read.
                    return;
                }
                if let Ok(session) = russh::server::run_stream(config, stream, Refuser(text)).await
                {
                    let _ = tokio::time::timeout(Duration::from_secs(20), session).await;
                }
            });
        }
    });
    Ok(Notice {
        addr,
        accept,
        relay,
    })
}
