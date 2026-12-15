//! The host as a Windows service: what Windows' service manager needs of
//! it (`run`), and installing and removing it (`install`, `uninstall`).
//!
//! The service is `pace-host run --as-service`, as LocalSystem, started
//! with the computer and restarted by Windows if it stops. It keeps its
//! key, settings and fleet in `%ProgramData%\Pace Remote`
//! (`pace_network::machine`), and runs from `%ProgramFiles%\Pace Remote`,
//! which only administrators can write. See docs/architecture.md,
//! "Windows: the Service and Its Helpers".

use super::console::quote;
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicIsize, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, NO_ERROR},
        System::{
            Services::{
                ChangeServiceConfig2W, CloseServiceHandle, ControlService, CreateServiceW,
                DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
                QueryServiceStatusEx, RegisterServiceCtrlHandlerExW, SC_ACTION, SC_ACTION_RESTART,
                SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE, SC_STATUS_PROCESS_INFO,
                SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS,
                SERVICE_AUTO_START, SERVICE_CONFIG_DESCRIPTION, SERVICE_CONFIG_FAILURE_ACTIONS,
                SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, SERVICE_CONTROL_INTERROGATE,
                SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW,
                SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONS_FLAG, SERVICE_FAILURE_ACTIONSW,
                SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
                SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE, SERVICE_STATUS_PROCESS,
                SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW,
                SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW,
                StartServiceW,
            },
            Threading::CREATE_NO_WINDOW,
        },
    },
    core::{PCWSTR, PWSTR, w},
};

/// The service's name in Windows' service manager (`sc query`).
const NAME_W: PCWSTR = w!("PaceRemoteHost");
const DISPLAY_W: PCWSTR = w!("Pace Remote Host");

/// The folder the programs are copied to and the service runs from.
pub fn program_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into()))
        .join("Pace Remote")
}

/// What the installer writes in the machine's folder: whom the install is
/// for, and what it changed. Only SYSTEM and administrators can write it
/// (the owner may read it), and it is read only from a folder that
/// `pace_network::machine` trusts.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Marker {
    /// The account the service is installed for, as `DOMAIN\user`, for
    /// people to read.
    pub owner: String,
    /// That account's SID: what every decision uses.
    pub owner_sid: String,
    /// Whether the installer changed the Ctrl+Alt+Del policy to allow
    /// services, and the value it had before (`None`: not set), which
    /// `uninstall` puts back.
    #[serde(default)]
    pub sas_changed: bool,
    #[serde(default)]
    pub sas_before: Option<u32>,
    /// The fingerprint of the key the service holds, which its owner's
    /// programs cannot read from the key itself.
    #[serde(default)]
    pub host_key: String,
    /// The fleet the install pinned, if the computer was in one.
    #[serde(default)]
    pub fleet: Option<String>,
    /// When, in seconds since 1970.
    #[serde(default)]
    pub installed: u64,
    /// The key made to replace `host_key`, until an admin device signs it
    /// in (`pace_network::rekey`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_key: Option<String>,
}

/// The marker of the installed service, from the folder the install made.
pub fn marker() -> Option<Marker> {
    let dir = pace_network::machine::dir()?;
    serde_json::from_slice(&std::fs::read(dir.join(pace_network::machine::MARKER)).ok()?).ok()
}

/// The SID of the account the service is installed for.
pub fn owner_sid() -> Option<String> {
    marker().map(|m| m.owner_sid).filter(|sid| !sid.is_empty())
}

// ---- Running under the service manager -------------------------------

static STATUS: AtomicIsize = AtomicIsize::new(0);
static STOP: AtomicBool = AtomicBool::new(false);
type Body = Box<dyn FnOnce() -> anyhow::Result<()> + Send>;
static BODY: Mutex<Option<Body>> = Mutex::new(None);

fn report(state: SERVICE_STATUS_CURRENT_STATE, exit: u32) {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: exit,
        dwWaitHint: 10_000,
        ..Default::default()
    };
    let handle = SERVICE_STATUS_HANDLE(STATUS.load(Ordering::SeqCst) as *mut _);
    // SAFETY: the handle the service manager gave `service_main`, and a
    // status structure that outlives the call.
    let _ = unsafe { SetServiceStatus(handle, &status) };
}

unsafe extern "system" fn handler(
    control: u32,
    _event: u32,
    _data: *mut core::ffi::c_void,
    _context: *mut core::ffi::c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report(SERVICE_STOP_PENDING, 0);
            STOP.store(true, Ordering::SeqCst);
        }
        SERVICE_CONTROL_INTERROGATE => {}
        _ => {}
    }
    NO_ERROR.0
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    // SAFETY: a static name and a handler that lives as long as the
    // process.
    let Ok(handle) = (unsafe { RegisterServiceCtrlHandlerExW(NAME_W, Some(handler), None) }) else {
        return;
    };
    STATUS.store(handle.0 as isize, Ordering::SeqCst);
    report(SERVICE_RUNNING, 0);
    let body = BODY.lock().unwrap_or_else(|e| e.into_inner()).take();
    let result = match body {
        Some(body) => body(),
        None => Ok(()),
    };
    if let Err(e) = &result {
        tracing::error!("the service stopped: {e:#}");
    }
    // A stop that was not asked for counts as a failure, so Windows
    // starts the service again.
    report(
        SERVICE_STOPPED,
        u32::from(result.is_err() || !STOP.load(Ordering::SeqCst)),
    );
}

/// Runs `body` as the service Windows' service manager just started, and
/// returns when it has stopped. Fails at once when this process was not
/// started by the service manager.
pub fn run(body: impl FnOnce() -> anyhow::Result<()> + Send + 'static) -> anyhow::Result<()> {
    *BODY.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(body));
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(NAME_W.as_ptr().cast_mut()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: a table ending in an empty entry, alive until this returns,
    // which is when the service has stopped.
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }.context(
        "`run --as-service` is how Windows' service manager starts the host. To run it \
         yourself, leave --as-service out",
    )
}

