//! Everything slow: reading the fleet, asking Tailscale, talking to hosts,
//! starting `pace-viewer` (a screen in a window of its own) and
//! `pace-host`. Each runs on the background
//! runtime and reports back with an [`Event`]; the interface thread never
//! waits on any of it.

use crate::tailnet::{self, Device};
use pace_cli::{Paths, Resolver};
use pace_client::native::{HostChange, HostChanged, HostFailed, OwnLog, OwnLogEntry};
use pace_network::{Fingerprint, fleet::Member};
use pace_protocol::control::HostServices;
use serde::Deserialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, mpsc},
    time::Duration,
};

/// What the background work reports.
pub enum Event {
    /// A kept shell's rename, finished: the computer, the new name, and
    /// what went wrong if it did not take.
    KeptRenamed(String, String, Result<(), String>),
    Loaded(Box<crate::clock::Loaded>),
    Tailnet(Result<Vec<Device>, String>),
    /// Which hosts answered, by host key, and what they serve when they
    /// said.
    Probed(crate::clock::Probed),
    /// The computers' last pictures, by name; and that they changed.
    Pictures(HashMap<String, pace_client::LastPicture>),
    PicturesChanged,
    /// This computer's host settings (`pace-host settings --json`).
    HostSettings(Result<HostSettings, String>),
    Doctor(Result<Doctor, String>),
    /// What the host measured of its permissions.
    Permissions(Option<Vec<pace_client::permissions::Measured>>),
    /// The fleet's root key asks for its person: the question, and where
    /// the answer goes (`crate::presence`).
    Ask(pace_network::keystore::Ask, mpsc::Sender<Option<String>>),
    /// A long action finished.
    Done(Action, Result<String, Problem>),
    /// Something to say as a notice, in its tone.
    Say(String, String, Tone),
    /// The viewer for this member closed: by the person (its window, or
    /// Disconnect here), or with a reason.
    ViewerClosed {
        member: String,
        /// Which viewer: the one `Open::id` named.
        id: u64,
        problem: Option<Problem>,
    },
    /// A computer could not be opened because as many devices have its
    /// screen open as can: the roster's names for them, as a sentence's
    /// end.
    InUse {
        member: String,
        holder: String,
    },
    /// Another of the person's devices disconnected this app's session.
    TakenOver {
        member: String,
        id: u64,
        by: String,
    },
    /// Back to Pace Remote was chosen in a screen's own window, which has
    /// closed: the computer opens in a tab again.
    Docked {
        member: String,
        id: u64,
    },
    /// What a session's viewer said it is doing now.
    Session {
        member: String,
        id: u64,
        news: SessionNews,
    },
    /// What `pace-host update --check` says about this machine.
    UpdateCheck(Result<UpdateCheck, String>),
    /// A choice in the tray's menu, or a second launch asking for the
    /// window.
    Tray(crate::tray::Choice),
    /// What the system's file dialog chose.
    Picked(crate::files_view::Pick, Vec<PathBuf>),
    /// This desktop has no system file dialog to choose that with.
    NoChooser(crate::files_view::Pick),
    /// Something to tell the person that is not tied to a dialog.
    Note {
        title: String,
        detail: String,
        tone: Tone,
    },
}

/// How a host answered the last check.
#[derive(Debug, Clone)]
pub struct Probe {
    /// What it serves (SSH), when it says.
    pub services: Option<HostServices>,
    /// The way it was reached.
    pub way: pace_network::reach::Way,
    /// The round trip to it.
    pub rtt: std::time::Duration,
}

/// How a message reads: done, worth knowing, or failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Something just became live (joined, awake, sharing): the lamp.
    Live,
    /// Something finished and stays done: the quiet check.
    Good,
    Warn,
    Bad,
    /// Still going ("Waking studio…"): the spinner in the mark's place.
    Working,
}

/// The long actions that are this app's own, each shown with progress
/// where it was started. What changes the fleet is a flow
/// (`crate::flow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    UpdateThis,
    /// Changing whether this computer updates by itself.
    UpdateAuto,
    /// Leaving the fleet behind: stop sharing, set its files aside.
    LeaveFleet,
    /// Putting the fleet's root key behind its person.
    ProtectKey,
}

/// An error for a person: what happened, and what to do.
#[derive(Debug, Clone)]
pub struct Problem {
    pub title: String,
    pub detail: String,
}

impl Problem {
    /// Every problem this app shows passes through here, and much of what
    /// it says comes from another computer (a host's refusal, the reason a
    /// connection ended, a name a peer chose): the text is drawn as plain
    /// text, so nothing a peer sends can draw lines of its own in a
    /// window (`pace_protocol::text::shown`).
    pub fn new(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            title: pace_protocol::text::shown(&title.into()).into_owned(),
            detail: pace_protocol::text::shown(&detail.into()).into_owned(),
        }
    }

    fn from_error(title: impl Into<String>, e: &anyhow::Error) -> Self {
        Self::new(title, sentence(&format!("{e:#}")))
    }
}

/// The text as a sentence, safe to show. A first word that is a name,
/// address or path (`studio`, `desk.example.ts.net`, `/home`) keeps its
/// case (`pace_protocol::text::sentence_start`).
pub fn sentence(text: &str) -> String {
    // Much of what is said here came from another machine: a host's
    // refusal, a program's output. Nothing in it may draw lines of its own.
    pace_protocol::text::sentence(&pace_protocol::text::shown(text))
}

/// What this device knows about its fleet, read from its own files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub fleet_id: Option<String>,
    pub version: u64,
    pub members: Vec<Member>,
    pub removed: usize,
    pub viewer_key: Option<Fingerprint>,
    /// Where this device's key is kept, and why not somewhere better.
    pub viewer_kept: Option<pace_network::Kept>,
    pub host_key: Option<Fingerprint>,
    /// This device holds the root key.
    pub admin: bool,
    /// An admin device made this computer host only.
    pub host_only: bool,
    /// How it keeps the key, and what asks before the key signs.
    pub root_key: Option<pace_cli::RootKeyStanding>,
    /// The fleet has a recovery code.
    pub recovery: bool,
    /// This device held a root key the fleet has since replaced.
    pub replaced_key: bool,
    /// Members whose last wake card says they can be woken.
    pub wakeable: Vec<String>,
    /// What kind of machine each computer says it is, in its wake card.
    pub chassis: std::collections::HashMap<String, pace_protocol::wake::Chassis>,
    /// The fleet removed this machine (or replaced it): what it knows of
    /// that. Its keys open and share nothing there now.
    pub removal: Option<pace_network::fleet::Removal>,
    /// The computers plain `ssh <name>` reaches from this device: this
    /// device's ssh_config includes the fleet's (`pace_cli::ssh_setup`).
    pub ssh_ready: Vec<String>,
    /// The groups the roster names.
    pub groups: Vec<pace_network::fleet::Group>,
    pub error: Option<String>,
}

impl Snapshot {
    pub fn me(&self) -> Option<&Member> {
        self.members.iter().find(|m| {
            (m.viewer.is_some() && m.viewer == self.viewer_key)
                || (m.host.is_some() && m.host == self.host_key)
        })
    }
}

pub fn load(paths: &Paths) -> Snapshot {
    let mut snap = Snapshot::default();
    match paths.viewer() {
        Ok(viewer) => {
            snap.viewer_key = Some(viewer.fingerprint());
            snap.viewer_kept = Some(viewer.kept().clone());
        }
        Err(e) => snap.error = Some(format!("{e:#}")),
    }
    snap.host_key = paths.host_fingerprint().ok().flatten();
    // A roster another program took (a viewer, a host running as a
    // service) reaches this device's ssh_config here; leaving takes it out.
    match pace_cli::ssh_setup::sync(paths) {
        Ok(setup) => snap.ssh_ready = setup.hosts,
        Err(e) => tracing::warn!("could not set up SSH for the fleet: {e:#}"),
    }
    match paths.fleet.load() {
        Ok(Some(mut fleet)) => {
            snap.fleet_id = Some(fleet.id());
            // Each computer at the address this device was told to reach
            // it at (Set Address), where it was.
            pace_cli::with_set_addresses(paths, &mut fleet);
            snap.version = fleet.roster.version;
            snap.host_only = fleet.host_only(snap.viewer_key, snap.host_key);
            snap.chassis = fleet
                .roster
                .members
                .iter()
                .filter_map(|m| {
                    let known = pace_network::wake::known_for(&paths.fleet, &m.host?)?;
                    Some((m.name.clone(), known.facts.chassis))
                })
                .collect();
            snap.removed = fleet.roster.removed.len();
            snap.recovery = fleet.roster.recovery().is_some();
            snap.groups = fleet.roster.groups;
            snap.members = fleet.roster.members;
            snap.admin = paths.fleet.has_root_key();
            snap.root_key = paths.root_key_standing();
            snap.replaced_key = paths.fleet.holds_replaced_key();
            snap.wakeable = pace_cli::wake::wakeable(paths);
            let keys: Vec<Fingerprint> = snap.viewer_key.into_iter().chain(snap.host_key).collect();
            if let Ok(Some(pace_network::fleet::Standing::Removed(removal))) =
                paths.fleet.standing(&keys)
            {
                snap.removal = Some(removal);
            }
            // A list with a computer gone, or this one, leaves no picture
            // of it here (docs/security.md, "Last Pictures").
            if let Err(e) = pace_cli::pictures::Pictures::of(paths).sweep(&paths.fleet, &keys) {
                tracing::warn!("couldn't delete an old last picture: {e}");
            }
        }
        Ok(None) => {}
        Err(e) => snap.error = Some(format!("{e:#}")),
    }
    snap
}

