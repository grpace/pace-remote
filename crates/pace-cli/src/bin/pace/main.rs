//! `pace`: one identity for all your machines.
//!
//! Creates a fleet, adds hosts and viewing devices to it, removes them, and
//! passes the signed roster to every host it can reach. It speaks to hosts
//! only over the tailnet (or this machine's loopback), with this machine's
//! viewer key: there is no server in between.

mod args;
mod engine;
mod members;
mod recover;
mod ssh;
mod sync;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use engine::Pass;
use pace_cli::{Paths, date};
use pace_network::Fingerprint;
use std::{
    ffi::OsString,
    io::{BufRead, Write},
    path::{Path, PathBuf},
};

use args::*;
use members::*;
use sync::*;

#[cfg(target_os = "linux")]
fn launcher(action: Option<LauncherAction>) -> anyhow::Result<()> {
    use pace_cli::launcher;
    let lines = match action {
        Some(LauncherAction::Add) => launcher::add()?,
        Some(LauncherAction::Remove) => launcher::remove()?,
        None => {
            let s = launcher::status()?;
            println!(
                "This copy: {}{}",
                s.here.display(),
                if s.appimage { " (an AppImage)" } else { "" }
            );
            match &s.entry {
                None => println!("Launcher: not added. To add it: pace launcher add"),
                Some(e) if e.here => println!("Launcher: added, and it opens this copy."),
                Some(e) if e.exists => println!(
                    "Launcher: added, and it opens another copy, {}. To open this one: \
                     pace launcher add",
                    e.file.display()
                ),
                Some(e) => println!(
                    "Launcher: added, but it opens {}, which isn't there anymore (moved or \
                     deleted). To point it here: pace launcher add",
                    e.file.display()
                ),
            }
            if let Some(lost) = &s.service_lost {
                println!(
                    "Sharing: the service starts {}, which isn't there anymore, so this computer \
                     isn't shared after the next sign-in. To point it here: pace launcher add",
                    lost.display()
                );
            }
            if s.entry.is_some() && !s.bin_on_path {
                println!(
                    "{} isn't on your PATH: add it to use the commands by name.",
                    s.bin.display()
                );
            }
            return Ok(());
        }
    };
    for line in lines {
        println!("{line}.");
    }
    Ok(())
}

