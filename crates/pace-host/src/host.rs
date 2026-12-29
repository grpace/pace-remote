//! The host program: its command line, and running it.

use crate::{
    brake::Kind,
    encode::{ChromaChoice, CodecChoice, EncoderChoice, PresetChoice},
    platform::{Screen, hostname},
    session::{self, StreamSettings},
};
use anyhow::Context;
use clap::{Parser, Subcommand};
use pace_network::{
    Fingerprint, Identity, Listener, NetError,
    exchange::{self, Next},
    fleet::FleetDir,
    quinn,
    reach::{Asks, Listeners, Way},
    tailscale::{self, Admission, LocalApi, TailnetNode},
};
use std::{
    fs,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

mod bench;
mod cli;
mod network;
mod serve;

use bench::*;
use cli::*;
use network::*;
use serve::*;

/// Holds `data_dir` for this process while it listens with the device
/// key (`run`, `join`): a second host on the same key would answer the
/// first one's connections with stateless resets that the viewer
/// accepts, since both derive them from that key. The lock is the
/// operating system's, so it is let go when the process ends, however
/// it ends; the process ID beside it is only for the message. A held
/// lock is waited on for up to 5 seconds, for a host that is stopping.
fn hold_data_dir(data_dir: &Path) -> anyhow::Result<std::fs::File> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("can't create {}", data_dir.display()))?;
    // The lock and the process number are the running host's own: in
    // the service's folder, which only it and administrators write.
    let own = pace_network::machine::service_dir(data_dir);
    pace_network::machine::make_service_dir(&own)
        .with_context(|| format!("can't create {}", own.display()))?;
    let lock_path = own.join("host.lock");
    let pid_path = own.join("host.pid");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("can't open {}", lock_path.display()))?;
    // A host that is stopping still holds it for a moment: a service
    // manager's restart (launchd's above all) can start the next one
    // before the last has let go. Wait for that, briefly.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut held = lock.try_lock();
    while matches!(held, Err(std::fs::TryLockError::WouldBlock))
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(100));
        held = lock.try_lock();
    }
    match held {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            let holder = std::fs::read_to_string(&pid_path)
                .ok()
                .and_then(|t| t.trim().parse::<u32>().ok());
            let who = holder.map_or_else(
                || "another pace-host".to_owned(),
                |pid| format!("another pace-host (process {pid})"),
            );
            anyhow::bail!(
                "{who} is already running with {}: two hosts with one device key would \
                     break each other's connections. Stop that one first, or give this one its own \
                     --data-dir",
                data_dir.display()
            );
        }
        Err(std::fs::TryLockError::Error(e)) => {
            return Err(e).with_context(|| format!("can't lock {}", lock_path.display()));
        }
    }
    // Best effort: the message above reads it.
    let _ = std::fs::write(&pid_path, format!("{}\n", std::process::id()));
    Ok(lock)
}

