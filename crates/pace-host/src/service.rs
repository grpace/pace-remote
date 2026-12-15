//! The service behind `pace share on`, `off` and `pace share`: install the
//! host so it starts by itself and comes back when it stops, remove it,
//! and say how it is doing.
//!
//! - Linux: a systemd user service, `pace-host.service`. It starts when
//!   the user's service manager does (at login, or at boot with lingering)
//!   and systemd restarts it if it fails. Logs go to the journal.
//! - Windows: a scheduled task, `pace-host`, that starts at the user's
//!   sign-in in their session (capture and input only work there), and
//!   every minute while they are signed in, which starts the supervisor
//!   again if it died.
//!   The supervisor frees the console Windows opens for it, so no window
//!   stays on the desktop. Logs go to `host.log` in the data directory.
//! - macOS: a launch agent, `~/Library/LaunchAgents/pace-host.plist`,
//!   that launchd starts in the user's GUI session at login and again if
//!   it exits. Logs go to `host.log` in the data directory. A host started
//!   this way needs its own Screen Recording and Accessibility grants.
//!
//! Each starts `pace-host service run`, a small supervisor that runs
//! `pace-host run` as its child and starts it again whenever it exits,
//! waiting longer after each quick failure. On Linux it also finds the X
//! display at run time when none was given: the desktop session puts
//! `DISPLAY`, `XAUTHORITY` and, on Wayland, `WAYLAND_DISPLAY` in the
//! service manager's environment at login, so the supervisor reads them
//! there and restarts the host when they change (a new login). With no
//! display yet, the host still listens and tells a viewer that nobody is
//! signed in.

use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Debug, clap::Subcommand)]
pub enum ServiceCommand {
    /// Install the host as a service that starts by itself and restarts if
    /// it stops, and start it now. Options after `--` go to `pace share
    /// now`, for example `-- --fps 120`.
    ///
    /// On Windows, from an administrator's prompt this installs a Windows
    /// service that starts with the computer and shows the sign-in
    /// screen; without administrator rights, a scheduled task that starts
    /// the host when you sign in, and shares nothing before.
    Install {
        /// Install the sign-in task instead of the Windows service, even
        /// from an administrator's prompt.
        #[cfg(windows)]
        #[arg(long)]
        task: bool,
        /// The account the service's data belongs to, as DOMAIN\user. By
        /// default whoever runs this. Its key and fleet are moved from the
        /// profile folder Windows has on record for it.
        #[cfg(windows)]
        #[arg(long, conflicts_with = "task")]
        owner: Option<String>,
        /// Install the system service (Linux and macOS): it starts with
        /// the computer, before anyone signs in, and shows the sign-in
        /// and lock screens. Run it once with sudo, from Pace Remote
        /// installed by the .rpm, the .deb or the Mac app.
        #[cfg(unix)]
        #[arg(long)]
        system: bool,
        /// The account whose computer this is, for --system: its desktop,
        /// shells and files are the ones served. By default whoever ran
        /// sudo.
        #[cfg(unix)]
        #[arg(long, requires = "system")]
        owner: Option<String>,
        /// Options for `pace share now`, after `--`.
        #[arg(last = true)]
        run_args: Vec<String>,
    },
    /// Stop the service and remove it. As an administrator (sudo), the
    /// system service; otherwise your own.
    Uninstall {
        /// Delete this computer's key, settings and fleet membership too,
        /// instead of moving them back to their owner's folder (the
        /// Windows service and the system service only).
        #[arg(long)]
        delete_data: bool,
        /// Leave this account's kept shells running: what the system
        /// service's install asks for when it takes over from this
        /// account's own service, since sharing goes on.
        #[arg(long, hide = true)]
        keep_shells: bool,
    },
    /// Lets the viewing key named pair this computer into a fleet for a
    /// few minutes: what joining a fleet asks an administrator for when
    /// the host is a system service.
    #[command(hide = true)]
    AllowJoin {
        /// The viewing key's fingerprint.
        #[arg(long)]
        viewer: String,
    },
    /// What the system service's install runs as the owner: prints the
    /// owner's host key and fleet for the service to take.
    #[cfg(unix)]
    #[command(hide = true)]
    HandOver {
        /// Delete the key instead, once the service holds it.
        #[arg(long)]
        remove: bool,
        /// Print the owner's copy of Cisco's OpenH264 instead.
        #[arg(long)]
        library: bool,
        /// The built-in Tailscale's identity instead of the key: stops
        /// the owner's node and prints it, or with --remove deletes it.
        #[arg(long)]
        tailnet: bool,
        /// The owner's audit log instead of the key: prints it, or with
        /// --remove deletes it, once the service holds it.
        #[arg(long)]
        audit: bool,
    },
    /// What the system service's install runs as the service's account:
    /// keeps the Tailscale identity it reads from standard input.
    #[cfg(unix)]
    #[command(hide = true)]
    TakeTailnet,
    /// What root runs as the system service's account (Linux): prints one
    /// of the service's keys, which root does not read itself.
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    GiveKey {
        /// The key's file.
        #[arg(long)]
        key: std::path::PathBuf,
    },
    /// What the system service's uninstall runs as the owner: puts the
    /// host key it reads from standard input back.
    #[cfg(unix)]
    #[command(hide = true)]
    TakeBack {
        /// Read the service's audit log from standard input, instead of
        /// the bundle.
        #[arg(long)]
        audit: bool,
    },
    /// Say whether the service is installed and running, where its logs
    /// are, and its last error. A service that starts another copy of
    /// Pace Remote is pointed at this one first (see `follow`).
    Status,
    /// What the app runs when it starts: a service that starts another
    /// copy of Pace Remote (moved, replaced, or opened from somewhere
    /// else before) is installed again from this one, with the options
    /// it had.
    #[command(hide = true)]
    Follow,
    /// The supervisor the service starts: runs `pace-host run` with these
    /// options and restarts it when it exits.
    #[command(hide = true)]
    Run {
        #[arg(last = true)]
        run_args: Vec<String>,
    },
    /// What the service runs after it stops, from an AppImage: unmounts
    /// what the stopped service left of it.
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    Tidy,
}