fn main() {
    // A command's answer is its sentences. What the libraries log stays out
    // of them unless asked for with RUST_LOG, and a warning of this
    // program's own reads as a plain line.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "error,fleet=warn,pace_cli=warn".into()),
        )
        .without_time()
        .with_target(false)
        .with_level(false)
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    if let Err(e) = run(cli) {
        // An error can carry a host's words: nothing in them may move the
        // cursor or print lines of its own.
        eprintln!(
            "{}",
            pace_protocol::text::error_line("pace", None, &format!("{e:#}"))
        );
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> anyhow::Result<()> {
    // What the engines do needs none of what follows (and runs as root
    // under sudo, where this person's folders are not the ones to touch).
    let cli = match engine_command(cli)? {
        Some(cli) => cli,
        None => return Ok(()),
    };
    // The fleet's root key asks for its person at this command's
    // terminal, when it has one (`pace_network::keystore::Terminal`).
    if let Some(terminal) = pace_network::keystore::Terminal::open() {
        pace_network::keystore::set_asker(std::sync::Arc::new(terminal));
    }
    let data_dir = cli.data_dir.clone();
    let paths = Paths::new(cli.data_dir)?;
    // Computer use is the viewer's: it has the session and the decoder.
    if let Some((word, shown, args)) = agent_word(&cli.command) {
        return engine::Run {
            program: "pace-viewer",
            places: paths.program_args(&paths.viewer_key),
            words: &[word],
            shown,
        }
        .hand_over(args);
    }
    // This device's ssh_config follows each roster this run takes.
    pace_cli::ssh_setup::follow(&paths);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    // Which Tailscale this device uses, the app's or the one built in, is
    // its folder's choice (`pace_network::tailnet`): decided once, here.
    pace_network::tailnet::set_home(paths.tailnet_home());
    if !matches!(
        cli.command,
        Command::SshKnownHosts(_) | Command::SshAgent(_) | Command::Leave | Command::Keys { .. }
    ) {
        runtime.block_on(pace_network::tailnet::choose());
    }
    // A change to the members is signed on the newest roster the fleet's
    // computers hold: another admin device may have changed it since.
    if matches!(
        cli.command,
        Command::Add { .. }
            | Command::Remove { .. }
            | Command::Rename { .. }
            | Command::Rekey { .. }
            | Command::Group {
                what: Some(
                    GroupCommand::Add { .. }
                        | GroupCommand::Remove { .. }
                        | GroupCommand::Rename { .. }
                        | GroupCommand::Delete { .. }
                )
            }
            | Command::Admin {
                what: AdminCommand::Add { .. } | AdminCommand::Remove { .. }
            }
            | Command::Role { .. }
    ) {
        runtime.block_on(pace_cli::catch_up(&paths, pace_cli::fleet_resolver(&paths)));
    }
    match cli.command {
        Command::Create { name, recovery_out } => {
            init(&paths, name, runtime.block_on(pace_cli::own_tailnet_ip()))?;
            let made = runtime.block_on(recover::at_creation(&paths, recovery_out));
            pace_cli::end_create_walk();
            made
        }
        Command::Status { sync } => {
            if sync {
                runtime.block_on(sync_and_settle(&paths))?;
                println!();
            }
            status(&paths)
        }
        Command::Join {
            name,
            share,
            host_address,
            listen,
            timeout,
        } => runtime.block_on(join(&paths, name, share, host_address, listen, timeout)),
        Command::Add {
            name,
            replace,
            no_admin,
            host_only,
            door,
        } => {
            // A name typed with spaces or capitals ("Mom's iPhone") is
            // kept to show, its address made from it.
            let named = name.map(|n| pace_cli::named(Some(n))).transpose();
            match named {
                Ok(named) => {
                    let (name, label) = named.map_or((None, None), |(n, l)| (Some(n), l));
                    runtime.block_on(add(
                        &paths,
                        pace_network::join::Choices {
                            name,
                            label,
                            replace,
                            no_admin: no_admin || host_only,
                            host_only,
                            door,
                        },
                    ))
                }
                Err(e) => Err(e),
            }
        }
        Command::Role {
            name,
            role: to,
            listen,
            minutes,
        } => runtime.block_on(role(&paths, &name, to, Offer { listen, minutes })),
        Command::Door => runtime.block_on(async {
            pace_cli::serve_door(&paths, |at| {
                println!("Handing the fleet's list to its devices at {at}, until Ctrl+C.");
            })
            .await
        }),
        Command::Remove { name } => runtime.block_on(remove(&paths, &name)),
        Command::Rename { name, new_name } => runtime.block_on(rename(&paths, &name, &new_name)),
        Command::Rekey { name } => runtime.block_on(rekey(&paths, name.as_deref())),
        Command::Group { what } => runtime.block_on(group(&paths, what)),
        Command::Recover {
            new_code: true,
            out,
            ..
        } => runtime.block_on(recover::recovery_code(&paths, out)),
        Command::Recover {
            computer,
            code_file,
            name,
            remove,
            out,
            yes,
            ..
        } => runtime.block_on(recover::recover(
            &paths, computer, code_file, name, remove, out, yes,
        )),
        #[cfg(target_os = "linux")]
        Command::Launcher { action } => launcher(action),
        Command::Admin { what } => match what {
            AdminCommand::Protect => {
                let standing = pace_cli::protect(&paths)?;
                println!("{}", standing.says());
                if let Some(command) = standing.command() {
                    println!("{command}");
                }
                Ok(())
            }
            AdminCommand::Add {
                name,
                listen,
                minutes,
            } => runtime.block_on(promote(&paths, &name, Offer { listen, minutes })),
            AdminCommand::Remove { name } => runtime.block_on(demote(&paths, &name)),
        },
        Command::Leave => leave(&paths),
        Command::Keys { remove_unused } => keys(&paths, remove_unused),
        Command::Tailnet { what } => runtime.block_on(tailnet(&paths, what)),
        Command::Wake { name, wait } => runtime.block_on(wake(&paths, &name, wait)),
        Command::Activity { device, limit, .. } => {
            runtime.block_on(show_activity(&paths, device.as_deref(), limit))
        }
        Command::Open(pass)
            if pass
                .args
                .first()
                .is_some_and(|a| a == "--guest" || a.to_string_lossy().starts_with("--guest=")) =>
        {
            // Asked first, here; then the viewer takes this terminal.
            let words = runtime.block_on(open_guest(&paths, pass.args))?;
            engine::Run {
                program: "pace-viewer",
                places: paths.program_args(&paths.viewer_key),
                words: &["connect"],
                shown: "pace open",
            }
            .hand_over(words)
        }
        Command::Open(pass) => open(&paths, pass.args),
        Command::Guest { what } => runtime.block_on(guest(&paths, what)),
        Command::Ssh(args) => ssh::ssh(&paths, data_dir.as_deref(), args),
        Command::SshAgent(args) => runtime.block_on(ssh::agent(&paths, args)),
        Command::SshProxy(args) => runtime.block_on(ssh::proxy(&paths, data_dir.as_deref(), args)),
        Command::SshKnownHosts(args) => ssh::known_hosts(&paths, args),
        Command::Share { .. } | Command::Doctor(_) | Command::Update(_) => {
            unreachable!("run by engine_command")
        }
        Command::Look(_)
        | Command::Click(_)
        | Command::Move(_)
        | Command::Drag(_)
        | Command::Scroll(_)
        | Command::Type(_)
        | Command::Key(_)
        | Command::Mcp(_) => unreachable!("handed to pace-viewer above"),
    }
}

/// The computer-use words, which `pace-viewer` does: its word, what the
/// person typed, and their options.
fn agent_word(command: &Command) -> Option<(&'static str, &'static str, Vec<OsString>)> {
    let (word, shown, pass) = match command {
        Command::Look(p) => ("look", "pace look", p),
        Command::Click(p) => ("click", "pace click", p),
        Command::Move(p) => ("move", "pace move", p),
        Command::Drag(p) => ("drag", "pace drag", p),
        Command::Scroll(p) => ("scroll", "pace scroll", p),
        Command::Type(p) => ("type", "pace type", p),
        Command::Key(p) => ("key", "pace key", p),
        Command::Mcp(p) => ("mcp", "pace mcp", p),
        _ => return None,
    };
    Some((word, shown, pass.args.clone()))
}

/// The commands the host engine does: run here, or handed back.
fn engine_command(cli: Cli) -> anyhow::Result<Option<Cli>> {
    let places = |dir: &str| match &cli.data_dir {
        Some(d) => vec![
            OsString::from("--data-dir"),
            d.join(dir).into(),
            "--fleet-dir".into(),
            d.join("fleet").into(),
        ],
        None => Vec::new(),
    };
    let host = |words: &'static [&'static str], shown: &'static str| engine::Run {
        program: "pace-host",
        places: places("host"),
        words,
        shown,
    };
    let (run, args) = match &cli.command {
        Command::Share { what: None } => {
            let run = host(&["service", "status"], "pace share");
            let mut ok = run.step(&[])?;
            println!();
            ok &= host(&["settings"], "pace share").step(&[])?;
            if !ok {
                std::process::exit(1);
            }
            return Ok(None);
        }
        Command::Share { what: Some(what) } => match what {
            ShareCommand::On(p) => {
                // A system service is installed as root, whose own folder
                // holds no settings of the owner's.
                let asks = |word: &str| p.args.iter().any(|a| a == word);
                if !asks("--help") && !asks("-h") && !asks("--system") {
                    let step = host(&["settings", "without-tailnet"], "pace share on");
                    if let Err(e) = step.step(&[]) {
                        eprintln!("Couldn't check for a way in without Tailscale: {e:#}");
                    }
                }
                if !asks("--help") && !asks("-h") && !asks("--system") {
                    sign_this_device_in(cli.data_dir.as_deref(), &p.args)?;
                }
                (host(&["service", "install"], "pace share on"), p)
            }
            #[cfg(target_os = "linux")]
            ShareCommand::Headless(p) => {
                let asks = |word: &str| p.args.iter().any(|a| a == word);
                if !asks("--help") && !asks("-h") && !asks("--off") {
                    let step = host(&["settings", "without-tailnet"], "pace share headless");
                    if let Err(e) = step.step(&[]) {
                        eprintln!("Couldn't check for a way in without Tailscale: {e:#}");
                    }
                }
                (host(&["headless"], "pace share headless"), p)
            }
            ShareCommand::Off(p) => (host(&["service", "uninstall"], "pace share off"), p),
            ShareCommand::Now(p) => {
                if !p.args.iter().any(|a| a == "--help" || a == "-h") {
                    sign_this_device_in(cli.data_dir.as_deref(), &p.args)?;
                }
                (host(&["run"], "pace share now"), p)
            }
            ShareCommand::Set(p) => (host(&["settings", "set"], "pace share set"), p),
            ShareCommand::Unset(p) => (host(&["settings", "unset"], "pace share unset"), p),
            ShareCommand::Openh264(p) => (host(&["openh264"], "pace share openh264"), p),
            #[cfg(windows)]
            ShareCommand::Firewall(p) => (host(&["firewall"], "pace share firewall"), p),
            #[cfg(windows)]
            ShareCommand::Screens(p) => (host(&["screens"], "pace share screens"), p),
            #[cfg(target_os = "linux")]
            ShareCommand::Controllers(p) => (host(&["controllers"], "pace share controllers"), p),
            #[cfg(target_os = "macos")]
            ShareCommand::Microphone(p) => (host(&["microphone"], "pace share microphone"), p),
            #[cfg(target_os = "linux")]
            ShareCommand::Consent(p) => (host(&["consent"], "pace share consent"), p),
        },
        Command::Doctor(p) => match p.args.first().and_then(|a| a.to_str()) {
            Some("bench") => (host(&["bench"], "pace doctor bench"), p),
            Some("focus") => (host(&["focus"], "pace doctor focus"), p),
            Some("screen") => (host(&["screen"], "pace doctor screen"), p),
            Some("wake") => (host(&["wake"], "pace doctor wake"), p),
            #[cfg(target_os = "linux")]
            Some("console") => (host(&["console"], "pace doctor console"), p),
            #[cfg(target_os = "macos")]
            Some("reset-permissions") => (
                host(&["reset-permissions"], "pace doctor reset-permissions"),
                p,
            ),
            #[cfg(target_os = "macos")]
            Some("console") => anyhow::bail!(
                "a Mac has no `pace doctor console`: macOS lets the login window and the lock \
                 screen be read only from inside the login window's own session, by the agent \
                 the system service installs there, so no command run here can read them the \
                 way the service does. To check it, turn the service on, log out, and open this \
                 Mac from another device. `pace share` says how the service is doing \
                 (docs/macos.md, \"The System Service\")"
            ),
            _ => (host(&["doctor"], "pace doctor"), p),
        },
        Command::Update(p) => (host(&["update"], "pace update"), p),
        Command::Activity {
            here: true, json, ..
        } => {
            let args = json.then(|| OsString::from("--json"));
            host(&["audit"], "pace activity --here").hand_over(args.into_iter().collect())?;
            return Ok(None);
        }
        _ => return Ok(Some(cli)),
    };
    let mut args = args.args.clone();
    // The word that chose the engine's own subcommand is not its option.
    if run.words.len() == 1
        && matches!(
            run.words[0],
            "bench" | "console" | "focus" | "screen" | "wake"
        )
    {
        args.remove(0);
    }
    run.hand_over(args)?;
    Ok(None)
}