/// One `pace-host doctor` check.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Check {
    pub name: String,
    pub purpose: String,
    pub ok: bool,
    pub required: bool,
    pub detail: String,
    pub fix: Option<String>,
    /// The one thing that puts it in place, when the app can do it:
    /// `get-openh264`, `add-screens` or `remove-screens`.
    #[serde(default)]
    pub action: Option<String>,
    /// With an action, the other ways (the fix without the command the
    /// action runs), or what to read before taking it.
    #[serde(default)]
    pub alternatives: Option<String>,
    /// A downloaded copy of OpenH264 is here to remove.
    #[serde(default)]
    pub removable: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Doctor {
    pub checks: Vec<Check>,
}

/// Shared by every background job.
#[derive(Clone)]
pub struct Env {
    pub paths: Paths,
    pub tailnet: tailnet::Source,
    pub events: mpsc::Sender<Event>,
    pub ctx: eframe::egui::Context,
    /// Where the viewer's and host's output goes.
    pub log_dir: PathBuf,
    /// In a demo, the host Share This Computer runs as this app's child.
    pub demo_host: Arc<std::sync::Mutex<Option<tokio::process::Child>>>,
    /// Coordinates Wayland close-to-tray window destroy/recreate.
    pub lifecycle: Arc<crate::input::WindowLifecycle>,
    /// The core on this device, once it is there.
    pub device: Arc<std::sync::OnceLock<Arc<pace_client::Device>>>,
    /// What the checks last told the app.
    pub told: Arc<crate::clock::Told>,
}

impl Env {
    pub fn send(&self, event: Event) {
        if self.told.tell(&self.events, event) {
            self.ctx.request_repaint();
        }
    }

    pub(crate) fn resolver(&self) -> Resolver {
        self.tailnet.resolver(&self.paths)
    }

    pub fn reload(&self) {
        self.send(Event::Loaded(Box::new(crate::clock::Loaded::read(self))));
    }
}

/// A program installed next to this one, or else on the PATH.
pub fn program(name: &str) -> PathBuf {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(&file)))
        .filter(|path| path.exists())
        .unwrap_or_else(|| PathBuf::from(file))
}

/// The program `name` beside this one, by its absolute path, and nothing
/// else: what is run as an administrator is never looked up on the PATH.
fn beside_app(name: &str) -> Result<PathBuf, HostFailed> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(&file)))
        .filter(|path| path.is_absolute() && path.is_file())
        .ok_or_else(|| {
            HostFailed::Said(format!(
                "{file} is not beside this app, and only a program beside it is run as an \
                 administrator"
            ))
        })
}

fn command(name: &str) -> tokio::process::Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = tokio::process::Command::new(program(name));
    // A console program started from a windowed one would open a console
    // window of its own.
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

pub async fn tailnet(env: Env) {
    let devices = env.tailnet.devices().await;
    env.send(Event::Tailnet(devices));
}

/// This computer's own host, asked as any device asks a computer, when
/// the fleet lists it with an address and it shares now.
async fn own_host_report(env: &Env) -> Option<pace_cli::SyncReport> {
    let fleet = env.paths.fleet.load().ok().flatten()?;
    let host = env.paths.host_fingerprint().ok().flatten()?;
    let member = fleet.roster.members.iter().find(|m| m.host == Some(host))?;
    let address = member.address.clone()?;
    let target = (env.resolver())(address.clone()).await.ok()?;
    let viewer = env.paths.viewer().ok()?;
    let result = pace_cli::sync_one(env.paths.fleet.clone(), viewer, host, target).await;
    Some(pace_cli::SyncReport {
        name: member.name.clone(),
        address,
        host,
        result,
    })
}

/// Syncs with every host in the fleet; the ones that answer are ready to
/// open.
pub async fn probe(env: Env, device: Option<Arc<pace_client::Device>>) {
    // No fleet (yet): nothing answers, but the check is over.
    let mut reports = pace_cli::sync_hosts(&env.paths, None, env.resolver())
        .await
        .unwrap_or_default();

    // What stays on a card once its computer stops answering.
    for report in &reports {
        if let Ok(said) = &report.result {
            pace_client::last_seen::note(
                env.paths.fleet.path(),
                &report.name,
                pace_client::LastSeen {
                    at: pace_client::last_seen::now_secs(),
                    way: if said.way == pace_network::reach::Way::Given {
                        String::new()
                    } else {
                        said.way.label().to_owned()
                    },
                    version: said.services.as_ref().map(|s| s.version.clone()),
                    ssh_known: said.services.is_some(),
                    ssh_port: said.services.as_ref().and_then(|s| s.ssh),
                },
            );
        }
    }
    // Someone knocking at one of them: said here too, wherever the
    // invite was made (`Device::knocks_heard`).
    if let Some(device) = &device {
        for report in &reports {
            if let Ok(said) = &report.result {
                let asking = said.services.as_ref().map(|s| s.asking.as_slice());
                device.heard_knocks(&report.name, asking.unwrap_or_default());
            }
        }
    }
    // This computer's own host too, which sync_hosts leaves out: what it
    // says of who has its screen open is told on their cards here, as the
    // sign tells it to the person at the computer. (Its knocks are the
    // sign's to say, here.)
    if let Some(own) = own_host_report(&env).await {
        reports.push(own);
    }
    let answers = reports
        .into_iter()
        .map(|r| {
            (
                r.host,
                r.result
                    .map(|s| Probe {
                        services: s.services,
                        way: s.way,
                        rtt: s.rtt,
                    })
                    .map_err(|e| format!("{e:#}")),
            )
        })
        .collect();
    env.send(Event::Probed(answers));
    // An admin keeps its own tailnet address in the roster (a fleet made
    // before Pace Remote kept it), so the others find it in Tailscale's
    // list whatever it is called there. Signs only when it is new, and
    // only after the sync above: signed on an older copy, it would carry
    // the same version as another admin device's change and drop it.
    if let Some(ip) = env
        .tailnet
        .devices()
        .await
        .ok()
        .and_then(|d| d.into_iter().find(|d| d.me))
        .and_then(|me| pace_cli::tailnet_ip(&me.addresses))
        && env.paths.fleet.has_root_key()
    {
        let _ = pace_cli::note_own_tailnet(&env.paths, ip);
    }
    // A host may have had a newer roster.
    env.reload();
    // A newer list may offer this device the fleet's key, or no longer
    // make it an admin device: the key kept here follows it, and the flow
    // that says so is the one every app shows.
    let Some(device) = device else { return };
    if let Ok(Some(pace_client::Effect::Notice { notice })) =
        tokio::task::spawn_blocking(move || device.settle_root_key()).await
    {
        env.reload();
        env.send(Event::Note {
            title: notice.title,
            detail: notice.detail,
            tone: match notice.tone {
                pace_client::flow::Tone::Live => Tone::Live,
                pace_client::flow::Tone::Warning => Tone::Warn,
                pace_client::flow::Tone::Danger => Tone::Bad,
                _ => Tone::Good,
            },
        });
    }
}

/// Puts this device's root key behind its person afresh: the key store
/// asks them how (`crate::presence`).
pub async fn protect_key(env: Env) {
    let result = pace_cli::protect(&env.paths)
        .map_err(|e| Problem::from_error("Couldn't protect the fleet key".to_owned(), &e));
    env.reload();
    // Still open to any program: said as a warning, never with the check
    // that says something was done.
    if let Ok(standing) = &result
        && standing.unasked()
    {
        env.send(Event::Say(
            "The fleet key isn't protected yet".to_owned(),
            standing.says(),
            Tone::Warn,
        ));
        env.send(Event::Done(Action::ProtectKey, Ok(String::new())));
        return;
    }
    env.send(Event::Done(
        Action::ProtectKey,
        result.map(|standing| standing.says()),
    ));
}

/// What the host program printed when it failed, or that it is missing.
fn said(output: std::io::Result<std::process::Output>) -> Result<std::process::Output, HostFailed> {
    output.map_err(|e| HostFailed::NoProgram(e.to_string()))
}

