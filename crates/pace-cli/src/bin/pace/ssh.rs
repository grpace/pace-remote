//! `pace ssh` and `pace ssh --setup`: the system's own `ssh`, set up to
//! reach the fleet's hosts with this device's key.
//!
//! Three small helpers make that work without copying a private key into
//! `~/.ssh` and without a trust-on-first-use prompt. The ssh_config that
//! `pace ssh --setup` writes points at them:
//!
//! - `pace ssh-agent`: an ssh-agent holding only this device's key
//!   (`IdentityAgent`). Started on demand; it exits after half an hour
//!   unused.
//! - `pace ssh-proxy`: finds the host on the tailnet, starts the agent if
//!   needed, and carries the connection (`ProxyCommand`). It is what says
//!   "desk has SSH turned off" rather than "connection refused".
//! - `pace ssh-known-hosts`: vouches for a host key only when it is the
//!   key the roster gives that host (`KnownHostsCommand`), checked against
//!   the current roster at every connection.

use crate::Paths;
use anyhow::{Context, bail};
use pace_cli::ssh_setup::{
    self, ALIAS_SUFFIX, SshFiles, device_settings, pace_command, quoted, write_public_key,
};
use pace_ssh::{DEFAULT_PORT, agent, key::DeviceKey};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

/// How long an agent started on demand waits unused before it exits.
const AGENT_IDLE: Duration = Duration::from_secs(30 * 60);

#[derive(clap::Args)]
pub struct SshArgs {
    /// The computer's name in the fleet, as `pace status` lists it.
    #[arg(required_unless_present_any = ["setup", "forget"])]
    name: Option<String>,
    /// The computer's SSH port.
    #[arg(long, default_value_t = DEFAULT_PORT)]
    port: u16,
    /// Attach to the kept shell NAME there, starting it if there is
    /// none: a shell that keeps running when this connection ends, as the
    /// app's terminal tabs do. Run it again to come back to it.
    #[arg(long, value_name = "NAME", conflicts_with_all = ["command"])]
    keep: Option<String>,
    /// List the kept shells there: each one's name, the device that
    /// opened it and what it is running.
    #[arg(long, conflicts_with_all = ["command", "keep", "end"])]
    kept: bool,
    /// End the kept shell NAME there, and what runs in it.
    #[arg(long, value_name = "NAME", conflicts_with_all = ["command", "keep"])]
    end: Option<String>,
    /// Write an ssh_config for the fleet's computers, so plain `ssh desk`
    /// reaches them. Pace Remote keeps the default one up to date by
    /// itself; this is for `--data-dir` and other ssh_config files.
    #[arg(long, conflicts_with_all = ["name", "keep", "kept", "end"])]
    setup: bool,
    /// With --setup: the ssh_config file that gets an `Include` of the
    /// fleet's config. By default ~/.ssh/config.
    #[arg(long, value_name = "FILE", requires = "setup")]
    ssh_config: Option<PathBuf>,
    /// With --setup: print the config instead of writing anything.
    #[arg(long, requires = "setup")]
    print: bool,
    /// Take the fleet's lines out of your ~/.ssh/config (and, on Windows,
    /// ~/.gitconfig). The uninstaller runs this.
    #[arg(long, conflicts_with_all = ["name", "setup", "keep", "kept", "end"])]
    forget: bool,
    /// A command to run there instead of a shell.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    command: Vec<String>,
}

#[derive(clap::Args)]
pub struct AgentArgs {
    /// Exit after this many seconds without a request. By default it runs
    /// until stopped.
    #[arg(long, value_name = "SECONDS")]
    idle_exit: Option<u64>,
}

#[derive(clap::Args)]
pub struct ProxyArgs {
    name: String,
    #[arg(long, default_value_t = DEFAULT_PORT)]
    port: u16,
}

#[derive(clap::Args)]
pub struct KnownHostsArgs {
    /// The known_hosts name ssh looks up (`%H`).
    host: String,
    /// The key type the host offered (`%t`).
    key_type: String,
    /// The key the host offered, base64 (`%K`).
    key: String,
}