/// Before sharing: an admin device whose list does not list it as a
/// computer yet signs its own host key in, and tells the fleet's computers.
/// A device that is not an admin device is told how by the host itself.
fn sign_this_device_in(
    data_dir: Option<&std::path::Path>,
    args: &[OsString],
) -> anyhow::Result<()> {
    // Whatever keeps these folders from being used is the host's to say.
    let Ok(paths) = Paths::new(data_dir.map(std::path::Path::to_path_buf)) else {
        return Ok(());
    };
    let paths = &paths;
    let wants = |flag: &str| {
        let at = args.iter().position(|a| a == flag)?;
        args.get(at + 1)?.to_str().map(str::to_owned)
    };
    let runtime = tokio::runtime::Runtime::new()?;
    let address = match wants("--listen") {
        // A wildcard says where to listen, not where it is found.
        Some(at) if !at.starts_with("0.0.0.0") && !at.starts_with("[::]") => at,
        _ => {
            let own = runtime.block_on(pace_cli::own_host_address());
            match wants("--port") {
                Some(port) => format!(
                    "{}:{port}",
                    own.rsplit_once(':').map_or(own.as_str(), |(name, _)| name)
                ),
                None => own,
            }
        }
    };
    if let Some(fleet) = pace_cli::share_this_device(paths, &address)? {
        let own = paths.host_fingerprint()?;
        let name = own
            .and_then(|key| fleet.roster.member_with(&key))
            .map_or("This device", |m| m.name.as_str());
        println!(
            "{name} is a computer your fleet can open now, at {address} (list version {}).",
            fleet.roster.version
        );
        if let Ok(reports) = runtime.block_on(pace_cli::sync_hosts(
            paths,
            own,
            pace_cli::fleet_resolver(paths),
        )) {
            for report in reports.iter().filter(|r| r.result.is_err()) {
                println!(
                    "{} hasn't heard yet: it hears at its next sync.",
                    report.name
                );
            }
        }
    }
    Ok(())
}

