//! SSH when the host is a service: the service runs no shell and opens no
//! file for a caller. While the account the service was installed for is
//! signed in, at the console or behind another account, a helper running
//! as that account in its session is the SSH server (`ssh_helper`). It
//! serves with a key of its own, and the service signs it an SSH host
//! certificate: the device key stays here. While that account is signed
//! in nowhere the service answers the SSH port with the reason
//! (`pace_ssh::notice`), to the owner's own tailnet devices only, and
//! admits nobody.

use super::{
    console::{self, Child, SpawnError},
    policy::{self, Job, Who},
    wire::{self, Reply, Request},
};
use anyhow::Context;
use pace_network::{
    Identity,
    fleet::FleetDir,
    tailscale::{LocalApi, TailnetNode},
};
use pace_ssh::gate::Recorder;
use std::{
    io::BufReader,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// SSH as the service runs it: a thread that keeps a helper, or the
/// notice, on the port.
pub struct Server {
    pub addr: SocketAddr,
    stop: Arc<AtomicBool>,
    helper: Arc<Mutex<Option<Child>>>,
    /// The way to the helper that serves now, shared with the thread
    /// that answers its questions so two messages never mix.
    talk: Talk,
    thread: Option<std::thread::JoinHandle<()>>,
}

type Talk = Arc<Mutex<Option<std::fs::File>>>;

/// The way to the helper that serves SSH now, for the connected sign.
static SERVING: Mutex<Option<Talk>> = Mutex::new(None);

/// The person chose Disconnect on the sign for a login the helper serves.
pub fn end_login(id: u64) {
    let serving = SERVING.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(talk) = serving
        && let Some(to) = talk.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
    {
        let _ = wire::send(to, &Request::EndLogin { id }, &[]);
    }
}

/// Starts the connected sign in the console session, as whoever is signed
/// in there: the person at the computer is who it is for, whichever
/// account that is. It holds no key and can do nothing but say Disconnect.
pub fn sign_in_console() -> crate::sign::Spawn {
    Box::new(|| {
        let child = console::spawn(Who::User, Job::Sign, None).map_err(|e| {
            std::io::Error::other(match e {
                SpawnError::NobodySignedIn | SpawnError::NoConsole => {
                    "nobody is signed in at the console".to_owned()
                }
                SpawnError::Other(e) => format!("{e:#}"),
            })
        })?;
        let to = child.to.try_clone()?;
        let from = child.from.try_clone()?;
        let session = child.session;
        Ok(crate::sign::Spawned {
            to: Box::new(to),
            from: Box::new(from),
            hold: Box::new(child),
            // Someone else came to the console: it starts again there.
            current: Box::new(move || console::active_session() == Some(session)),
        })
    })
}

impl Server {
    /// SSH was turned off: has the helper end the kept shells, which a
    /// process of the user's own holds, then ends the helper.
    pub async fn turn_off(self, why: &str) {
        let told = {
            let mut talk = self.talk.lock().unwrap_or_else(|e| e.into_inner());
            talk.as_mut().is_some_and(|to| {
                wire::send(
                    to,
                    &Request::EndShells {
                        why: why.to_owned(),
                    },
                    &[],
                )
                .is_ok()
            })
        };
        if told {
            // The helper ends them and each device hears why.
            tokio::time::sleep(Duration::from_millis(700)).await;
        }
        self.stop().await;
    }

    /// Ends the helper, and with it every SSH session, and frees the
    /// port. Kept shells stay: they are held apart from the helper.
    pub async fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Ending the helper is what wakes the thread from its read.
        drop(self.helper.lock().unwrap_or_else(|e| e.into_inner()).take());
        if let Some(thread) = self.thread.take() {
            let _ = tokio::task::spawn_blocking(move || thread.join()).await;
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        drop(self.helper.lock().unwrap_or_else(|e| e.into_inner()).take());
    }
}

struct Plan {
    args: pace_ssh::SshArgs,
    addr: SocketAddr,
    /// The device key: it signs the helper's certificate, and answers the
    /// port itself while there is no helper.
    identity: Identity,
    /// The roster the service holds, which names this computer.
    fleet: FleetDir,
    /// The fleet folder the helper reads, as its account can.
    fleet_dir: PathBuf,
    gate: Option<Arc<dyn Recorder>>,
    log: Option<PathBuf>,
    /// This machine's Tailscale, to ask who a caller is before the notice
    /// reads anything from it; `None` on loopback.
    tailnet: Option<(LocalApi, TailnetNode)>,
}

/// Starts SSH for the service. The same refusals as `pace_ssh::start`:
/// no fleet, or no tailnet to listen on.
pub async fn start(
    args: &pace_ssh::SshArgs,
    identity: &Identity,
    fleet: &FleetDir,
    wait_for_tailnet: bool,
    gate: Option<Arc<dyn Recorder>>,
    log: Option<PathBuf>,
) -> anyhow::Result<Option<Server>> {
    if !args.ssh {
        return Ok(None);
    }
    if fleet.load()?.is_none() {
        anyhow::bail!(
            "SSH is turned on, but this host is not in a fleet, so no roster says which devices \
             may log in. Join one with `pace join --share` first, or turn SSH off"
        );
    }
    let mut tailnet = None;
    let ip = if args.loopback.is_some_and(|ip| ip.is_loopback()) {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        let api = pace_network::tailscale::here();
        let status = match &api {
            Some(api) => api.status().await.ok(),
            None => None,
        };
        match status.filter(|s| s.running) {
            Some(status) => {
                let ip = status
                    .me
                    .addresses
                    .iter()
                    .find(|a| a.is_ipv4())
                    .or(status.me.addresses.first())
                    .copied()
                    .context("Tailscale reports no address for this machine")?;
                tailnet = api.map(|api| (api, status.me));
                ip
            }
            // The local network or the open port: the helper listens
            // there (`pace_ssh::start` decides where, as it does for a
            // host that is no service).
            None if args.lan || args.open => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            None if wait_for_tailnet => {
                tracing::warn!(
                    "SSH listens only on this machine's tailnet address, and Tailscale is \
                     not connected: SSH starts when it is"
                );
                return Ok(None);
            }
            None => anyhow::bail!(
                "SSH listens only on this machine's tailnet address, and Tailscale is not \
                 running here. Start Tailscale, or sign in to the built-in one: `pace \
                 tailnet sign-in`"
            ),
        }
    };
    let plan = Plan {
        args: args.clone(),
        addr: SocketAddr::new(ip, args.ssh_port.unwrap_or(pace_ssh::DEFAULT_PORT)),
        identity: identity.clone(),
        fleet: fleet.clone(),
        // The owner's programs' folder: the service's pinned copy is the
        // service's to write.
        fleet_dir: FleetDir::default_path().unwrap_or_else(|_| fleet.path().to_path_buf()),
        gate,
        log,
        tailnet,
    };
    let addr = plan.addr;
    let stop = Arc::new(AtomicBool::new(false));
    let helper: Arc<Mutex<Option<Child>>> = Arc::default();
    let talk: Talk = Arc::default();
    *SERVING.lock().unwrap_or_else(|e| e.into_inner()) = Some(talk.clone());
    let runtime = tokio::runtime::Handle::current();
    let thread = {
        let (stop, helper, talk) = (stop.clone(), helper.clone(), talk.clone());
        std::thread::Builder::new()
            .name("ssh-helper".into())
            .spawn(move || keep_serving(&plan, &stop, &helper, &talk, &runtime))
            .context("cannot start the SSH thread")?
    };
    tracing::info!(
        "SSH on TCP {addr}: served by a helper running as the account the service was \
         installed for, while it is signed in; refused with the reason otherwise"
    );
    Ok(Some(Server {
        addr,
        stop,
        helper,
        talk,
        thread: Some(thread),
    }))
}

fn keep_serving(
    plan: &Plan,
    stop: &AtomicBool,
    slot: &Mutex<Option<Child>>,
    talk: &Mutex<Option<std::fs::File>>,
    runtime: &tokio::runtime::Handle,
) {
    let stopped = || stop.load(Ordering::SeqCst);
    let pause = |d: Duration| {
        let until = std::time::Instant::now() + d;
        while !stopped() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    // Read from the folder the install made; with none, nobody is the
    // owner and no helper is started.
    let owner = super::winservice::owner_sid();
    while !stopped() {
        let session = match owner.as_deref().map(console::owner_session) {
            Some(Ok(session)) => session,
            None => None,
            Some(Err(e)) => {
                tracing::warn!("cannot tell where the owner is signed in: {e}");
                pause(Duration::from_secs(5));
                continue;
            }
        };
        let (Some(owner), Some(session)) = (owner.as_deref(), session) else {
            // Signed in nowhere: callers are told why.
            let console = console::console_user_sid();
            let text = match &console {
                Ok(Some(_)) => policy::not_the_owner("shell or file access"),
                _ => policy::nobody_signed_in("shell or file access"),
            };
            let notice = match runtime.block_on(pace_ssh::notice::serve(
                plan.addr,
                &plan.identity,
                &text,
                plan.tailnet.clone(),
            )) {
                Ok(notice) => {
                    tracing::info!(
                        "no SSH while {}: SSH callers are told so and turned away",
                        if matches!(console, Ok(Some(_))) {
                            "only another account than the service's owner is signed in"
                        } else {
                            "nobody is signed in"
                        }
                    );
                    Some(notice)
                }
                Err(e) => {
                    tracing::warn!("cannot tell SSH callers why there is no shell: {e:#}");
                    None
                }
            };
            let signed_in = || {
                owner
                    .as_deref()
                    .is_some_and(|sid| matches!(console::owner_session(sid), Ok(Some(_))))
            };
            let then = console.ok().flatten();
            while !stopped()
                && !signed_in()
                && console::console_user_sid().is_ok_and(|now| now == then)
            {
                std::thread::sleep(Duration::from_millis(500));
            }
            if let Some(notice) = notice {
                runtime.block_on(notice.stop());
            }
            continue;
        };
        match console::spawn_owner(owner, session, Job::Ssh, plan.log.as_deref()) {
            Ok(child) => {
                let pipes = child.from.try_clone().and_then(|from| {
                    let to = child.to.try_clone()?;
                    Ok((BufReader::new(from), to))
                });
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
                if let Ok((mut from, to)) = pipes {
                    *talk.lock().unwrap_or_else(|e| e.into_inner()) = Some(to);
                    serve_through(plan, &mut from, talk);
                    drop(talk.lock().unwrap_or_else(|e| e.into_inner()).take());
                }
                drop(slot.lock().unwrap_or_else(|e| e.into_inner()).take());
                pause(Duration::from_secs(3));
            }
            Err(SpawnError::NobodySignedIn | SpawnError::NoConsole) => {
                pause(Duration::from_secs(1));
            }
            Err(SpawnError::Other(e)) => {
                tracing::warn!("cannot start the SSH helper: {e:#}");
                pause(Duration::from_secs(5));
            }
        }
    }
}

/// How long a certificate for the helper's key stands, and how often it
/// is renewed: as on Linux and macOS (`system::remote`).
const CERTIFICATE_FOR: Duration = Duration::from_secs(14 * 24 * 3600);
const RENEW_EVERY: Duration = Duration::from_secs(7 * 24 * 3600);

/// The device key's certificate for the helper's key, under this
/// computer's names in the roster. `None` while the roster does not list
/// this computer, when there is nothing to serve for.
fn certificate(plan: &Plan, shell_key: &[u8]) -> Option<Vec<u8>> {
    let own = plan.identity.fingerprint();
    let name = plan
        .fleet
        .load()
        .ok()
        .flatten()?
        .roster
        .member_with(&own)?
        .name
        .clone();
    let alias = format!("{name}{}", pace_ssh::key::HOST_ALIAS_SUFFIX);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    pace_ssh::key::sign_host_certificate(
        &pace_ssh::key::DeviceKey::of(&plan.identity),
        shell_key,
        &[&name, &alias],
        now.saturating_sub(pace_ssh::key::CERTIFICATE_BACKDATE),
        now + CERTIFICATE_FOR.as_secs(),
    )
    .map_err(|e| tracing::warn!("cannot vouch for the SSH helper's key: {e}"))
    .ok()
}

/// Ends the kept shells of the account the service was installed for, when
/// the service finds SSH off: a helper does it as that account, and nothing
/// else runs. While that account is signed in nowhere there are none, since
/// a holder lasts only as long as its session.
pub async fn end_kept_shells(why: &str) {
    let why = why.to_owned();
    let _ = tokio::task::spawn_blocking(move || {
        let Some(owner) = super::winservice::owner_sid() else {
            return;
        };
        let Ok(Some(session)) = console::owner_session(&owner) else {
            return;
        };
        let Ok(mut child) = console::spawn_owner(&owner, session, Job::Ssh, None) else {
            return;
        };
        if wire::send(&mut child.to, &Request::EndShells { why }, &[]).is_err() {
            return;
        }
        // It ends when it is done; one that hangs is ended with `child`.
        let Ok(mut from) = child.from.try_clone() else {
            return;
        };
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut from, &mut std::io::sink());
            let _ = done.send(());
        });
        let _ = wait.recv_timeout(Duration::from_secs(8));
    })
    .await;
}

