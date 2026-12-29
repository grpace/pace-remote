//! This device's SSH client, set up for the fleet's computers: plain
//! `ssh studio`, `scp`, `rsync` and `git` reach any computer of the fleet,
//! with this device's key and no trust-on-first-use prompt.
//!
//! The fleet's entries live in a file of their own, `ssh/config` in the
//! fleet's folder, with the host keys it checks against beside it
//! (`ssh/known_hosts`, though the roster vouches for every key through
//! `pace ssh-known-hosts`). The person's own `~/.ssh/config` gets one
//! line, an `Include` of that file at its top, added once and never
//! anything else; leaving the fleet takes the line out again.
//!
//! The file follows the roster: [`follow`] has this process rewrite it
//! each time it takes a roster, and [`sync`] brings it up to date at any
//! time (the app calls it as it reads the fleet). Both do this only for
//! the default folders ([`target`]): a `--data-dir` machine is set up by
//! `pace ssh --setup --ssh-config FILE`, by hand.
//!
//! The entries point ssh at three helpers of the `pace` program
//! (`pace ssh-proxy`, `pace ssh-known-hosts`, and the key's own
//! `pace ssh-agent`): see the `pace` command's `ssh` module.

use crate::Paths;
use anyhow::Context;
use pace_network::fleet::valid_name;
use pace_ssh::{DEFAULT_PORT, agent};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Host key aliases get this suffix, so the fleet's keys never mix with
/// entries for the same names in other known_hosts files.
pub const ALIAS_SUFFIX: &str = pace_ssh::key::HOST_ALIAS_SUFFIX;

/// The comment above the `Include` line in the person's ssh_config.
const MARK: &str = "# Pace Remote: your fleet's computers, kept up to date by Pace Remote";

/// The fleet-owned files ssh is pointed at.
pub struct SshFiles {
    /// The folder they are in.
    pub dir: PathBuf,
}

impl SshFiles {
    /// The files of the fleet at `paths`.
    pub fn new(paths: &Paths) -> Self {
        Self {
            dir: paths.fleet.path().join("ssh"),
        }
    }
    /// The ssh configuration the person's own includes.
    pub fn config(&self) -> PathBuf {
        self.dir.join("config")
    }
    /// This device's public key, in OpenSSH's format.
    pub fn public_key(&self) -> PathBuf {
        self.dir.join("device-key.pub")
    }
    /// The fleet's host keys, as ssh reads them.
    pub fn known_hosts(&self) -> PathBuf {
        self.dir.join("known_hosts")
    }
}

/// A path or program as ssh_config reads it: double-quoted, with forward
/// slashes (OpenSSH on Windows takes those too).
pub fn quoted(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    };
    format!("\"{text}\"")
}

/// The `pace` program and its `--data-dir`, as the start of a command in
/// an ssh_config. The `pace` beside the running program (the app, the
/// host and `pace` itself are installed together), or the AppImage and
/// "pace" when this runs from one: ssh reads this file long after the
/// mount this program runs from is gone.
pub fn pace_command(data_dir: Option<&Path>) -> anyhow::Result<String> {
    let exe = crate::Lasting::of("pace").context("can't find the pace program")?;
    let mut cmd = quoted(&exe.program);
    for arg in &exe.args {
        cmd.push(' ');
        cmd.push_str(&quoted(Path::new(arg)));
    }
    if let Some(dir) = data_dir {
        let dir = std::path::absolute(dir)?;
        cmd.push_str(&format!(" --data-dir {}", quoted(&dir)));
    }
    Ok(cmd)
}