/// What the supervisor writes down for `status`: the processes, and how
/// often the host had to be restarted.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    pub supervisor_pid: u32,
    pub host_pid: Option<u32>,
    /// Unix seconds when the host last started.
    pub host_started: u64,
    pub restarts: u32,
    /// How the host last ended, if it has.
    pub last_exit: Option<String>,
    /// The X display the host was given (Linux).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    /// The supervisor's version: how an update sees that the new version
    /// came up (`pace update`).
    #[serde(default)]
    pub version: String,
}

pub fn state_path(data_dir: &Path) -> PathBuf {
    pace_network::machine::service_dir(data_dir).join("service-state.json")
}

pub fn read_state(data_dir: &Path) -> Option<State> {
    serde_json::from_slice(&std::fs::read(state_path(data_dir)).ok()?).ok()
}

fn write_state(data_dir: &Path, state: &State) {
    if let Ok(json) = serde_json::to_vec_pretty(state) {
        let path = state_path(data_dir);
        if let Some(dir) = path.parent() {
            let _ = pace_network::machine::make_service_dir(dir);
        }
        let _ = std::fs::write(path, json);
    }
}

/// The service's health, for `status` and `doctor`.
pub struct Health {
    pub installed: bool,
    pub running: bool,
    /// One line on each thing worth knowing, already in words.
    pub notes: Vec<String>,
    /// Where the logs are, as something to type or open.
    pub logs: String,
    pub last_error: Option<String>,
}

/// Ends every kept shell this account has here, and what holds them:
/// they outlive the host, and must not outlive its removal. How many
/// holders there were.
pub async fn end_kept_shells(why: &str) -> usize {
    pace_ssh::retire_shell_holders(why).await
}

/// What a kept shell's devices are told when sharing is removed.
const REMOVED: &str = "Pace Remote's sharing was removed from this computer";