/// Leaves the fleet behind on this machine, after it was removed: stops
/// sharing (the service, or a demo's host), then sets the fleet's files
/// aside, so the machine is in no fleet and first run's choices apply.
pub async fn leave_fleet(env: Env) {
    let result = async {
        let left = |e: anyhow::Error| Problem::from_error("Couldn't leave the fleet", &e);
        if env.tailnet.is_demo() {
            let _ = stop(&env).await;
        } else {
            let moved = stop_own_service(&env).await.map_err(|why| {
                Problem::new(
                    "Couldn't stop sharing",
                    match why {
                        HostFailed::Said(said) => sentence(&said),
                        HostFailed::NoProgram(why) | HostFailed::NoPrompt { why, .. } => why,
                        HostFailed::NotApproved => {
                            "No administrator approved it, so nothing changed.".to_owned()
                        }
                    },
                )
            })?;
            // The Windows service's data moved back to this account's
            // folder, which is where leaving sets it aside. This app
            // found its files in the service's folder: it starts again
            // from this account's, in no fleet.
            if moved {
                let moved = Paths::new(env.paths.data_dir.clone()).map_err(left)?;
                pace_cli::leave(&moved).map_err(left)?;
                #[cfg(windows)]
                follow_the_data(&env);
                return Ok(
                    "This computer isn't in a fleet now, and its service is removed.".to_owned(),
                );
            }
        }
        pace_cli::leave(&env.paths).map_err(left)?;
        Ok(
            "This computer isn't in a fleet now. It joins again with new keys, and its Recent \
             Activity starts over."
                .to_owned(),
        )
    }
    .await;
    env.reload();
    env.send(Event::Done(Action::LeaveFleet, result));
}

/// Points a service that shares this computer from another copy of Pace
/// Remote (one since moved, replaced or deleted, or opened from
/// elsewhere) at this copy, with the options it had (`pace-host service
/// follow`). Run once as the app starts. The host decides when to leave
/// it, and logs what it did.
pub async fn follow_service(env: Env) {
    // (A stand-in machine has no service, unless a test one is named:
    // pace-host says.)
    #[cfg(unix)]
    if env.paths.system_service().is_some() {
        return;
    }
    let output = command("pace-host")
        .args(env.paths.program_args(&env.paths.host_key))
        .args(["service", "follow"])
        .stdin(Stdio::null())
        .output()
        .await;
    match output {
        Ok(out) if out.status.success() => {
            let said = String::from_utf8_lossy(&out.stdout);
            if !said.trim().is_empty() {
                tracing::info!("{}", said.trim());
            }
        }
        Ok(out) => tracing::warn!(
            "couldn't point the service at this copy: {}",
            last_line(&String::from_utf8_lossy(&out.stderr))
        ),
        Err(e) => tracing::warn!("couldn't run pace-host to check the service: {e}"),
    }
}

pub async fn doctor(env: Env) {
    let result = async {
        let output = command("pace-host")
            .args(env.paths.program_args(&env.paths.host_key))
            .args(["doctor", "--json"])
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| {
                format!(
                    "Pace Remote's host program (pace-host) isn't installed next to this app: {e}"
                )
            })?;
        // It exits with 1 when a required check fails, and still reports.
        let stdout = env.tailnet.redact(&String::from_utf8_lossy(&output.stdout));
        serde_json::from_str::<Doctor>(&stdout).map_err(|_| {
            let err = String::from_utf8_lossy(&output.stderr);
            let line = last_line(&err);
            if line.is_empty() {
                "pace-host couldn't check this computer".to_owned()
            } else {
                line
            }
        })
    }
    .await;
    env.send(Event::Doctor(result));
}

/// What this computer's host measured of its permissions
/// (`pace-host doctor --permissions --json`): each asked of the program
/// that holds it. `None` when the host couldn't say.
pub async fn host_permissions(env: Env) {
    let said = measure_permissions(&env).await;
    env.send(Event::Permissions(said));
}

/// What the host measures of its permissions now (`pace-host doctor
/// --permissions`); `None` when it couldn't say.
pub async fn measure_permissions(env: &Env) -> Option<Vec<pace_client::permissions::Measured>> {
    #[derive(Deserialize)]
    struct Said {
        permissions: Vec<pace_client::permissions::Measured>,
    }
    let output = command("pace-host")
        .args(env.paths.program_args(&env.paths.host_key))
        .args(["doctor", "--permissions", "--json"])
        .stdin(Stdio::null())
        .output()
        .await
        .ok()?;
    serde_json::from_slice::<Said>(&output.stdout)
        .ok()
        .map(|s| s.permissions)
}

/// The address this computer's host is reached at: a stand-in's own
/// listening address, else its tailnet name, else its own name.
pub async fn own_address(env: &Env) -> String {
    if let Some(at) = env.tailnet.demo_listen() {
        return at.to_string();
    }
    let devices = env.tailnet.devices().await.unwrap_or_default();
    let name = devices
        .iter()
        .find(|d| d.me)
        .map(|d| d.short.clone())
        .unwrap_or_else(pace_cli::hostname);
    pace_cli::with_port(&name)
}

/// One change to how this computer is shared, through `pace-host` and
/// the system's service manager. What each outcome means is said by the
/// flow that asked (`pace_client`, This Computer).
pub async fn host_change(env: &Env, change: HostChange) -> Result<HostChanged, HostFailed> {
    match change {
        HostChange::Start => start(env).await,
        HostChange::Stop => stop(env).await,
        HostChange::AtSignIn(true) => at_sign_in(env).await,
        // The service that starts with the computer goes, and the host
        // starts at sign-in again.
        HostChange::AtSignIn(false) => {
            stop(env).await?;
            install_service(env).await?;
            Ok(HostChanged::AtSignIn(false))
        }
        HostChange::GetOpenH264 => {
            openh264(env, "install").await?;
            Ok(HostChanged::GotOpenH264)
        }
        HostChange::RemoveOpenH264 => {
            openh264(env, "remove").await?;
            Ok(HostChanged::RemovedOpenH264)
        }
        HostChange::DisplayDriver(on) => display_driver(on).await,
        HostChange::Launcher(add) => launcher(env, add).await,
        HostChange::LocalNetwork(on) => {
            way_switch(env, "local-network", on).await?;
            Ok(HostChanged::LocalNetwork(on))
        }
        HostChange::LocalNetworkIfNoTailnet => local_network_if_no_tailnet(env).await,
        HostChange::OpenToInternet(on) => {
            way_switch(env, "open-to-internet", on).await?;
            Ok(HostChanged::OpenToInternet(on))
        }
        HostChange::AskConsent => ask_consent(env).await,
        HostChange::ResetPermissions => reset_permissions(env).await,
        HostChange::GameControllers(on) => {
            host_setting(env, "gamepads", on).await?;
            Ok(HostChanged::GameControllers(on))
        }
        HostChange::AgentMarks(on) => {
            host_setting(env, "agent-marks", on).await?;
            Ok(HostChanged::AgentMarks(on))
        }
    }
}

/// Reset Permissions (macOS): `pace-host reset-permissions` clears Pace
/// Remote's own entries in macOS's privacy lists, forgets that this build
/// asked, and restarts sharing, so macOS asks afresh.
async fn reset_permissions(env: &Env) -> Result<HostChanged, HostFailed> {
    if !cfg!(target_os = "macos") {
        return Err(HostFailed::Said(
            "only a Mac keeps permissions this way".to_owned(),
        ));
    }
    let output = command("pace-host")
        .args(env.paths.program_args(&env.paths.host_key))
        .arg("reset-permissions")
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| HostFailed::NoProgram(e.to_string()))?;
    if output.status.success() {
        Ok(HostChanged::ResetPermissions)
    } else {
        Err(HostFailed::Said(last_line(&String::from_utf8_lossy(
            &output.stderr,
        ))))
    }
}

/// Prompts the Linux Wayland desktop's screen-sharing consent dialog now so
/// unattended connections do not stall waiting on an empty desk.
async fn ask_consent(env: &Env) -> Result<HostChanged, HostFailed> {
    #[cfg(target_os = "linux")]
    {
        let output = command("pace-host")
            .args(env.paths.program_args(&env.paths.host_key))
            .arg("consent")
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| HostFailed::NoProgram(e.to_string()))?;
        if output.status.success() {
            Ok(HostChanged::AskedConsent)
        } else {
            let line = last_line(&String::from_utf8_lossy(&output.stderr));
            Err(HostFailed::Said(if line.is_empty() {
                "Screen-sharing consent was not allowed.".to_owned()
            } else {
                line
            }))
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = env;
        Ok(HostChanged::AskedConsent)
    }
}

