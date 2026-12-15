//! The SSH helper: the whole SSH and SFTP server (`pace_ssh`), with its
//! shells and kept shells, running as the account the service was
//! installed for, in that account's session. Nothing of SSH runs as
//! SYSTEM.
//!
//! It never holds the device key. It serves with a key of its own, kept
//! for this account, and the service signs an SSH host certificate for
//! that key, which a device checks against the roster. The service is told
//! each device's login for the audit log it holds.

use super::wire::{self, Ask, Reply, Request};
use pace_network::{Fingerprint, Identity, fleet::FleetDir};
use pace_ssh::gate::{Caller, Recorder};
use std::{
    io::{BufWriter, Stdout},
    sync::{Arc, Mutex},
};

type Out = Arc<Mutex<BufWriter<Stdout>>>;

/// The service, told over the pipe what a device did.
struct PipeGate {
    out: Out,
}

impl Recorder for PipeGate {
    fn device(&self, key: Fingerprint, caller: &Caller, action: &str, detail: &str) {
        // The service writes the audit log; this process only tells it.
        let _ = wire::send(
            &mut *self.out.lock().unwrap_or_else(|e| e.into_inner()),
            &Reply::Ask(Ask {
                key: key.to_string(),
                label: caller.label.clone(),
                action: action.to_owned(),
                detail: detail.to_owned(),
            }),
            &[],
        );
    }
}

/// The helper's own key, in this account's data folder: not in the
/// machine's, whose `host` folder holds what the service reads.
fn shell_key() -> anyhow::Result<Identity> {
    let dir = pace_network::standin::data_root()?.join("ssh-helper");
    std::fs::create_dir_all(&dir)?;
    Ok(Identity::load_or_create_for(
        &dir.join("shell-key.pem"),
        pace_network::KeyUse::Host,
    )?)
}

pub fn run(mut input: std::io::Stdin, out: BufWriter<Stdout>) -> anyhow::Result<()> {
    let out: Out = Arc::new(Mutex::new(out));
    let tell = |reply: Reply| {
        wire::send(
            &mut *out.lock().unwrap_or_else(|e| e.into_inner()),
            &reply,
            &[],
        )
    };
    let mut payload = Vec::new();
    let shell = match wire::recv::<Request>(&mut input, &mut payload)? {
        Request::ShellKey => match shell_key() {
            Ok(shell) => {
                tell(Reply::ShellKey {
                    point: shell.point().to_vec(),
                })?;
                shell
            }
            Err(e) => {
                tell(Reply::Failed {
                    message: format!("the SSH helper has no key of its own: {e:#}"),
                    ours: true,
                })?;
                return Ok(());
            }
        },
        // The service started with SSH off and found this account signed
        // in: nothing is served, and the shells a holder kept end.
        Request::EndShells { why } => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            // Nothing was served from this process, so the holder is found
            // by the fleet folder it was serving for.
            let fleet = FleetDir::new(FleetDir::default_path()?);
            runtime.block_on(pace_ssh::end_kept_shells_in(&fleet, &why));
            return Ok(());
        }
        _ => anyhow::bail!("the SSH helper was not told to start"),
    };
    let Request::SshStart {
        host,
        port,
        loopback,
        lan,
        open,
        fleet_dir,
        tailnet,
    } = wire::recv::<Request>(&mut input, &mut payload)?
    else {
        anyhow::bail!("the SSH helper was not told to start");
    };
    let Ok(host) = host.parse::<Fingerprint>() else {
        tell(Reply::Failed {
            message: "the service named no host key".to_owned(),
            ours: true,
        })?;
        return Ok(());
    };
    let mut certificate = payload.clone();
    let args = pace_ssh::SshArgs {
        ssh: true,
        ssh_port: Some(port),
        // The helper is not told which loopback address the service
        // listens on, so a test host's SSH here is on 127.0.0.1.
        loopback: loopback.then_some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
        lan,
        open,
    };
    let fleet = FleetDir::new(fleet_dir);
    // On the built-in Tailscale, SSH listens through the door of the node
    // the service holds.
    pace_network::tailnet::set_home(pace_network::tailnet::home_beside(fleet.path()));
    let gate = Some(Arc::new(PipeGate { out: out.clone() }) as Arc<dyn Recorder>);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    // The service's tailnet or none. While its door does not answer nothing
    // is served, and the service starts this helper again in a few seconds.
    if let Err(message) = runtime.block_on(pace_network::tailnet::follow(tailnet)) {
        tell(Reply::Failed {
            message,
            ours: false,
        })?;
        return Ok(());
    }
    let start = |certificate: &[u8]| {
        runtime.block_on(pace_ssh::start_for(
            &args,
            &shell,
            Some(pace_ssh::Behalf {
                host,
                certificate: certificate.to_vec(),
            }),
            &fleet,
            false,
            gate.clone(),
        ))
    };
    let mut server = match start(&certificate) {
        Ok(Some(server)) => {
            tell(Reply::Serving {
                addr: server.addr.to_string(),
                user: std::env::var("USERNAME").unwrap_or_default(),
            })?;
            Some(server)
        }
        Ok(None) => return Ok(()),
        Err(e) => {
            tell(Reply::Failed {
                message: format!("{e:#}"),
                ours: false,
            })?;
            return Ok(());
        }
    };
    // The logins open here, now and at each change, for the sign.
    {
        let out = out.clone();
        let mut logins = pace_ssh::gate::watch_logins();
        runtime.spawn(async move {
            loop {
                let open = logins.borrow_and_update().clone();
                let told = wire::send(
                    &mut *out.lock().unwrap_or_else(|e| e.into_inner()),
                    &Reply::Logins { open },
                    &[],
                );
                if told.is_err() || logins.changed().await.is_err() {
                    return;
                }
            }
        });
    }
    // The service's answers, until it closes the pipe, which ends SSH.
    loop {
        match wire::recv::<Request>(&mut input, &mut payload) {
            Ok(Request::EndLogin { id }) => {
                pace_ssh::gate::end_login(id);
            }
            Ok(Request::EndShells { why }) => {
                runtime.block_on(pace_ssh::end_kept_shells(&why));
            }
            // Listens again with the new certificate; the logins that are
            // open go on. One that will not start leaves the old listener
            // down, and the service starts this helper again.
            Ok(Request::SshRenew) => {
                certificate.clone_from(&payload);
                if let Some(old) = server.take() {
                    runtime.block_on(old.stop());
                }
                match start(&certificate) {
                    Ok(Some(new)) => server = Some(new),
                    Ok(None) => return Ok(()),
                    Err(e) => {
                        tell(Reply::Failed {
                            message: format!("{e:#}"),
                            ours: false,
                        })?;
                        return Ok(());
                    }
                }
            }
            Ok(_) => {}
            Err(_) => return Ok(()),
        }
    }
}
