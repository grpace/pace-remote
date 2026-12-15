//! The host's SSH server, wherever it runs: in this process
//! (`pace_ssh`), or, when the host is a Windows service, in a helper
//! running as the signed-in user (`windows::remote_ssh`), so that no
//! shell, command or file transfer ever runs as the system account. When
//! the host is a system service on Linux or macOS, the owner's helper is
//! the SSH server (`system::remote`).

use pace_network::{Identity, fleet::FleetDir};
use pace_ssh::gate::Recorder;
use std::{net::SocketAddr, sync::Arc};

pub enum Server {
    Here(pace_ssh::Server),
    #[cfg(windows)]
    Helper(crate::windows::remote_ssh::Server),
    /// The system service on Linux and macOS: the owner's helper serves
    /// it, with a key of its own that the device key vouches for.
    #[cfg(unix)]
    Owner(crate::system::remote::SshServer),
}

impl Server {
    /// Where SSH listens.
    pub fn addr(&self) -> SocketAddr {
        match self {
            Self::Here(server) => server.addr,
            #[cfg(windows)]
            Self::Helper(server) => server.addr,
            #[cfg(unix)]
            Self::Owner(server) => server.addr,
        }
    }

    /// Stops taking connections and waits until the port is free.
    pub async fn stop(self) {
        match self {
            Self::Here(server) => server.stop().await,
            #[cfg(windows)]
            Self::Helper(server) => server.stop().await,
            #[cfg(unix)]
            Self::Owner(server) => server.stop().await,
        }
    }

    /// Stops taking connections and ends every open session. Kept
    /// shells stay: this is SSH moving to another port.
    pub async fn stop_all(self) {
        match self {
            Self::Here(server) => server.stop_all().await,
            #[cfg(windows)]
            Self::Helper(server) => server.stop().await,
            #[cfg(unix)]
            Self::Owner(server) => server.stop().await,
        }
    }

    /// SSH was turned off: ends every open session and every kept shell,
    /// telling each why. The shells are held apart from the host, by a
    /// process that is their owner's, so whoever serves SSH as the owner
    /// ends them.
    pub async fn turn_off(self, why: &str) {
        match self {
            Self::Here(server) => {
                server.stop_all().await;
                pace_ssh::end_kept_shells(why).await;
            }
            #[cfg(windows)]
            Self::Helper(server) => server.turn_off(why).await,
            #[cfg(unix)]
            Self::Owner(server) => server.turn_off(why).await,
        }
    }
}

/// Ends the kept shells of a host that serves no SSH now: one that starts
/// with SSH turned off, or in no fleet, may find shells a holder kept
/// from before. Only a host that is the shells' own account does this.
/// A system service is not, and as it starts it does not yet know its
/// owner's settings: there the owner's helper reads the owner's own
/// switch and ends them (`system::helper`). A Windows service starts a
/// helper as the owner for it, if the owner is signed in: a holder lasts
/// no longer than its session.
pub async fn end_kept_shells(fleet: &FleetDir, why: &str) {
    #[cfg(windows)]
    if crate::windows::remote::in_service() {
        crate::windows::remote_ssh::end_kept_shells(why).await;
        return;
    }
    #[cfg(unix)]
    if crate::system::in_service() {
        return;
    }
    pace_ssh::end_kept_shells_in(fleet, why).await;
}

/// Starts SSH when `args` turn it on (`pace_ssh::start`).
pub async fn start(
    args: &pace_ssh::SshArgs,
    identity: &Identity,
    fleet: &FleetDir,
    wait_for_tailnet: bool,
    gate: Option<Arc<dyn Recorder>>,
    #[cfg_attr(not(windows), allow(unused_variables))] data_dir: &std::path::Path,
) -> anyhow::Result<Option<Server>> {
    #[cfg(windows)]
    if crate::windows::remote::in_service() {
        return Ok(crate::windows::remote_ssh::start(
            args,
            identity,
            fleet,
            wait_for_tailnet,
            gate,
            // The service's own log, in the folder its owner cannot change.
            Some(crate::service::service_log(data_dir)),
        )
        .await?
        .map(Server::Helper));
    }
    #[cfg(unix)]
    if crate::system::in_service() {
        return Ok(
            crate::system::remote::ssh_start(args, fleet, wait_for_tailnet, gate)
                .await?
                .map(Server::Owner),
        );
    }
    Ok(
        pace_ssh::start(args, identity, fleet, wait_for_tailnet, gate)
            .await?
            .map(Server::Here),
    )
}
