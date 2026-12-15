//! The owner's helper: `pace-host helper`, run by the account the system
//! service was installed for (as their own service, started with the
//! computer), and by no one else.
//!
//! It does what is that person's and nothing more: their shells and files
//! (the whole SSH and SFTP server, with a key of its own), the clipboard
//! and sound of their desktop, and a file a viewer dropped. It runs with
//! the owner's
//! rights and none of the service's: it never holds the device key.
//!
//! It listens on a socket in a folder that belongs to the owner, so no
//! other account can listen there in its place, and answers only the
//! service's account (the kernel says who connected). Each connection is
//! one job, named by its first message.

use super::{
    Places, fdpass,
    jobs::{self, Desk},
};
use crate::windows::wire::{self, Ask};
use anyhow::Context;
use pace_network::{Fingerprint, Identity, fleet::FleetDir};
use pace_ssh::gate::{Caller, Recorder};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufReader, Read},
    net::IpAddr,
    os::{
        fd::OwnedFd,
        unix::net::{UnixListener, UnixStream},
    },
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

/// What a connection from the service is for: its first message.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum Hello {
    /// The one long connection: settings, the roster, SSH.
    Control,
    /// The owner's files.
    Files,
    /// A job on the owner's desktop, done in a process of its own.
    Desk(Desk),
}

/// SSH as the service asks for it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SshPlan {
    pub port: u16,
    /// A loopback address to listen on instead of the tailnet's, for a
    /// trial run.
    pub loopback: Option<IpAddr>,
    /// Also on the local network, and on every address for a port opened
    /// to the internet: the host's settings (`pace_network::reach`).
    #[serde(default)]
    pub lan: bool,
    #[serde(default)]
    pub open: bool,
    /// The host's device key in the roster, which the helper serves for.
    pub host: String,
    /// The certificate that key signed for the helper's own.
    #[serde(with = "base64_bytes")]
    pub certificate: Vec<u8>,
    /// The tailnet the service is on, the only one SSH may use.
    pub tailnet: pace_network::tailnet::Following,
}