/// The settings a fleet host gets for this device's own key, as
/// `(keyword, value)`. `port` is the SSH port to try first; without
/// `--port`, `pace ssh-proxy` asks a host that refuses the default port
/// which one it serves.
///
/// `name` goes into the settings as it is, a command line among them, so
/// it must be what a member can be named: letters, digits, `.`, `-` and
/// `_`, which need no quoting anywhere they land. The roster holds no
/// other name ([`pace_network::fleet::RootPublic::verify`]); this does
/// not rely on that.
pub fn device_settings(
    paths: &Paths,
    command: &str,
    name: &str,
    port: u16,
) -> anyhow::Result<Vec<(&'static str, String)>> {
    anyhow::ensure!(
        valid_name(name),
        "{name:?} can't name a computer, so no SSH settings are written for it"
    );
    let files = SshFiles::new(paths);
    // Only a computer that says it can: on an older one a command that takes
    // no input holds up every other on its connection.
    let shares = paths.fleet.ssh_shared();
    let host = paths
        .fleet()?
        .roster
        .member(name)
        .and_then(|m| m.host)
        .filter(|host| shares.contains(host));
    let port_arg = if port == DEFAULT_PORT {
        String::new()
    } else {
        " --port %p".to_owned()
    };
    let mut settings = vec![
        ("HostName", name.to_owned()),
        ("Port", port.to_string()),
        (
            "ProxyCommand",
            format!("{command} ssh-proxy {name}{port_arg}"),
        ),
        ("HostKeyAlias", format!("{name}{ALIAS_SUFFIX}")),
        (
            "KnownHostsCommand",
            format!("{command} ssh-known-hosts %H %t %K"),
        ),
        ("UserKnownHostsFile", quoted(&files.known_hosts())),
        ("StrictHostKeyChecking", "yes".into()),
        ("UpdateHostKeys", "no".into()),
        (
            "IdentityAgent",
            quoted(&agent::socket_path(paths.fleet.path())),
        ),
        ("IdentityFile", quoted(&files.public_key())),
        ("IdentitiesOnly", "yes".into()),
        ("PreferredAuthentications", "publickey".into()),
    ];
    if let Some(path) = host.and_then(|host| shared_path(paths.fleet.path(), &host)) {
        settings.extend([
            ("ControlMaster", "auto".to_owned()),
            // `%` starts a token of ssh's own.
            ("ControlPath", quoted(&path).replace('%', "%%")),
            ("ControlPersist", SHARED_IDLE.to_owned()),
            // A shared connection that died (another network, the computer
            // switched off) would hold up every command until TCP gave up.
            ("ServerAliveInterval", "15".to_owned()),
            ("ServerAliveCountMax", "3".to_owned()),
        ]);
    }
    Ok(settings)
}

/// How long a connection waits, unused, for the next command.
const SHARED_IDLE: &str = "5m";

/// Where ssh shares its connection to the computer with the key `host`, so
/// that the next command to it needs no new one: beside the key agent's
/// socket, in a folder only this account can open. Named by the computer's
/// key, so a computer added again under an old name is never reached over
/// the old one's connection.
///
/// `None` where ssh can't share one: OpenSSH on Windows has no such
/// sockets, and a path too long for a socket would make ssh refuse to
/// connect at all.
fn shared_path(fleet: &Path, host: &pace_network::Fingerprint) -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    // A socket's path has 104 bytes on a Mac (108 on Linux) with its
    // closing zero, and ssh makes it under a name 17 longer.
    const LONGEST: usize = 104 - 1 - 17;
    let agent = agent::socket_path(fleet);
    let fleet = agent.file_stem()?.to_str()?.rsplit('-').next()?;
    let host = hex::encode(&host.as_bytes()[..4]);
    // Short on a Mac, where the folder is this program's own and its path
    // takes most of what there is.
    let prefix = if cfg!(target_os = "macos") {
        ""
    } else {
        "pace-remote-ssh-"
    };
    let path = agent.with_file_name(format!("{prefix}{}{host}", fleet.get(..6)?));
    (path.as_os_str().len() <= LONGEST).then_some(path)
}

/// The names the fleet's ssh_config and gitconfig have a block for: every
/// computer in the roster. A name that could not name one gets none (see
/// [`device_settings`]).
pub fn host_names(fleet: &pace_network::fleet::Fleet) -> Vec<String> {
    fleet
        .roster
        .members
        .iter()
        .filter(|m| m.host.is_some() && valid_name(&m.name))
        .map(|m| m.name.clone())
        .collect()
}

/// The fleet's ssh_config: one block per computer in the roster.
pub fn render(paths: &Paths, data_dir: Option<&Path>, port: u16) -> anyhow::Result<String> {
    let fleet = paths.fleet()?;
    let command = pace_command(data_dir)?;
    let mut out = format!(
        "# The computers of fleet {}, from roster version {}.\n\
         # Pace Remote rewrites this file whenever the fleet changes: put your own settings \
         in your own ssh_config.\n",
        fleet.id(),
        fleet.roster.version
    );
    for name in host_names(&fleet) {
        out.push_str(&format!("\nHost {name}\n"));
        for (keyword, value) in device_settings(paths, &command, &name, port)? {
            out.push_str(&format!("    {keyword} {value}\n"));
        }
    }
    Ok(out)
}