/// Turns a way in on or off. On Windows its firewall rules go with it, by
/// an administrator's approval: asked first when turning on, so that a
/// refusal changes nothing. Turning off always takes effect; a rule that
/// could not be removed is left for `pace doctor` to name.
async fn way_switch(env: &Env, name: &str, on: bool) -> Result<(), HostFailed> {
    #[cfg(windows)]
    if on && !env.tailnet.is_demo() {
        firewall_way(env, name, true).await?;
    }
    host_setting(env, name, on).await?;
    #[cfg(windows)]
    if !on
        && !env.tailnet.is_demo()
        && let Err(e) = firewall_way(env, name, false).await
    {
        tracing::warn!("the firewall rule for {name} was not removed: {e:?}");
    }
    Ok(())
}

/// Writes or removes one way's firewall rules, as an administrator, on the
/// ports this computer's settings use.
#[cfg(windows)]
async fn firewall_way(env: &Env, name: &str, on: bool) -> Result<(), HostFailed> {
    let mut args = vec![
        "firewall".to_owned(),
        if on { "--add" } else { "--remove" }.to_owned(),
        format!("--{name}"),
    ];
    if on {
        let output = said(
            command("pace-host")
                .args(env.paths.program_args(&env.paths.host_key))
                .args(["settings", "--json"])
                .stdin(Stdio::null())
                .output()
                .await,
        )?;
        let settings: HostSettings = serde_json::from_slice(&output.stdout)
            .map_err(|_| HostFailed::Said("pace-host couldn't read its settings".to_owned()))?;
        if let Some(port) = settings.number("port") {
            args.extend(["--port".to_owned(), port.to_string()]);
        }
        if settings.switch("ssh") == Some(true) {
            args.push("--ssh".to_owned());
            if let Some(port) = settings.number("ssh-port") {
                args.extend(["--ssh-port".to_owned(), port.to_string()]);
            }
        }
    }
    elevated(&args).await
}

/// What `pace-host settings without-tailnet` found.
#[derive(serde::Deserialize)]
struct WithoutTailnet {
    turned_on: bool,
    #[cfg_attr(not(windows), allow(dead_code))]
    needs_firewall: bool,
}

/// With no tailnet in use, Local Network comes on, unless someone already
/// chose (the host decides). A stand-in fleet's host stays where it was
/// told to listen, and a system service's settings take an administrator
/// and were chosen when it was installed.
async fn local_network_if_no_tailnet(env: &Env) -> Result<HostChanged, HostFailed> {
    if env.tailnet.is_demo() {
        return Ok(HostChanged::WaysKept);
    }
    #[cfg(unix)]
    if env.paths.system_service().is_some() {
        return Ok(HostChanged::WaysKept);
    }
    let output = said(
        command("pace-host")
            .args(env.paths.program_args(&env.paths.host_key))
            .args(["settings", "--json", "without-tailnet"])
            .stdin(Stdio::null())
            .output()
            .await,
    )?;
    if !output.status.success() {
        return Err(HostFailed::Said(last_line(&String::from_utf8_lossy(
            &output.stderr,
        ))));
    }
    let found: WithoutTailnet = serde_json::from_slice(&output.stdout)
        .map_err(|_| HostFailed::Said("pace-host couldn't read its settings".to_owned()))?;
    #[cfg(windows)]
    if found.needs_firewall && firewall_way(env, "local-network", true).await.is_err() {
        return Err(HostFailed::Said(
            "Local Network is on, but Windows Firewall still blocks your devices: it didn't get \
             an administrator's approval. In a command prompt run as administrator: `pace share \
             firewall --add --local-network`"
                .to_owned(),
        ));
    }
    Ok(if found.turned_on {
        HostChanged::LocalNetworkForNoTailnet
    } else {
        HostChanged::WaysKept
    })
}

/// Turns one of the host's switches on or off (`pace-host settings set`).
/// A running host applies it within a few seconds. Beside a system service
/// the file is still the owner's own: the owner's helper sends it to the
/// service whenever it changes, as it does for `pace share set`.
async fn host_setting(env: &Env, name: &str, on: bool) -> Result<(), HostFailed> {
    let value = if on { "on" } else { "off" };
    let output = said(
        command("pace-host")
            .args(env.paths.program_args(&env.paths.host_key))
            .args(["settings", "set", name, value])
            .stdin(Stdio::null())
            .output()
            .await,
    )?;
    if !output.status.success() {
        return Err(HostFailed::Said(last_line(&String::from_utf8_lossy(
            &output.stderr,
        ))));
    }
    Ok(())
}

/// Has the host get Cisco's OpenH264 from Cisco, or remove the copy it got
/// (`pace-host openh264 install` or `remove`). The library is in the
/// person's own Pace Remote folder; on Windows it is beside the programs,
/// which takes an administrator's approval.
async fn openh264(env: &Env, what: &str) -> Result<(), HostFailed> {
    #[cfg(windows)]
    {
        let _ = env;
        elevated(&["openh264".to_owned(), what.to_owned()]).await?;
    }
    #[cfg(unix)]
    {
        // A system service keeps its own copy, in its own folder: changing
        // it takes an administrator's password, asked by the system's
        // prompt.
        if env.paths.system_service().is_some() {
            as_administrator(&["openh264", what]).await?;
        }
        if what == "remove" || env.paths.system_service().is_none() {
            let output = said(
                command("pace-host")
                    .args(["openh264", what])
                    .stdin(Stdio::null())
                    .output()
                    .await,
            )?;
            if !output.status.success() {
                return Err(HostFailed::Said(last_line(&String::from_utf8_lossy(
                    &output.stderr,
                ))));
            }
        }
    }
    Ok(())
}

async fn start(env: &Env) -> Result<HostChanged, HostFailed> {
    if env.tailnet.is_demo() {
        return start_demo_host(env).await;
    }
    // Windows, installed by the installer with "Start with Windows, as a
    // Service" chosen: that way first. Without an administrator's
    // approval, the sign-in task, said plainly.
    #[cfg(windows)]
    if program("pace-host")
        .with_file_name("start-as-service")
        .is_file()
    {
        return match windows_service(env).await {
            Ok(done) => Ok(done),
            Err(_) => install_service(env)
                .await
                .map(|_| HostChanged::StartedAtSignInOnly),
        };
    }
    install_service(env).await
}

/// `pace-host service install`: the host starts now, at each sign-in,
/// and again if it stops.
async fn install_service(env: &Env) -> Result<HostChanged, HostFailed> {
    let output = said(
        command("pace-host")
            .args(env.paths.program_args(&env.paths.host_key))
            .args(["service", "install"])
            .stdin(Stdio::null())
            .output()
            .await,
    )?;
    if output.status.success() {
        Ok(HostChanged::Started)
    } else {
        Err(HostFailed::Said(last_line(&String::from_utf8_lossy(
            &output.stderr,
        ))))
    }
}

/// Runs `pace-host` with `args` as an administrator: Windows asks for
/// approval once (User Account Control), and this waits for the program
/// to end. What it printed is not seen; the caller looks at what changed.
#[cfg(windows)]
async fn elevated(args: &[String]) -> Result<(), HostFailed> {
    let host = beside_app("pace-host")?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = tokio::process::Command::from(pace_update::elevate::command(&host, &args))
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| HostFailed::Said(e.to_string()))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(HostFailed::NotApproved)
    }
}

/// Installs or removes Pace Remote's display driver, with one
/// administrator's approval.
#[cfg(windows)]
async fn display_driver(on: bool) -> Result<HostChanged, HostFailed> {
    let args: &[&str] = if on {
        &["screens", "--install", "--yes"]
    } else {
        &["screens", "--remove"]
    };
    elevated(&args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>()).await?;
    Ok(HostChanged::DisplayDriver(on))
}

/// Only Windows needs a driver to make a screen, and only there does the
/// page offer this.
#[cfg(not(windows))]
async fn display_driver(_on: bool) -> Result<HostChanged, HostFailed> {
    Err(HostFailed::Said(
        "only Windows needs a display driver for this".to_owned(),
    ))
}

/// Installing or removing the Windows service moves this computer's key
/// and fleet (to the machine's folder, or back to this account's), and
/// this app found its files when it started: it starts again from the
/// new place rather than show a computer with no fleet.
#[cfg(windows)]
fn follow_the_data(env: &Env) {
    let Ok(now) = Paths::new(env.paths.data_dir.clone()) else {
        return;
    };
    if now.fleet.path() == env.paths.fleet.path() {
        return;
    }
    let again = std::env::current_exe()
        .and_then(|exe| {
            std::process::Command::new(exe)
                .args(std::env::args_os().skip(1))
                .spawn()
        })
        .is_ok();
    if again {
        // A screen open now is not waited for (`pace_viewer::end`).
        pace_viewer::end(0);
    }
}