pub fn command(
    command: ServiceCommand,
    data_dir_arg: Option<&Path>,
    fleet_dir_arg: Option<&Path>,
    data_dir: &Path,
) -> anyhow::Result<()> {
    // Removing the service removes what it left running too: the kept
    // shells, which are held apart from it. As an administrator removing
    // a system service, the owner's are ended as the owner, further on.
    if matches!(
        command,
        ServiceCommand::Uninstall {
            keep_shells: false,
            ..
        }
    ) && !test_service()
        && let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
    {
        if let Some(dir) = fleet_dir_arg {
            runtime.block_on(pace_ssh::retire_shell_holder(dir, REMOVED));
        }
        runtime.block_on(end_kept_shells(REMOVED));
        // On Windows a holder may have run as a scheduled task of its
        // own, which it removes when it ends; one that was stopped
        // before it could is removed here.
        #[cfg(windows)]
        platform::remove_holder_tasks();
    }
    match command {
        #[cfg(windows)]
        ServiceCommand::Install {
            task: false,
            owner,
            run_args,
        } if crate::windows::desktop::is_elevated() && !test_service() => {
            // The sign-in task gives way to the service.
            if platform::installed_task() {
                platform::uninstall_task(data_dir)?;
            }
            let ports = crate::settings::load(data_dir)
                .map(|file| crate::settings::Resolved::new(&file, &Default::default()))
                .ok();
            crate::windows::winservice::install(crate::windows::winservice::Install {
                run_args,
                owner,
                port: pace_protocol::DEFAULT_PORT,
                ssh_port: ports.map_or(pace_ssh::DEFAULT_PORT, |s| s.number("ssh-port") as u16),
            })
        }
        #[cfg(unix)]
        ServiceCommand::Install {
            system: true,
            owner,
            ..
        } => crate::system::install::install(owner.as_deref()),
        ServiceCommand::AllowJoin { viewer } => crate::hostkey::allow_join(&viewer),
        #[cfg(unix)]
        ServiceCommand::HandOver { library: true, .. } => {
            crate::system::install::hand_over_library()
        }
        #[cfg(unix)]
        ServiceCommand::HandOver {
            audit: true,
            remove,
            ..
        } => crate::system::install::hand_over_audit(remove),
        #[cfg(unix)]
        ServiceCommand::HandOver {
            tailnet: true,
            remove,
            ..
        } => crate::system::install::hand_over_tailnet(remove),
        #[cfg(unix)]
        ServiceCommand::TakeTailnet => crate::system::install::take_tailnet(),
        #[cfg(target_os = "linux")]
        ServiceCommand::GiveKey { key } => crate::system::install::give_key(&key),
        #[cfg(unix)]
        ServiceCommand::HandOver { remove, .. } => crate::system::install::hand_over(remove),
        #[cfg(unix)]
        ServiceCommand::TakeBack { audit: true } => crate::system::install::take_back_audit(),
        #[cfg(unix)]
        ServiceCommand::TakeBack { audit: false } => crate::system::install::take_back(),
        ServiceCommand::Install { run_args, .. } => {
            #[cfg(unix)]
            if !test_service()
                && let Some(marker) = crate::system::installed()
            {
                anyhow::bail!(
                    "this computer shares through a system service (installed for {}), which \
                     already starts with the computer. To go back to a host that starts when you \
                     sign in, remove it first: sudo pace share off",
                    marker.owner
                );
            }
            let exe = program()?;
            let mut args: Vec<String> = exe
                .args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            if let Some(dir) = data_dir_arg {
                args.push("--data-dir".to_owned());
                args.push(absolute(dir)?.display().to_string());
            }
            // The host must read the same fleet as the one installing it.
            if let Some(dir) = fleet_dir_arg {
                args.push("--fleet-dir".to_owned());
                args.push(absolute(dir)?.display().to_string());
            }
            args.extend(["service".to_owned(), "run".to_owned()]);
            if !run_args.is_empty() {
                args.push("--".to_owned());
                args.extend(run_args);
            }
            platform::install(&exe.program, &args, data_dir, true)
        }
        #[cfg(windows)]
        ServiceCommand::Uninstall { delete_data, .. } => {
            // Also with the service gone but its folder still here: an
            // uninstall that stopped before moving the data back (a link
            // in the way) is finished by running it again.
            if !test_service()
                && (crate::windows::winservice::installed()
                    || !matches!(
                        pace_network::machine::folder(),
                        pace_network::machine::Folder::Absent
                    ))
            {
                crate::windows::winservice::uninstall(delete_data)?;
                if platform::installed_task() {
                    platform::uninstall_task(data_dir)?;
                }
                return Ok(());
            }
            platform::uninstall(data_dir)
        }
        #[cfg(unix)]
        ServiceCommand::Uninstall { delete_data, .. }
            if !test_service()
                && (crate::system::my_uid() == 0 || crate::system::installed().is_some()) =>
        {
            crate::system::install::uninstall(delete_data)
        }
        #[cfg(not(windows))]
        ServiceCommand::Uninstall { .. } => platform::uninstall(data_dir),
        ServiceCommand::Status => {
            // The system service, when that is how this computer's host
            // runs.
            #[cfg(unix)]
            if !pace_network::standin::only()
                && let Some(status) = crate::system::install::status()
            {
                let healthy = status.print();
                if !healthy {
                    std::process::exit(1);
                }
                return Ok(());
            }
            match follow(data_dir) {
                Ok(Some(moved)) => println!("{moved}\n"),
                Ok(None) => {}
                Err(e) => eprintln!("{e:#}\n"),
            }
            let health = health(data_dir);
            print_health(&health, data_dir);
            if health.installed && !health.running {
                std::process::exit(1);
            }
            Ok(())
        }
        ServiceCommand::Follow => {
            if let Some(moved) = follow(data_dir)? {
                println!("{moved}");
            }
            Ok(())
        }
        ServiceCommand::Run { run_args } => {
            #[cfg(target_os = "linux")]
            platform::tidy();
            supervise(data_dir_arg, fleet_dir_arg, data_dir, &run_args)
        }
        #[cfg(target_os = "linux")]
        ServiceCommand::Tidy => {
            platform::tidy();
            Ok(())
        }
    }
}