/// Starts SSH in the helper and answers its questions until it ends.
fn serve_through(
    plan: &Plan,
    from: &mut BufReader<std::fs::File>,
    talk: &Mutex<Option<std::fs::File>>,
) {
    // One message at a time: the service's own thread may speak too.
    let say = |request: &Request, payload: &[u8]| {
        let mut talk = talk.lock().unwrap_or_else(|e| e.into_inner());
        talk.as_mut()
            .is_some_and(|to| wire::send(to, request, payload).is_ok())
    };
    // The helper's key, then a certificate for it. The device key signs
    // here and goes nowhere.
    let mut payload = Vec::new();
    if !say(&Request::ShellKey, &[]) {
        return;
    }
    let shell_key = match wire::recv::<Reply>(from, &mut payload) {
        Ok(Reply::ShellKey { point }) => point,
        Ok(Reply::Failed { message, .. }) => {
            tracing::warn!("SSH cannot start as the owner: {message}");
            return;
        }
        _ => return,
    };
    let Some(first) = certificate(plan, &shell_key) else {
        tracing::warn!(
            "SSH waits: the roster does not list this computer's key, so there is no name to \
             serve under"
        );
        std::thread::sleep(Duration::from_secs(5));
        return;
    };
    let start = Request::SshStart {
        host: plan.identity.fingerprint().to_string(),
        port: plan.addr.port(),
        loopback: plan.args.loopback.is_some_and(|ip| ip.is_loopback()),
        lan: plan.args.lan,
        open: plan.args.open,
        fleet_dir: plan.fleet_dir.display().to_string(),
        tailnet: pace_network::tailnet::Following {
            way: pace_network::tailnet::service_way(),
            connected: plan.tailnet.is_some(),
        },
    };
    if !say(&start, &first) {
        return;
    }
    // A new certificate before the old one runs out, for as long as this
    // helper serves.
    let (ended, ends) = std::sync::mpsc::channel::<()>();
    let (say, shell_key) = (&say, &shell_key);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
                ends.recv_timeout(RENEW_EVERY)
            {
                if let Some(renewed) = certificate(plan, shell_key)
                    && !say(&Request::SshRenew, &renewed)
                {
                    return;
                }
            }
        });
        answer(plan, from, &mut payload);
        drop(ended);
    });
}

/// What the helper says, until it ends.
fn answer(plan: &Plan, from: &mut BufReader<std::fs::File>, payload: &mut Vec<u8>) {
    loop {
        match wire::recv::<Reply>(from, payload) {
            Ok(Reply::Serving { addr, user }) => {
                tracing::info!("SSH on TCP {addr}, served as {user} by a helper in their session")
            }
            Ok(Reply::Ask(ask)) => {
                if let Some(gate) = &plan.gate {
                    ask.record(gate.as_ref());
                }
            }
            Ok(Reply::Logins { open }) => crate::connected::set_logins(open),
            Ok(Reply::Failed { message, .. }) => {
                tracing::warn!("SSH cannot start as the signed-in user: {message}");
                crate::connected::set_logins(Vec::new());
                return;
            }
            Ok(_) => {}
            // The helper ended: its user signed out, or SSH was stopped.
            Err(_) => {
                crate::connected::set_logins(Vec::new());
                return;
            }
        }
    }
}