/// Installs the host as the Windows service that starts with the
/// computer, in place of the task that starts at sign-in. One
/// administrator's approval; this computer's key and fleet move with it.
#[cfg(windows)]
async fn windows_service(env: &Env) -> Result<HostChanged, HostFailed> {
    let mut args = vec!["service".to_owned(), "install".to_owned()];
    // Approved with another account's password, the installer would take
    // that account for the owner: say who is. The data moves from the
    // profile Windows has on record for that account.
    if let Ok(user) = std::env::var("USERNAME") {
        let owner = match std::env::var("USERDOMAIN") {
            Ok(domain) if !domain.is_empty() => format!("{domain}\\{user}"),
            _ => user,
        };
        args.extend(["--owner".to_owned(), owner]);
    }
    elevated(&args).await?;
    // Before this app starts again from the machine's folder, while the
    // new fleet's key may still be held for this walk.
    approve_own_service(env).await;
    follow_the_data(env);
    Ok(HostChanged::AtSignIn(true))
}

/// Runs `pace-host` with `args` as root: the system asks for an
/// administrator's password once, in its own prompt (polkit on Linux,
/// macOS' own dialog), and this waits for the program to end. Returns
/// what it printed.
#[cfg(unix)]
async fn as_administrator(args: &[&str]) -> Result<String, HostFailed> {
    let host = beside_app("pace-host")?;
    // The same step in `pace`'s words, which is what a person types.
    let words = match args {
        ["service", "install", rest @ ..] => format!("share on {}", rest.join(" ")),
        ["service", "uninstall", rest @ ..] => format!("share off {}", rest.join(" ")),
        _ => format!("share {}", args.join(" ")),
    };
    run_as_administrator(
        pace_update::elevate::command(&host, args),
        format!("sudo pace {}", words.trim_end()),
    )
    .await
}

/// Runs `cmd`, which asks for an administrator's approval, and waits for
/// it. `by_hand` is the same step for a person to type, if the system's
/// prompt cannot open.
#[cfg(unix)]
async fn run_as_administrator(
    cmd: std::process::Command,
    by_hand: String,
) -> Result<String, HostFailed> {
    let mut cmd = tokio::process::Command::from(cmd);
    let output = cmd
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| HostFailed::NoPrompt {
            why: e.to_string(),
            command: by_hand,
        })?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let said = last_line(&stderr);
        Err(
            if said.is_empty() || pace_update::elevate::declined(output.status.code(), &stderr) {
                HostFailed::NotApproved
            } else {
                HostFailed::Said(said)
            },
        )
    }
}

/// The system service on a Mac runs a copy of the programs in a folder
/// only root can change, never the app's own: an app in /Applications
/// belongs to whoever put it there, and `pace-host` refuses to become a
/// root service from such a place (`pace_host::system::mac::program`).
/// In the one step the administrator approves, this makes that copy, as
/// docs/macos.md's three lines do by hand, and installs from it.
#[cfg(target_os = "macos")]
async fn mac_system_service(owner: &str) -> Result<String, HostFailed> {
    const DIR: &str = "/Library/Application Support/Pace Remote/bin";
    let host = beside_app("pace-host")?;
    let from = host
        .parent()
        .unwrap_or(Path::new("/"))
        .to_string_lossy()
        .into_owned();
    // `install` follows `pace-host`'s link into the helper app and copies
    // the program itself. `pace-tailnet` is there in the app, and may not
    // be beside a build from source.
    let script = format!(
        "set -e; dir='{DIR}'; /bin/mkdir -p \"$dir\"; for p in pace pace-host pace-tailnet; do \
         if [ -e \"$1/$p\" ]; then /usr/bin/install -m 755 \"$1/$p\" \"$dir/\"; fi; done; \
         exec \"$dir/pace-host\" service install --system --owner \"$2\""
    );
    let by_hand = format!(
        "sudo mkdir -p \"{DIR}\"\nsudo install -m 755 \"{from}/\"{{pace,pace-host,pace-tailnet}} \
         \"{DIR}/\"\nsudo \"{DIR}/pace\" share on --system"
    );
    run_as_administrator(
        pace_update::elevate::command(Path::new("/bin/sh"), &["-c", &script, "sh", &from, owner]),
        by_hand,
    )
    .await
}

/// Installs the host as the service that starts with the computer, in
/// place of the one that starts at sign-in. One administrator's approval;
/// this computer's host key moves to the service, which holds it from
/// then on.
async fn at_sign_in(env: &Env) -> Result<HostChanged, HostFailed> {
    #[cfg(windows)]
    {
        windows_service(env).await
    }
    #[cfg(unix)]
    {
        let _ = env;
        let owner = std::env::var("USER").unwrap_or_default();
        #[cfg(target_os = "macos")]
        mac_system_service(&owner).await?;
        #[cfg(not(target_os = "macos"))]
        as_administrator(&["service", "install", "--system", "--owner", &owner]).await?;
        approve_own_service(env).await;
        Ok(HostChanged::AtSignIn(true))
    }
}

/// The service just installed made a new key for this computer. When this
/// device holds the fleet key it approves that key in the same step, so
/// nothing is left to look alarming on the Fleet page. If it can't (the
/// passphrase is declined, the service is slow), the Fleet page says what
/// is left, in words for a key that is expected.
async fn approve_own_service(env: &Env) {
    let Ok(paths) = Paths::new(env.paths.data_dir.clone()) else {
        return;
    };
    let resolver = env.tailnet.resolver(&paths);
    match pace_cli::approve_own_service(&paths, resolver, Duration::from_secs(20)).await {
        Ok(Some(done)) => tracing::info!("approved {}'s new key", done.name),
        Ok(None) => {}
        Err(e) => tracing::warn!("this computer's new key is still to be approved: {e:#}"),
    }
    paths.done_with_root_key();
}

/// What macOS calls the host in its prompts and in System Settings: the
/// app, "Pace Remote", for the programs inside the app bundle (macOS asks
/// for the bundle), and `pace-host` for programs built from source.
pub fn mac_listed_as() -> &'static str {
    let bundled = std::env::current_exe()
        .ok()
        .and_then(|exe| pace_update::bundle::of_program(&exe.canonicalize().unwrap_or(exe)))
        .is_some();
    if bundled { "Pace Remote" } else { "pace-host" }
}

/// In a demo (`--demo-tailnet`), sharing never installs a service: the
/// service would share the desktop session the service manager knows,
/// which on a development machine is its owner's. The host runs as this
/// app's child instead, on the app's own display and the demo file's port,
/// until sharing is turned off or the app ends. See docs/development.md.
async fn start_demo_host(env: &Env) -> Result<HostChanged, HostFailed> {
    let fail = HostFailed::Said;
    // Without the demo file's port the host would listen on the real
    // tailnet address.
    let listen = env.tailnet.demo_listen().ok_or_else(|| {
        fail("the demo file gives this device no port: add a \"port\" to its entry".to_owned())
    })?;
    let mut cmd = command("pace-host");
    cmd.args(env.paths.program_args(&env.paths.host_key)).args([
        "run",
        "--listen",
        &listen.to_string(),
    ]);
    #[cfg(target_os = "linux")]
    {
        let display = std::env::var("DISPLAY")
            .map_err(|_| fail("a demo host needs this app's DISPLAY to share".to_owned()))?;
        cmd.args(["--display", &display, "--backend", "x11"]);
    }
    let _ = std::fs::create_dir_all(&env.log_dir);
    let log = std::fs::File::create(env.log_dir.join("demo-host.log"))
        .map_err(|e| fail(e.to_string()))?;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| HostFailed::NoProgram(e.to_string()))?;
    // A host that cannot start (its port taken, no display) ends at once.
    tokio::time::sleep(Duration::from_secs(1)).await;
    if let Ok(Some(status)) = child.try_wait() {
        let text = std::fs::read_to_string(env.log_dir.join("demo-host.log")).unwrap_or_default();
        return Err(fail(if text.trim().is_empty() {
            format!("the host ended at once ({status})")
        } else {
            last_line(&text)
        }));
    }
    {
        let mut held = env.demo_host.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut old) = held.replace(child) {
            let _ = old.start_kill();
        }
    }
    end_demo_host_with_the_app(env);
    Ok(HostChanged::StartedDemo)
}

/// A demo's host must not outlive the app. Closing the window drops the
/// child, which ends it; a signal that ends the app (a terminal's Ctrl+C,
/// `kill`) drops nothing, so the first demo host started also starts one
/// watcher that ends the host and then the app when such a signal comes.
#[cfg(unix)]
fn end_demo_host_with_the_app(env: &Env) {
    use tokio::signal::unix::{SignalKind, signal};
    static WATCHING: std::sync::Once = std::sync::Once::new();
    let held = env.demo_host.clone();
    WATCHING.call_once(move || {
        tokio::spawn(async move {
            let (Ok(mut term), Ok(mut int), Ok(mut hup)) = (
                signal(SignalKind::terminate()),
                signal(SignalKind::interrupt()),
                signal(SignalKind::hangup()),
            ) else {
                return;
            };
            tokio::select! {
                _ = term.recv() => {}
                _ = int.recv() => {}
                _ = hup.recv() => {}
            }
            let child = held.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(mut child) = child {
                let _ = child.kill().await;
            }
            // A screen decoding now is not waited for (`pace_viewer::end`).
            pace_viewer::end(0);
        });
    });
}