/// This program's command line for a systemd unit of its own, with these
/// words after the folders it was told to use.
#[cfg(target_os = "linux")]
pub fn unit_command(
    data_dir_arg: Option<&Path>,
    fleet_dir_arg: Option<&Path>,
    words: &[&str],
) -> anyhow::Result<String> {
    let exe = program()?;
    let mut line = platform::quote(&exe.program.to_string_lossy());
    let mut add = |word: &str| {
        line.push(' ');
        line.push_str(&platform::quote(word));
    };
    for arg in &exe.args {
        add(&arg.to_string_lossy());
    }
    for (flag, dir) in [("--data-dir", data_dir_arg), ("--fleet-dir", fleet_dir_arg)] {
        if let Some(dir) = dir {
            add(flag);
            add(&absolute(dir)?.display().to_string());
        }
    }
    for word in words {
        add(word);
    }
    Ok(line)
}

fn print_health(health: &Health, data_dir: &Path) {
    let state = match (health.installed, health.running) {
        (false, _) => "not installed",
        (true, true) => "installed and running",
        (true, false) => "installed, not running",
    };
    println!("Service: {state}");
    if health.running
        && let Some(s) = read_state(data_dir)
    {
        if let Some(pid) = s.host_pid {
            println!("Host: process {pid}, up since {}", ago(s.host_started));
        }
        if s.restarts > 0 {
            println!(
                "Restarted: {} time{}, last because {}",
                s.restarts,
                if s.restarts == 1 { "" } else { "s" },
                s.last_exit.as_deref().unwrap_or("it stopped")
            );
        }
        if let Some(display) = &s.display {
            println!("Display: {display}");
        }
    }
    for note in &health.notes {
        println!("{note}");
    }
    println!("Logs: {}", health.logs);
    println!(
        "Last error: {}",
        health.last_error.as_deref().unwrap_or("none logged")
    );
    if !health.installed && !pace_network::standin::only() {
        println!("To install it: pace share on");
    }
}