mod base64_bytes {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&hex::encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        hex::decode(String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// What the service says on the control connection.
#[derive(Debug, Serialize, Deserialize)]
pub enum ToHelper {
    /// The newest roster the service holds.
    Roster { signed: String },
    /// Serve SSH this way, or stop. With `off`, SSH was turned off: the
    /// open sessions and the kept shells end too, each told why.
    Ssh {
        plan: Option<SshPlan>,
        #[serde(default)]
        off: Option<String>,
    },
    /// Who the connected sign shows now.
    Sign { people: Vec<crate::sign::Person> },
    /// The person chose Disconnect for this SSH login.
    EndLogin { id: u64 },
}

/// What the helper says on the control connection.
#[derive(Debug, Serialize, Deserialize)]
pub enum FromHelper {
    Hello {
        user: String,
        home: String,
        /// The public point of the key the helper serves SSH with.
        #[serde(with = "base64_bytes")]
        shell_key: Vec<u8>,
    },
    /// The owner's settings file, whenever it changes; `None` for none.
    Settings {
        text: Option<String>,
    },
    Serving {
        addr: String,
    },
    SshFailed {
        message: String,
    },
    /// What a device did over SSH, for the service's audit log.
    Ask(Ask),
    /// The roster in the owner's own fleet folder, whenever it changes:
    /// a change the owner made on this computer reaches the service
    /// without the network. The service takes it only if the root key it
    /// pinned signed it and it is newer.
    Roster {
        signed: String,
    },
    /// Whether the owner's screen is locked (macOS, where only a program
    /// in the owner's session can tell).
    Locked {
        locked: bool,
    },
    /// The SSH logins open now, whenever they change: the service keeps
    /// the one list of who is connected.
    Logins {
        open: Vec<pace_ssh::gate::OpenLogin>,
    },
    /// The person at the computer chose Disconnect on the sign.
    EndPerson {
        id: String,
    },
    /// Where the agents' chips are on the screen (`crate::sign::Said::Chips`).
    Chips {
        chips: Vec<[i32; 4]>,
    },
}

/// Reads one message of the control connection: a header and nothing
/// after it, of a size a settings file or a roster fits in. Either side
/// may be handed anything by the other, and neither sets aside memory on
/// the other's say-so.
pub fn recv_control<T: for<'de> Deserialize<'de>>(input: &mut impl Read) -> std::io::Result<T> {
    let invalid =
        |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_owned());
    let mut lengths = [0u8; 8];
    input.read_exact(&mut lengths)?;
    let header = u32::from_le_bytes(lengths[..4].try_into().expect("four bytes")) as usize;
    let body = u32::from_le_bytes(lengths[4..].try_into().expect("four bytes"));
    if header > 1 << 20 || body != 0 {
        return Err(invalid("a control message of the wrong shape"));
    }
    let mut json = vec![0u8; header];
    input.read_exact(&mut json)?;
    serde_json::from_slice(&json).map_err(|e| invalid(&e.to_string()))
}

/// `pace-host helper`: serves until the socket closes. Ends at once, in
/// good order, for any account that is not the owner, and when no system
/// service is installed.
pub fn run(root: Option<&Path>) -> anyhow::Result<()> {
    let places = match root {
        Some(root) => Places::under(root),
        None => Places::system(),
    };
    let Some(marker) = places.read_marker() else {
        println!("No system service is installed on this computer: nothing to help.");
        return Ok(());
    };
    if marker.owner_uid != super::my_uid() {
        // Every account's service manager starts this; only the owner's
        // copy stays.
        return Ok(());
    }
    // SSH is served from here, and on the built-in Tailscale that is through
    // the door of the node the service holds.
    if let Ok(fleet) = FleetDir::default_path() {
        pace_network::tailnet::set_home(pace_network::tailnet::home_beside(&fleet));
    }
    // No tailnet at all until the service names one: never the Tailscale
    // app by default, which may be on another tailnet.
    pace_network::tailnet::set_following(pace_network::tailnet::ServiceWay::Neither);
    // On a Mac the helper is what reads the owner's screen, so its grants
    // are the ones `pace doctor` reports.
    #[cfg(target_os = "macos")]
    if let Ok(data) = pace_network::standin::data_root() {
        crate::macos::grants::keep(data.join("host"));
        crate::macos::ask_accessibility_once(&data.join("host"));
    }
    let service_uid = service_uid(&places)?;
    let path = places.helper();
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).with_context(|| {
        format!(
            "cannot listen at {} (the folder is made when the system service is installed)",
            path.display()
        )
    })?;
    // The folder lets in only the owner and the service's account; the
    // socket itself is then open to whoever got that far.
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666));
    }
    tracing::info!(
        "helping this computer's system service as {} (answering user {service_uid} only)",
        marker.owner
    );
    for conn in listener.incoming() {
        let Ok(conn) = conn else {
            continue;
        };
        // Who connected is the kernel's word. Anyone but the service is
        // not answered.
        match fdpass::peer_uid(&conn) {
            Ok(uid) if super::policy::is_peer(uid, service_uid) => {}
            Ok(uid) => {
                tracing::warn!("turned away user {uid}: only the system service is answered");
                continue;
            }
            Err(_) => continue,
        }
        let places = places.clone();
        let _ = std::thread::Builder::new()
            .name("helper-job".into())
            .spawn(move || {
                if let Err(e) = jobs::ended(serve(conn, &places)) {
                    tracing::warn!("a job for the system service failed: {e:#}");
                }
            });
    }
    Ok(())
}

/// The account the service runs as: its own on Linux, root on macOS, and
/// in a trial run whoever runs both.
fn service_uid(places: &Places) -> anyhow::Result<u32> {
    if !places.real() {
        return Ok(super::my_uid());
    }
    #[cfg(target_os = "linux")]
    {
        super::keeper::uid_of(super::ACCOUNT)
            .with_context(|| format!("this computer has no account named {}", super::ACCOUNT))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(0)
    }
}

/// One connection to the login window's helper (macOS): only the screen,
/// input and the pointer are done there, and nothing else is answered.
#[cfg(target_os = "macos")]
pub fn serve_desk_only(conn: UnixStream) -> anyhow::Result<()> {
    let mut payload = Vec::new();
    match wire::recv::<Hello>(&mut &conn, &mut payload)? {
        Hello::Desk(job @ (Desk::Capture | Desk::Input | Desk::Pointer)) => {
            desk(conn, job, &Places::system())
        }
        other => anyhow::bail!("the login window's helper was asked for {other:?}"),
    }
}

fn serve(conn: UnixStream, places: &Places) -> anyhow::Result<()> {
    // The first message is read byte for byte, with nothing read ahead:
    // what follows it may come with files attached, which only the read
    // that expects them receives.
    let mut payload = Vec::new();
    let hello = wire::recv::<Hello>(&mut &conn, &mut payload)?;
    match hello {
        Hello::Control => control(BufReader::new(conn.try_clone()?), conn),
        Hello::Files => jobs::files(
            &mut BufReader::new(conn.try_clone()?),
            &mut std::io::BufWriter::new(conn),
        ),
        Hello::Desk(job) => desk(conn, job, places),
    }
}