#[cfg(not(unix))]
fn end_demo_host_with_the_app(_env: &Env) {}

/// Removes the service this account installed. The Windows service is
/// removed as it was installed, with one administrator's approval: `true`
/// then, for its data has moved back to this account's folder.
async fn stop_own_service(env: &Env) -> Result<bool, HostFailed> {
    let output = said(
        command("pace-host")
            .args(env.paths.program_args(&env.paths.host_key))
            .args(["service", "uninstall"])
            .stdin(Stdio::null())
            .output()
            .await,
    )?;
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    #[cfg(windows)]
    if !output.status.success() && said.contains("needs an administrator") {
        elevated(&["service".to_owned(), "uninstall".to_owned()]).await?;
        return Ok(true);
    }
    if output.status.success() {
        Ok(false)
    } else {
        Err(HostFailed::Said(last_line(&said)))
    }
}

async fn stop(env: &Env) -> Result<HostChanged, HostFailed> {
    if env.tailnet.is_demo() {
        let held = env
            .demo_host
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(mut child) = held {
            let _ = child.kill().await;
        }
        return Ok(HostChanged::Stopped);
    }
    // The system service is removed as it was installed: with one
    // administrator's password.
    #[cfg(unix)]
    if env.paths.system_service().is_some() {
        as_administrator(&["service", "uninstall"]).await?;
        return Ok(HostChanged::StoppedSystemService);
    }
    #[cfg_attr(not(windows), allow(unused_variables))]
    let moved = stop_own_service(env).await?;
    #[cfg(windows)]
    if moved {
        follow_the_data(env);
    }
    Ok(HostChanged::Stopped)
}

/// What `pace-host settings --json` says that this app reads.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct HostSettings {
    /// The running host's process, when one runs from this data directory.
    pub running: Option<u32>,
    #[serde(default)]
    pub settings: Vec<HostSetting>,
    /// Each way the running host listens now.
    #[serde(default)]
    pub reached: Vec<HostReached>,
}

/// One of the host's settings, as it stands.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct HostSetting {
    pub name: String,
    pub value: serde_json::Value,
}

/// One way the running host listens.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct HostReached {
    pub label: String,
    pub address: String,
}

impl HostSettings {
    pub fn switch(&self, name: &str) -> Option<bool> {
        self.settings
            .iter()
            .find(|s| s.name == name)
            .and_then(|s| s.value.as_bool())
    }

    pub fn number(&self, name: &str) -> Option<u64> {
        self.settings
            .iter()
            .find(|s| s.name == name)
            .and_then(|s| s.value.as_u64())
    }
}

pub async fn host_settings(env: Env) {
    let result = async {
        let output = command("pace-host")
            .args(env.paths.program_args(&env.paths.host_key))
            .args(["settings", "--json"])
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| format!("pace-host isn't installed next to this app: {e}"))?;
        serde_json::from_slice::<HostSettings>(&output.stdout).map_err(|_| {
            let line = last_line(&String::from_utf8_lossy(&output.stderr));
            if line.is_empty() {
                "pace-host couldn't read its settings".to_owned()
            } else {
                env.tailnet.redact(&sentence(&line))
            }
        })
    }
    .await;
    env.send(Event::HostSettings(result));
}

/// Live check for whether this computer's host is currently running (probed on
/// implicit tray ToggleSharing and while waiting for a service toggle to settle).
pub async fn is_host_running(env: &Env) -> Option<bool> {
    let output = command("pace-host")
        .args(env.paths.program_args(&env.paths.host_key))
        .args(["settings", "--json"])
        .stdin(Stdio::null())
        .output()
        .await
        .ok()?;
    let settings = serde_json::from_slice::<HostSettings>(&output.stdout).ok()?;
    Some(settings.running.is_some())
}

/// One line of the host's audit log.
#[derive(Debug, Clone, Deserialize)]
struct AuditLine {
    #[serde(default)]
    seq: u64,
    time: String,
    /// The device that acted, by its name in the roster.
    device: String,
    node: String,
    action: String,
    summary: String,
    result: String,
    #[serde(default)]
    step: Option<String>,
    #[serde(default)]
    of: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
struct AuditMarker {
    #[serde(default)]
    pace_audit_service: bool,
    #[serde(default)]
    pace_audit_broken: Vec<String>,
}

/// This computer's own audit log, newest first, through `pace-host audit
/// --json`, which also checks its hash chain. Separates verified tampering
/// (`pace_audit_broken`) and a system-service-owned log (`pace_audit_service`)
/// from operational/permission errors so non-zero exit codes never trigger a
/// false tamper alarm.
pub async fn own_log(env: &Env) -> Result<OwnLog, String> {
    let output = command("pace-host")
        .args(env.paths.program_args(&env.paths.host_key))
        .args(["audit", "--json"])
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| format!("pace-host isn't installed next to this app: {e}"))?;
    let mut actions: Vec<AuditLine> = Vec::new();
    let mut tampered: Vec<String> = Vec::new();
    let mut held_by_service = false;
    // A demo's replacements cover the log too (tailnet node names).
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let redacted = env.tailnet.redact(line);
        if let Ok(marker) = serde_json::from_str::<AuditMarker>(&redacted) {
            if marker.pace_audit_service {
                held_by_service = true;
                continue;
            }
            if !marker.pace_audit_broken.is_empty() {
                tampered.extend(marker.pace_audit_broken);
                continue;
            }
        }
        let Ok(line) = serde_json::from_str::<AuditLine>(&redacted) else {
            continue;
        };
        if line.step.as_deref() == Some("after")
            && let Some(start) = actions.iter_mut().rev().find(|e| Some(e.seq) == line.of)
        {
            start.result = line.result;
            continue;
        }
        actions.push(line);
    }
    if held_by_service {
        return Ok(OwnLog::HeldByService);
    }
    // Non-zero exit without a verified cryptographic failure marker is an
    // operational error, never a tamper alarm.
    if !output.status.success() && tampered.is_empty() {
        let why = env
            .tailnet
            .redact(&last_line(&String::from_utf8_lossy(&output.stderr)));
        return Err(if why.is_empty() {
            "couldn't read this computer's audit log".to_owned()
        } else {
            why
        });
    }
    let entries = actions
        .into_iter()
        .rev()
        .take(40)
        .map(|e| OwnLogEntry {
            time: e.time,
            device: e.device,
            node: e.node,
            action: e.action,
            summary: e.summary,
            result: e.result,
        })
        .collect();
    Ok(OwnLog::Read { entries, tampered })
}

/// How something that outlives this run starts `name` (a terminal
/// window): the AppImage and the program's
/// name when the app runs from one, else the program beside this one.
fn lasting(name: &str) -> pace_cli::Lasting {
    pace_cli::Lasting::of(name).unwrap_or_else(|_| {
        let path = program(name);
        let path = std::path::absolute(&path).unwrap_or(path);
        pace_cli::Lasting {
            program: path.clone(),
            args: vec![],
            file: path,
        }
    })
}

/// Add to Launcher and Point It Here (`add`), or Remove From Launcher:
/// `pace_cli::launcher`, as `pace launcher` runs it.
async fn launcher(env: &Env, add: bool) -> Result<HostChanged, HostFailed> {
    #[cfg(target_os = "linux")]
    {
        let done = tokio::task::spawn_blocking(move || {
            if add {
                pace_cli::launcher::add()
            } else {
                pace_cli::launcher::remove()
            }
        })
        .await;
        match done {
            Ok(Ok(lines)) => Ok(HostChanged::Launcher(
                lines.iter().map(|l| env.tailnet.redact(l)).collect(),
            )),
            Ok(Err(e)) => Err(HostFailed::Said(format!("{e:#}"))),
            Err(e) => Err(HostFailed::Said(e.to_string())),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (env, add);
        Err(HostFailed::Said(
            "only a Linux desktop has a launcher to add to".to_owned(),
        ))
    }
}

/// Opens `pace ssh <member>` in the system's terminal program.
pub fn open_terminal(env: &Env, member: &str, port: u16) -> Result<String, Problem> {
    // A terminal outlives this app, and many are started by a server of
    // their own that an AppImage's mount does not follow.
    let mut words = lasting("pace").words();
    if let Some(dir) = &env.paths.data_dir {
        words.push("--data-dir".into());
        words.push(dir.into());
    }
    words.extend(["ssh".into(), member.into()]);
    if port != pace_ssh::DEFAULT_PORT {
        words.extend(["--port".into(), port.to_string().into()]);
    }
    let shown = format!("pace ssh {member}");
    let mut cmd = crate::terminal::command(&words).ok_or_else(|| {
        Problem::new(
            "No terminal program found",
            format!(
                "Install one (such as xterm), or set `TERMINAL` to the one you use. In a \
                 terminal, this opens {member}: `{shown}`"
            ),
        )
    })?;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Problem::new("Couldn't open a terminal", e.to_string()))?;
    // Reaped when it closes, so it leaves nothing behind.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(format!("A terminal on {member} is opening."))
}