/// `pace open NAME [viewer options]`: the viewer engine, at the address
/// the fleet's list gives for NAME, or at NAME itself.
fn open(paths: &Paths, mut args: Vec<OsString>) -> anyhow::Result<()> {
    let view = |shown| engine::Run {
        program: "pace-viewer",
        places: paths.program_args(&paths.viewer_key),
        words: &["connect"],
        shown,
    };
    let Some(first) = args.first().and_then(|a| a.to_str()).map(str::to_owned) else {
        bail!("say which computer to open: `pace open NAME`, a name `pace status` lists");
    };
    if first != "-h" && first != "--help" {
        paths.may_open_others()?;
    }
    if first == "--group" || first.starts_with("--group=") {
        let name = match first.strip_prefix("--group=") {
            Some(name) => name.to_owned(),
            None if args.len() > 1 => args.remove(1).to_string_lossy().into_owned(),
            None => bail!("name the group: `pace open --group NAME`; `pace group` lists them"),
        };
        args.remove(0);
        return open_group(paths, &name, args);
    }
    if first.starts_with('-') {
        if first == "-h" || first == "--help" {
            return view("pace open").hand_over(vec!["--help".into()]);
        }
        bail!("name the computer first: `pace open NAME [options]`");
    }
    let fleet = paths.fleet.load()?;
    let member = fleet
        .as_ref()
        .and_then(|f| f.roster.member(&first).cloned());
    // A bare word is a name in the fleet; an address has a dot or a colon.
    if fleet.is_some() && member.is_none() && !first.contains(['.', ':']) {
        bail!("no computer called {first} is in your fleet; see `pace status`");
    }
    if let Some(m) = member {
        let address = m.address.clone().with_context(|| {
            format!(
                "{} is in your fleet as a device that opens computers, not one that is opened",
                m.name
            )
        })?;
        args[0] = address.into();
        args.extend(["--name".into(), m.name.into()]);
    }
    view("pace open").hand_over(args)
}

/// `pace open --guest LINK [--as NAME] [viewer options]`: asks the
/// computer an invite is for to let this device in, waits while its owner
/// is asked, and returns what the viewer is then started with to open its
/// screen as a guest. Needs no fleet.
async fn open_guest(paths: &Paths, mut args: Vec<OsString>) -> anyhow::Result<Vec<OsString>> {
    use pace_network::NetError;
    let first = args.remove(0).to_string_lossy().into_owned();
    let link = match first.strip_prefix("--guest=") {
        Some(link) => link.to_owned(),
        None if !args.is_empty() => args.remove(0).to_string_lossy().into_owned(),
        None => bail!("paste the invite: `pace open --guest LINK`"),
    };
    let mut name = pace_cli::hostname();
    if let Some(at) = args.iter().position(|a| a == "--as") {
        anyhow::ensure!(at + 1 < args.len(), "give the name: `--as NAME`");
        name = args.remove(at + 1).to_string_lossy().into_owned();
        args.remove(at);
    }
    let parsed =
        pace_protocol::guest::GuestLink::parse(&link).map_err(|e| anyhow::anyhow!("{e}"))?;
    let viewer = paths.viewer()?;
    let own = viewer.fingerprint();
    let mut welcome = None;
    for (i, place) in parsed.at.iter().enumerate() {
        let connected = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            pace_network::connect(*place, &viewer, pace_network::ServerTrust::FirstUse),
        )
        .await;
        let Ok(Ok(session)) = connected else {
            continue;
        };
        let asked =
            pace_network::guest::knock(&session.conn, &parsed, own, session.peer, &name, || {
                println!("Waiting to be let in: the computer's owner sees that {name} is asking…")
            })
            .await;
        session.conn.close(0u32.into(), b"done");
        match asked {
            Ok(said) => {
                welcome = Some((said, i));
                break;
            }
            Err(NetError::Refused(reason)) => {
                bail!(
                    "you weren't let in: {}",
                    pace_protocol::text::shown(&reason)
                )
            }
            Err(NetError::Lost(e)) => bail!("{}", pace_network::explain(e, own)),
            Err(e) => bail!("{e}"),
        }
    }
    let Some((welcome, place)) = welcome else {
        bail!(
            "no answer from the computer that invited you. It may be off, or this device can't \
             reach it: use the same Wi-Fi as the computer, or Tailscale signed in to an account \
             it's shared with"
        );
    };
    let mut link = parsed.clone();
    link.at.swap(0, place);
    println!(
        "{} let you in as its guest, until you leave or its owner ends your visit. You see \
         and hear it{}{}.",
        welcome.name,
        if welcome.seat.controller {
            ", and can use one game controller"
        } else {
            ""
        },
        if welcome.seat.keyboard_mouse {
            ", the keyboard and the mouse"
        } else {
            "; its owner decides whether you may use the keyboard and mouse"
        }
    );
    let mut words: Vec<OsString> = vec![
        welcome.name.clone().into(),
        "--guest".into(),
        link.to_text().into(),
        "--guest-name".into(),
        name.into(),
    ];
    words.extend(args);
    Ok(words)
}