/// Completes when the service manager asks the service to stop. Never,
/// in a process that is not the service.
pub async fn stop_requested() {
    loop {
        if STOP.load(Ordering::SeqCst) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

// ---- Asking the service manager ---------------------------------------

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle this value owns, closed once.
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

fn manager(access: u32) -> anyhow::Result<Handle> {
    // SAFETY: the local machine's manager, no strings.
    Ok(Handle(
        unsafe { OpenSCManagerW(None, None, access) }
            .context("cannot reach Windows' service manager")?,
    ))
}

fn open(access: u32) -> anyhow::Result<Option<Handle>> {
    let manager = manager(SC_MANAGER_CONNECT)?;
    // SAFETY: a live manager handle and a static name.
    match unsafe { OpenServiceW(manager.0, NAME_W, access) } {
        Ok(service) => Ok(Some(Handle(service))),
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(None),
        Err(e) => Err(e).context("cannot open the Pace Remote Host service"),
    }
}

/// Whether the service exists, and whether it is running.
pub fn state() -> Option<bool> {
    let service = open(SERVICE_QUERY_STATUS).ok()??;
    let mut status = SERVICE_STATUS::default();
    // SAFETY: a live handle and an out-pointer to a local.
    unsafe { QueryServiceStatus(service.0, &mut status) }.ok()?;
    Some(status.dwCurrentState == SERVICE_RUNNING)
}

pub fn installed() -> bool {
    state().is_some()
}

/// The running service's process, as Windows' service manager reports it.
/// Any account may ask, where only an administrator may open the process
/// itself: so an unelevated program (the app, through
/// `pace share`) can still tell that the service's host runs.
pub fn process_id() -> Option<u32> {
    let service = open(SERVICE_QUERY_STATUS).ok()??;
    let mut status = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0u32;
    // SAFETY: a live handle, and a buffer the size of the structure the
    // info level fills.
    unsafe {
        QueryServiceStatusEx(
            service.0,
            SC_STATUS_PROCESS_INFO,
            Some(std::slice::from_raw_parts_mut(
                (&mut status as *mut SERVICE_STATUS_PROCESS).cast::<u8>(),
                size_of::<SERVICE_STATUS_PROCESS>(),
            )),
            &mut needed,
        )
    }
    .ok()?;
    (status.dwCurrentState == SERVICE_RUNNING && status.dwProcessId != 0)
        .then_some(status.dwProcessId)
}

fn stop_and_wait() -> anyhow::Result<()> {
    let Some(service) = open(SERVICE_ALL_ACCESS)? else {
        return Ok(());
    };
    let mut status = SERVICE_STATUS::default();
    // SAFETY: a live handle and an out-pointer to a local. Failing
    // because it is not running is fine.
    let _ = unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) };
    let started = Instant::now();
    loop {
        // SAFETY: as above.
        unsafe { QueryServiceStatus(service.0, &mut status) }
            .context("cannot ask whether the service has stopped")?;
        if status.dwCurrentState == SERVICE_STOPPED {
            return Ok(());
        }
        if started.elapsed() > Duration::from_secs(30) {
            bail!("the service did not stop within 30 seconds");
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn start() -> anyhow::Result<()> {
    let service = open(SERVICE_ALL_ACCESS)?.context("the service is not installed")?;
    // SAFETY: a live handle; no arguments.
    unsafe { StartServiceW(service.0, None) }.context("Windows would not start the service")
}

/// Stops the service and starts it again.
pub fn restart() -> anyhow::Result<()> {
    stop_and_wait()?;
    start()
}

// ---- Installing --------------------------------------------------------

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Runs a Windows tool and returns what it printed, or its error.
fn tool(program: &str, args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .with_context(|| format!("cannot run {program}"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if !out.status.success() {
        bail!("{program} failed: {}", text.trim());
    }
    Ok(text)
}

/// The machine folder's owner and access list, made with it: SYSTEM and
/// Administrators in full, and the account it is for allowed to read the
/// folder and the files directly in it (the marker) and nothing more, so
/// that account can neither replace the folder nor rewrite the marker.
fn folder_sddl(owner: &str) -> String {
    format!(
        "O:BAG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OI;0x{:x};;;{owner})",
        pace_network::machine::OWNER_ON_FOLDER
    )
}

/// `service` inside it: the account it is for may read it and what is in
/// it (the app shows the host's log and what it says about itself), and
/// change none of it. Nothing the service writes as the system account
/// sits anywhere that account can change.
fn service_sddl(owner: &str) -> String {
    format!(
        "O:BAG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x{:x};;;{owner})",
        pace_network::machine::OWNER_ON_FOLDER
    )
}

/// `host` and `fleet` inside it: the account it is for may add, change and
/// delete what is inside (the app keeps the fleet there), but not
/// delete, rename or change the folder itself.
fn data_sddl(owner: &str) -> String {
    format!(
        "O:BAG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;0x1201bf;;;{owner})(A;OICIIO;0x1301bf;;;{owner})"
    )
}

/// `service\tailnet`: this computer's Tailscale identity, for the service
/// and administrators alone. Its owner's programs come in through the node's
/// door, and never read this.
const TAILNET_SDDL: &str = "O:BAG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

/// `service\\key`: the device key, for the service and administrators
/// alone. The owner's programs learn its fingerprint from the marker.
const KEY_SDDL: &str = TAILNET_SDDL;

/// Names in `service` that do not move to the owner's `host` folder as
/// they are: the service's node, which moves on its own terms; the device
/// key, which goes back as a key; and the pinned fleet, which goes back
/// as the owner's fleet.
const NOT_HOST_FILES: [&str; 6] = [
    pace_network::machine::TAILNET,
    pace_network::machine::TAILNET_DOOR,
    pace_network::machine::KEY,
    pace_network::machine::PINNED,
    // An approval to join a fleet, which means nothing past the service.
    "vouch.json",
    "allow-pin.json",
];

/// The files a key may be kept in, beside each other in a folder.
const KEY_FILES: [&str; 3] = ["device-key.pem", "device-key.json", "device-key.lock"];

/// Called as the service starts: the computer's Tailscale node is the
/// service's, kept where only it and administrators can read it, with a
/// door for the owner's programs.
pub fn serve_tailnet() {
    let Some(machine) = pace_network::machine::dir() else {
        return;
    };
    let service = machine.join(pace_network::machine::SERVICE);
    let home = service.join(pace_network::machine::TAILNET);
    if std::fs::symlink_metadata(&home).is_err()
        && let Err(e) = super::nofollow::make_dir(&home, TAILNET_SDDL)
    {
        tracing::warn!("cannot make the service's Tailscale folder: {e:#}");
        return;
    }
    pace_network::node::serve_door(pace_network::node::Door::File(
        service.join(pace_network::machine::TAILNET_DOOR),
    ));
    pace_network::tailnet::set_home(home);
}

/// Stops the node of the owner's own folder, so that two copies of one
/// device never run: asked with its token where this account can read it,
/// and ended by its process number where another administrator runs this.
fn stop_owners_node(from: &Path) {
    if pace_network::node::quit_blocking(from).is_ok() && !from.join("node.json").exists() {
        return;
    }
    let pid = super::nofollow::open_plain(&from.join("node.json"))
        .ok()
        .and_then(|file| serde_json::from_reader::<_, serde_json::Value>(file).ok())
        .and_then(|node| node.get("pid")?.as_u64());
    // Only if that number is still this program: a stale file's may by now
    // be anything.
    if let Some(pid) = pid {
        let _ = tool(
            "taskkill.exe",
            &[
                "/f",
                "/im",
                pace_network::node::PROGRAM,
                "/fi",
                &format!("PID eq {pid}"),
            ],
        );
    }
}

/// Moves this computer's built-in Tailscale from the owner's own folder to
/// the service's: its identity and the settings it signs in with go to
/// `service\tailnet`, where only the system and administrators read them.
/// The owner's own choice of Tailscale stays in their folder. The same
/// device, name and address.
fn move_tailnet_in(profile: &Path, machine: &Path) -> anyhow::Result<bool> {
    use super::nofollow::Copy;
    use pace_network::machine::{SERVICE, TAILNET};
    use pace_network::tailnet::{Settings, Use};
    let (local, _pins) = super::nofollow::pin_path(profile, &OWN_DATA[..2])?;
    let from = local.join(OWN_DATA[2]).join(TAILNET);
    if std::fs::symlink_metadata(&from).is_err() {
        return Ok(false);
    }
    let _from = super::nofollow::pin(&from, false)?;
    stop_owners_node(&from);
    let state = from.join("state");
    // Read from a handle that was checked: this is the owner's folder.
    let chose_app =
        read_settings(&from).is_some_and(|settings: Settings| settings.choice == Use::App);
    if chose_app || std::fs::symlink_metadata(state.join("tailscaled.state")).is_err() {
        return Ok(false);
    }
    let home = machine.join(SERVICE).join(TAILNET);
    if std::fs::symlink_metadata(home.join("state").join("tailscaled.state")).is_ok() {
        println!(
            "The service already holds a Tailscale device, so the one in {} was left there, \
             unused.",
            from.display()
        );
        return Ok(false);
    }
    let (mut kept, mut made) = (Vec::new(), Vec::new());
    let moved = super::nofollow::copy_tree(
        &from,
        &home,
        &Copy {
            only: Some(&["settings.json"]),
            private_to: None,
            skip: &[],
        },
        &mut kept,
        &mut made,
    )
    .and_then(|()| {
        super::nofollow::copy_tree(
            &state,
            &home.join("state"),
            &Copy {
                only: Some(&["tailscaled.state"]),
                private_to: None,
                skip: &[],
            },
            &mut kept,
            &mut made,
        )
    });
    if let Err(e) = moved {
        for copy in made {
            let _ = std::fs::remove_file(copy);
        }
        return Err(e.context("the built-in Tailscale was not moved"));
    }
    if let Err(e) = std::fs::remove_dir_all(&state) {
        println!(
            "Could not remove {} after moving it: {e}. Delete it, so that two copies of this \
             device never run.",
            state.display()
        );
    }
    Ok(true)
}

/// A tailnet folder's settings, from a handle that was checked.
fn read_settings(home: &Path) -> Option<pace_network::tailnet::Settings> {
    let file = super::nofollow::open_plain(&home.join("settings.json")).ok()?;
    serde_json::from_reader(file).ok()
}

/// Moves the service's Tailscale identity back to the owner's own folder,
/// theirs alone. A node already there stays. Where the service's node
/// came to sign in somewhere else than the owner's settings say, its
/// settings go back with it.
fn move_tailnet_out(machine: &Path, profile: &Path, owner: &str) -> anyhow::Result<bool> {
    use pace_network::machine::{SERVICE, TAILNET};
    let home = machine.join(SERVICE).join(TAILNET);
    if std::fs::symlink_metadata(home.join("state").join("tailscaled.state")).is_err() {
        return Ok(false);
    }
    // The owner's folders on the way, held as they were checked: each
    // name below leads where it led.
    let (to, _pins) = super::nofollow::pin_path(profile, OWN_DATA)?;
    let target = to.join(TAILNET);
    let _target = match std::fs::symlink_metadata(&target) {
        Ok(_) => Some(super::nofollow::pin(&target, false)?),
        Err(_) => None,
    };
    if std::fs::symlink_metadata(target.join("state").join("tailscaled.state")).is_ok() {
        return Ok(false);
    }
    if let (Some(theirs), Some(node)) = (read_settings(&target), read_settings(&home))
        && (theirs.control_url != node.control_url || theirs.hostname != node.hostname)
    {
        // Only the plain file that was read: never what a link names.
        if super::nofollow::open_plain(&target.join("settings.json")).is_ok() {
            let _ = std::fs::remove_file(target.join("settings.json"));
        }
    }
    let (mut kept, mut made) = (Vec::new(), Vec::new());
    let copy = super::nofollow::Copy {
        only: Some(&["state", "settings.json"]),
        private_to: Some(owner),
        skip: &[],
    };
    super::nofollow::copy_tree(&home, &target, &copy, &mut kept, &mut made).map_err(|e| {
        for copy in &made {
            let _ = std::fs::remove_file(copy);
        }
        e.context("the built-in Tailscale could not be moved back")
    })?;
    Ok(true)
}

/// Takes a newer roster from the owner's fleet folder, for as long as the
/// service runs: a change made on this computer reaches the service without
/// the network. Only a roster the root key the service pinned signed is
/// taken (`FleetDir::adopt`), so a fleet some program put in that folder
/// changes nothing here. Read without following a link: the folder is the
/// owner's.
pub fn take_owners_rosters(pinned: pace_network::fleet::FleetDir) {
    let spawned = std::thread::Builder::new()
        .name("owners-roster".into())
        .spawn(move || {
            let Some(machine) = pace_network::machine::dir() else {
                return;
            };
            let file = machine.join("fleet").join("roster.json");
            let mut seen = None::<String>;
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let Some(text) = read_plain(&file) else {
                    continue;
                };
                if seen.as_ref() == Some(&text) {
                    continue;
                }
                match pinned.adopt(&text) {
                    Ok(taken) => tracing::info!(
                        "took roster version {} from the owner's fleet folder",
                        taken.roster.version
                    ),
                    // Another fleet, if an administrator approved joining
                    // one.
                    Err(e) => {
                        if crate::hostkey::take_first_roster(&pinned, &text).is_none() {
                            tracing::debug!("left the owner's roster alone: {e}");
                        }
                    }
                }
                seen = Some(text);
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("cannot follow the owner's fleet folder: {e}");
    }
}

/// A small plain file's text, read from a handle that was checked not to
/// be a link.
fn read_plain(path: &Path) -> Option<String> {
    use std::io::Read;
    let file = super::nofollow::open_plain(path).ok()?;
    let mut text = String::new();
    file.take(1 << 20).read_to_string(&mut text).ok()?;
    Some(text)
}

/// Pins the fleet in the machine's `fleet` folder as the one the service
/// holds to, if it holds none yet: what a host reads to decide who is
/// admitted, checked as a host checks it. Its fleet's ID, if there is one.
fn pin_fleet(machine: &Path, owner_sid: &str) -> anyhow::Result<Option<String>> {
    use pace_network::{
        fleet::FleetDir,
        machine::{PINNED, PINNED_FILES, SERVICE},
    };
    let pinned = machine.join(SERVICE).join(PINNED);
    if std::fs::symlink_metadata(&pinned).is_err() {
        super::nofollow::make_dir(&pinned, &service_sddl(owner_sid))?;
    }
    let held = FleetDir::new(&pinned);
    if std::fs::symlink_metadata(pinned.join("root.pub")).is_err() {
        let from = machine.join("fleet");
        if std::fs::symlink_metadata(from.join("root.pub")).is_err() {
            return Ok(None);
        }
        let (mut kept, mut made) = (Vec::new(), Vec::new());
        let copied = super::nofollow::copy_tree(
            &from,
            &pinned,
            &super::nofollow::Copy {
                only: Some(&PINNED_FILES),
                private_to: None,
                skip: &[],
            },
            &mut kept,
            &mut made,
        )
        .and_then(|()| {
            held.load()
                .context("the fleet does not check out: its roster is not signed by its root key")
        });
        if let Err(e) = copied {
            for copy in made {
                let _ = std::fs::remove_file(copy);
            }
            return Err(e.context("nothing was pinned"));
        }
    }
    Ok(held.load()?.map(|fleet| fleet.id()))
}

/// What only one running host makes sense of, and stays behind.
const STATE_FILES: &[&str] = &[
    "host.lock",
    "host.pid",
    "service-state.json",
    "settings-running.json",
];

/// A file beside the programs saying the installer wrote the firewall
/// rules, so that `pace share off` leaves them.
const FIREWALL_BY_INSTALLER: &str = "firewall-by-installer";

/// What only the host itself writes, which lives in the machine folder's
/// `service` rather than in `host`, where its owner may change what is
/// inside (`pace_network::machine::service_dir`).
const SERVICE_FILES: &[&str] = &[
    "audit.jsonl",
    "host.log",
    "host.log.old",
    "update.json",
    "update.log",
    "witness",
];

/// `host` and `fleet` without what belongs in `service`, the key included.
fn without_service() -> Vec<&'static str> {
    STATE_FILES
        .iter()
        .chain(SERVICE_FILES)
        .chain(&KEY_FILES)
        .copied()
        .collect()
}

/// The owner's own data folder, `<profile>\AppData\Local\pace-remote`,
/// as the steps below the profile.
const OWN_DATA: &[&str] = &["AppData", "Local", "pace-remote"];

/// A machine folder this install made: removed if dropped before the
/// install finished with it.
struct MadeHere(PathBuf);

impl Drop for MadeHere {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Moves a folder that is not the install's out of the way, unused, and
/// says why: another account may have made it, and anything in it could
/// be theirs.
fn set_aside(machine: &Path, why: &str) -> anyhow::Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let stamp = pace_network::date_time(now).replace(':', ".");
    let aside = (1..)
        .map(|n| {
            machine.with_file_name(if n == 1 {
                format!("Pace Remote (set aside {stamp})")
            } else {
                format!("Pace Remote (set aside {stamp}, {n})")
            })
        })
        .find(|p| std::fs::symlink_metadata(p).is_err())
        .expect("some name is free");
    std::fs::rename(machine, &aside).with_context(|| {
        format!(
            "{} is here already and is not the folder an install makes ({why}), and it cannot \
             be moved out of the way. An administrator can look at it and delete it, then \
             install again",
            machine.display()
        )
    })?;
    println!(
        "{} was here already and is not the folder an install makes ({why}). Another account \
         could have put anything in it, so nothing in it is used: it was set aside as {}, and \
         a new one made. Look at it, then delete it.",
        machine.display(),
        aside.display()
    );
    Ok(())
}

/// Moves the owner's data from their own folder into the machine folder:
/// copied without following a link, and the originals removed only once
/// every copy is made. Whether there was anything to move.
fn move_in(
    profile: &Path,
    machine: &Path,
    kept: &mut Vec<String>,
) -> anyhow::Result<Option<PathBuf>> {
    let (local, _pins) = super::nofollow::pin_path(profile, &OWN_DATA[..2])?;
    let from = local.join(OWN_DATA[2]);
    if std::fs::symlink_metadata(&from).is_err() {
        return Ok(None);
    }
    let _from = super::nofollow::pin(&from, false)?;
    let parts: Vec<&str> = ["host", "fleet"]
        .into_iter()
        .filter(|part| std::fs::symlink_metadata(from.join(part)).is_ok())
        .collect();
    if parts.is_empty() {
        return Ok(None);
    }
    // The owner's `host` folder, held for as long as its files are worked
    // on and copied: not a junction, and not renamed or replaced meanwhile.
    let host = parts
        .contains(&"host")
        .then(|| super::nofollow::pin(&from.join("host"), false))
        .transpose()?;
    // The key was sealed for this account alone, which the service is
    // not: it moves as the file it used to be, into the folder only the
    // service and administrators read, and the service seals it for the
    // computer when it first reads it.
    if host.is_some() {
        pace_network::keystore::to_file(&from.join("host").join("device-key.pem")).context(
            "this computer's key is sealed for the account that set it up, and could not be \
             opened to hand it to the service: run this signed in as that account",
        )?;
    }
    let _to = super::nofollow::pin(machine, false)?;
    let theirs = without_service();
    let copy = super::nofollow::Copy {
        only: None,
        private_to: None,
        skip: &theirs,
    };
    let mut made = Vec::new();
    let copied = parts
        .iter()
        .try_for_each(|part| {
            super::nofollow::copy_tree(
                &from.join(part),
                &machine.join(part),
                &copy,
                kept,
                &mut made,
            )
        })
        // What the host wrote about itself goes to `service`.
        .and_then(|()| {
            super::nofollow::copy_tree(
                &from.join("host"),
                &machine.join(pace_network::machine::SERVICE),
                &super::nofollow::Copy {
                    only: Some(SERVICE_FILES),
                    private_to: None,
                    skip: STATE_FILES,
                },
                kept,
                &mut made,
            )
        })
        // The key, to where its owner's programs cannot read it.
        .and_then(|()| {
            let host = from.join("host");
            if std::fs::symlink_metadata(host.join("device-key.pem")).is_err() {
                return Ok(());
            }
            super::nofollow::copy_tree(
                &host,
                &machine
                    .join(pace_network::machine::SERVICE)
                    .join(pace_network::machine::KEY),
                &super::nofollow::Copy {
                    only: Some(&["device-key.pem"]),
                    private_to: None,
                    skip: &[],
                },
                kept,
                &mut made,
            )
        });
    drop(host);
    if let Err(e) = copied {
        for copy in made {
            let _ = std::fs::remove_file(copy);
        }
        return Err(e.context(format!(
            "nothing was moved: this computer's key and fleet are still in {}",
            from.display()
        )));
    }
    for part in parts {
        // std's remove_dir_all removes a link itself, never what it leads to.
        if let Err(e) = std::fs::remove_dir_all(from.join(part)) {
            println!(
                "Could not remove {} after copying it: {e}",
                from.join(part).display()
            );
        }
    }
    Ok(Some(from))
}

/// The service's pinned fleet folder, when it should go back in place of
/// the roster in the owner's: it is of the same fleet (the same root key,
/// or one the pinned roster succeeded). It first takes anything newer the
/// owner's folder holds, which its root key signed. `None` when the owner's
/// folder is of another fleet, or the service pinned none.
fn pinned_is_current(machine: &Path) -> Option<PathBuf> {
    use pace_network::{
        fleet::{FleetDir, RootPublic},
        machine::{PINNED, SERVICE},
    };
    let pinned = machine.join(SERVICE).join(PINNED);
    let held = FleetDir::new(&pinned);
    let fleet = held.load().ok()??;
    let own = machine.join("fleet");
    if let Some(root) = read_plain(&own.join("root.pub")) {
        let root = RootPublic::from_base64(root.trim()).ok()?;
        if root != fleet.root && !fleet.roster.ancestors().contains(&root.fleet_id()) {
            return None;
        }
        if let Some(roster) = read_plain(&own.join("roster.json")) {
            let _ = held.adopt(&roster);
        }
    }
    Some(pinned)
}

/// Leaves one key in the service's key folder: the new one if the roster
/// names it, else the old one, and the new one is dropped unused.
fn settle_keys(home: &Path, pinned: &Path) -> anyhow::Result<()> {
    use pace_network::{Identity, KeyUse, fleet::FleetDir, keystore};
    let (key, next) = (home.join("device-key.pem"), home.join(crate::hostkey::NEXT));
    let Some(new) = Identity::fingerprint_at(&next) else {
        return Ok(());
    };
    let named = FleetDir::new(pinned)
        .load()
        .ok()
        .flatten()
        .is_some_and(|fleet| fleet.roster.trusts_host(&new));
    if named || !Identity::exists(&key) {
        keystore::forget(&key).context("cannot delete the key the fleet replaced")?;
        // Opened first, so that a key that will not open stops this here.
        Identity::load_for(&next, KeyUse::Host)?;
        keystore::move_to(&next, &key).context("cannot put the new key in place")?;
    } else {
        keystore::forget(&next).context("cannot delete the unused new key")?;
    }
    Ok(())
}

/// Moves the data back into the owner's own folder, each file theirs
/// alone again, as it was before the service.
fn move_out(
    machine: &Path,
    profile: &Path,
    owner: &str,
    kept: &mut Vec<String>,
    made: &mut Vec<PathBuf>,
) -> anyhow::Result<PathBuf> {
    let (local, _pins) = super::nofollow::pin_path(profile, &OWN_DATA[..2])?;
    let to = local.join(OWN_DATA[2]);
    let copy = super::nofollow::Copy {
        only: None,
        private_to: Some(owner),
        skip: STATE_FILES,
    };
    let _from = super::nofollow::pin(machine, false)?;
    let service = machine.join(pace_network::machine::SERVICE);
    let key = service.join(pace_network::machine::KEY);
    settle_keys(&key, &service.join(pace_network::machine::PINNED))?;
    // The key was sealed for the computer: it goes back as a file that is
    // the owner's alone, and their own host seals it for their account
    // when it first reads it.
    pace_network::keystore::to_file(&key.join("device-key.pem"))
        .context("this computer's key could not be opened to move it back")?;
    let copied = (|| {
        // The owner's folder is made (or found) and held like the rest.
        let created = match std::fs::create_dir(&to) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(e) => {
                return Err(
                    anyhow::Error::from(e).context(format!("cannot create {}", to.display()))
                );
            }
        };
        let _to = super::nofollow::pin(&to, created)?;
        // The newest roster first: the one the service holds, when it is
        // of the fleet the owner's folder is of.
        let newest = pinned_is_current(machine);
        if let Some(pinned) = &newest {
            super::nofollow::copy_tree(
                pinned,
                &to.join("fleet"),
                &super::nofollow::Copy {
                    only: Some(&pace_network::machine::PINNED_FILES),
                    ..copy
                },
                kept,
                made,
            )?;
        }
        for part in ["host", "fleet"] {
            if std::fs::symlink_metadata(machine.join(part)).is_ok() {
                let skip: Vec<&str> = STATE_FILES
                    .iter()
                    .copied()
                    .chain(
                        (part == "fleet" && newest.is_some())
                            .then_some(pace_network::machine::PINNED_FILES)
                            .into_iter()
                            .flatten(),
                    )
                    .collect();
                let files = super::nofollow::Copy {
                    skip: &skip,
                    ..copy
                };
                super::nofollow::copy_tree(
                    &machine.join(part),
                    &to.join(part),
                    &files,
                    kept,
                    made,
                )?;
            }
        }
        // The key, the owner's alone again.
        if std::fs::symlink_metadata(key.join("device-key.pem")).is_ok() {
            super::nofollow::copy_tree(
                &key,
                &to.join("host"),
                &super::nofollow::Copy {
                    only: Some(&["device-key.pem"]),
                    ..copy
                },
                kept,
                made,
            )?;
        }
        // The host's own files go back beside the rest, where a host that
        // runs as its user keeps them.
        if std::fs::symlink_metadata(&service).is_ok() {
            let skip: Vec<&str> = STATE_FILES.iter().chain(&NOT_HOST_FILES).copied().collect();
            let host_files = super::nofollow::Copy {
                skip: &skip,
                ..copy
            };
            super::nofollow::copy_tree(&service, &to.join("host"), &host_files, kept, made)?;
        }
        anyhow::Ok(())
    })();
    if let Err(e) = copied {
        for copy in made.drain(..) {
            let _ = std::fs::remove_file(copy);
        }
        return Err(e.context(format!(
            "nothing was moved back: this computer's key and fleet are still in {}",
            machine.display()
        )));
    }
    Ok(to)
}

/// Whether `name` is one of the files a Windows build of Pace Remote puts
/// beside its programs: the only ones copied into the folder the service
/// runs from as the system account, so that no other library lying
/// beside a downloaded copy is ever loaded there.
fn is_ours(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    const FILES: &[&str] = &[
        "pace-host.exe",
        "pace.exe",
        "pace-remote.exe",
        "pace-viewer.exe",
        "pace-tailnet.exe",
        "sdl3.dll",
        "pace-display.dll",
        "pace-display.inf",
        "license.txt",
        "third_party_notices.md",
    ];
    FILES.contains(&name.as_str())
        || ((name.starts_with("avcodec-") || name.starts_with("avutil-")) && name.ends_with(".dll"))
        || crate::codec::library_file().is_some_and(|file| file.eq_ignore_ascii_case(&name))
}

/// Copies the programs beside this one into the protected folder, unless
/// this one already runs from it. Returns the host program there.
fn install_programs() -> anyhow::Result<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    let exe = std::env::current_exe().context("cannot find this program's own path")?;
    let from = exe.parent().context("this program has no folder")?;
    let to = program_dir();
    let name = exe.file_name().context("this program has no name")?;
    let same = |a: &Path, b: &Path| {
        a.canonicalize()
            .ok()
            .zip(b.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
    };
    if to.exists() && same(from, &to) {
        return Ok(to.join(name));
    }
    std::fs::create_dir_all(&to).with_context(|| format!("cannot create {}", to.display()))?;
    for entry in std::fs::read_dir(from)
        .with_context(|| format!("cannot read {}", from.display()))?
        .flatten()
    {
        let source = entry.path();
        if !entry.file_name().to_str().is_some_and(is_ours) {
            continue;
        }
        // Plain files only: a link is never followed into the folder the
        // service runs from.
        match std::fs::symlink_metadata(&source) {
            Ok(meta) if meta.is_file() && meta.file_attributes() & 0x400 == 0 => {}
            _ => continue,
        }
        let target = to.join(entry.file_name());
        std::fs::copy(&source, &target).with_context(|| {
            format!(
                "cannot copy {} to {} (is a program there still running?)",
                source.display(),
                target.display()
            )
        })?;
    }
    println!("Copied the programs to {}.", to.display());
    Ok(to.join(name))
}

pub struct Install {
    /// Options for `pace-host run`.
    pub run_args: Vec<String>,
    /// The owner, as `DOMAIN\user`; by default whoever runs the install.
    /// Their data is moved from their own profile, which Windows names.
    pub owner: Option<String>,
    /// The ports the firewall rules are for.
    pub port: u16,
    pub ssh_port: u16,
}

/// Installs the service and starts it. Needs an elevated process.
pub fn install(options: Install) -> anyhow::Result<()> {
    if !super::desktop::is_elevated() {
        bail!(
            "installing the service needs an administrator. Open a command prompt with Run as \
             administrator and run `pace share on` there, or turn on Keep \
             Sharing at the Sign-In and Lock Screen in the app. Without administrator rights, `pace share on \
             --task` installs the lesser mode: a task that starts at your sign-in"
        );
    }
    // This administrator's process works in the owner's folders, which the
    // owner (or the administrator's own programs, unelevated) may change:
    // Windows itself refuses the junctions they could put there.
    super::nofollow::refuse_other_accounts_junctions();
    let owner = match options.owner {
        Some(owner) => owner,
        None => {
            let user = std::env::var("USERNAME").context("USERNAME is not set")?;
            match std::env::var("USERDOMAIN") {
                Ok(domain) if !domain.is_empty() => format!("{domain}\\{user}"),
                _ => user,
            }
        }
    };
    // Everything from here on is decided by the account's SID and Windows'
    // own record of its profile, never by a path or a name in a file the
    // account could write.
    let owner_sid = super::nofollow::account_sid(&owner)?;
    let owner = pace_network::account_name_of(&owner_sid);
    let profile = super::nofollow::profile_of(&owner_sid)
        .with_context(|| format!("cannot install the service for {owner}"))?;

    // An earlier install's service lets go of the programs and the key,
    // and its Tailscale node of its program.
    stop_and_wait().context("cannot stop the service that is installed now")?;
    if let Some(home) = pace_network::machine::service_tailnet() {
        let _ = pace_network::node::quit_blocking(&home);
    }

    let program = install_programs()?;

    // The machine folder: the one an earlier install made for this owner,
    // or a new one. Anything else in its place is set aside, unused.
    let machine = pace_network::machine::path().context("Windows did not name %ProgramData%")?;
    use pace_network::machine::Folder;
    let reuse = match pace_network::machine::folder() {
        Folder::Trusted { owner: sid, .. } if sid == owner_sid => true,
        Folder::Trusted { owner: sid, .. } => bail!(
            "Pace Remote is already installed here as a service for {}. Remove it first \
             (`pace share off`, as an administrator), then install it for {owner}",
            pace_network::account_name_of(&sid)
        ),
        Folder::Untrusted { why, .. } => {
            set_aside(&machine, &why)?;
            false
        }
        Folder::Unreadable { .. } => {
            set_aside(
                &machine,
                "even an administrator may not read who may use it",
            )?;
            false
        }
        Folder::Absent => {
            if std::fs::symlink_metadata(&machine).is_ok() {
                set_aside(&machine, "no install's marker is in it")?;
            }
            false
        }
    };
    if !reuse {
        super::nofollow::make_dir(&machine, &folder_sddl(&owner_sid))?;
    }
    // A folder this install made, taken away again if it cannot finish:
    // one left without a marker would be set aside by the next install.
    let made = (!reuse).then(|| MadeHere(machine.clone()));
    for part in ["host", "fleet"] {
        let dir = machine.join(part);
        if std::fs::symlink_metadata(&dir).is_err() {
            super::nofollow::make_dir(&dir, &data_sddl(&owner_sid))?;
        }
    }
    // What only the host writes, which its owner may read and not change:
    // a folder they cannot swap for a link, since the folder around it
    // admits them to read only.
    let service = machine.join(pace_network::machine::SERVICE);
    if std::fs::symlink_metadata(&service).is_err() {
        super::nofollow::make_dir(&service, &service_sddl(&owner_sid))?;
    }
    let node_home = service.join(pace_network::machine::TAILNET);
    if std::fs::symlink_metadata(&node_home).is_err() {
        super::nofollow::make_dir(&node_home, TAILNET_SDDL)?;
    }
    let key_home = service.join(pace_network::machine::KEY);
    if std::fs::symlink_metadata(&key_home).is_err() {
        super::nofollow::make_dir(&key_home, KEY_SDDL)?;
    }
    let host_dir = machine.join("host");
    let mut marker = if reuse {
        marker().unwrap_or_default()
    } else {
        Marker::default()
    };
    marker.owner = owner.clone();
    marker.owner_sid = owner_sid.clone();

    // The data: moved once, so there is one device key and one roster.
    let mut kept = Vec::new();
    let moved = move_in(&profile, &machine, &mut kept)?;
    let moved_a_key = moved.is_some() && !reuse;
    if let Some(from) = moved {
        println!(
            "Moved this computer's key, settings and fleet from {} to {}.",
            from.display(),
            machine.display()
        );
        for path in &kept {
            println!("  Kept the file already at {path}; the one in the old place stays there.");
        }
    }

    // This computer's device on the tailnet moves as its key does.
    match move_tailnet_in(&profile, &machine) {
        Ok(true) => println!(
            "Moved this computer's Tailscale device to the service: the same device, name and \
             address, signed in with nobody at the computer."
        ),
        Ok(false) => {}
        Err(e) => println!(
            "The built-in Tailscale stays in {owner}'s folder: {e:#}. The service uses the \
             Tailscale app or the local network until it is moved."
        ),
    }

    // Ctrl+Alt+Del: allowed for services, once, remembering what was.
    if !marker.sas_changed && !super::sas::allowed() {
        match super::sas::allow() {
            Ok(before) => {
                marker.sas_changed = true;
                marker.sas_before = before;
                println!(
                    "Set Windows' policy so that a service may send Ctrl+Alt+Del \
                     (SoftwareSASGeneration: {} before, {} now). `pace share off` puts it back.",
                    before.map_or_else(|| "not set".to_owned(), |v| v.to_string()),
                    before.unwrap_or(0) | 1
                );
            }
            Err(e) => println!("Send Ctrl+Alt+Del will not work: {e:#}"),
        }
    }
    let write_marker = |marker: &Marker| -> anyhow::Result<()> {
        std::fs::write(
            machine.join(pace_network::machine::MARKER),
            serde_json::to_vec_pretty(marker)?,
        )
        .context("cannot write the machine's marker")
    };
    write_marker(&marker)?;
    // The folder is the install's now, marker and all.
    if let Some(made) = made {
        std::mem::forget(made);
    }
    // The programs that read the folder judge it as this does: say now if
    // they would not take it.
    match pace_network::machine::folder() {
        Folder::Trusted { owner: sid, .. } if sid == owner_sid => {}
        Folder::Trusted { .. } | Folder::Absent | Folder::Unreadable { .. } => {
            bail!(
                "{} was made, but its marker does not read back",
                machine.display()
            )
        }
        Folder::Untrusted { why, .. } => bail!(
            "{} was made, but the programs would not use it: {why}",
            machine.display()
        ),
    }
    // The fleet the service holds to from now on, and the key it serves
    // with: made here on a computer that had none, so that the marker can
    // name it. Only an administrator has got this far.
    marker.fleet = pin_fleet(&machine, &owner_sid)?;
    let key_path = key_home.join("device-key.pem");
    let key = pace_network::Identity::load_or_create_for(&key_path, pace_network::KeyUse::Host)
        .context("the service's key could not be kept")?;
    marker.host_key = key.fingerprint().to_string();
    // A key that was the owner's could have been copied by a program of
    // theirs. A new one takes over once an admin device signs it in; one no
    // roster names yet is simply replaced.
    let next_path = key_home.join(crate::hostkey::NEXT);
    let listed = pace_network::machine::pinned_fleet()
        .and_then(|dir| {
            pace_network::fleet::FleetDir::new(dir)
                .load()
                .ok()
                .flatten()
        })
        .is_some_and(|fleet| fleet.roster.trusts_host(&key.fingerprint()));
    if moved_a_key && listed {
        let next =
            pace_network::Identity::load_or_create_for(&next_path, pace_network::KeyUse::Host)
                .context("the service's new key could not be kept")?;
        marker.next_key = Some(next.fingerprint().to_string());
        println!(
            "Made this computer a new key ({}). Until an admin device signs it in, a copy of \
             the old one still works: on an admin device, run `pace rekey`.",
            next.fingerprint()
        );
    } else if moved_a_key {
        pace_network::keystore::forget(&key_path).context("cannot replace the service's key")?;
        marker.host_key =
            pace_network::Identity::load_or_create_for(&key_path, pace_network::KeyUse::Host)
                .context("the service's key could not be kept")?
                .fingerprint()
                .to_string();
    }
    if marker.installed == 0 {
        marker.installed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
    }
    write_marker(&marker)?;

    // The firewall: the stream's rule and SSH's, both tailnet only, so
    // turning SSH on later needs no administrator.
    let (port, ssh_port) = (options.port.to_string(), options.ssh_port.to_string());
    match tool(
        &program.to_string_lossy(),
        &[
            "firewall",
            "--add",
            "--port",
            &port,
            "--ssh",
            "--ssh-port",
            &ssh_port,
        ],
    ) {
        Ok(_) => println!(
            "Added Windows Firewall rules for UDP {port} and TCP {ssh_port}, from tailnet \
             addresses only."
        ),
        Err(e) => println!("The firewall rules were not added: {e:#}"),
    }

    // The service itself.
    let mut command = format!("{} run --as-service", quote(&program.to_string_lossy()));
    for arg in &options.run_args {
        command.push(' ');
        command.push_str(&quote(arg));
    }
    let command = wide(&command);
    let manager = manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
    if let Some(old) = open(SERVICE_ALL_ACCESS)? {
        // SAFETY: a live handle. The service is stopped.
        unsafe { DeleteService(old.0) }.context("cannot replace the service installed now")?;
    }
    // Deleting takes effect when the last handle closes; give it a moment.
    let started = Instant::now();
    let service = loop {
        // SAFETY: a live manager handle; every string is NUL-terminated
        // and outlives the call. No account means LocalSystem.
        let created = unsafe {
            CreateServiceW(
                manager.0,
                NAME_W,
                DISPLAY_W,
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                PCWSTR(command.as_ptr()),
                None,
                None,
                None,
                None,
                None,
            )
        };
        match created {
            Ok(service) => break Handle(service),
            Err(e) if started.elapsed() > Duration::from_secs(10) => {
                return Err(e).context("Windows would not create the service");
            }
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    };
    let mut description = wide(
        "Shares this computer's screen with your own devices over Tailscale, from the sign-in \
         screen on. Installed by pace share on.",
    );
    let description = SERVICE_DESCRIPTIONW {
        lpDescription: PWSTR(description.as_mut_ptr()),
    };
    // Started again 5 seconds after it stops by itself, however often.
    let mut actions = [SC_ACTION {
        Type: SC_ACTION_RESTART,
        Delay: 5000,
    }; 3];
    let failure = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 86_400,
        cActions: actions.len() as u32,
        lpsaActions: actions.as_mut_ptr(),
        ..Default::default()
    };
    let flag = SERVICE_FAILURE_ACTIONS_FLAG {
        fFailureActionsOnNonCrashFailures: true.into(),
    };
    // A service starts with none of this process's environment: the
    // administrator's choice of key store goes in its own.
    if let Some(store) = pace_network::keystore::choice() {
        tool(
            "reg.exe",
            &[
                "add",
                r"HKLM\SYSTEM\CurrentControlSet\Services\PaceRemoteHost",
                "/v",
                "Environment",
                "/t",
                "REG_MULTI_SZ",
                "/d",
                &format!("{}={store}", pace_network::keystore::VARIABLE),
                "/f",
            ],
        )
        .context("cannot hand the service the choice of key store")?;
    }
    // SAFETY: a live service handle, and structures of the kind each
    // information level takes, alive across the calls.
    unsafe {
        let _ = ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_DESCRIPTION,
            Some((&raw const description).cast()),
        );
        ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            Some((&raw const failure).cast()),
        )
        .context("cannot set how Windows restarts the service")?;
        let _ = ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
            Some((&raw const flag).cast()),
        );
        StartServiceW(service.0, None).context("Windows would not start the service")?;
    }
    println!("Installed the service \"Pace Remote Host\" and started it.");
    println!(
        "It starts with the computer, before anyone signs in, and Windows restarts it if it \
         stops. A viewer sees the sign-in screen, the lock screen and permission prompts."
    );
    println!(
        "It runs as the system account from {}.",
        program_dir().display()
    );
    println!(
        "SSH and its shells run as {owner} while {owner} is signed in; files and the \
         clipboard as whoever is signed in. None of it runs as the system \
         account, and all of it is refused while nobody is signed in."
    );
    println!(
        "Its data is in {}, for {owner} and administrators only.",
        machine.display()
    );
    println!(
        "Logs: {}",
        pace_network::machine::service_dir(&host_dir)
            .join("host.log")
            .display()
    );
    println!("Check on it: pace share");
    Ok(())
}

/// Copies the key, settings, fleet and Tailscale identity back to the
/// owner, leaving the machine folder whole: it is removed only after this
/// has worked. Returns what to tell the person.
fn hand_back(machine: &Path, owner_sid: &str) -> anyhow::Result<Vec<String>> {
    let owner = pace_network::account_name_of(owner_sid);
    let profile = super::nofollow::profile_of(owner_sid).with_context(|| {
        format!(
            "this computer's key and fleet could not be moved back to {owner}, and stay in {}",
            machine.display()
        )
    })?;
    let (mut kept, mut made) = (Vec::new(), Vec::new());
    let back = move_out(machine, &profile, owner_sid, &mut kept, &mut made)?;
    let mut said = Vec::new();
    match move_tailnet_out(machine, &profile, owner_sid) {
        Ok(true) => said.push(format!(
            "Moved this computer's Tailscale device back to {owner}: the same device, name and \
             address."
        )),
        Ok(false) => {}
        // All of it or none: the service keeps its key and goes on.
        Err(e) => {
            for copy in made {
                let _ = std::fs::remove_file(copy);
            }
            return Err(e);
        }
    }
    said.push(format!(
        "Moved this computer's key, settings and fleet back to {} ({owner}'s alone again): it \
         keeps its key and its place in the fleet.",
        back.display()
    ));
    said.extend(
        kept.iter()
            .map(|path| format!("  Kept the file already at {path}.")),
    );
    Ok(said)
}

/// Stops and removes the service, its firewall rules and its policy
/// change, and moves the data back to its owner or deletes it. The data
/// goes first: if that fails the service is started again.
pub fn uninstall(delete_data: bool) -> anyhow::Result<()> {
    if !super::desktop::is_elevated() {
        bail!(
            "removing the service needs an administrator. Open a command prompt with Run as \
             administrator and run `pace share off` there"
        );
    }
    // As for the install: the owner's folders are theirs to change.
    super::nofollow::refuse_other_accounts_junctions();
    stop_and_wait()?;
    // Its Tailscale node outlives it by moments, and stops before its
    // identity moves.
    let node_stopped = match pace_network::machine::service_tailnet() {
        Some(home) => pace_network::node::quit_blocking(&home),
        None => Ok(()),
    };
    use pace_network::machine::Folder;
    let folder = pace_network::machine::folder();
    // The data goes back first, while the service is only stopped. If that
    // fails the service is started again and nothing has been removed.
    let mut handed = Vec::new();
    if !delete_data && let Folder::Trusted { path, owner } = &folder {
        let back = node_stopped
            .map_err(|e| {
                anyhow::Error::from(e)
                    .context("the service's Tailscale did not stop, so its identity cannot move")
            })
            .and_then(|()| hand_back(path, owner));
        match back {
            Ok(lines) => handed = lines,
            Err(e) => {
                let again = match start() {
                    Ok(()) => "The service is running again, as it was.".to_owned(),
                    Err(back) => format!(
                        "The service is still installed, and did not start again ({back:#})."
                    ),
                };
                return Err(e.context(format!(
                    "the service was not removed, and nothing was deleted. {again} `pace share \
                     off --delete-data` deletes this computer's key and fleet instead"
                )));
            }
        }
    }
    if let Some(service) = open(SERVICE_ALL_ACCESS)? {
        // SAFETY: a live handle.
        unsafe { DeleteService(service.0) }.context("Windows would not remove the service")?;
        println!("Stopped and removed the service \"Pace Remote Host\".");
    }
    let exe = std::env::current_exe().context("cannot find this program's own path")?;
    // Rules the installer wrote stay for as long as the programs are here:
    // this computer may be shared at sign-in next, and its uninstaller
    // removes them.
    if exe.with_file_name(FIREWALL_BY_INSTALLER).is_file() {
        println!("Kept the Windows Firewall rules the installer added.");
    } else {
        match tool(&exe.to_string_lossy(), &["firewall", "--remove"]) {
            Ok(_) => println!("Removed its Windows Firewall rules."),
            Err(e) => println!("The firewall rules were not removed: {e:#}"),
        }
    }
    let after = || {
        println!(
            "The programs are still in {}; delete that folder to remove them.",
            program_dir().display()
        )
    };
    let machine = match folder {
        Folder::Trusted { path, .. } => path,
        Folder::Untrusted { path, why } => {
            println!(
                "{} was left as it is: it is not the folder an install makes ({why}), so \
                 nothing in it was used, moved back or deleted. An administrator can look at \
                 it and delete it.",
                path.display()
            );
            after();
            return Ok(());
        }
        Folder::Unreadable { path } => {
            println!(
                "{} was left as it is: not even an administrator may read who may use it, so \
                 it is not the folder an install makes, and nothing in it was used, moved back \
                 or deleted. An administrator can take it over, look at it and delete it.",
                path.display()
            );
            after();
            return Ok(());
        }
        Folder::Absent => {
            after();
            return Ok(());
        }
    };
    // Read only from the folder the install made, which only SYSTEM and
    // administrators can write.
    let marker = marker();
    if let Some(marker) = marker.as_ref().filter(|m| m.sas_changed) {
        match super::sas::restore(marker.sas_before) {
            Ok(()) => println!("Put Windows' Ctrl+Alt+Del policy back as it was."),
            Err(e) => println!("{e:#}"),
        }
    }
    for line in handed {
        println!("{line}");
    }
    // The marker goes with the folder, and only now: until the data is
    // back where the owner's programs look, they keep looking here. std's
    // remove_dir_all removes a link itself, never what it leads to.
    match std::fs::remove_dir_all(&machine) {
        Ok(()) => println!("Removed {}.", machine.display()),
        Err(e) => println!("Could not remove {}: {e}", machine.display()),
    }
    after();
    Ok(())
}