/// The owner's desktop, as their own session manager knows it: a helper
/// that started with the computer has none of this in its own
/// environment, and a desktop comes and goes while it runs.
fn desktop_environment() -> Vec<(String, String)> {
    #[cfg(target_os = "linux")]
    {
        const NAMES: [&str; 7] = [
            "DISPLAY",
            "XAUTHORITY",
            "WAYLAND_DISPLAY",
            "XDG_CURRENT_DESKTOP",
            "XDG_SESSION_TYPE",
            "DBUS_SESSION_BUS_ADDRESS",
            "XDG_RUNTIME_DIR",
        ];
        if pace_network::standin::only() {
            return Vec::new();
        }
        let out = match std::process::Command::new("systemctl")
            .args(["--user", "show-environment"])
            .output()
        {
            Ok(out) if out.status.success() => out,
            _ => return Vec::new(),
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| line.split_once('='))
            .filter(|(name, _)| NAMES.contains(name))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}

/// Runs one desktop job in a process of its own, with the connection as
/// its standard input and output, and waits for it.
fn desk(conn: UnixStream, job: Desk, places: &Places) -> anyhow::Result<()> {
    let exe = std::env::current_exe().context("cannot find this program's own path")?;
    let mut command = std::process::Command::new(exe);
    command.args(["helper-job", job.name()]);
    let _ = places;
    // The session manager's word replaces this helper's own, which may be
    // a desktop's that ended. When it cannot be asked (it restarts as a
    // package is installed), the helper's own is the best there is: a job
    // with no desktop at all would answer for the rest of its life that
    // there is none.
    let desktop = desktop_environment();
    if !desktop.is_empty() {
        for name in ["DISPLAY", "XAUTHORITY", "WAYLAND_DISPLAY"] {
            command.env_remove(name);
        }
        command.envs(desktop);
    }
    command
        .stdin(OwnedFd::from(conn.try_clone()?))
        .stdout(OwnedFd::from(conn));
    let status = command.status().context("cannot start a desktop job")?;
    anyhow::ensure!(
        status.success(),
        "the {} job ended with {status}",
        job.name()
    );
    Ok(())
}

/// The service, told over the control connection what a device did.
struct ServiceGate {
    out: Arc<Mutex<UnixStream>>,
}

impl Recorder for ServiceGate {
    fn device(&self, key: Fingerprint, caller: &Caller, action: &str, detail: &str) {
        // The service writes the audit log; this process only tells it.
        let _ = wire::send(
            &mut *self.out.lock().unwrap_or_else(|e| e.into_inner()),
            &FromHelper::Ask(Ask {
                key: key.to_string(),
                label: caller.label.clone(),
                action: action.to_owned(),
                detail: detail.to_owned(),
            }),
            &[],
        );
    }
}

/// Whether the owner has a switch on ("ssh"), read from the owner's own
/// settings file at the moment it matters: whether SSH is served at all
/// is the owner's own switch, and the helper obeys it itself, whatever a
/// service that has been taken over asks.
pub fn owner_has_on(name: &str) -> bool {
    let Ok(root) = pace_network::standin::data_root() else {
        return false;
    };
    crate::settings::load(&root.join("host")).is_ok_and(|file| {
        crate::settings::Resolved::new(&file, &crate::settings::Values::new()).bool(name)
    })
}

/// Ends the owner's kept shells, which a process of the owner's own holds
/// apart from this helper (`pace_ssh::hold`).
fn end_kept_shells(fleet: &FleetDir, why: &str) {
    if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        runtime.block_on(pace_ssh::end_kept_shells_in(fleet, why));
    }
}