/// `pace ssh --setup`: writes the fleet's ssh_config now, as Pace Remote
/// does by itself for the default folders whenever the fleet's list changes
/// (`pace_cli::ssh_setup`). For a `--data-dir` machine, and for scripts.
fn config(paths: &Paths, data_dir: Option<&Path>, args: SshArgs) -> anyhow::Result<()> {
    if args.print {
        print!("{}", ssh_setup::render(paths, data_dir, args.port)?);
        return Ok(());
    }
    let target = include_target(&args.ssh_config)?;
    let automatic = args.ssh_config.is_none()
        && args.port == DEFAULT_PORT
        && ssh_setup::target(paths).is_some();
    let files = if automatic {
        // What Pace Remote keeps up to date by itself, Git's part on
        // Windows included.
        let files = SshFiles::new(paths);
        let line = quoted(&files.config());
        let included = || fs::read_to_string(&target).is_ok_and(|t| t.contains(&line));
        let had = included();
        ssh_setup::sync(paths)?;
        anyhow::ensure!(
            included(),
            "this device's key isn't one of the fleet's viewing devices, so it can't log in to \
             the fleet's computers; see `pace status`"
        );
        if had {
            println!(
                "{} already includes {}.",
                target.display(),
                files.config().display()
            );
        } else {
            println!(
                "Added {} to {}.",
                files.config().display(),
                target.display()
            );
        }
        files
    } else {
        let files = write_public_key(paths)?;
        fs::write(
            files.config(),
            ssh_setup::render(paths, data_dir, args.port)?,
        )?;
        say_included(&target, &files.config())?;
        files
    };
    let fleet = paths.fleet()?;
    let hosts = ssh_setup::host_names(&fleet);
    println!("Computers: {}", hosts.join(", "));
    println!("Config: {}", files.config().display());
    if let Some(first) = hosts.first() {
        println!();
        println!("Try:  ssh {first}");
        println!("      scp notes.txt {first}:");
    }
    println!();
    if automatic {
        println!(
            "Pace Remote keeps this up to date by itself as computers join and leave the fleet. \
             SSH is on by default on every computer; one turned off there says so."
        );
    } else {
        println!(
            "SSH is on by default on every computer; one turned off there says so. Run this \
             again after the fleet changes: Pace Remote keeps only the default folders' \
             settings up to date by itself."
        );
    }
    // Git for Windows runs its own ssh, which neither reads this config
    // nor reaches the key agent's pipe: Windows' own ssh does both.
    #[cfg(windows)]
    if !automatic {
        println!();
        println!(
            "Git: Git for Windows uses its own ssh, which can't use these computers. Point it at \
             Windows' own once: git config --global core.sshCommand \
             C:/Windows/System32/OpenSSH/ssh.exe"
        );
    }
    Ok(())
}

/// The ssh_config that gets the `Include`: the one given, or the person's
/// own unless the stand-in guard keeps this run off it.
fn include_target(given: &Option<PathBuf>) -> anyhow::Result<PathBuf> {
    match given {
        Some(file) => Ok(file.clone()),
        None => {
            pace_network::standin::own_files(
                "change your own ~/.ssh/config",
                "Pass --ssh-config with a file of the stand-in machine's, or --print.",
            )?;
            ssh_setup::user_config().context("pass --ssh-config")
        }
    }
}

/// Includes `config` from `target`, and says so.
fn say_included(target: &Path, config: &Path) -> anyhow::Result<()> {
    if ssh_setup::include_in(target, config)? {
        println!("Added {} to {}.", config.display(), target.display());
    } else {
        println!(
            "{} already includes {}.",
            target.display(),
            config.display()
        );
    }
    Ok(())
}