/// Writes this device's public key (the public half only, so ssh knows
/// which of the agent's keys to offer), when it is not there already.
pub fn write_public_key(paths: &Paths) -> anyhow::Result<SshFiles> {
    let files = SshFiles::new(paths);
    fs::create_dir_all(&files.dir)
        .with_context(|| format!("can't create {}", files.dir.display()))?;
    // The public half is read from the key's note where the key is in a
    // store, which is then not opened: this runs with every command, and
    // must ask nothing of a keyring or a TPM. A device with no key yet
    // makes one.
    let (point, fingerprint) = match (
        pace_network::keystore::public_at(&paths.viewer_key),
        pace_network::Identity::fingerprint_at(&paths.viewer_key),
    ) {
        (Some(point), Some(fingerprint)) => (point, fingerprint),
        _ => {
            let viewer = paths.viewer()?;
            (*viewer.point(), viewer.fingerprint())
        }
    };
    let comment = format!("pace-remote device key ({fingerprint})");
    replace_if_changed(
        &files.public_key(),
        &(pace_ssh::key::openssh_public(&point, &comment) + "\n"),
    )?;
    Ok(files)
}

/// Writes `text` to `path`, a file of the fleet's own, unless it already
/// says that: beside it, then renamed over it, so ssh never reads half.
/// Whether it changed.
fn replace_if_changed(path: &Path, text: &str) -> anyhow::Result<bool> {
    if fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(false);
    }
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temp, text).with_context(|| format!("can't write {}", temp.display()))?;
    fs::rename(&temp, path).with_context(|| format!("can't write {}", path.display()))?;
    Ok(true)
}

/// The person's own ssh_config.
pub fn user_config() -> anyhow::Result<PathBuf> {
    Ok(dirs::home_dir()
        .context("can't find your home directory")?
        .join(".ssh")
        .join("config"))
}

/// The line that includes `config`.
fn include_line(config: &Path) -> String {
    format!("Include {}", quoted(config))
}

/// Adds `Include <config>` at the top of `target` (the person's
/// ssh_config), unless it is there. Leaves every other line as it was.
/// Whether it added the line.
pub fn include_in(target: &Path, config: &Path) -> anyhow::Result<bool> {
    let include = include_line(config);
    let existing = match fs::read_to_string(target) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("can't read {}", target.display())),
    };
    if existing.lines().any(|l| l.trim() == include) {
        return Ok(false);
    }
    // At the top: an Include after a Host line would apply only to that
    // host.
    let text = format!("{MARK}\n{include}\n\n{existing}");
    if let Some(dir) = target.parent() {
        create_private_dir(dir)?;
    }
    write_private(target, &text).with_context(|| format!("can't write {}", target.display()))?;
    Ok(true)
}

/// Takes out of `target` every `Include` of a file in `dir` (the fleet's
/// own ssh folder), with the comment this
/// added above each and the blank line below it. Leaves every other line
/// as it was. Whether it changed anything.
pub fn remove_includes(target: &Path, dir: &Path) -> anyhow::Result<bool> {
    let text = match fs::read_to_string(target) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e).with_context(|| format!("can't read {}", target.display())),
    };
    // `Include "<dir>/`: quoted() writes forward slashes on Windows too.
    let prefix = format!("Include {}/", quoted(dir).trim_end_matches('"'));
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let ours = |l: &str| l.trim().starts_with(&prefix);
    let mut kept: Vec<&str> = Vec::with_capacity(lines.len());
    let mut changed = false;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        let marks = trimmed == MARK || trimmed == "# Pace Remote (pace ssh-config)";
        if marks && lines.get(i + 1).is_some_and(|next| ours(next)) {
            i += 1;
            continue;
        }
        if ours(line) {
            changed = true;
            i += 1;
            if lines.get(i).is_some_and(|next| next.trim().is_empty()) {
                i += 1;
            }
            continue;
        }
        kept.push(line);
        i += 1;
    }
    if changed {
        write_private(target, &kept.concat())
            .with_context(|| format!("can't write {}", target.display()))?;
    }
    Ok(changed)
}

/// The ssh_config this device's fleet entries are included from without
/// being asked: the person's own, for the default folders, unless they
/// are a trial's (`pace_network::standin::own_files`: the guard, or a
/// folder marked as a stand-in's under the account's own home). `None` for a machine
/// given `--data-dir`, which `pace ssh --setup` sets up by hand.
pub fn target(paths: &Paths) -> Option<PathBuf> {
    if paths.data_dir.is_some() || paths.root_store.is_some() {
        return None;
    }
    pace_network::standin::own_files("", "").ok()?;
    user_config().ok()
}

/// What [`sync`] left in place.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Setup {
    /// The computers plain `ssh <name>` reaches from this device, as the
    /// roster names them. Empty when nothing is set up.
    pub hosts: Vec<String>,
}