/// "3 minutes ago", for a Unix time.
fn ago(unix: u64) -> String {
    let secs = now_unix().saturating_sub(unix);
    match secs {
        0..120 => format!("{} ago", pace_protocol::text::count(secs, "second")),
        120..7200 => format!("{} minutes ago", secs / 60),
        7200..172_800 => format!("{} hours ago", secs / 3600),
        _ => format!("{} days ago", secs / 86_400),
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// This program, as the service should start it: the AppImage and this
/// program's name when it runs from one, whose own path is a mount that
/// is gone when this run ends.
fn program() -> anyhow::Result<pace_update::appimage::Lasting> {
    pace_update::appimage::Lasting::of_this_program("pace-host")
        .context("can't find this program's own path")
}

fn absolute(path: &Path) -> anyhow::Result<PathBuf> {
    std::path::absolute(path).with_context(|| format!("can't resolve {}", path.display()))
}

/// The last warning or error among log lines, without its timestamp.
fn last_problem<'a>(lines: impl DoubleEndedIterator<Item = &'a str>) -> Option<String> {
    lines
        .rev()
        .find(|l| l.contains(" ERROR ") || l.contains(" WARN "))
        .map(|l| {
            // "2026-11-18T10:00:00.000000Z  WARN pace_host: text"
            let l = l.trim();
            match l.split_once(' ') {
                Some((stamp, rest)) if stamp.contains('T') => {
                    format!(
                        "{} ({})",
                        rest.trim(),
                        stamp.split('.').next().unwrap_or(stamp)
                    )
                }
                _ => l.to_owned(),
            }
        })
}

/// Runs `pace-host run` and starts it again whenever it exits. Never
/// returns.
fn supervise(
    data_dir_arg: Option<&Path>,
    fleet_dir_arg: Option<&Path>,
    data_dir: &Path,
    run_args: &[String],
) -> anyhow::Result<()> {
    let exe = std::env::current_exe().context("can't find this program's own path")?;
    let mut state = State {
        supervisor_pid: std::process::id(),
        version: pace_update::VERSION.to_owned(),
        ..State::default()
    };
    let mut backoff = Duration::from_secs(1);
    #[cfg(windows)]
    platform::detach_console();
    tracing::info!("the service started; running the host");
    loop {
        let mut cmd = Command::new(&exe);
        if let Some(dir) = data_dir_arg {
            cmd.arg("--data-dir").arg(dir);
        }
        if let Some(dir) = fleet_dir_arg {
            cmd.arg("--fleet-dir").arg(dir);
        }
        cmd.arg("run").args(run_args);
        cmd.env(crate::update::SUPERVISED, "1");
        let display = platform::prepare_child(&mut cmd, run_args, data_dir);
        #[cfg(target_os = "linux")]
        platform::adopt_on_spawn(&mut cmd);
        // The host reads nothing; under the service there is no console.
        cmd.stdin(std::process::Stdio::null());
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => {
                tracing::error!("cannot start the host: {e}; trying again in 30 s");
                std::thread::sleep(Duration::from_secs(30));
                continue;
            }
        };
        platform::adopt(&child);
        state.host_pid = Some(child.id());
        state.host_started = now_unix();
        state.display = display.as_ref().map(platform::describe_display);
        write_state(data_dir, &state);
        let started = Instant::now();

        let ended = wait(&mut child, || {
            platform::display_now(run_args).is_some_and(|now| Some(&now) != display.as_ref())
        });
        let why = match ended {
            Ended::Exited(status) => format!("it exited ({status})"),
            Ended::DisplayChanged => {
                // Stopped on purpose: not a failure of a version on trial.
                crate::update::end_run(data_dir);
                "the desktop session changed".to_owned()
            }
        };
        state.host_pid = None;
        state.restarts += 1;
        state.last_exit = Some(why.clone());
        write_state(data_dir, &state);
        // A host that failed on its own, with the desktop it was given
        // still there, during a new version's trial: that version goes
        // back, and this supervisor with it.
        if let Ended::Exited(status) = &ended
            && !status.success()
            && platform::display_now(run_args) == display
        {
            crate::update::trial_failed(data_dir);
        }

        // A host that ran a while is restarted after a second; one that
        // keeps failing quickly, less and less often.
        if matches!(ended, Ended::DisplayChanged) || started.elapsed() > Duration::from_secs(60) {
            backoff = Duration::from_secs(1);
        }
        tracing::warn!(
            "the host stopped: {why}; starting it again in {} s",
            backoff.as_secs()
        );
        std::thread::sleep(backoff);
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

enum Ended {
    Exited(std::process::ExitStatus),
    DisplayChanged,
}

/// Waits for the child to exit, checking every few seconds whether it
/// should be restarted for a new display.
fn wait(child: &mut Child, display_changed: impl Fn() -> bool) -> Ended {
    let mut checked = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ended::Exited(status),
            Ok(None) => {}
            Err(e) => {
                tracing::warn!("cannot check on the host: {e}");
            }
        }
        if checked.elapsed() > Duration::from_secs(5) {
            checked = Instant::now();
            if display_changed() {
                tracing::info!("the desktop session changed; restarting the host for it");
                let _ = child.kill();
                let _ = child.wait();
                return Ended::DisplayChanged;
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "linux")]
pub use linux::{quote, unquote};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;

/// Moves a log over 8 MB aside, keeping one older file: a log and its
/// older file together stay under 16 MB.
pub fn rotate(log: &Path) {
    if std::fs::metadata(log).is_ok_and(|m| m.len() > 8 << 20) {
        let _ = std::fs::rename(log, log.with_extension("log.old"));
    }
}

/// Writes log lines to `log`, kept open between them. Every so many
/// lines it looks at the file's size and sets it aside past it
/// ([`rotate`]), while running too, so nothing a caller does grows it
/// without end; the helpers a service starts write to the same file,
/// which is why its size is asked and not counted.
pub fn log_file(log: PathBuf) -> impl Fn(&[u8]) + Send + Sync + 'static {
    use std::io::Write;
    /// Lines between two looks at the file's size.
    const LOOK_EVERY: u32 = 32;
    let open: std::sync::Mutex<(Option<std::fs::File>, u32)> = std::sync::Mutex::new((None, 0));
    move |line| {
        let mut open = open.lock().unwrap_or_else(|e| e.into_inner());
        let (file, lines) = &mut *open;
        if file.is_none() || *lines >= LOOK_EVERY {
            *lines = 0;
            if std::fs::metadata(&log).is_ok_and(|m| m.len() > 8 << 20) || file.is_none() {
                *file = None;
                rotate(&log);
                *file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&log)
                    .ok();
            }
        }
        *lines += 1;
        if let Some(open) = file
            && open.write_all(line).is_err()
        {
            // Tried again from the next line.
            *file = None;
        }
    }
}