/// What a screen's tab had on that its own window keeps (Pop Out): its
/// sound muted, the clipboard shared or not, Capture Keys, and whether it
/// is a second screen of the computer.
#[derive(Debug, Clone, Copy, Default)]
pub struct Carried {
    pub muted: bool,
    pub capture: bool,
    pub second_screen: bool,
    pub clipboard: bool,
}

/// What to pass the viewer.
#[derive(Debug, Clone)]
pub struct Open {
    pub member: String,
    /// The person chose Disconnect Others: end every other device's
    /// session there as this one joins.
    pub take_over: bool,
    /// This viewer, apart from an earlier one for the same member that is
    /// still closing.
    pub id: u64,
    pub address: String,
    /// Whether the session shares this device's clipboard.
    pub clipboard: bool,
    /// The video codec the person asked for.
    pub codec: pace_viewer::decode::CodecWanted,
    /// What its tab had on, for Pop Out.
    pub carried: Carried,
    /// A point on the monitor to open on: the app window's middle.
    pub at: Option<(i32, i32)>,
    /// Disconnect: ends the viewer this app started.
    pub stop: Arc<tokio::sync::Notify>,
    /// Focus: asks the viewer to raise its window.
    pub focus: Arc<tokio::sync::Notify>,
}

/// What a session is doing, in the viewer's own words
/// (`pace-viewer`'s `report` module): the app says nothing about a session
/// that the session did not say.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionState {
    /// Started; no picture yet.
    Connecting,
    /// Still connecting: the computer's owner is being asked to allow
    /// screen sharing, in these words.
    AskingOwner(String),
    /// A picture shows and input reaches the host.
    Live,
    /// Connected, but the host sends no picture.
    NoPicture,
    /// Connected, and nothing heard for a while.
    Waiting,
    /// The link dropped and the viewer is trying again, for this reason.
    Reconnecting(String),
    /// Over: the window shows why until the person closes it.
    Ended(String),
    /// Over: another device (its roster name) took the session over.
    TakenOver(String),
}

impl SessionState {
    /// Over, either way: its window waits only for the person to close it.
    pub fn over(&self) -> bool {
        matches!(self, SessionState::Ended(_) | SessionState::TakenOver(_))
    }
}

/// One line from the viewer.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionNews {
    State(SessionState),
    /// The Meter's lit bars (4 is excellent) and the delay, while live.
    Meter(u8, Duration),
    /// Guests… was chosen in the window: Invite a Guest, for this
    /// computer, here.
    Guests,
}

impl SessionNews {
    /// Reads one line the viewer wrote.
    fn read(line: &str) -> Option<SessionNews> {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        // A reason can carry a host's own words: plain text, like every
        // word another computer sends.
        let rest = pace_protocol::text::shown(rest.trim()).into_owned();
        let rest = rest.as_str();
        Some(SessionNews::State(match word {
            "asking" => SessionState::AskingOwner(rest.to_owned()),
            "live" => SessionState::Live,
            "no-picture" => SessionState::NoPicture,
            "waiting" => SessionState::Waiting,
            "reconnecting" => SessionState::Reconnecting(rest.to_owned()),
            "ended" => SessionState::Ended(rest.to_owned()),
            "taken-over" => SessionState::TakenOver(rest.to_owned()),
            "guests" => return Some(SessionNews::Guests),
            "meter" => {
                let (bars, ms) = rest.split_once(' ')?;
                return Some(SessionNews::Meter(
                    bars.parse::<u8>().ok()?.clamp(1, 4),
                    Duration::from_millis(ms.parse().ok()?),
                ));
            }
            _ => return None,
        }))
    }
}

/// Starts `pace-viewer` for a computer and follows what it says about the
/// session (`PACE_VIEW_REPORT`). Its log goes to a file, so it keeps
/// running if the app closes. How it ended is what it said last: `failed`
/// before a session started, `ended` after one did; a viewer that exits
/// without either was closed, however its window went away.
pub async fn open(env: Env, open: Open) {
    let problem = async {
        // The demo tailnet's names mean nothing to the viewer: give it the
        // address.
        let address = if env.tailnet.is_demo() {
            let target = (env.resolver())(open.address.clone())
                .await
                .map_err(|e| Problem::from_error(format!("Can't Find {}", open.member), &e))?;
            target.addr.to_string()
        } else {
            open.address.clone()
        };
        std::fs::create_dir_all(&env.log_dir).ok();
        let log_path = env.log_dir.join(format!("view-{}.log", open.member));
        let log = std::fs::File::create(&log_path)
            .map_err(|e| Problem::new("Couldn't open the screen's window", e.to_string()))?;
        let mut cmd = command("pace-viewer");
        cmd.args(env.paths.program_args(&env.paths.viewer_key))
            .args(["connect", &address])
            // What its windows call it: the fleet's name, not an address.
            .args(["--name", &open.member])
            // Only after the person chose Disconnect Others.
            .args(open.take_over.then_some("--disconnect-others"))
            .args((!open.clipboard).then_some("--no-clipboard"))
            .args(["--codec", open.codec.arg()])
            .args(open.carried.second_screen.then_some("--second-screen"))
            .args(open.carried.muted.then_some("--muted"))
            .args(open.carried.capture.then_some("--capture-keys"))
            .args(open.at.map(|(x, y)| format!("--at={x},{y}")))
            .env("NO_COLOR", "1")
            // Focus asks through this pipe: one line, `focus`.
            .env("PACE_VIEW_FOCUS_PIPE", "1")
            // And the session says what it is doing on standard output.
            .env("PACE_VIEW_REPORT", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log);
        let mut child = cmd.spawn().map_err(|e| {
            Problem::new(
                "Couldn't open the screen's window",
                format!("pace-viewer isn't installed next to this app: {e}"),
            )
        })?;
        let mut focus_pipe = child.stdin.take();
        let mut said = child
            .stdout
            .take()
            .map(|out| tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(out)));
        // The viewer's last word: `failed …`, `ended …`, `taken-over …`
        // or `in-use …`.
        let mut last: Option<Last> = None;
        let status = loop {
            tokio::select! {
            status = child.wait() => break status
                .map_err(|e| Problem::new("The screen's window stopped", e.to_string()))?,
            line = async {
                match &mut said {
                    Some(lines) => lines.next_line().await,
                    None => std::future::pending().await,
                }
            } => match line {
                Ok(Some(line)) => {
                    if let Some(said) = Last::read(&line) {
                        last = Some(said);
                    }
                    if let Some(news) = SessionNews::read(&line) {
                        env.send(Event::Session {
                            member: open.member.clone(),
                            id: open.id,
                            news,
                        });
                    }
                }
                // Closed: only the exit is left to wait for.
                _ => said = None,
            },
            () = open.focus.notified() => {
                use tokio::io::AsyncWriteExt;
                if let Some(pipe) = &mut focus_pipe
                    && pipe.write_all(b"focus\n").await.is_err()
                {
                    focus_pipe = None;
                }
            }
            () = open.stop.notified() => {
                // Disconnect: the person's choice, so no reason to show.
                // Ask the viewer to close first, as closing its window
                // does, so it says goodbye and the host frees the screen
                // at once instead of after its idle timeout. The pipe is
                // the way on every system; a signal also reaches a viewer
                // that has no window yet, where there is one to send.
                use tokio::io::AsyncWriteExt;
                let mut asked = false;
                if let Some(pipe) = &mut focus_pipe {
                    asked = pipe.write_all(b"close\n").await.is_ok()
                        && pipe.flush().await.is_ok();
                }
                #[cfg(unix)]
                if let Some(pid) = child.id() {
                    asked |= std::process::Command::new("kill")
                        .args(["-TERM", &pid.to_string()])
                        .status()
                        .is_ok_and(|s| s.success());
                }
                if asked {
                    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                }
                let _ = child.kill().await;
                return Ok(());
            }
            }
        };
        // What it wrote just before it exited.
        if let Some(lines) = &mut said {
            while let Ok(Ok(Some(line))) =
                tokio::time::timeout(Duration::from_millis(200), lines.next_line()).await
            {
                if let Some(said) = Last::read(&line) {
                    last = Some(said);
                }
            }
        }
        match last {
            Some(Last::Failed(why)) => Err(Problem::new(
                format!("Couldn't open {}", open.member),
                sentence(why.strip_prefix("Couldn't connect: ").unwrap_or(&why)),
            )),
            Some(Last::Ended(why)) => Err(Problem::new(
                format!("The session with {} ended", open.member),
                sentence(&why),
            )),
            // It is full: the app says who has it, and offers Disconnect
            // Others. Not a failure.
            Some(Last::InUse(holder)) => {
                env.send(Event::InUse {
                    member: open.member.clone(),
                    holder,
                });
                Ok(())
            }
            Some(Last::TakenOver(by)) => {
                env.send(Event::TakenOver {
                    member: open.member.clone(),
                    id: open.id,
                    by,
                });
                Ok(())
            }
            // Back to Pace Remote: the computer opens in a tab again, now
            // that the window has said its goodbye.
            Some(Last::Docked) => {
                env.send(Event::Docked {
                    member: open.member.clone(),
                    id: open.id,
                });
                Ok(())
            }
            // A panic or a crash is the viewer's own fault, not a way of
            // closing.
            None if crashed(&status) => Err(Problem::new(
                format!("The window for {} stopped", open.member),
                format!("It quit with an error. Its log is {}.", log_path.display()),
            )),
            // Closed: its window, Leave, or the window gone from outside
            // (an X server's I/O error is not a reason to show anyone).
            None => Ok(()),
        }
    }
    .await;
    env.send(Event::ViewerClosed {
        member: open.member,
        id: open.id,
        problem: problem.err(),
    });
}