/// Brings this device's SSH client settings up to date with its roster:
/// the fleet's ssh_config and this device's public key written, and
/// included from the person's ssh_config; or, outside a fleet (or on a
/// device whose key is not one of the fleet's viewing devices), the
/// `Include` taken out again. Only for the default folders ([`target`]);
/// otherwise it does nothing and says nothing is set up.
pub fn sync(paths: &Paths) -> anyhow::Result<Setup> {
    let Some(target) = target(paths) else {
        return Ok(Setup::default());
    };
    let files = SshFiles::new(paths);
    let fleet = paths.fleet.load()?;
    // Only a device that can log in: one whose viewing key the roster
    // admits. Never make a key for it here.
    // (Read from the key's public half: its store is not opened.)
    let admitted = fleet.as_ref().is_some_and(|f| {
        pace_network::Identity::fingerprint_at(&paths.viewer_key)
            .is_some_and(|own| f.roster.admits_viewer(&own))
    });
    let Some(fleet) = fleet.filter(|_| admitted) else {
        remove_includes(&target, &files.dir)?;
        let _ = fs::remove_file(files.config());
        if cfg!(windows) {
            git_remove(&files)?;
        }
        return Ok(Setup::default());
    };
    write_public_key(paths)?;
    replace_if_changed(&files.config(), &render(paths, None, DEFAULT_PORT)?)?;
    include_in(&target, &files.config())?;
    let hosts = host_names(&fleet);
    if cfg!(windows) {
        git_sync(&files, &hosts)?;
    }
    Ok(Setup { hosts })
}

/// Windows' own OpenSSH client, which reaches the fleet's ssh-agent
/// through its named pipe.
fn windows_ssh() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    quoted(
        &Path::new(&root)
            .join("System32")
            .join("OpenSSH")
            .join("ssh.exe"),
    )
}

/// The fleet's gitconfig: Git for Windows runs an ssh of its own, which
/// cannot reach the fleet's ssh-agent on its named pipe, so a remote on
/// one of the fleet's computers gets Windows' own instead. Only those
/// remotes: `hasconfig:remote.*.url` applies when cloning too.
fn render_git(files: &SshFiles, hosts: &[String]) -> String {
    let command = quoted(&files.dir.join("git-ssh.gitconfig"));
    let mut out = String::from(
        "# Git remotes on the fleet's computers use Windows' own ssh, which reaches the \
         fleet's key.\n# Pace Remote rewrites this file whenever the fleet changes.\n",
    );
    for name in hosts {
        // Git matches these with `/` as a path separator: `*` stops at
        // one, `/**` goes on past it.
        let patterns = [
            format!("{name}:*"),
            format!("{name}:*/**"),
            format!("*@{name}:*"),
            format!("*@{name}:*/**"),
            format!("ssh://{name}/**"),
            format!("ssh://*@{name}/**"),
        ];
        for pattern in patterns {
            out.push_str(&format!(
                "[includeIf \"hasconfig:remote.*.url:{pattern}\"]\n\tpath = {command}\n"
            ));
        }
    }
    out
}

/// The person's own gitconfig.
fn user_gitconfig() -> anyhow::Result<PathBuf> {
    Ok(dirs::home_dir()
        .context("can't find your home directory")?
        .join(".gitconfig"))
}

/// Writes the fleet's gitconfig and includes it from the person's, once
/// Git is there to read it (Windows only).
fn git_sync(files: &SshFiles, hosts: &[String]) -> anyhow::Result<()> {
    let target = user_gitconfig()?;
    if !target.exists() && !on_path("git.exe") {
        return Ok(());
    }
    replace_if_changed(
        &files.dir.join("git-ssh.gitconfig"),
        &format!("[core]\n\tsshCommand = {}\n", windows_ssh()),
    )?;
    replace_if_changed(&files.dir.join("gitconfig"), &render_git(files, hosts))?;
    let line = format!("\tpath = {}", quoted(&files.dir.join("gitconfig")));
    let existing = fs::read_to_string(&target).unwrap_or_default();
    if existing.lines().any(|l| l.trim_end() == line) {
        return Ok(());
    }
    // At the end: Git takes the last value it reads, and these apply only
    // to the fleet's remotes.
    let sep = if existing.is_empty() || existing.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    write_private(
        &target,
        &format!("{existing}{sep}{MARK}\n[include]\n{line}\n"),
    )
    .with_context(|| format!("can't write {}", target.display()))
}