/// `pace guest …`: one request to a computer about its guests, and what
/// it says.
async fn guest(paths: &Paths, what: GuestCommand) -> anyhow::Result<()> {
    use pace_cli::guests;
    use pace_protocol::control::Control;
    let resolver = pace_cli::fleet_resolver(paths);
    let reach = |computer: Option<String>| async move {
        guests::open(paths, computer.as_deref(), resolver).await
    };
    // What the computer would not do is the command's failure.
    let done = |said: guests::Said| match said.refused {
        Some(why) => Err(anyhow::anyhow!("{why}")),
        None => Ok(said),
    };
    match what {
        GuestCommand::List { computer } => {
            let (desk, said) = reach(computer).await?;
            print_guests(&desk.computer, &said);
            desk.close().await;
        }
        GuestCommand::Invite {
            computer,
            no_ask,
            wait,
            elsewhere,
            screen,
        } => {
            let (mut desk, first) = reach(computer).await?;
            let screens = match &screen {
                Some(word) => guests::screens_named(word, &first.monitors)?,
                None if first.monitors.len() > 1 => bail!(
                    "{} has more than one monitor: say which the guest sees with --screen and \
                     one of {}, or --screen all",
                    desk.computer,
                    (0..first.monitors.len())
                        .map(|i| format!(
                            "\"{}\" ({})",
                            first.monitors[i].name,
                            guests::which_words(&first.monitors, i)
                                .trim_end_matches('.')
                                .to_lowercase()
                        ))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                None => pace_protocol::control::GuestScreens::Main,
            };
            let said = done(
                desk.ask(Control::GuestInvite {
                    ask: !no_ask,
                    elsewhere,
                    screens,
                })
                .await?,
            )?;
            let made = said
                .made
                .and_then(|n| said.invites.iter().find(|i| i.invite == n))
                .context("the computer made no invite")?;
            let computer = desk.computer.clone();
            println!("{}", pace_cli::qr_text(&made.link)?);
            println!("An invite to {computer}, for one device:");
            println!();
            println!("    {}", made.link);
            println!();
            println!(
                "Send it only to the person you mean. It works for the next {}; the guest then \
                 sees {} and hears it, and can use one game controller there, until you end the \
                 invite or they leave.",
                guests::time_left(made.ends.unwrap_or_default()),
                guests::screens_sentence(&made.screens, &said.monitors, &computer),
            );
            if let Some(words) = guests::elsewhere_words(made, &computer) {
                println!();
                println!("{}: {}", words.title, words.text);
                println!();
            }
            if no_ask {
                println!("The first device that uses it is let in without asking.");
            } else if !wait {
                println!(
                    "When a device uses it, the connected sign at {computer} and Pace Remote on \
                     your devices ask to let it in; so does `pace guest list`, and `pace guest \
                     allow NAME --on {computer}` lets it in."
                );
            }
            if wait {
                let number = made.invite;
                println!(
                    "Waiting for a device to use it (Ctrl+C stops waiting; the invite stays)."
                );
                let mut asked = Vec::new();
                loop {
                    let said = desk.next().await?;
                    let Some(invite) = said.invites.iter().find(|i| i.invite == number) else {
                        println!("The invite ended.");
                        break;
                    };
                    if let Some(name) = &invite.guest {
                        println!("Guest {name} is in.");
                        break;
                    }
                    for asker in &invite.asking {
                        if asked.contains(&asker.id) {
                            continue;
                        }
                        asked.push(asker.id);
                        eprint!(
                            "Guest {} is asking, from {}. Let in? [y/N] ",
                            asker.name, asker.from
                        );
                        std::io::stderr().flush()?;
                        let mut line = String::new();
                        std::io::stdin().lock().read_line(&mut line)?;
                        let let_in = matches!(line.trim(), "y" | "Y" | "yes");
                        done(
                            desk.ask(Control::GuestAnswer {
                                invite: number,
                                asker: asker.id,
                                let_in,
                            })
                            .await?,
                        )?;
                        println!(
                            "{}",
                            if let_in {
                                format!("Let in: Guest {}.", asker.name)
                            } else {
                                "Turned away. The invite stays open.".to_owned()
                            }
                        );
                        if let_in {
                            desk.close().await;
                            return Ok(());
                        }
                    }
                }
            }
            desk.close().await;
        }
        GuestCommand::Allow {
            guest,
            on,
            keyboard_mouse,
            controller,
            screen,
            turn_away,
        } => {
            let (mut desk, said) = reach(on).await?;
            let screens = screen
                .as_deref()
                .map(|s| guests::screens_named(s, &said.monitors))
                .transpose()?;
            let invite = guests::find(&said.invites, &guest)?.clone();
            let n = invite.invite;
            let on_off = |s: Switch| s == Switch::On;
            // A device that is asking is answered first.
            let asking = match invite.asking.as_slice() {
                [] => None,
                [one] => Some(one.clone()),
                many => Some(
                    many.iter()
                        .find(|a| a.name.to_lowercase().starts_with(&guest.to_lowercase()))
                        .context(
                            "more than one device is asking with that invite: name the one \
                             you mean",
                        )?
                        .clone(),
                ),
            };
            if turn_away {
                let asker = asking.context("no device is asking with that invite")?;
                done(
                    desk.ask(Control::GuestAnswer {
                        invite: n,
                        asker: asker.id,
                        let_in: false,
                    })
                    .await?,
                )?;
                println!(
                    "Turned Guest {} away. The invite stays open for the right device.",
                    asker.name
                );
                desk.close().await;
                return Ok(());
            }
            let mut name = invite.guest.clone();
            if invite.guest.is_none() {
                let asker = asking
                    .context("nobody has used that invite yet: there is no device to let in")?;
                done(
                    desk.ask(Control::GuestAnswer {
                        invite: n,
                        asker: asker.id,
                        let_in: true,
                    })
                    .await?,
                )?;
                println!(
                    "Let Guest {} in to {}: it sees and hears it, and can use one game \
                     controller.",
                    asker.name, desk.computer
                );
                name = Some(asker.name);
            }
            if keyboard_mouse.is_some() || controller.is_some() || screens.is_some() {
                let said = done(
                    desk.ask(Control::GuestGrant {
                        invite: n,
                        controller: controller.map(on_off),
                        keyboard_mouse: keyboard_mouse.map(on_off),
                        screens,
                    })
                    .await?,
                )?;
                let now = said.invites.iter().find(|i| i.invite == n);
                let seat = now.map(|i| i.seat).unwrap_or_default();
                println!(
                    "Guest {} now has: {}, and sees {}.{}",
                    name.unwrap_or_default(),
                    guests::seat_words(seat),
                    guests::screens_sentence(
                        &now.map(|i| i.screens.clone()).unwrap_or_default(),
                        &said.monitors,
                        &desk.computer
                    ),
                    if keyboard_mouse == Some(Switch::On) {
                        format!(
                            " That's your hands at {}: its files, a terminal, and your other \
                             computers from it. `--keyboard-mouse off` takes it back at once.",
                            desk.computer
                        )
                    } else {
                        String::new()
                    }
                );
            }
            desk.close().await;
        }
        GuestCommand::End { guest, on } => {
            let (mut desk, said) = reach(on).await?;
            let ending: Vec<pace_protocol::control::InviteState> = if guest == "all" {
                said.invites.clone()
            } else {
                vec![guests::find(&said.invites, &guest)?.clone()]
            };
            anyhow::ensure!(!ending.is_empty(), "{} has no invite to end", desk.computer);
            for invite in ending {
                done(
                    desk.ask(Control::GuestEnd {
                        invite: invite.invite,
                    })
                    .await?,
                )?;
                match invite.guest {
                    Some(name) => println!(
                        "Removed Guest {name} from {}: the session ended, and the link opens \
                         nothing again.",
                        desk.computer
                    ),
                    None => println!("Ended invite {}: its link opens nothing.", invite.invite),
                }
            }
            desk.close().await;
        }
    }
    Ok(())
}

/// A computer's invites, a few lines each.
fn print_guests(computer: &str, said: &pace_cli::guests::Said) {
    let invites = &said.invites;
    if invites.is_empty() {
        println!(
            "{computer} has no guests and no invites. `pace guest invite{}` makes one.",
            if computer.is_empty() {
                String::new()
            } else {
                format!(" {computer}")
            }
        );
        return;
    }
    println!("{computer}'s guests and invites:");
    if said.monitors.len() > 1 {
        let names: Vec<String> = said
            .monitors
            .iter()
            .map(|m| format!("{} ({})", m.name, m.id))
            .collect();
        println!("Its monitors, for --screen: {}", names.join(", "));
    }
    for invite in invites {
        println!();
        println!(
            "  {}  {}",
            invite.invite,
            pace_cli::guests::standing(invite)
        );
        for asker in &invite.asking {
            // Its first word names it unless another guest shares it; the
            // computer too, so the command works from any of the owner's
            // devices.
            println!(
                "      Guest {} is asking, from {}: `pace guest allow {}{}` lets it in",
                asker.name,
                asker.from,
                pace_cli::guests::allow_word(invites, invite.invite, &asker.name),
                if computer.is_empty() {
                    String::new()
                } else {
                    format!(" --on {computer}")
                }
            );
        }
        println!(
            "      Sees {}",
            pace_cli::guests::screens_sentence(&invite.screens, &said.monitors, computer)
        );
        if invite.guest.is_none() {
            println!("      {}", invite.link);
        }
        if let Some(words) = pace_cli::guests::elsewhere_words(invite, computer) {
            println!("      {}: {}", words.title, words.text);
        }
    }
}

/// `pace open --group NAME [viewer options]`: every computer of the
/// group, each in a viewer window of its own, all at once. Waits until
/// every window is closed.
fn open_group(paths: &Paths, name: &str, args: Vec<OsString>) -> anyhow::Result<()> {
    let fleet = paths.fleet()?;
    let (name, members) = pace_cli::group_computers(&fleet, name)?;
    let (reachable, unknown): (Vec<_>, Vec<_>) =
        members.into_iter().partition(|m| m.address.is_some());
    for m in &unknown {
        eprintln!(
            "{}: the fleet's list gives no address for it, so it isn't opened",
            m.name
        );
    }
    anyhow::ensure!(
        !reachable.is_empty(),
        "the group {name} has no computer to open"
    );
    let view = engine::Run {
        program: "pace-viewer",
        places: paths.program_args(&paths.viewer_key),
        words: &["connect"],
        shown: "pace open",
    };
    let mut windows = Vec::new();
    for m in &reachable {
        let mut each: Vec<OsString> = vec![m.address.clone().unwrap_or_default().into()];
        each.extend(args.iter().cloned());
        each.extend(["--name".into(), m.name.clone().into()]);
        match view.spawn(each) {
            Ok(child) => windows.push((m.name.clone(), child)),
            Err(e) => eprintln!("{}: {e:#}", m.name),
        }
    }
    let names: Vec<&str> = windows.iter().map(|(n, _)| n.as_str()).collect();
    println!(
        "Opening {} of {name}: {}. Close a window to end its session.",
        if names.len() == 1 {
            "the one computer".to_owned()
        } else {
            format!("all {} computers", names.len())
        },
        names.join(", ")
    );
    let mut failed = 0;
    for (computer, mut child) in windows {
        match child.wait() {
            Ok(status) if status.success() => {}
            Ok(_) => {
                failed += 1;
                eprintln!("{computer}: its viewer ended with an error (above)");
            }
            Err(e) => {
                failed += 1;
                eprintln!("{computer}: {e}");
            }
        }
    }
    if failed > 0 {
        std::process::exit(1);
    }
    Ok(())
}

/// `pace group`: list the groups, or change them and pass the fleet's list on.
async fn group(paths: &Paths, what: Option<GroupCommand>) -> anyhow::Result<()> {
    let changed = match what.unwrap_or(GroupCommand::List) {
        GroupCommand::List => {
            let fleet = paths.fleet()?;
            if fleet.roster.groups.is_empty() {
                println!(
                    "Your fleet has no groups. Make one by putting computers in it: `pace \
                     group add Lab desk studio`."
                );
            }
            for g in &fleet.roster.groups {
                let names: Vec<String> = fleet
                    .roster
                    .in_group(g)
                    .iter()
                    .map(|m| m.name.clone())
                    .collect();
                println!("{}: {}", g.name, names.join(", "));
            }
            return Ok(());
        }
        GroupCommand::Add { group, computers } => {
            let names: Vec<&str> = computers.iter().map(String::as_str).collect();
            pace_cli::set_in_group(paths, &group, &names, true)?.map(|f| {
                let g = f
                    .roster
                    .group(&group)
                    .map(|g| g.name.clone())
                    .unwrap_or(group);
                format!("{} in {g}", names.join(", "))
            })
        }
        GroupCommand::Remove { group, computers } => {
            let names: Vec<&str> = computers.iter().map(String::as_str).collect();
            let shown = paths
                .fleet()?
                .roster
                .group(&group)
                .map_or(group.clone(), |g| g.name.clone());
            pace_cli::set_in_group(paths, &group, &names, false)?.map(|f| {
                if f.roster.group(&group).is_some() {
                    format!("{} out of {shown}", names.join(", "))
                } else {
                    format!(
                        "{} out of {shown}, which has no computers now, so is gone",
                        names.join(", ")
                    )
                }
            })
        }
        GroupCommand::Rename { group, new_name } => {
            pace_cli::rename_group(paths, &group, &new_name)?;
            Some(format!("{group} is called {} now", new_name.trim()))
        }
        GroupCommand::Delete { group } => {
            pace_cli::delete_group(paths, &group)?;
            Some(format!(
                "Deleted the group {group}; its computers stay in the fleet"
            ))
        }
    };
    let Some(said) = changed else {
        println!("Nothing to change: the fleet's list says so already.");
        return Ok(());
    };
    println!("{said} (list version {}).", paths.fleet()?.roster.version);
    println!();
    push(paths, None).await;
    Ok(())
}

async fn wake(paths: &Paths, name: &str, wait: u64) -> anyhow::Result<()> {
    use pace_cli::wake::{Woke, seconds};
    let wait = std::time::Duration::from_secs(wait);
    let woke = pace_cli::wake::wake(
        paths,
        name,
        pace_cli::fleet_resolver(paths),
        wait,
        |asked| {
            println!("{}", asked.sentence());
            println!(
                "Waiting up to {} for {} to answer…",
                seconds(wait),
                asked.name
            );
        },
    )
    .await?;
    match woke {
        Woke::AlreadyAwake => println!("{name} is awake already: it answered."),
        Woke::Answered(after) => println!("{name} answered after {}.", seconds(after)),
        Woke::NoAnswer(waited) => bail!(
            "{name} didn't answer within {}. It may still be starting; or Wake-on-LAN may be off \
             in its firmware, or it is on battery or Wi-Fi, where most computers don't wake by \
             network",
            seconds(waited)
        ),
    }
    Ok(())
}

/// `pace activity`: which devices opened each computer, and how.
async fn show_activity(paths: &Paths, name: Option<&str>, limit: usize) -> anyhow::Result<()> {
    use pace_cli::activity::{HostLog, Status};
    use pace_protocol::text::shown;

    let read = pace_cli::activity::read(paths, name, pace_cli::fleet_resolver(paths)).await?;
    if read.activity.is_empty() {
        match name {
            Some(n) => println!("{n} has done nothing on the computers that answered."),
            None => println!("Nothing was done on the computers that answered."),
        }
    } else {
        println!(
            "{:<20} {:<10} {:<10} {:<9} {:<24} WHAT",
            "TIME (UTC)", "COMPUTER", "WHO", "STATUS", "ALSO HELD BY"
        );
    }
    for a in read.activity.iter().take(limit) {
        let (status, why) = match &a.status {
            Status::Done => ("done", String::new()),
            Status::Started => ("running", String::new()),
            Status::Refused(why) => ("refused", format!(" ({why})")),
            Status::Failed(why) => ("failed", format!(" ({why})")),
        };
        // Everything here is text from a host's log, which anything running
        // there could write into: nothing in it may move the cursor. The same words as
        // the app's and the phone's.
        let said = pace_cli::activity::said(&a.action, &a.summary);
        let detail = said.detail.map(|d| format!(": {d}")).unwrap_or_default();
        let what: String = shown(&format!("{}{detail}{why}", said.doing))
            .chars()
            .take(110)
            .collect();
        println!(
            "{:<20} {:<10} {:<10} {:<9} {:<24} {what}",
            shown(&a.time).replace('T', " ").trim_end_matches('Z'),
            shown(&a.host),
            shown(&a.device),
            status,
            if a.dispute.is_some() {
                format!("{} (!)", a.held.words())
            } else {
                a.held.words()
            }
        );
    }
    if read.activity.len() > limit {
        println!("({} more; --limit shows more)", read.activity.len() - limit);
    }
    let not_read: Vec<String> = read
        .hosts
        .iter()
        .filter_map(|(h, log)| match log {
            // The reason is the computer's own words, or this device's
            // about reaching it: drawn plain, like every line above.
            HostLog::NotRead(why) => Some(format!("{h} ({})", shown(why))),
            HostLog::Read { .. } => None,
        })
        .collect();
    let broken: Vec<&str> = read
        .hosts
        .iter()
        .filter_map(|(h, log)| match log {
            HostLog::Read { intact: false, .. } => Some(h.as_str()),
            _ => None,
        })
        .collect();
    // Who keeps each computer's entries, and how many nothing else holds.
    println!();
    for (host, log) in &read.hosts {
        let HostLog::Read {
            witnesses, unheld, ..
        } = log
        else {
            continue;
        };
        let HostLog::Read { total: 1.., .. } = log else {
            continue;
        };
        let kept = if witnesses.is_empty() {
            "no other computer keeps its entries".to_owned()
        } else {
            format!("entries also kept by {}", witnesses.join(", "))
        };
        let alone = match unheld {
            0 => String::new(),
            n => format!(
                "; {} read so far only on {host}",
                pace_protocol::text::count(*n, "entry")
            ),
        };
        println!("{host}: {kept}{alone}");
    }
    for (host, log) in &read.hosts {
        if let HostLog::Read { problems, .. } = log {
            for problem in problems {
                println!("(!) {host}: {}", shown(problem));
            }
        }
    }
    println!();
    let read_from: Vec<&str> = read
        .hosts
        .iter()
        .filter(|(_, log)| matches!(log, HostLog::Read { .. }))
        .map(|(h, _)| h.as_str())
        .collect();
    println!(
        "Read from: {}. The last {} entries of each log at most.",
        if read_from.is_empty() {
            "none".to_owned()
        } else {
            read_from.join(", ")
        },
        pace_cli::activity::PER_HOST
    );
    if !not_read.is_empty() {
        println!("Not reached: {}", not_read.join("; "));
    }
    if !broken.is_empty() {
        println!(
            "Something doesn't hold together about the record of {}: that computer's own chain, a \
             copy kept elsewhere that says otherwise, or entries another computer holds that it \
             didn't sign (the lines marked (!) above say which). What is listed is the copy, \
             where there is one that computer signed.",
            broken.join(", ")
        );
    }
    Ok(())
}

/// `pace tailnet`: which Tailscale this device uses, and the built-in
/// one's sign-in.
async fn tailnet(paths: &Paths, what: Option<TailnetCommand>) -> anyhow::Result<()> {
    use pace_cli::tailnet::{self, SignIn};
    use pace_network::tailnet::Use;
    match what {
        None => {
            let s = tailnet::standing(paths).await;
            let side = |side: &tailnet::Side, missing: &str| {
                if !side.present {
                    missing.to_owned()
                } else if side.connected {
                    format!(
                        "connected as {} ({}){}",
                        side.name,
                        side.address,
                        if side.login.is_empty() {
                            String::new()
                        } else {
                            format!(", signed in as {}", side.login)
                        }
                    )
                } else if side.state.is_empty() {
                    "not connected".to_owned()
                } else {
                    format!("not connected ({})", side.state)
                }
            };
            println!("Tailscale app:      {}", side(&s.app, "not installed"));
            let built_in = if s.built_in.connected || !s.built_in.state.is_empty() {
                side(&s.built_in, "not installed")
            } else if !s.built_in.present {
                "not installed beside this program".to_owned()
            } else if s.signed_in {
                "signed in before, not running".to_owned()
            } else {
                "not signed in: `pace tailnet sign-in`".to_owned()
            };
            println!("Built-in Tailscale: {built_in}");
            if s.by_service {
                println!(
                    "                    {}",
                    if s.signed_in {
                        "kept by this computer's system service, so it is on the tailnet \
                         before anyone signs in"
                    } else {
                        "kept by this computer's system service once it is signed in"
                    }
                );
            }
            if let Some(url) = &s.sign_in_url {
                println!("                    waiting for you to sign in at {url}");
            }
            if let Some(url) = &s.control_url {
                println!("                    control server {url}");
            }
            println!(
                "This device uses:   {} (set to {})",
                match s.in_use {
                    Some(way) => way.words(),
                    None => "neither now: the local network, or an address you give",
                },
                s.choice.id()
            );
        }
        Some(TailnetCommand::SignIn { auth_key_file }) => {
            let key = match auth_key_file {
                Some(file) => Some(
                    std::fs::read_to_string(&file)
                        .with_context(|| format!("can't read {}", file.display()))?
                        .trim()
                        .to_owned(),
                ),
                None => None,
            };
            let connected = match tailnet::sign_in(paths, key.as_deref()).await? {
                SignIn::Connected { name, address } => Some((name, address)),
                SignIn::Page(url) => {
                    println!("To sign this device in to your tailnet, open:\n\n  {url}\n");
                    println!("Waiting for you to finish there (Ctrl+C stops waiting)...");
                    tailnet::signed_in(std::time::Duration::from_secs(600)).await
                }
            };
            match connected {
                Some((name, address)) => println!(
                    "The built-in Tailscale is connected as {name} ({address}). Pace Remote uses \
                     it wherever the Tailscale app isn't connected."
                ),
                None => bail!(
                    "nobody signed in within ten minutes. Run `pace tailnet sign-in` again \
                     for a new page"
                ),
            }
        }
        Some(TailnetCommand::SignOut) => {
            tailnet::sign_out(paths).await?;
            println!("The built-in Tailscale is signed out.");
        }
        Some(TailnetCommand::Forget) => {
            tailnet::forget(paths).await?;
            println!(
                "The built-in Tailscale's identity is deleted: the next sign-in is a new \
                 device. Remove the old one in your tailnet's admin console."
            );
        }
        Some(TailnetCommand::Use { which }) => {
            let choice = Use::from_id(&which).context("auto, app or built-in")?;
            tailnet::set_use(paths, choice).await?;
            println!(
                "This device uses: {}.",
                match choice {
                    Use::Auto => {
                        "the Tailscale app when it is connected, else the built-in one once it is \
                     signed in"
                    }
                    Use::App => "the Tailscale app only",
                    Use::BuiltIn => "the Tailscale built into Pace Remote",
                }
            );
        }
        Some(TailnetCommand::Control { url }) => {
            let url = (url != "default").then_some(url);
            tailnet::set_control(paths, url.as_deref())?;
            match url {
                Some(url) => println!(
                    "The built-in Tailscale signs in to {url}. One that is signed in already \
                     keeps its tailnet until `pace tailnet sign-out`."
                ),
                None => println!("The built-in Tailscale signs in to Tailscale's own service."),
            }
        }
    }
    Ok(())
}

/// `pace keys`: every entry of Pace Remote's in this account's stores,
/// whether a note in its folders still names it, and with
/// `--remove-unused` those that none does taken out.
fn keys(paths: &Paths, remove_unused: bool) -> anyhow::Result<()> {
    use pace_network::keystore;
    let (entries, failed) = keystore::entries();
    for (store, why) in &failed {
        eprintln!("pace: {} couldn't be listed: {why}", store.name());
    }
    // Every note in Pace Remote's folders, including keys `pace leave`
    // set aside: those are kept, not unused.
    let mut roots: Vec<PathBuf> = Vec::new();
    match &paths.data_dir {
        Some(dir) => roots.push(dir.clone()),
        None => roots.extend(pace_network::standin::data_root().ok()),
    }
    roots.extend(paths.fleet.path().parent().map(Path::to_path_buf));
    roots.extend(pace_network::machine::dir());
    let mut notes = Vec::new();
    for root in &roots {
        notes_under(root, 6, &mut notes);
    }
    if entries.is_empty() {
        println!(
            "No keys of Pace Remote's in this account's {}.",
            if failed.is_empty() {
                "stores"
            } else {
                "other stores"
            }
        );
        return Ok(());
    }
    let mut unused = Vec::new();
    for entry in &entries {
        let user = notes
            .iter()
            .find(|note| entry.named_by(&note.with_extension("pem")));
        let place = match user {
            Some(note) => format!("used by {}", note.display()),
            None => {
                unused.push(entry);
                "unused: no folder names it".to_owned()
            }
        };
        let label = if entry.label.is_empty() || entry.label == entry.name() {
            String::new()
        } else {
            format!(" \"{}\"", entry.label)
        };
        println!(
            "{:<18} {}{label}  {place}",
            entry.store.name(),
            entry.name()
        );
    }
    if unused.is_empty() {
        return Ok(());
    }
    if !remove_unused {
        println!(
            "\n{} unused. `pace keys --remove-unused` takes {} out.",
            unused.len(),
            if unused.len() == 1 { "it" } else { "them" }
        );
        return Ok(());
    }
    for entry in &unused {
        keystore::remove(entry);
    }
    let (left, _) = keystore::entries();
    let gone = unused.iter().filter(|e| !left.contains(e)).count();
    println!("\nTook out {gone} of {}.", unused.len());
    if gone < unused.len() {
        anyhow::bail!(
            "{} couldn't be taken out: the store refused, or asked and wasn't answered",
            unused.len() - gone
        );
    }
    Ok(())
}

/// The key notes under `dir`, `depth` folders down at most.
fn notes_under(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for item in read.flatten() {
        let path = item.path();
        let Ok(kind) = item.file_type() else {
            continue;
        };
        if kind.is_dir() && depth > 0 {
            notes_under(&path, depth - 1, out);
        } else if kind.is_file()
            && path.extension().is_some_and(|e| e == "json")
            && std::fs::read_to_string(&path).is_ok_and(|t| t.contains("\"kept\""))
        {
            out.push(path);
        }
    }
}