/// `pace ssh`: the system's ssh, with the fleet's settings.
pub fn ssh(paths: &Paths, data_dir: Option<&Path>, args: SshArgs) -> anyhow::Result<()> {
    if args.forget {
        let changed = ssh_setup::forget(paths)?;
        println!(
            "{}",
            if changed {
                "Took the fleet's lines out of your SSH and Git settings."
            } else {
                "Your SSH and Git settings hold nothing of the fleet."
            }
        );
        return Ok(());
    }
    paths.may_open_others()?;
    if args.setup {
        return config(paths, data_dir, args);
    }
    let fleet = paths.fleet()?;
    let asked = args.name.as_deref().unwrap_or_default();
    let member = fleet
        .roster
        .member(asked)
        .with_context(|| format!("no device called {asked} is in your fleet; see `pace status`"))?;
    anyhow::ensure!(
        member.host.is_some(),
        "{} is in your fleet as a viewing device, not a computer to open",
        member.name
    );
    let name = member.name.clone();
    write_public_key(paths)?;

    let mut cmd = std::process::Command::new("ssh");
    let settings = device_settings(paths, &pace_command(data_dir)?, &name, args.port)?;
    for (keyword, value) in settings {
        cmd.arg("-o").arg(format!("{keyword}={value}"));
    }
    if args.kept {
        cmd.arg("-s").arg(&name);
        cmd.arg(format!("{} list", pace_ssh::kept::SUBSYSTEM));
        let out = cmd
            .stderr(std::process::Stdio::inherit())
            .output()
            .context("can't run ssh. Install OpenSSH's client")?;
        if !out.status.success() {
            std::process::exit(out.status.code().unwrap_or(255));
        }
        let reply: pace_ssh::kept::ListReply = serde_json::from_slice(&out.stdout)
            .with_context(|| format!("{name} didn't answer with its kept shells"))?;
        print!("{}", kept_list(&name, &reply, now_secs()));
        return Ok(());
    }
    if let Some(keep) = args.keep.as_ref().or(args.end.as_ref()) {
        anyhow::ensure!(
            pace_ssh::kept::valid_name(keep),
            "{keep:?} isn't a kept shell's name: use 1 to 64 letters, digits, '.', '-' or '_'"
        );
    }
    if let Some(end) = &args.end {
        cmd.arg("-s").arg(&name);
        cmd.arg(format!("{} end {end}", pace_ssh::kept::SUBSYSTEM));
        let status = cmd
            .status()
            .context("can't run ssh. Install OpenSSH's client")?;
        if !status.success() {
            std::process::exit(status.code().unwrap_or(255));
        }
        println!("Ended the kept shell {end} on {name}, and what ran in it.");
        return Ok(());
    }
    if let Some(keep) = &args.keep {
        // A kept shell is the host's subsystem, in a terminal.
        cmd.arg("-t").arg("-s").arg(&name);
        cmd.arg(format!("{} open {keep}", pace_ssh::kept::SUBSYSTEM));
    } else {
        cmd.arg(&name);
        cmd.args(&args.command);
    }
    exec(cmd)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A computer's kept shells, one a line: its name, the device that
/// opened it, and what it is running.
fn kept_list(host: &str, reply: &pace_ssh::kept::ListReply, now: u64) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    if reply.shells.is_empty() {
        let _ = writeln!(out, "{host} keeps no shell now.");
    }
    for k in &reply.shells {
        let _ = write!(out, "{}", k.described());
        if k.attached > 0 {
            let _ = write!(
                out,
                " ({} attached)",
                match k.attached {
                    1 => "a device".to_owned(),
                    n => format!("{n} devices"),
                }
            );
        } else if let Some(ends) = k.ends {
            let _ = write!(
                out,
                " (no device attached; ends in {} h unless one attaches)",
                ends.saturating_sub(now).div_ceil(3600)
            );
        }
        let _ = writeln!(out);
    }
    if !reply.shells.is_empty() {
        let _ = writeln!(
            out,
            "Come back to one with `pace ssh {host} --keep NAME`; end one with `pace ssh {host} \
             --end NAME`. {}",
            if reply.outlive_host {
                format!(
                    "They carry on through an update or a restart of Pace Remote on {host}, and \
                     end when {host} restarts or its user signs out."
                )
            } else {
                format!(
                    "Pace Remote on {host} holds them itself, so they end when it restarts (an \
                     update, its service starting again)."
                )
            }
        );
    }
    out
}