/// How a viewer the app started said its session ended, as its last
/// report line.
/// The viewer ended by its own fault: a panic (Rust's 101), or the system
/// stopped it for a fault or an abort. Not closed, nor stopped from outside.
fn crashed(status: &std::process::ExitStatus) -> bool {
    if status.code() == Some(101) {
        return true;
    }
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(status) {
        // SIGILL, SIGTRAP, SIGABRT, SIGFPE, SIGSEGV, and SIGBUS (7 on Linux,
        // 10 on a Mac).
        const BUS: i32 = if cfg!(target_os = "linux") { 7 } else { 10 };
        return matches!(signal, 4 | 5 | 6 | 8 | 11) || signal == BUS;
    }
    // An NTSTATUS error: an access violation (0xC0000005), a stack
    // overflow (0xC00000FD), an abort (0xC0000409).
    #[cfg(windows)]
    if let Some(code) = status.code() {
        return code as u32 >= 0xC000_0000;
    }
    false
}

#[derive(Debug, Clone, PartialEq)]
enum Last {
    /// It never connected: why.
    Failed(String),
    /// The host or the link ended it: why.
    Ended(String),
    /// As many devices (their roster names) have the screen as can.
    InUse(String),
    /// Another device (its roster name) disconnected this one.
    TakenOver(String),
    /// Back to Pace Remote was chosen in the window.
    Docked,
}

impl Last {
    fn read(line: &str) -> Option<Last> {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        // A host's words, and a peer's name: plain text.
        let rest = pace_protocol::text::shown_within(rest.trim(), 300).into_owned();
        Some(match word {
            "failed" => Last::Failed(rest),
            "ended" => Last::Ended(rest),
            "full" => Last::InUse(rest),
            "taken-over" => Last::TakenOver(rest),
            "docked" => Last::Docked,
            _ => return None,
        })
    }
}

/// The last line with words in it, without a log line's time stamp and
/// level.
pub fn last_line(text: &str) -> String {
    let line = text
        .lines()
        .rev()
        .map(strip_ansi)
        .find(|l| !l.trim().is_empty())
        .unwrap_or_default();
    let line = line.trim();
    // `2026-11-18T20:00:00.000Z  INFO pace_viewer: message`
    for level in [" ERROR ", " WARN ", " INFO ", " DEBUG "] {
        if let Some((_, rest)) = line.split_once(level) {
            return rest
                .split_once(": ")
                .map_or(rest, |(_, msg)| msg)
                .to_owned();
        }
    }
    // A program's own failure: `Error: message`, as Rust's main prints it.
    without_program(line).to_owned()
}

/// A command's error without the program's name in front of it: the app
/// says what failed in its own words.
fn without_program(line: &str) -> &str {
    ["pace-host: ", "pace-viewer: ", "pace: ", "Error: "]
        .iter()
        .find_map(|prefix| line.strip_prefix(prefix))
        .unwrap_or(line)
}

fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The app's own directory: settings and logs.
pub fn app_dir(data_dir: Option<&Path>) -> PathBuf {
    match data_dir {
        Some(dir) => dir.join("app"),
        None => dirs::data_local_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("pace-remote")
            .join("app"),
    }
}

/// This machine's update state, from `pace-host update --check --json`.
#[derive(Debug, Clone, Deserialize)]
pub struct UpdateCheck {
    pub channel: String,
    pub stable_exists: bool,
    /// Why this copy does not update itself (a package manager's), and
    /// what updates it instead.
    #[serde(default)]
    pub managed: Option<String>,
    /// A Mac build signed ad hoc: macOS takes its permissions away when it
    /// is replaced.
    #[serde(default)]
    pub loses_permissions: bool,
    /// The system service's own copy of the programs, when it has one.
    #[serde(default)]
    pub system_service: Option<SystemServiceCopy>,
    /// A newer version on this machine's channel.
    pub available: Option<String>,
    /// Why no update could be checked.
    pub error: Option<String>,
    /// Whether this computer updates by itself.
    #[serde(default)]
    pub auto: UpdateAuto,
    /// That, in words.
    #[serde(default)]
    pub auto_says: String,
}

/// What `pace-host update --check --json` says of updating by itself.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateAuto {
    /// `off`, `notify` or `install`.
    #[serde(default)]
    pub mode: String,
}

/// What `pace-host update --check --json` says of a system service's
/// own copy.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct SystemServiceCopy {
    pub version: Option<String>,
    /// The package manager updates it.
    #[serde(default)]
    pub packaged: bool,
    /// It is not the copy this app runs from.
    #[serde(default)]
    pub separate: bool,
    /// It runs another version than this copy.
    #[serde(default)]
    pub behind: bool,
}

pub async fn update_check(env: Env) {
    let result = async {
        let output = command("pace-host")
            .args(env.paths.program_args(&env.paths.host_key))
            .args(["update", "--check", "--json"])
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| format!("pace-host isn't installed next to this app: {e}"))?;
        serde_json::from_slice::<UpdateCheck>(&output.stdout).map_err(|_| {
            let line = last_line(&String::from_utf8_lossy(&output.stderr));
            if line.is_empty() {
                "this pace-host can't report on updates".to_owned()
            } else {
                sentence(&line)
            }
        })
    }
    .await;
    env.send(Event::UpdateCheck(result));
}

/// Whether this account may change the folder the programs run from: not
/// the installer's `C:\Program Files\Pace Remote` without an
/// administrator's approval.
#[cfg(windows)]
fn programs_writable() -> bool {
    let Some(dir) = program("pace-host").parent().map(Path::to_path_buf) else {
        return false;
    };
    let probe = dir.join(format!(".pace-remote-write-{}", std::process::id()));
    let made = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok();
    if made {
        let _ = std::fs::remove_file(&probe);
    }
    made
}

/// Sets whether this computer updates by itself: `off`, `notify` or `on`.
pub async fn set_update_auto(env: Env, mode: &'static str) {
    let result = async {
        let output = command("pace-host")
            .args(env.paths.program_args(&env.paths.host_key))
            .args(["update", "--auto", mode])
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| Problem::new("Couldn't change that", e.to_string()))?;
        if output.status.success() {
            Ok(sentence(&last_line(&String::from_utf8_lossy(
                &output.stdout,
            ))))
        } else {
            let why = last_line(&String::from_utf8_lossy(&output.stderr));
            Err(Problem::new(
                "Couldn't change that",
                sentence(without_program(&why)),
            ))
        }
    }
    .await;
    env.send(Event::Done(Action::UpdateAuto, result));
    update_check(env).await;
}

/// Runs `pace-host update` on this machine, then checks again.
pub async fn update_this(env: Env) {
    let result = async {
        // Installed in a folder only administrators may change (the
        // installer's Program Files): Windows asks for an administrator's
        // approval, as the installer did.
        #[cfg(windows)]
        if !programs_writable() {
            return elevated(&["update".to_owned()])
                .await
                .map(|()| "Updated. Sharing restarts on the new version.".to_owned())
                .map_err(|_| {
                    Problem::new(
                        "No update was installed",
                        "Windows didn't get an administrator's approval, or the step failed. \
                         Nothing changed here.",
                    )
                });
        }
        let output = command("pace-host")
            .args(env.paths.program_args(&env.paths.host_key))
            .arg("update")
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| Problem::new("Couldn't run the update", e.to_string()))?;
        let said = String::from_utf8_lossy(&output.stdout);
        if output.status.success() {
            Ok(sentence(&last_line(&said)))
        } else {
            let why = last_line(&String::from_utf8_lossy(&output.stderr));
            Err(Problem::new(
                "No update was installed",
                sentence(without_program(&why)),
            ))
        }
    }
    .await;
    env.send(Event::Done(Action::UpdateThis, result));
    update_check(env).await;
}