/// The control connection: the owner's settings go to the service, the
/// roster comes back, and SSH is served as the service plans it.
fn control(mut input: BufReader<UnixStream>, conn: UnixStream) -> anyhow::Result<()> {
    let root = pace_network::standin::data_root()?;
    let data_dir = root.join("host");
    std::fs::create_dir_all(&data_dir)
        .with_context(|| format!("cannot create {}", data_dir.display()))?;
    let fleet = FleetDir::new(FleetDir::default_path()?);
    // A key of the helper's own for SSH: the device key stays with the
    // service, which signs a certificate for this one.
    let shell =
        Identity::load_or_create_for(&data_dir.join("shell-key.pem"), pace_network::KeyUse::Host)?;
    let point = shell.point().to_vec();
    let out = Arc::new(Mutex::new(conn));
    let tell = |message: &FromHelper| {
        wire::send(
            &mut *out.lock().unwrap_or_else(|e| e.into_inner()),
            message,
            &[],
        )
    };
    tell(&FromHelper::Hello {
        user: std::env::var("USER").unwrap_or_default(),
        home: dirs::home_dir()
            .map(|h| h.display().to_string())
            .unwrap_or_default(),
        shell_key: point,
    })?;
    // The owner's settings, now and whenever the file changes.
    {
        let (out, data_dir, kept) = (out.clone(), data_dir.clone(), fleet.clone());
        std::thread::Builder::new()
            .name("helper-settings".into())
            .spawn(move || {
                let mut sent: Option<Option<String>> = None;
                let mut refused: Option<String> = None;
                loop {
                    // Read as `pace share` reads it: a file another user
                    // could have written is refused, and the service keeps
                    // what it was last sent. Forwarded, it would become
                    // the service's own private file.
                    let text = match crate::settings::read_checked(&data_dir) {
                        Ok(text) => {
                            refused = None;
                            Some(text)
                        }
                        Err(e) => {
                            let why = format!("{e:#}");
                            if refused.as_ref() != Some(&why) {
                                tracing::warn!(
                                    "{why}. The system service keeps the settings it had"
                                );
                                refused = Some(why);
                            }
                            None
                        }
                    };
                    if let Some(text) = text
                        && sent.as_ref() != Some(&text)
                    {
                        // The owner's own switch, read here and now: with
                        // SSH off no device may reach a kept shell, so
                        // none is left running. The service is not asked:
                        // as it starts it does not know these settings
                        // yet, and would take SSH for off.
                        if !owner_has_on("ssh") {
                            end_kept_shells(
                                &kept,
                                "SSH is switched off in this computer's own settings",
                            );
                        }
                        let told = wire::send(
                            &mut *out.lock().unwrap_or_else(|e| e.into_inner()),
                            &FromHelper::Settings { text: text.clone() },
                            &[],
                        );
                        if told.is_err() {
                            return;
                        }
                        sent = Some(text);
                    }
                    std::thread::sleep(Duration::from_secs(2));
                    if out
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .peer_addr()
                        .is_err()
                    {
                        return;
                    }
                }
            })?;
    }
    // The owner's own roster, now and whenever it changes.
    {
        let (out, fleet) = (out.clone(), fleet.clone());
        std::thread::Builder::new()
            .name("helper-roster".into())
            .spawn(move || {
                let mut sent: Option<String> = None;
                loop {
                    if let Ok(Some(current)) = fleet.load()
                        && sent.as_ref() != Some(&current.digest())
                    {
                        // Every roster held: one signed apart from the
                        // newest is part of what the fleet says.
                        for signed in current.documents() {
                            let told = wire::send(
                                &mut *out.lock().unwrap_or_else(|e| e.into_inner()),
                                &FromHelper::Roster {
                                    signed: signed.to_owned(),
                                },
                                &[],
                            );
                            if told.is_err() {
                                return;
                            }
                        }
                        sent = Some(current.digest());
                    }
                    std::thread::sleep(Duration::from_secs(2));
                    if out
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .peer_addr()
                        .is_err()
                    {
                        return;
                    }
                }
            })?;
    }
    // Whether the owner's screen is locked, now and whenever it changes.
    #[cfg(target_os = "macos")]
    {
        let out = out.clone();
        std::thread::Builder::new()
            .name("helper-lock".into())
            .spawn(move || {
                let mut said = None;
                loop {
                    let locked = crate::macos::screen_locked();
                    if said != Some(locked) {
                        let told = wire::send(
                            &mut *out.lock().unwrap_or_else(|e| e.into_inner()),
                            &FromHelper::Locked { locked },
                            &[],
                        );
                        if told.is_err() {
                            return;
                        }
                        said = Some(locked);
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            })?;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let gate: Arc<dyn Recorder> = Arc::new(ServiceGate { out: out.clone() });
    let mut server: Option<pace_ssh::Server> = None;
    // The logins open here, now and at each change. A service that comes
    // back after a restart hears the ones that outlived it.
    {
        let out = out.clone();
        let mut logins = pace_ssh::gate::watch_logins();
        runtime.spawn(async move {
            loop {
                let open = logins.borrow_and_update().clone();
                let told = wire::send(
                    &mut *out.lock().unwrap_or_else(|e| e.into_inner()),
                    &FromHelper::Logins { open },
                    &[],
                );
                if told.is_err() || logins.changed().await.is_err() {
                    return;
                }
            }
        });
    }
    // The desktop's consent, asked once while someone is at it: what the
    // service shows through this helper must not wait on a dialog later.
    #[cfg(target_os = "linux")]
    if let Ok(root) = pace_network::standin::data_root() {
        crate::wayland::consent::ask_once_in_background(root.join("host"), desktop_environment);
    }
    // The sign, in the owner's own session.
    let sign = {
        let out = out.clone();
        crate::sign::Pump::start(
            crate::sign::own_session(desktop_environment),
            Box::new(move |said| match said {
                crate::sign::Said::End(id) => {
                    let _ = wire::send(
                        &mut *out.lock().unwrap_or_else(|e| e.into_inner()),
                        &FromHelper::EndPerson { id },
                        &[],
                    );
                }
                crate::sign::Said::Surface(surface) => crate::sign::note_surface(&surface),
                crate::sign::Said::Chips(chips) => {
                    let _ = wire::send(
                        &mut *out.lock().unwrap_or_else(|e| e.into_inner()),
                        &FromHelper::Chips { chips },
                        &[],
                    );
                }
            }),
        )
    };
    loop {
        match recv_control::<ToHelper>(&mut input) {
            Ok(ToHelper::Sign { people }) => sign.show(people),
            Ok(ToHelper::EndLogin { id }) => {
                pace_ssh::gate::end_login(id);
            }
            Ok(ToHelper::Roster { signed }) => {
                // Checked against the root key the owner's own folder
                // holds, as any device checks a roster it is handed; one
                // that is not newer, or not that fleet's, changes nothing.
                if fleet.load().ok().flatten().is_some() {
                    let _ = fleet.adopt(&signed);
                }
            }
            Ok(ToHelper::Ssh { plan, off }) => {
                match (server.take(), &off) {
                    // Open sessions and kept shells go on; only the
                    // listening stops.
                    (Some(old), None) => runtime.block_on(old.stop()),
                    (Some(old), Some(_)) => runtime.block_on(old.stop_all()),
                    (None, _) => {}
                }
                // Turned off: the kept shells are the owner's, held by a
                // process of the owner's, and end here.
                if let Some(why) = &off {
                    runtime.block_on(pace_ssh::end_kept_shells_in(&fleet, why));
                }
                let Some(plan) = plan else {
                    continue;
                };
                // SSH is served as the owner, so it is the owner's own
                // switch that turns it on, not the service's plan.
                if !owner_has_on("ssh") {
                    runtime.block_on(pace_ssh::end_kept_shells_in(
                        &fleet,
                        "SSH is switched off in this computer's own settings",
                    ));
                    tell(&FromHelper::SshFailed {
                        message: "SSH is switched off in this computer's own settings".to_owned(),
                    })?;
                    continue;
                }
                // The service's tailnet or none. While its door does not
                // answer nothing is served, and the service asks again.
                if let Err(why) = runtime.block_on(pace_network::tailnet::follow(plan.tailnet)) {
                    tracing::warn!("SSH is {why}");
                    tell(&FromHelper::SshFailed { message: why })?;
                    continue;
                }
                let started = (|| {
                    let host: Fingerprint = plan
                        .host
                        .parse()
                        .map_err(|_| anyhow::anyhow!("the service named no host key"))?;
                    let args = pace_ssh::SshArgs {
                        ssh: true,
                        ssh_port: Some(plan.port),
                        loopback: plan.loopback,
                        lan: plan.lan,
                        open: plan.open,
                    };
                    runtime.block_on(pace_ssh::start_for(
                        &args,
                        &shell,
                        Some(pace_ssh::Behalf {
                            host,
                            certificate: plan.certificate.clone(),
                        }),
                        &fleet,
                        true,
                        Some(gate.clone()),
                    ))
                })();
                match started {
                    Ok(Some(started)) => {
                        tell(&FromHelper::Serving {
                            addr: started.addr.to_string(),
                        })?;
                        server = Some(started);
                    }
                    Ok(None) => tell(&FromHelper::SshFailed {
                        message: "Tailscale is not connected yet".to_owned(),
                    })?,
                    Err(e) => tell(&FromHelper::SshFailed {
                        message: format!("{e:#}"),
                    })?,
                }
            }
            // The service went away (it restarts for an update): no new
            // login is taken until it is back, and what is open goes on.
            Err(_) => {
                if let Some(old) = server.take() {
                    runtime.block_on(old.stop());
                }
                return Ok(());
            }
        }
    }
}