/// What the Windows service writes when it starts, where the supervisor
/// writes its own: the service is its own supervisor, restarted by
/// Windows. `status` and `pace update` read it.
#[cfg(windows)]
pub fn note_service_started(data_dir: &Path) {
    write_state(
        data_dir,
        &State {
            supervisor_pid: std::process::id(),
            host_pid: Some(std::process::id()),
            host_started: now_unix(),
            version: pace_update::VERSION.to_owned(),
            ..State::default()
        },
    );
}

/// The log the Windows service and its helpers write to.
#[cfg(windows)]
pub fn service_log(data_dir: &Path) -> PathBuf {
    let log = platform::log_path(data_dir);
    rotate(&log);
    log
}

/// The service's health for `doctor`.
pub fn health(data_dir: &Path) -> Health {
    if off_limits() {
        return Health {
            installed: false,
            running: false,
            notes: vec![
                "This is a stand-in machine: it has no service, and reads none of this \
                 computer's."
                    .to_owned(),
            ],
            logs: "none on a stand-in machine".to_owned(),
            last_error: None,
        };
    }
    let mut health = platform::health(data_dir);
    if let Some(other) = other_copy() {
        health.notes.insert(0, other.said());
    }
    health
}

impl OtherCopy {
    /// What `pace share` and `pace doctor` say of it.
    pub fn said(&self) -> String {
        if self.exists {
            format!(
                "It starts another copy of Pace Remote than this one: {}",
                self.file.display()
            )
        } else {
            format!(
                "It starts a copy of Pace Remote that isn't there anymore: {} (moved or \
                 deleted)",
                self.file.display()
            )
        }
    }
}

/// Whether `pid` is a live pace-host process, not another program that
/// took over the number.
pub fn host_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        // The service's own process cannot be opened by its unelevated
        // owner, but the service manager says which process it is.
        platform::is_host(pid) || crate::windows::winservice::process_id() == Some(pid)
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read(format!("/proc/{pid}/cmdline"))
            .is_ok_and(|c| String::from_utf8_lossy(&c).contains("pace-host"))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
    }
}

/// Restarts the service, so it runs the programs installed now. `false`
/// when the host is not installed as a service.
pub fn restart(data_dir: &Path) -> anyhow::Result<bool> {
    if off_limits() {
        return Ok(false);
    }
    platform::restart(data_dir)
}

/// The program of a Windows sign-in task that runs from another folder
/// than `dir`: a copy of its own, which an update of this one must reach.
pub fn task_copy_elsewhere(dir: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if pace_network::standin::only() {
            return None;
        }
        let program = platform::task_program()?;
        let same = match (program.parent()?.canonicalize(), dir.canonicalize()) {
            (Ok(theirs), Ok(ours)) => theirs == ours,
            _ => program.parent() == Some(dir),
        };
        (!same && program.is_file()).then_some(program)
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        None
    }
}

/// Whether the host is installed as a service.
pub fn installed() -> bool {
    !off_limits() && platform::installed()
}

/// The variable that names a test service under the guard for real data.
const TEST_SERVICE: &str = "PACE_TEST_SERVICE";