/// Takes the fleet's `[include]` out of the person's gitconfig. Whether
/// it was there.
fn git_remove(files: &SshFiles) -> anyhow::Result<bool> {
    let target = user_gitconfig()?;
    let Ok(text) = fs::read_to_string(&target) else {
        return Ok(false);
    };
    let line = format!("\tpath = {}", quoted(&files.dir.join("gitconfig")));
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let Some(at) = lines.iter().position(|l| l.trim_end() == line) else {
        return Ok(false);
    };
    let mut start = at;
    if start > 0 && lines[start - 1].trim() == "[include]" {
        start -= 1;
        if start > 0 && lines[start - 1].trim() == MARK {
            start -= 1;
        }
    }
    let kept: String = lines[..start].concat() + &lines[at + 1..].concat();
    write_private(&target, &kept).with_context(|| format!("can't write {}", target.display()))?;
    Ok(true)
}

/// Whether `program` is in a folder of `PATH`.
fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// Has this process keep this device's SSH client settings current: each
/// time it takes a roster for `paths`'s fleet, [`sync`] runs. For the
/// programs a person runs (`pace`, the app, a host running as them),
/// never for a system service.
pub fn follow(paths: &Paths) {
    if target(paths).is_none() {
        return;
    }
    let paths = paths.clone();
    pace_network::fleet::on_roster_written(move |dir| {
        if dir.path() != paths.fleet.path() {
            return;
        }
        if let Err(e) = sync(&paths) {
            tracing::warn!("could not update this device's SSH settings for the fleet: {e:#}");
        }
    });
}

/// Takes the fleet's entries out of the person's ssh_config, for leaving
/// the fleet: what [`sync`] does outside one. Only for the default
/// folders.
pub fn remove(paths: &Paths) -> anyhow::Result<()> {
    if let Some(target) = target(paths) {
        let files = SshFiles::new(paths);
        remove_includes(&target, &files.dir)?;
        if cfg!(windows) {
            git_remove(&files)?;
        }
    }
    Ok(())
}

/// Takes the fleet's lines out of this account's ssh_config and gitconfig
/// for good, for the uninstaller: the ones naming the fleet's folder here,
/// or the one a Windows service keeps, moved or not. Only for the default
/// folders. Whether it changed anything.
pub fn forget(paths: &Paths) -> anyhow::Result<bool> {
    let Some(target) = target(paths) else {
        return Ok(false);
    };
    let mut dirs = vec![SshFiles::new(paths).dir];
    dirs.push(
        pace_network::standin::data_root()?
            .join("fleet")
            .join("ssh"),
    );
    if let Some(machine) = pace_network::machine::dir() {
        dirs.push(machine.join("fleet").join("ssh"));
    }
    #[cfg(windows)]
    if let Some(data) = std::env::var_os("ProgramData") {
        dirs.push(
            PathBuf::from(data)
                .join("Pace Remote")
                .join("fleet")
                .join("ssh"),
        );
    }
    dirs.dedup();
    let mut changed = false;
    for dir in dirs {
        changed |= remove_includes(&target, &dir)?;
        if cfg!(windows) {
            changed |= git_remove(&SshFiles { dir })?;
        }
    }
    Ok(changed)
}

/// Makes `dir` and its parents, for its owner alone.
#[cfg(unix)]
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// Makes `dir` and its parents.
#[cfg(not(unix))]
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)
}

/// Replaces what `path` holds, keeping a new file readable by its owner
/// only on Unix. Written in place, so a symbolic link (an ssh_config kept
/// with a person's dotfiles) stays one, and an existing file keeps its
/// permissions.
pub fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(text.as_bytes())
    }
    #[cfg(not(unix))]
    fs::write(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A person's own ssh_config comes back exactly as it was after the
    /// fleet's line is added (once, however often) and taken out again:
    /// their file is never Pace Remote's to change otherwise.
    #[test]
    fn a_persons_own_lines_survive_include_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("config");
        let own = "Host github.com\n    User git\n\nInclude ~/.ssh/work\n";
        fs::write(&target, own).unwrap();
        let fleet = dir.path().join("fleet").join("ssh");
        assert!(include_in(&target, &fleet.join("config")).unwrap());
        assert!(!include_in(&target, &fleet.join("config")).unwrap());
        let text = fs::read_to_string(&target).unwrap();
        assert!(text.starts_with(MARK));
        assert!(text.ends_with(own));
        assert_eq!(text.matches("Include").count(), 2);
        assert!(remove_includes(&target, &fleet).unwrap());
        assert_eq!(fs::read_to_string(&target).unwrap(), own);
        assert!(!remove_includes(&target, &fleet).unwrap());
    }
}