/// Runs ssh in this process's place.
fn exec(mut cmd: std::process::Command) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = cmd.exec();
        bail!("can't run ssh: {e}. Install OpenSSH's client")
    }
    #[cfg(not(unix))]
    {
        let status = cmd
            .status()
            .context("can't run ssh. Install OpenSSH's client")?;
        std::process::exit(status.code().unwrap_or(255));
    }
}

/// `pace ssh-agent`: serves the agent in the foreground.
pub async fn agent(paths: &Paths, args: AgentArgs) -> anyhow::Result<()> {
    let path = agent::socket_path(paths.fleet.path());
    let viewer = paths.viewer()?;
    let key = DeviceKey::of(&viewer);
    eprintln!(
        "ssh-agent for this device's key ({}) at {}",
        viewer.fingerprint(),
        path.display()
    );
    let comment = format!("pace-remote device key ({})", viewer.fingerprint());
    // Leaving the fleet sets this key aside for a new one: an agent that
    // stayed would answer with a key no computer admits.
    let replaced = async {
        while pace_network::Identity::fingerprint_at(&paths.viewer_key)
            .is_none_or(|now| now == viewer.fingerprint())
        {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    tokio::select! {
        served = agent::serve(&path, key, comment, args.idle_exit.map(Duration::from_secs)) => {
            served.with_context(|| format!("the ssh-agent at {} stopped", path.display()))
        }
        () = replaced => Ok(()),
    }
}

/// Starts this device's ssh-agent in the background unless one is
/// running.
async fn ensure_agent(paths: &Paths, data_dir: Option<&Path>) -> anyhow::Result<()> {
    let path = agent::socket_path(paths.fleet.path());
    if agent::is_running(&path).await {
        return Ok(());
    }
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    if let Some(dir) = data_dir {
        cmd.arg("--data-dir").arg(std::path::absolute(dir)?);
    }
    cmd.args([
        "ssh-agent",
        "--idle-exit",
        &AGENT_IDLE.as_secs().to_string(),
    ]);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        // Its own process group, so Ctrl+C in this terminal leaves it be.
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    cmd.spawn().context("can't start the fleet's ssh-agent")?;
    for _ in 0..50 {
        if agent::is_running(&path).await {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    bail!(
        "the fleet's ssh-agent didn't start at {}. Run `pace ssh-agent` to see why",
        path.display()
    )
}

/// `pace ssh-proxy`: connects to the host's SSH port over the tailnet and
/// carries the connection between ssh and the host. Its error messages are
/// what the user sees when the host cannot be reached.
pub async fn proxy(paths: &Paths, data_dir: Option<&Path>, args: ProxyArgs) -> anyhow::Result<()> {
    let mut fleet = paths.fleet()?;
    paths.may_open_others()?;
    // Where this device was told the computer is (Set Address in the app).
    pace_cli::with_set_addresses(paths, &mut fleet);
    let resolver = pace_cli::fleet_resolver(paths);
    let stream = match pace_cli::reach::reach(&fleet, &args.name, args.port, &resolver).await {
        Ok((_, stream)) => stream,
        // Nothing on the default port: the computer may serve SSH on
        // another, which it says when asked.
        Err(pace_cli::reach::Unreachable::SshOff { .. })
            if args.port == DEFAULT_PORT
                && let Some(port) = served_port(paths, &fleet, &args.name, &resolver).await =>
        {
            pace_cli::reach::reach(&fleet, &args.name, port, &resolver)
                .await?
                .1
        }
        Err(e) => return Err(e.into()),
    };
    ensure_agent(paths, data_dir).await?;
    // Other commands may share this connection and outlive the one that
    // opened it: a session of its own keeps that one's Ctrl+C, and its
    // terminal closing, from ending theirs. ssh closing our stdin still
    // ends this.
    #[cfg(unix)]
    // SAFETY: setsid takes no arguments and touches no memory; where it
    // fails (already a group's leader) nothing changes.
    unsafe {
        libc::setsid();
    }
    stream.set_nodelay(true)?;
    let (mut from_host, mut to_host) = stream.into_split();
    let upstream = async {
        let mut stdin = tokio::io::stdin();
        let _ = tokio::io::copy(&mut stdin, &mut to_host).await;
        let _ = tokio::io::AsyncWriteExt::shutdown(&mut to_host).await;
    };
    let downstream = async {
        let mut stdout = tokio::io::stdout();
        let _ = tokio::io::copy(&mut from_host, &mut stdout).await;
        let _ = tokio::io::AsyncWriteExt::flush(&mut stdout).await;
    };
    // The host closing ends it; ssh closing our stdin ends it too, once
    // the host has finished.
    tokio::pin!(upstream);
    tokio::select! {
        _ = downstream => {}
        _ = &mut upstream => {}
    }
    // Reading stdin blocks a thread that cannot be canceled; leave now.
    std::process::exit(0)
}

/// The SSH port the computer `name` serves, as it says when this device
/// syncs with it: `None` when it has SSH off or does not answer.
async fn served_port(
    paths: &Paths,
    fleet: &pace_network::fleet::Fleet,
    name: &str,
    resolver: &pace_cli::Resolver,
) -> Option<u16> {
    let member = fleet.roster.member(name)?;
    let target = resolver(member.address.clone()?).await.ok()?;
    let synced = pace_cli::sync_one(
        paths.fleet.clone(),
        paths.viewer().ok()?,
        member.host?,
        target,
    )
    .await
    .ok()?;
    synced.services?.ssh
}

/// `pace ssh-known-hosts`: prints a known_hosts line for the offered key
/// only when the fleet's list gives that host that key.
pub fn known_hosts(paths: &Paths, args: KnownHostsArgs) -> anyhow::Result<()> {
    // `%H` is the alias, or `[alias]:port` for a port other than 22.
    let alias = args.host.trim_start_matches('[');
    let alias = alias.split(']').next().unwrap_or(alias);
    let Some(name) = alias.strip_suffix(ALIAS_SUFFIX) else {
        return Ok(()); // not one of ours: vouch for nothing
    };
    // Before the key exchange ssh asks with no key (`NONE`), only to learn
    // which key types to prefer; there is nothing to check yet.
    if args.key_type == "NONE" || args.key.is_empty() {
        return Ok(());
    }
    let fleet = paths.fleet()?;
    // A host that is a system service serves its shells with a key of
    // their own and a certificate its device key signed for it: ssh then
    // asks about the certificate, and is told which key may sign such
    // certificates for this host, which is the roster's key for it and no
    // other.
    if args.key_type == pace_ssh::key::CERT_TYPE {
        use base64::{Engine, engine::general_purpose::STANDARD as B64};
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let checked = B64
            .decode(args.key.trim())
            .map_err(|_| format!("{name} offered a certificate that can't be read"))
            .and_then(|cert| {
                pace_ssh::key::host_certificate_trusted(&fleet.roster, name, &cert, now)
                    .map(|()| cert)
            });
        match checked {
            Ok(cert) => {
                let signer = pace_ssh::key::certificate_signer(&cert).unwrap_or_default();
                println!(
                    "@cert-authority {} {} {}",
                    args.host,
                    pace_ssh::key::KEY_TYPE,
                    B64.encode(signer)
                );
            }
            Err(reason) => eprintln!("{reason}"),
        }
        return Ok(());
    }
    match pace_ssh::key::host_key_trusted(&fleet.roster, name, &args.key_type, &args.key) {
        Ok(()) => {
            println!("{} {} {}", args.host, args.key_type, args.key);
            // The same key as the one that may sign this host's shell
            // certificates, for an ssh that asks about a certificate by
            // its signer.
            println!(
                "@cert-authority {} {} {}",
                args.host, args.key_type, args.key
            );
        }
        Err(reason) => eprintln!("{reason}"),
    }
    Ok(())
}