/// A test service's name: under the guard for real data
/// (`PACE_STANDIN_ONLY`), `PACE_TEST_SERVICE` names a service apart from
/// the real one (a launch agent's label, a systemd user unit's name, a
/// scheduled task's), which `pace share on`, `off`, `pace share` and the
/// app's start then use (docs/development.md, "The Guard for Real
/// Data").
fn test_name() -> Option<String> {
    if !pace_network::standin::only() {
        return None;
    }
    std::env::var(TEST_SERVICE).ok().filter(|name| {
        name != "pace-host"
            && name.starts_with("pace-host-test")
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// Whether a test service is named ([`test_name`]).
pub fn test_service() -> bool {
    test_name().is_some()
}

/// The service's name: `pace-host`, or a test service's.
fn name() -> String {
    test_name().unwrap_or_else(|| "pace-host".to_owned())
}

/// Whether the service is not this program's to look at: on a stand-in
/// machine, unless a test service is named.
fn off_limits() -> bool {
    pace_network::standin::only() && test_name().is_none()
}

/// The installed service starts another copy of Pace Remote than this
/// one: a copy that was moved, replaced, or opened from somewhere else
/// when sharing was turned on (the disk image, a build folder, another
/// AppImage).
#[derive(Debug, Clone)]
pub struct OtherCopy {
    /// The file it starts: the program, or the AppImage.
    pub file: PathBuf,
    /// Whether that file is still there.
    pub exists: bool,
    /// Its options after the copy's own words: the folders, `service
    /// run`, and what goes to the host.
    rest: Vec<String>,
}

/// The copy the service the person installed starts, when it is not
/// this one. `None` when no such service is installed, on a stand-in
/// machine, and beside a system service or the Windows service, which
/// run from a copy of their own in a fixed place
/// (`/usr/bin`, the system's Pace Remote folder, Program Files) that
/// installing them again refreshes.
pub fn other_copy() -> Option<OtherCopy> {
    if off_limits() {
        return None;
    }
    #[cfg(unix)]
    if !test_service() && crate::system::installed().is_some() {
        return None;
    }
    let words = platform::installed_words()?;
    let here = program().ok()?;
    // What the copy's own words are: everything before the first of
    // the options `install` adds after them.
    let split = words
        .iter()
        .position(|w| matches!(w.as_str(), "--data-dir" | "--fleet-dir" | "service"))?;
    let (own, rest) = words.split_at(split);
    let file = copy_file(own)?;
    let same = here
        .words()
        .iter()
        .map(|w| w.to_string_lossy())
        .eq(own.iter().map(|w| std::borrow::Cow::Borrowed(w.as_str())))
        || match (file.canonicalize(), here.file.canonicalize()) {
            (Ok(theirs), Ok(ours)) => theirs == ours,
            _ => file == here.file,
        };
    (!same).then(|| OtherCopy {
        exists: file.exists(),
        file,
        rest: rest.to_vec(),
    })
}

/// The file a copy's words start: the program, or the AppImage an
/// `/usr/bin/env VARIABLE=1 FILE NAME` command names.
fn copy_file(own: &[String]) -> Option<PathBuf> {
    let first = own.first()?;
    if Path::new(first).file_name().is_some_and(|n| n == "env") {
        return own[1..]
            .iter()
            .find(|w| !w.contains('='))
            .map(PathBuf::from);
    }
    Some(PathBuf::from(first))
}

/// Why this copy can't be what a service starts, when it can't: the
/// path it runs from is gone after this run.
fn passing(file: &Path) -> Option<&'static str> {
    let place = file.to_string_lossy();
    if cfg!(target_os = "macos") && place.starts_with("/Volumes/") {
        return Some("it runs from its disk image");
    }
    if place.contains("/AppTranslocation/") {
        return Some("macOS runs it from a hidden copy until it is moved to Applications");
    }
    None
}

/// Whether `file` is a build from source, in a cargo `target` folder.
fn from_source(file: &Path) -> bool {
    let parts: Vec<_> = file.components().map(|c| c.as_os_str()).collect();
    parts.iter().any(|p| *p == "target") && parts.iter().any(|p| *p == "release" || *p == "debug")
}

/// Points a service that starts another copy of Pace Remote at this one:
/// installs it again from this copy, with the options it had, and starts
/// it. What the app does when it opens, and `pace share`. Says what it
/// did, or nothing when there was nothing to do.
///
/// It leaves the service alone when this copy can't stay where it is (the
/// disk image, macOS's hidden copy of a downloaded app), and when this
/// copy is a build from source and the one the service starts is still
/// there: someone trying a build doesn't take the computer's sharing
/// with it. `pace doctor` names a service left that way.
pub fn follow(data_dir: &Path) -> anyhow::Result<Option<String>> {
    let Some(other) = other_copy() else {
        return Ok(None);
    };
    let here = program()?;
    if let Some(why) = passing(&here.file) {
        tracing::info!(
            "the service starts {}, and this copy can't take it over: {why}",
            other.file.display()
        );
        return Ok(None);
    }
    if other.exists && from_source(&here.file) && !from_source(&other.file) {
        tracing::info!(
            "the service starts {}; this build from source leaves it there",
            other.file.display()
        );
        return Ok(None);
    }
    let mut args: Vec<String> = here
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    args.extend(other.rest.iter().cloned());
    // Its own data folder, where its log goes.
    let own_dir = other
        .rest
        .iter()
        .position(|w| w == "--data-dir")
        .and_then(|i| other.rest.get(i + 1))
        .map(PathBuf::from);
    platform::install(
        &here.program,
        &args,
        own_dir.as_deref().unwrap_or(data_dir),
        false,
    )
    .with_context(|| {
        format!(
            "the service starts another copy of Pace Remote ({}), and couldn't be moved to              this one",
            other.file.display()
        )
    })?;
    #[cfg(target_os = "linux")]
    if !test_service() {
        crate::headless::follow(&here);
    }
    let said = format!(
        "The service that shares this computer started {} ({}). It starts this copy now, {}, \
         with the same options, and was restarted.",
        other.file.display(),
        if other.exists {
            "another copy of Pace Remote"
        } else {
            "which isn't there anymore"
        },
        here.file.display()
    );
    tracing::info!("{said}");
    platform::note(own_dir.as_deref().unwrap_or(data_dir), &said);
    Ok(Some(said))
}

/// The programs a system service runs from: its own copy, which only an
/// administrator can change and which a person's own update does not
/// reach unless it is the very folder they run from.
#[derive(Debug, Clone)]
pub struct SystemCopy {
    /// `pace-host` there.
    pub program: PathBuf,
    /// The package manager's to replace (Linux, where the service runs
    /// only from the package).
    pub packaged: bool,
    /// The version the service says it runs, when it says.
    pub version: Option<String>,
}

impl SystemCopy {
    /// Whether the programs in `dir` are this copy.
    pub fn is_at(&self, dir: &Path) -> bool {
        let Some(own) = self.program.parent() else {
            return false;
        };
        match (own.canonicalize(), dir.canonicalize()) {
            (Ok(own), Ok(dir)) => own == dir,
            _ => own == dir,
        }
    }

    /// What a person types to run `args` on it, as an administrator.
    pub fn command(&self, args: &str) -> String {
        if cfg!(windows) {
            format!(
                "\"{}\" {args}, from a command prompt opened with Run as administrator",
                self.program.display()
            )
        } else {
            format!("sudo \"{}\" {args}", self.program.display())
        }
    }
}

/// The system service's copy of the programs, when one is installed.
pub fn system_copy(data_dir: &Path) -> Option<SystemCopy> {
    if pace_network::standin::only() {
        return None;
    }
    #[cfg(windows)]
    {
        use crate::windows::winservice;
        winservice::installed().then(|| SystemCopy {
            program: winservice::program_dir().join("pace-host.exe"),
            packaged: false,
            version: read_state(data_dir)
                .map(|s| s.version)
                .filter(|v| !v.is_empty()),
        })
    }
    #[cfg(unix)]
    {
        let _ = data_dir;
        crate::system::installed()?;
        let version = said().map(|s| s.version);
        #[cfg(target_os = "macos")]
        let (program, packaged) = (crate::system::mac::service_program(), false);
        #[cfg(not(target_os = "macos"))]
        let (program, packaged) = (PathBuf::from("/usr/bin/pace-host"), true);
        Some(SystemCopy {
            program,
            packaged,
            version,
        })
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = data_dir;
        None
    }
}

/// What the system service last said about itself.
#[cfg(unix)]
fn said() -> Option<crate::system::Said> {
    let path = crate::system::Places::system().status();
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Whether this process may change what a system service runs.
pub fn is_administrator() -> bool {
    #[cfg(windows)]
    {
        crate::windows::desktop::is_elevated()
    }
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no arguments and cannot fail.
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(any(windows, unix)))]
    {
        false
    }
}

/// How the running service reports itself, however it is installed.
#[derive(Debug, Clone)]
pub struct Reported {
    /// The process that stays through a host's restarts.
    pub pid: u32,
    pub version: String,
    /// How often its host had to be started again.
    pub restarts: u32,
    /// Whether its host runs now.
    pub host_up: bool,
    /// Unix seconds when its host last started.
    pub since: u64,
    pub last_exit: Option<String>,
}

/// The service's own word on what runs, for an update to wait on.
pub fn reported(data_dir: &Path) -> Option<Reported> {
    #[cfg(target_os = "macos")]
    if is_administrator() && crate::system::installed().is_some() {
        let said = said()?;
        return Some(Reported {
            pid: said.pid,
            version: said.version,
            restarts: 0,
            host_up: alive(said.pid),
            since: said.started,
            last_exit: None,
        });
    }
    let state = read_state(data_dir)?;
    Some(Reported {
        pid: state.supervisor_pid,
        host_up: state.host_pid.is_some_and(alive),
        version: state.version,
        restarts: state.restarts,
        since: state.host_started,
        last_exit: state.last_exit,
    })
}

/// Whether process `pid` is running.
pub fn alive(pid: u32) -> bool {
    platform::alive(pid)
}

/// Where the supervisor writes its own log lines: on Windows the log file,
/// which the host's output goes to as well; elsewhere standard error, which
/// the journal collects.
#[cfg(windows)]
pub fn supervisor_log(data_dir: &Path) -> Option<PathBuf> {
    Some(platform::log_path(data_dir))
}

#[cfg(not(windows))]
pub fn supervisor_log(_: &Path) -> Option<PathBuf> {
    None
}