pub fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    // The watcher over blanked monitors: no key, no data folder, no
    // network, and nothing to say unless it has to act.
    #[cfg(any(target_os = "linux", windows))]
    if let Command::DisplayGuard = &cli.command {
        return crate::display::guard::watch();
    }
    // The sign has no key, no data folder and no log of its own: what
    // it has to say goes to the host that started it.
    if let Command::Sign { example } = &cli.command {
        tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "warn".into()),
            )
            .with_ansi(false)
            .with_writer(std::io::stderr)
            .init();
        return crate::sign::run(*example);
    }
    // The shells' holder: no key, no data folder, no network. It
    // answers only this account, at the place it was given.
    if let Command::Shells { at, end, task } = &cli.command {
        // Started by Task Scheduler, it would show a console window.
        #[cfg(windows)]
        if task.is_some() {
            pace_ssh::hide_shell_holder_console();
        }
        #[cfg(not(windows))]
        let _ = task;
        tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "info".into()),
            )
            .with_ansi(false)
            .with_writer(std::io::stderr)
            .init();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        return match at {
            Some(at) if !end => {
                let held = runtime.block_on(pace_ssh::hold_shells(at));
                // Its task is of no use until the next kept shell,
                // which makes it again.
                #[cfg(windows)]
                if let Some(task) = task {
                    pace_ssh::remove_shell_holder_task(task);
                }
                held
            }
            _ => {
                // The holder of a fleet folder named here, which may
                // be anywhere, and every one in this account's usual
                // places.
                const WHY: &str = "this computer's kept shells were ended there";
                let mut n = 0;
                if let Some(dir) = &cli.fleet_dir
                    && runtime.block_on(pace_ssh::retire_shell_holder(dir, WHY))
                {
                    n += 1;
                }
                n += runtime.block_on(crate::service::end_kept_shells(WHY));
                if n > 0 {
                    println!("Ended this account's kept shells and what held them.");
                }
                Ok(())
            }
        };
    }
    // How this program starts that holder, wherever it serves SSH
    // (here, or in a helper that is the owner's): its own program, as
    // it still works after this run has ended.
    if let Ok(own) = pace_update::appimage::Lasting::of_this_program("pace-host") {
        pace_ssh::hold_with(pace_ssh::Launch {
            program: own.program,
            args: own.args,
        });
    }
    // The computer's device rule for controllers: no data directory.
    #[cfg(target_os = "linux")]
    if let Command::Controllers { switch, rules_dir } = &cli.command {
        return crate::seat_rule::command(*switch, rules_dir.as_deref());
    }
    // The Mac's microphone for viewers: no data directory either.
    #[cfg(target_os = "macos")]
    if let Command::Microphone { switch, trial_dir } = &cli.command {
        return crate::macos::microphone_driver::command(*switch, trial_dir.as_deref());
    }
    #[cfg(target_os = "macos")]
    if let Command::OneScreenTest {
        made,
        sized,
        seconds,
        die,
        dry_run,
        r#use,
        list,
    } = &cli.command
    {
        let test = crate::display::mac::OneScreenTest {
            made: made.clone(),
            sized: *sized,
            seconds: *seconds,
            die: *die,
            dry_run: *dry_run,
            take: r#use.clone(),
            list: *list,
        };
        return crate::macos::with_display_events(move || test.run())?;
    }
    // The local data directory: on Windows, a roaming profile would copy
    // the device key to every machine the user signs in to. On a
    // Windows computer whose host is a service, the machine's folder,
    // which the service reads. Neither, under the stand-in guard.
    // The system service keeps its own, which no other account reads.
    #[cfg(unix)]
    let service_places = match &cli.command {
        Command::Run {
            system: true,
            system_root,
            ..
        } => Some(match system_root {
            Some(root) => crate::system::Places::under(root),
            None => crate::system::Places::system(),
        }),
        _ => None,
    };
    #[cfg(not(unix))]
    let service_places: Option<std::convert::Infallible> = None;
    let data_dir = match (&cli.data_dir, &service_places) {
        (Some(dir), _) => dir.clone(),
        #[cfg(unix)]
        (None, Some(places)) => places.state().join("host"),
        _ => {
            let own = pace_network::standin::data_root()?;
            match pace_network::machine::dir() {
                Some(machine) => machine.join("host"),
                None => own.join("host"),
            }
        }
    };
    #[cfg(target_os = "linux")]
    crate::uhid::set_state_dir(&data_dir);
    #[cfg(any(target_os = "linux", windows))]
    crate::display::guard::set_record_dir(&data_dir);
    // On Wayland the screen keeps the owner's consent with the host's data.
    #[cfg(target_os = "linux")]
    let cli = {
        let mut cli = cli;
        // A host that was named no display shares the desktop it was
        // started from: on a development machine, its owner's.
        // The console bench's stand-in screen is nobody's desktop.
        let console_test = matches!(
            &cli.command,
            Command::Bench {
                console_test: Some(_),
                ..
            }
        );
        if let Command::Run { screen, .. }
        | Command::Bench { screen, .. }
        | Command::Screen { screen, .. }
        | Command::Wake { screen, .. }
        | Command::Focus { screen, .. } = &cli.command
            && !console_test
            && screen.display.is_none()
            && screen.backend != Some(crate::linux::Backend::Wayland)
            && service_places.is_none()
        {
            pace_network::standin::named(
                "share the desktop this shell is on",
                "Pass --display with a throwaway X display, such as `--display :55`.",
            )?;
        }
        if let Command::Run { screen, .. }
        | Command::Doctor { screen, .. }
        | Command::Screen { screen, .. }
        | Command::Bench { screen, .. } = &mut cli.command
        {
            screen.data_dir = Some(data_dir.clone());
        }
        cli
    };
    // The doctor's report is its output; progress logs would clutter it.
    let level = match cli.command {
        Command::Doctor { .. }
        | Command::Settings { .. }
        | Command::Service {
            command:
                crate::service::ServiceCommand::Status
                | crate::service::ServiceCommand::Install { .. }
                | crate::service::ServiceCommand::Uninstall { .. },
        } => "warn",
        _ => "info",
    };
    let filter =
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| level.into());
    let supervisor_log = match cli.command {
        Command::Service {
            command: crate::service::ServiceCommand::Run { .. },
        } => crate::service::supervisor_log(&data_dir),
        // The Windows service has no console; neither have its
        // helpers, whose standard error the service points at the log.
        #[cfg(windows)]
        Command::Run {
            as_service: true, ..
        } => Some(crate::service::service_log(&data_dir)),
        _ => None,
    };
    // Lines logged where the viewers' connections run are written by a
    // thread of the log's own, so a session never waits for a terminal
    // or a disk (`pace_network::log`); what is still queued is written
    // when this function returns.
    let _log = match supervisor_log {
        Some(log) => {
            let _ = fs::create_dir_all(&data_dir);
            let (lines, flush) = pace_network::log::lines(crate::service::log_file(log));
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_writer(move || lines.clone())
                .init();
            flush
        }
        None => {
            use std::io::IsTerminal;
            let (lines, flush) = pace_network::log::to_stderr();
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                // Colors only on a terminal, not in a log or the journal.
                .with_ansi(std::io::stderr().is_terminal())
                .with_writer(move || lines.clone())
                .init();
            flush
        }
    };
    // A bug on any thread is in the host's log: a service's standard
    // error is read by nobody.
    pace_network::log::tell_panics(|line| tracing::error!("{line}"));

    // Commands that need no key or data directory.
    #[cfg(windows)]
    match cli.command {
        Command::Helper { job } => return crate::windows::helper::run(job),
        Command::Test(test) => return crate::windows::cli::run(test),
        Command::Screens {
            install,
            remove,
            yes,
        } => return crate::windows::display_driver::command(install, remove, yes),
        Command::Firewall {
            add,
            port,
            ssh,
            ssh_port,
            guest_port,
            guests_elsewhere,
            local_network,
            open_to_internet,
            ..
        } => {
            // The ports this computer's settings use, unless named: an
            // administrator's prompt may be another account's, so the
            // app names them.
            let settings = crate::settings::in_force(&data_dir);
            let number = |given: Option<u16>, name| given.unwrap_or(settings.number(name) as u16);
            let ways = crate::windows::firewall::Ways {
                lan: local_network,
                open: open_to_internet,
            };
            let with_ssh = ssh || ((ways.lan || ways.open) && settings.bool("ssh"));
            return crate::windows::firewall::command(
                add,
                number(port, "port"),
                with_ssh.then(|| number(ssh_port, "ssh-port")),
                number(guest_port, "guest-port"),
                guests_elsewhere,
                ways,
            );
        }
        _ => {}
    }
    #[cfg(unix)]
    match &cli.command {
        #[cfg(target_os = "macos")]
        Command::Helper {
            system_root,
            login_window: true,
        } => {
            return crate::system::mac::login_window(system_root.as_deref());
        }
        Command::Helper { system_root, .. } => {
            return crate::system::helper::run(system_root.as_deref());
        }
        // A job of the helper reads, and on a Mac makes, the screens a
        // viewer is shown: on a Mac it hears of new ones through the
        // system's events.
        // Not the login window's jobs, which run as root and make no
        // screen: they have no use for an application's events.
        #[cfg(target_os = "macos")]
        Command::HelperJob { job } => {
            let job = *job;
            if crate::system::my_uid() == 0 {
                return crate::system::jobs::run(job);
            }
            return crate::macos::with_display_events(move || crate::system::jobs::run(job))?;
        }
        #[cfg(not(target_os = "macos"))]
        Command::HelperJob { job } => return crate::system::jobs::run(*job),
        _ => {}
    }
    if let Command::Focus { screen, seconds } = &cli.command {
        return crate::focus::check(screen, *seconds);
    }
    if let Command::Wake {
        screen,
        after,
        seconds,
        #[cfg(windows)]
        through_helper,
    } = &cli.command
    {
        #[cfg(windows)]
        if *through_helper {
            let log = std::env::temp_dir().join("pace-host-wake-helper.log");
            println!("The helper's log: {}", log.display());
            crate::windows::remote::serve_through_helpers(log);
        }
        crate::awake::try_out(screen, *after, *seconds);
        return Ok(());
    }
    if let Command::Screen {
        screen,
        size,
        scale,
        privacy,
        seconds,
        then,
        shot,
    } = &cli.command
    {
        let viewer = crate::platform::ViewerScreen {
            width: size.0,
            height: size.1,
            scale: *scale,
        };
        #[cfg(target_os = "macos")]
        {
            let (screen, privacy, seconds, then, shot) =
                (screen.clone(), *privacy, *seconds, *then, shot.clone());
            return crate::macos::with_display_events(move || {
                crate::display::try_out(&screen, viewer, privacy, seconds, then, shot.as_deref())
            })?;
        }
        #[cfg(not(target_os = "macos"))]
        return crate::display::try_out(screen, viewer, *privacy, *seconds, *then, shot.as_deref());
    }
    #[cfg(target_os = "linux")]
    if let Command::Console { shot } = &cli.command {
        if !crate::system::console::check(shot.as_deref())? {
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if let Command::Keeper { socket, allow_uid } = &cli.command {
        let allowed = match allow_uid {
            Some(uid) => *uid,
            None => crate::system::keeper::uid_of(crate::system::ACCOUNT).with_context(|| {
                format!(
                    "this computer has no account named {}, which the package makes",
                    crate::system::ACCOUNT
                )
            })?,
        };
        // By hand, for a trial, the account answered is also the one
        // whose screen is handed out.
        return crate::system::keeper::run(socket.as_deref(), allowed, *allow_uid);
    }
    #[cfg(target_os = "linux")]
    if let Command::Headless(args) = cli.command {
        return crate::headless::command(
            args,
            cli.data_dir.as_deref(),
            cli.fleet_dir.as_deref(),
            &data_dir,
        );
    }
    if let Command::Service { command } = cli.command {
        // A service belongs to the session of whoever runs this, and
        // starts a host there at every sign-in.
        // (The two halves of the system service's install that run
        // as the owner are a step of it, not a service of their own.)
        if matches!(
            command,
            crate::service::ServiceCommand::Install { .. }
                | crate::service::ServiceCommand::Uninstall { .. }
        ) && !crate::service::test_service()
        {
            pace_network::standin::named(
                "install or remove a service in your own session",
                "Start a stand-in host by hand instead: `pace share now --display … --listen …`.",
            )?;
        }
        return crate::service::command(
            command,
            cli.data_dir.as_deref(),
            cli.fleet_dir.as_deref(),
            &data_dir,
        );
    }
    if let Command::Settings {
        command: Some(crate::settings::SettingsCommand::WithoutTailnet),
        json,
    } = cli.command
    {
        let fleet_dir = match &cli.fleet_dir {
            Some(dir) => dir.clone(),
            None => FleetDir::default_path()?,
        };
        return crate::settings::without_tailnet(
            &data_dir,
            &pace_network::tailnet::home_beside(&fleet_dir),
            json,
        );
    }
    if let Command::Settings { command, json } = cli.command {
        return crate::settings::command(&data_dir, cli.data_dir.is_some(), command, json);
    }
    #[cfg(target_os = "macos")]
    if let Command::ResetPermissions = cli.command {
        return crate::macos::grants::reset(&data_dir);
    }
    #[cfg(target_os = "linux")]
    if let Command::Consent { once } = cli.command {
        return crate::wayland::consent::ask_now(&data_dir, once);
    }
    // An update that stopped part way is undone before anything runs
    // from a folder of two versions' programs.
    crate::update::settle_interrupted(&data_dir);
    if let Command::Update(args) = cli.command {
        return crate::update::command(args, &data_dir);
    }
    if let Command::Openh264 { command } = cli.command {
        return crate::codec::command(command);
    }
    // Beside a system service, this computer's host key is the
    // service's and not in this folder: what an account's own
    // `pace-host` says and does is said from the service's record,
    // and no second key is made here.
    #[cfg(windows)]
    let as_service = matches!(
        cli.command,
        Command::Run {
            as_service: true,
            ..
        }
    );
    #[cfg(unix)]
    let beside_service = match (&service_places, &cli.data_dir) {
        (None, None) => crate::system::installed(),
        _ => None,
    };
    #[cfg(windows)]
    let beside_service = match (as_service, &cli.data_dir) {
        (false, None) => pace_network::machine::system_service(),
        _ => None,
    };
    if let Some(marker) = &beside_service {
        let held = || {
            anyhow::anyhow!(
                "this computer shares through a system service (installed for {}), which \
                     holds its key, its fleet and its audit log: `pace share` says how it is \
                     doing. To change which fleet this computer is in, or to go back to a host \
                     that runs as you, turn it off first: {}",
                marker.owner,
                if cfg!(windows) {
                    "`pace share off` from an administrator's prompt"
                } else {
                    "sudo pace share off"
                }
            )
        };
        match &cli.command {
            Command::Doctor {
                screen,
                permissions: true,
                ..
            } => {
                crate::doctor::print_permissions(screen, &data_dir)?;
                return Ok(());
            }
            Command::Doctor {
                screen,
                json,
                for_ai,
                ..
            } => {
                let fleet = FleetDir::new(match &cli.fleet_dir {
                    Some(dir) => dir.clone(),
                    None => FleetDir::default_path()?,
                });
                let held = fleet.load().ok().flatten();
                let own: Option<Fingerprint> = marker
                    .key_now(held.as_ref().map(|f| &f.roster))
                    .parse()
                    .ok();
                let summary = fleet
                    .load()
                    .ok()
                    .flatten()
                    .map(|f| crate::doctor::FleetSummary {
                        id: f.id(),
                        version: f.roster.version,
                        viewers: f
                            .roster
                            .members
                            .iter()
                            .filter(|m| m.viewer.is_some())
                            .count(),
                        root_key_here: fleet.has_root_key(),
                        removed: match (own, fleet.standing(own.as_slice())) {
                            (Some(_), Ok(Some(pace_network::fleet::Standing::Removed(r)))) => {
                                Some(r.words())
                            }
                            _ => None,
                        },
                    });
                let healthy = crate::doctor::run(
                    screen,
                    &data_dir,
                    summary,
                    &fleet,
                    own,
                    crate::doctor::Print::of(*json, *for_ai),
                )?;
                if !healthy {
                    std::process::exit(1);
                }
                return Ok(());
            }
            Command::Bench { .. } => {}
            // Its log is the service's, and its owner may read it on Windows;
            // on Linux and macOS the JSON path tells the app cleanly that the
            // system service owns it so Recent Activity reads it from the
            // running service instead of showing a false tamper alarm.
            #[cfg(windows)]
            Command::Audit { .. } => {}
            #[cfg(unix)]
            Command::Audit { json: true } => {
                println!("{}", serde_json::json!({ "pace_audit_service": true }));
                return Ok(());
            }
            _ => return Err(held()),
        }
    }
    // The Windows service holds to the fleet it pinned, which its
    // owner's programs cannot write.
    #[cfg(windows)]
    let pinned = as_service
        .then(pace_network::machine::pinned_fleet)
        .flatten();
    let fleet = FleetDir::new(match (cli.fleet_dir, &service_places) {
        (Some(dir), _) => dir,
        #[cfg(unix)]
        (None, Some(places)) => places.state().join("fleet"),
        #[cfg(windows)]
        (None, _) if pinned.is_some() => pinned.expect("checked"),
        _ => FleetDir::default_path()?,
    });
    let identity = match beside_service {
        // Timing capture and encoding needs no key of anyone's.
        Some(_) => Identity::generate()?,
        None => crate::hostkey::open(
            &pace_network::machine::host_key_path(&data_dir),
            &fleet,
            &crate::audit::AuditLog::path(&data_dir),
        )?,
    };
    // A host running as its person, in the default folders, keeps
    // that person's SSH client settings current as the roster it takes
    // changes (`pace_cli::ssh_setup`): never a system service's.
    if matches!(cli.command, Command::Run { .. })
        && cli.data_dir.is_none()
        && service_places.is_none()
        && pace_network::machine::dir().is_none()
        && fleet.path() == FleetDir::default_path()?.as_path()
        && let Ok(paths) = pace_cli::Paths::new(None)
    {
        pace_cli::ssh_setup::follow(&paths);
    }

    // On an admin device, a host that is running answers for the
    // fleet's roster too, for a device that knows of no computer.
    if matches!(cli.command, Command::Run { .. })
        && service_places.is_none()
        && pace_network::machine::dir().is_none()
    {
        let own = cli
            .data_dir
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        if (cli.data_dir.is_none() || own.is_some())
            && let Ok(paths) = pace_cli::Paths::new(own)
        {
            pace_cli::keep_door(move || Some(paths.clone()));
        }
    }

    match cli.command {
        Command::Audit { json } => {
            let roster = fleet.load().ok().flatten().map(|f| f.roster);
            crate::audit::print(&data_dir, &identity.public(), roster.as_ref(), json)?
        }
        Command::Doctor {
            screen,
            permissions: true,
            ..
        } => crate::doctor::print_permissions(&screen, &data_dir)?,
        Command::Doctor {
            screen,
            json,
            for_ai,
            ..
        } => {
            let healthy = crate::doctor::run(
                &screen,
                &data_dir,
                fleet
                    .load()
                    .ok()
                    .flatten()
                    .map(|f| crate::doctor::FleetSummary {
                        id: f.id(),
                        version: f.roster.version,
                        viewers: f
                            .roster
                            .members
                            .iter()
                            .filter(|m| m.viewer.is_some())
                            .count(),
                        root_key_here: fleet.has_root_key(),
                        removed: match fleet.standing(&[identity.fingerprint()]) {
                            Ok(Some(pace_network::fleet::Standing::Removed(r))) => Some(r.words()),
                            _ => None,
                        },
                    }),
                &fleet,
                Some(identity.fingerprint()),
                crate::doctor::Print::of(json, for_ai),
            )?;
            if !healthy {
                std::process::exit(1);
            }
        }
        Command::Bench {
            screen,
            frames,
            bitrate,
            full,
            #[cfg(target_os = "linux")]
            no_pin,
            encoder,
            encoder_preset,
            codec,
            chroma,
            fit,
            #[cfg(windows)]
            through_helper,
            #[cfg(target_os = "linux")]
            console_test,
            #[cfg(target_os = "linux")]
            console_format,
            #[cfg(target_os = "linux")]
            console_fps,
        } => {
            #[cfg(target_os = "linux")]
            let console = match console_test {
                Some(size) => {
                    let code: [u8; 4] = console_format.as_bytes().try_into().map_err(|_| {
                        anyhow::anyhow!("--console-format: a DRM format, such as XR24")
                    })?;
                    let fourcc = u32::from_le_bytes(code);
                    Some((size, fourcc, console_fps.clamp(1, 360)))
                }
                None => None,
            };
            #[cfg(target_os = "linux")]
            let pin = !no_pin;
            #[cfg(not(target_os = "linux"))]
            let pin = false;
            #[cfg(not(windows))]
            let through_helper = false;
            #[cfg(windows)]
            if through_helper {
                // From here the capture and its encoders are the
                // helper's, which writes its log beside this one.
                let log = std::env::temp_dir().join("pace-host-bench-helper.log");
                eprintln!("the capture helper's log: {}", log.display());
                crate::windows::remote::serve_through_helpers(log);
            }
            bench(
                &screen,
                BenchArgs {
                    choice: encoder,
                    preset: encoder_preset,
                    codec,
                    chroma,
                    frames,
                    bitrate_kbps: bitrate,
                    full,
                    pin,
                    fit,
                    wait: through_helper,
                    #[cfg(target_os = "linux")]
                    console,
                },
            )?
        }

        Command::Run {
            listen,
            port,
            guest_port,
            local_network,
            open_to_internet,
            screen,
            fps,
            bitrate,
            min_bitrate,
            no_adaptive,
            encoder,
            encoder_preset,
            codec,
            chroma,
            fec,
            ssh,
            share,
            audio,
            gamepads,
            #[cfg(windows)]
            as_service,
            #[cfg(unix)]
                system: _,
            #[cfg(unix)]
                system_root: _,
        } => {
            // A version on trial whose last host died goes back here;
            // otherwise this computer starts checking for updates, if
            // it was told to.
            crate::update::begin_run(&data_dir);
            crate::update::watch(data_dir.clone());
            // From here every screen, input, clipboard and sound call
            // in this process goes to the keeper or the owner's
            // helper.
            #[cfg(unix)]
            if let Some(places) = service_places {
                let service = crate::system::serve_as_service(places)?;
                #[cfg(target_os = "macos")]
                crate::system::mac::prepare(service);
                // The computer's Tailscale node is the service's, in
                // its own folder, with a door for its owner.
                if let Some(dir) = service.places.tailnet_door().parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                pace_network::node::serve_door(pace_network::node::Door::Socket {
                    path: service.places.tailnet_door(),
                    uid: service.marker.owner_uid,
                });
                pace_network::tailnet::set_home(service.places.tailnet());
                tracing::info!(
                    "running as this computer's system service, for {} (user {})",
                    service.marker.owner,
                    service.marker.owner_uid
                );
            }
            #[cfg(windows)]
            let data_dir_for_log = data_dir.clone();
            use crate::settings::{Resolved, Values, parse};
            // The flags given, as settings: they win over the file.
            let mut flags = Values::new();
            let mut flag = |name: &str, value: Option<String>| -> anyhow::Result<()> {
                if let Some(value) = value {
                    flags.insert(name.into(), parse(name, &value)?);
                }
                Ok(())
            };
            let name_of = |v: &dyn Fn() -> Option<clap::builder::PossibleValue>| {
                v().map(|p| p.get_name().to_owned())
            };
            use clap::ValueEnum;
            flag("ssh", ssh.ssh.then(|| "on".into()))?;
            flag("ssh-port", ssh.ssh_port.map(|p| p.to_string()))?;
            flag("port", port.map(|p| p.to_string()))?;
            flag("guest-port", guest_port.map(|p| p.to_string()))?;
            flag("local-network", local_network.then(|| "on".into()))?;
            flag("open-to-internet", open_to_internet.then(|| "on".into()))?;
            flag("fps", fps.map(|v| v.to_string()))?;
            flag("bitrate", bitrate.map(|v| v.to_string()))?;
            flag("min-bitrate", min_bitrate.map(|v| v.to_string()))?;
            flag("adaptive", no_adaptive.then(|| "off".into()))?;
            flag("fec", fec.map(|v| v.to_string()))?;
            flag(
                "encoder",
                encoder.and_then(|e| name_of(&|| e.to_possible_value())),
            )?;
            flag(
                "encoder-preset",
                encoder_preset.and_then(|p| name_of(&|| p.to_possible_value())),
            )?;
            flag(
                "codec",
                codec.and_then(|c| name_of(&|| c.to_possible_value())),
            )?;
            flag(
                "chroma",
                chroma.and_then(|c| name_of(&|| c.to_possible_value())),
            )?;
            flag("clipboard", share.no_clipboard.then(|| "off".into()))?;
            flag("file-drop", share.no_file_drop.then(|| "off".into()))?;
            flag(
                "file-drop-limit",
                share.file_drop_limit.map(|v| v.to_string()),
            )?;
            flag("audio", audio.no_audio.then(|| "off".into()))?;
            flag("gamepads", gamepads.no_gamepads.then(|| "off".into()))?;
            // --audio-bitrate has a default, so whether it was given
            // is read from the command line itself.
            let bitrate_given = std::env::args()
                .any(|a| a == "--audio-bitrate" || a.starts_with("--audio-bitrate="));
            flag(
                "audio-bitrate",
                bitrate_given.then(|| audio.audio_bitrate.to_string()),
            )?;
            #[cfg(windows)]
            let pinned_fleet = fleet.clone();
            let serve_until_stopped = move || -> anyhow::Result<()> {
                let _held = hold_data_dir(&data_dir)?;
                // Screens a host that is gone left changed (it lost power
                // with One Screen or the privacy screen on) go back before
                // this one changes anything, and only once it holds the
                // folder: what a host still running wrote down is its own.
                #[cfg(any(target_os = "linux", windows))]
                crate::display::guard::replay_left();
                let file = crate::settings::load(&data_dir)?;
                let resolved = Resolved::new(&file, &flags);
                crate::settings::record_running(&data_dir, &flags);
                let base = Base {
                    screen,
                    name: hostname(),
                    data_dir: data_dir.clone(),
                    flags,
                    audio,
                };
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()?;
                let result = runtime.block_on(serve(listen, identity, fleet, base, resolved));
                // What still runs off the async threads (an encoder opening
                // as the stop came) is waited for a moment, not for ever.
                runtime.shutdown_timeout(std::time::Duration::from_secs(2));
                crate::settings::clear_running(&data_dir);
                crate::reached::clear(&data_dir);
                result
            };
            #[cfg(windows)]
            if as_service {
                // This process is the system account and reads and
                // writes folders its owner may change: Windows itself
                // refuses a path that leads through their junctions.
                crate::windows::nofollow::refuse_other_accounts_junctions();
                crate::windows::winservice::serve_tailnet();
                crate::windows::winservice::take_owners_rosters(pinned_fleet);
                // From here every screen, input, clipboard and sound
                // call in this process goes to a helper.
                crate::windows::remote::serve_through_helpers(crate::service::service_log(
                    &data_dir_for_log,
                ));
                crate::service::note_service_started(&data_dir_for_log);
                return crate::windows::winservice::run(serve_until_stopped);
            }
            // A Mac hears of the screens it makes for viewers through
            // the system's events, which run on this thread. Not the
            // system service, a daemon that makes and reads no screen: an
            // application's events tie it to the WindowServer of whoever
            // is logged in, and it was stopped when they logged out.
            #[cfg(target_os = "macos")]
            if crate::system::in_service() {
                serve_until_stopped()?;
            } else {
                crate::macos::with_display_events(serve_until_stopped)??;
            }
            #[cfg(not(target_os = "macos"))]
            serve_until_stopped()?;
        }
        Command::Service { .. }
        | Command::Settings { .. }
        | Command::Update(_)
        | Command::Shells { .. }
        | Command::Openh264 { .. } => {
            unreachable!("handled above")
        }
        #[cfg(windows)]
        Command::Test(_)
        | Command::Screens { .. }
        | Command::Firewall { .. }
        | Command::Helper { .. } => {
            unreachable!("handled above")
        }
        #[cfg(target_os = "linux")]
        Command::Keeper { .. }
        | Command::Controllers { .. }
        | Command::Console { .. }
        | Command::Consent { .. }
        | Command::Headless(_) => {
            unreachable!("handled above")
        }
        #[cfg(target_os = "macos")]
        Command::Microphone { .. } | Command::OneScreenTest { .. } | Command::ResetPermissions => {
            unreachable!("handled above")
        }
        #[cfg(any(target_os = "linux", windows))]
        Command::DisplayGuard => unreachable!("handled above"),
        Command::Focus { .. }
        | Command::Screen { .. }
        | Command::Wake { .. }
        | Command::Sign { .. } => {
            unreachable!("handled above")
        }
        #[cfg(unix)]
        Command::Helper { .. } | Command::HelperJob { .. } => {
            unreachable!("handled above")
        }
    }
    Ok(())
}
