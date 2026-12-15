//! `pace update`: check this machine's channel, download, verify,
//! install, restart the service, and confirm the new version came up, or
//! put the previous one back. Each machine updates itself.
//!
//! A **system service** runs a copy of its own that only an administrator
//! can change (`crate::service::SystemCopy`). A person's update replaces
//! the copy they run, then asks once for an administrator and has *the
//! service's own program* update itself: it downloads and checks the
//! release with the keys compiled into it, so nothing from a folder the
//! person can write is ever run or copied as an administrator. If that
//! cannot happen, the person's copy stays updated and the update says what
//! is still behind.
//!
//! Every trust decision is `pace_update`'s, with the keys compiled into
//! this program.

use crate::service::SystemCopy;
use anyhow::{Context, bail};
use pace_update::{
    Channel, Decision, Freshness, TRUSTED_KEYS, VERSION, decide, fetch,
    install::Install,
    state::{Auto, AutoMode, Outcome, Record, Settings, now},
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Debug, clap::Args)]
pub struct UpdateArgs {
    /// Only say what would happen.
    #[arg(long, conflicts_with = "rollback")]
    check: bool,
    /// With --check: print it as JSON, for the desktop app and scripts.
    #[arg(long, requires = "check")]
    json: bool,
    /// Go back to the version the last update replaced.
    #[arg(long)]
    rollback: bool,
    /// Read the channel's manifest here instead, for trying updates
    /// against a local server. A test-keys build only. Remembered;
    /// `default` forgets it. Every check still applies.
    #[arg(long, hide = true)]
    manifest_url: Option<String>,
    /// Whether this computer updates by itself: `off`, `notify` (checks,
    /// and says when there is a newer version) or `on` (checks and
    /// installs). Kept per computer.
    #[arg(long, value_name = "MODE", value_parser = ["off", "notify", "on"], conflicts_with_all = ["rollback", "check"])]
    auto: Option<String>,
    /// With `--auto on`: the hours it may install in, this computer's
    /// time, such as `02:00-05:00`. `any` for any time.
    #[arg(long, value_name = "FROM-TO", requires = "auto")]
    window: Option<String>,
    /// As the computer's own check runs it: an update that would have to
    /// ask for an administrator is left, and said, instead of asking
    /// nobody.
    #[arg(long, hide = true)]
    unattended: bool,
}

/// `02:00-05:00` as minutes after midnight.
fn parse_window(text: &str) -> anyhow::Result<Option<(u16, u16)>> {
    if text == "any" {
        return Ok(None);
    }
    let minute = |t: &str| -> Option<u16> {
        let (h, m) = t.trim().split_once(':')?;
        let (h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
        (h < 24 && m < 60).then_some(h * 60 + m)
    };
    let parsed = text
        .split_once('-')
        .and_then(|(from, to)| Some((minute(from)?, minute(to)?)));
    match parsed {
        Some((from, to)) if from != to => Ok(Some((from, to))),
        _ => bail!("{text:?} isn't a window: write it as 02:00-05:00, or `any`"),
    }
}

/// Whether replacing this program costs it its macOS permissions: true
/// on a Mac whose build is signed ad hoc, which macOS knows only by its
/// exact contents (docs/macos.md, "A New Build Loses the Permissions").
fn loses_permissions() -> bool {
    #[cfg(target_os = "macos")]
    return crate::macos::grants_survive_replacement() != Some(true);
    #[cfg(not(target_os = "macos"))]
    false
}

/// How long the new version has to come up.
const CONFIRM_WITHIN: Duration = Duration::from_secs(60);
/// How long its host must stay up to count as up.
const STAY_UP: u64 = 10;
/// An update recorded as in progress for longer than this has died.
const STALE: u64 = 15 * 60;
/// How long a new version is on trial after it came up: long enough for
/// what a first minute does not reach, such as reconnecting to the tailnet
/// and the first viewer. A host that dies in it brings the previous
/// version back.
const TRIAL: u64 = 10 * 60;
/// How often a computer that updates by itself reads the manifest.
const CHECK_EVERY: u64 = 6 * 3600;
/// How often it looks at whether it is time to do anything.
const TICK: Duration = Duration::from_secs(10 * 60);

pub fn command(args: UpdateArgs, data_dir: &Path) -> anyhow::Result<()> {
    // What this writes down (the last update) is the host's own, kept
    // where only it writes.
    let data_dir = pace_network::machine::service_dir(data_dir);
    let mut install = Install::of_running_program()?;
    let system = crate::service::system_copy(&data_dir);
    let is_system_copy = system.as_ref().is_some_and(|c| c.is_at(&install.dir));
    // A Mac's system service runs from a plain folder that a disk image
    // updates, and root keeps its record in the service's own folder.
    install.takes_disk_image = is_system_copy && cfg!(target_os = "macos");
    #[cfg(target_os = "macos")]
    let data_dir = if is_system_copy && crate::service::is_administrator() {
        crate::system::Places::system().state().join("host")
    } else {
        data_dir
    };
    let data_dir = &data_dir;
    let mut settings = Settings::load(data_dir);
    // The host's own folder: a service's may be changed by administrators
    // only, which is worth saying in place of "access denied".
    let save = |settings: &Settings| {
        settings.save(data_dir).map_err(|e| {
            if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied {
                anyhow::anyhow!(
                    "can't save the update settings in {}: only an administrator may change them, \
                     since the host is installed as a service. Run this again from a command \
                     prompt opened with Run as administrator",
                    data_dir.display()
                )
            } else {
                anyhow::Error::new(e).context("can't save the update settings")
            }
        })
    };
    if let Some(url) = &args.manifest_url {
        if url != "default" {
            given_url(url)?;
        }
        settings.manifest_url = (url != "default").then(|| url.clone());
        save(&settings)?;
    }
    if let Some(mode) = &args.auto {
        let mode = match mode.as_str() {
            "off" => AutoMode::Off,
            "notify" => AutoMode::Notify,
            _ => AutoMode::Install,
        };
        let window = match &args.window {
            Some(text) => parse_window(text)?,
            None => settings.auto.window,
        };
        if mode == AutoMode::Install
            && let Some(why) = pace_update::managed()
        {
            bail!("{why}. `pace update --auto notify` still says when there is a newer version.");
        }
        settings.auto = Auto { mode, window };
        if mode == AutoMode::Off {
            settings.available = None;
        }
        save(&settings)?;
        println!("Updates on this computer: {}.", settings.auto.describe());
        if mode == AutoMode::Install && loses_permissions() {
            println!(
                "This Mac's build has no lasting signature, so a new version would lose its \
                 Screen Recording and Accessibility permissions: it will say when there is a \
                 new version, and leave installing it to you."
            );
        }
        return Ok(());
    }
    // The service's copy, run by someone who may not change it: the same
    // command again, as an administrator.
    let needs_administrator = !crate::service::is_administrator()
        && system.as_ref().is_some_and(|c| !c.packaged)
        && is_system_copy;
    if args.rollback {
        if let Some(why) = pace_update::managed() {
            bail!("{why}.");
        }
        if needs_administrator && let Some(copy) = &system {
            return as_administrator(copy, data_dir, &["update", "--rollback"]).map_err(|why| {
                anyhow::anyhow!(
                    "Nothing was changed: {why}. To do it: {}",
                    copy.command("update --rollback")
                )
            });
        }
        let separate = system.as_ref().filter(|_| !is_system_copy);
        return rollback(&install, data_dir, separate);
    }
    let channel = settings.channel();
    let url = manifest_url(&settings);
    // Nobody is there to answer the administrator's prompt.
    if args.unattended
        && (needs_administrator
            || system
                .as_ref()
                .is_some_and(|c| !is_system_copy && !c.packaged))
    {
        bail!(
            "updating here needs an administrator's approval, and this computer's own check \
             has nobody to ask: run `pace update`"
        );
    }
    if args.check && args.json {
        check_json(&install, data_dir, &settings, &url, system.as_ref());
        return Ok(());
    }
    if args.check {
        check(&install, data_dir, &settings, &url, system.as_ref());
        return Ok(());
    }
    // A package manager's copy is the package manager's to replace.
    if let Some(why) = pace_update::managed() {
        bail!("{why}. `pace update --check` still says whether a newer version exists.");
    }
    if needs_administrator && let Some(copy) = &system {
        let mut forwarded = vec!["update"];
        if let Some(url) = test_url(&settings) {
            forwarded.extend(["--manifest-url", url]);
        }
        as_administrator(copy, data_dir, &forwarded).map_err(|why| {
            anyhow::anyhow!(
                "Nothing was changed: {why}. To do it: {}",
                copy.command("update")
            )
        })?;
        println!("Updated: the system service runs the new version.");
        return Ok(());
    }
    let separate = system.as_ref().filter(|_| !is_system_copy);
    update(
        &install,
        data_dir,
        channel,
        &url,
        test_url(&settings),
        separate,
    )
}

/// Runs the system service's own program with `args` as an administrator
/// (one prompt), and says why when it did not finish.
fn as_administrator(copy: &SystemCopy, data_dir: &Path, args: &[&str]) -> Result<(), String> {
    let out = pace_update::elevate::command(&copy.program, args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("the system's administrator prompt couldn't start: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let last = said.lines().rev().find(|l| !l.trim().is_empty());
    if out.status.code() == Some(pace_update::elevate::DECLINED)
        || last.is_some_and(|l| l.contains("(-128)"))
    {
        return Err("an administrator's approval wasn't given".to_owned());
    }
    // Windows does not hand back what an elevated program printed: it
    // wrote down how it went.
    let written = cfg!(windows)
        .then(|| Settings::load(data_dir).last.map(|last| last.describe()))
        .flatten();
    Err(written
        .or_else(|| last.map(|l| l.trim().trim_start_matches("Error: ").to_owned()))
        .unwrap_or_else(|| format!("the administrator's step ended with {}", out.status)))
}

/// After this copy is on `to` (or already was): brings the system
/// service's own copy along. Never undoes this copy: what could not be
/// reached is said, and left for an administrator.
fn update_system_copy(
    data_dir: &Path,
    copy: &SystemCopy,
    manifest: Option<&str>,
    to: &str,
) -> anyhow::Result<()> {
    let behind = copy.version.as_deref().unwrap_or("an older version");
    // Only an update of this copy has something to write down.
    let note = |outcome| {
        if to != VERSION {
            record(data_dir, VERSION, to, outcome);
        }
    };
    if copy.packaged {
        let why = "it runs the installed package, which the package manager updates";
        note(Outcome::ServiceBehind {
            why: why.to_owned(),
        });
        println!(
            "This copy runs {to}. The system service still runs {behind}: {why}. Install the \
             newer .rpm or .deb to update it."
        );
        return Ok(());
    }
    println!(
        "The system service runs its own copy in {}: asking for an administrator to update it.",
        copy.program.parent().unwrap_or(&copy.program).display()
    );
    let mut args = vec!["update"];
    if let Some(url) = manifest {
        args.extend(["--manifest-url", url]);
    }
    let reached = as_administrator(copy, data_dir, &args).and_then(|()| {
        match crate::service::system_copy(data_dir).and_then(|now| now.version) {
            Some(now) if now != to => Err(format!("it reports version {now} after updating")),
            _ => Ok(()),
        }
    });
    match reached {
        Ok(()) => {
            note(Outcome::Updated);
            println!("Updated to {to}: this copy and the system service both run it.");
        }
        Err(why) => {
            note(Outcome::ServiceBehind { why: why.clone() });
            println!(
                "This copy runs {to}. The system service still runs {behind}, because {why}. \
                 To update it: {}.",
                copy.command("update")
            );
        }
    }
    Ok(())
}

fn manifest_url(settings: &Settings) -> String {
    test_url(settings)
        .map(str::to_owned)
        .unwrap_or_else(|| fetch::manifest_url(settings.channel()).to_owned())
}

/// Whether `--manifest-url` may name `url`: only in a test-keys build,
/// which is for trying updates against a server of one's own, and only
/// over https or to this machine. A release reads its channel's own
/// manifest and nothing else.
fn given_url(url: &str) -> anyhow::Result<()> {
    if !pace_update::TEST_KEYS {
        bail!(
            "--manifest-url is for trying updates in a test-keys build: this build reads only \
             its channel's own manifest"
        );
    }
    if !pace_update::allowed_url(url) {
        bail!("{url} is not an address a manifest may come from: https, or http to this machine");
    }
    Ok(())
}

/// The manifest address `--manifest-url` saved, when this build may use
/// it: one saved otherwise (by another build, or written by hand) is
/// passed over.
fn test_url(settings: &Settings) -> Option<&str> {
    settings
        .manifest_url
        .as_deref()
        .filter(|url| given_url(url).is_ok())
}

/// Reads the channel's manifest and decides what it means here, and
/// remembers how new it was, so an older one is refused from now on.
fn plan(data_dir: &Path, channel: Channel, url: &str) -> anyhow::Result<Decision> {
    if channel == Channel::Stable && !TRUSTED_KEYS.iter().any(|k| k.stable) {
        bail!(
            "there are no stable releases yet: the stable signing key doesn't exist, so no build \
             can accept one. A nightly build follows nightly builds"
        );
    }
    let bytes = fetch::get(url, fetch::MANIFEST_LIMIT)?;
    let text = String::from_utf8(bytes).context("the manifest isn't text")?;
    let mut settings = Settings::load(data_dir);
    let decision = decide(
        &text,
        TRUSTED_KEYS,
        channel,
        VERSION,
        &pace_update::platform(),
        Freshness {
            now: now(),
            newest_seen: settings.newest_manifest,
        },
    )
    .map_err(|e| anyhow::anyhow!("refused the manifest at {url}: {e}"))?;
    let published = match &decision {
        Decision::Current { published } => *published,
        Decision::Install { manifest, .. } => manifest.published,
    };
    if published > settings.newest_manifest {
        settings.newest_manifest = published;
        // A folder this account may not write (a service's) only loses
        // the memory of this one.
        if let Err(e) = settings.save(data_dir) {
            tracing::debug!("cannot note how new the manifest was: {e}");
        }
    }
    Ok(decision)
}

fn record(data_dir: &Path, from: &str, to: &str, outcome: Outcome) {
    let record = Record {
        from: from.to_owned(),
        to: to.to_owned(),
        at: now(),
        outcome,
    };
    match Settings::record(data_dir, record) {
        // A Windows service's folder is the administrator's: its own
        // update writes there, and a person's copy has nothing to add.
        Err(e)
            if e.kind() == std::io::ErrorKind::PermissionDenied
                && pace_network::machine::dir().is_some_and(|dir| data_dir.starts_with(dir)) => {}
        Err(e) => tracing::warn!("cannot write down how the update went: {e}"),
        Ok(()) => {}
    }
}

fn check(
    install: &Install,
    data_dir: &Path,
    settings: &Settings,
    url: &str,
    system: Option<&SystemCopy>,
) {
    let channel = settings.channel();
    println!(
        "This device: {VERSION}, {channel} channel, {} {}",
        if install.appimage.is_some() {
            "the AppImage"
        } else if install.bundle.is_some() {
            "the app"
        } else {
            "installed in"
        },
        install.place().display()
    );
    println!("Manifest: {url}");
    let separate = system.filter(|c| !c.is_at(&install.dir));
    if let Some(copy) = system {
        println!(
            "System service: runs {} from {}{}",
            copy.version.as_deref().unwrap_or("an unknown version"),
            copy.program.parent().unwrap_or(&copy.program).display(),
            match (separate.is_some(), copy.packaged) {
                (true, true) => ", which the package manager updates",
                (true, false) => ", its own copy, which an update asks an administrator to change",
                (false, _) => "",
            }
        );
    }
    let service = crate::service::installed() || system.is_some();
    match plan(data_dir, channel, url) {
        Ok(Decision::Current { .. }) => {
            println!("Up to date: {VERSION} is the newest {channel} build.");
        }
        Ok(Decision::Install { manifest, .. }) if pace_update::managed().is_some() => {
            println!(
                "Available: {} (commit {}).",
                manifest.version, manifest.commit
            );
        }
        Ok(Decision::Install { manifest, artifact }) => {
            println!(
                "Available: {} (commit {}). `pace update` would download it ({:.1} MB), \
                 check its signature and hash, {}, and {}.",
                manifest.version,
                manifest.commit,
                artifact.size as f64 / 1e6,
                if install.appimage.is_some() {
                    "put it in this file's place"
                } else if install.bundle.is_some() {
                    "put the app in its disk image in this one's place"
                } else {
                    "install it here"
                },
                if separate.is_some_and(|c| c.packaged) {
                    "leave the system service on the package's version"
                } else if separate.is_some() {
                    "ask once for an administrator, to update the system service's own copy too"
                } else if service {
                    "restart the service, putting this version back if the new one doesn't come \
                     up within a minute"
                } else {
                    "leave the host to be restarted by hand: it is not installed as a service"
                }
            );
        }
        Err(e) => println!("Cannot update: {e:#}"),
    }
    if let Some(why) = pace_update::managed() {
        println!("Updates: {why}.");
        return;
    }
    match install.previous_version() {
        Some(v) => println!("Previous version kept: {v} (pace update --rollback)"),
        None => println!("Previous version kept: none"),
    }
    let settings = Settings::load(data_dir);
    match &settings.last {
        Some(last) => println!("Last update: {}", last.describe()),
        None => println!("Last update: none recorded"),
    }
    println!("By itself: {}.", settings.auto.describe());
    if let Some(version) = &settings.available {
        println!("It last found {version} available.");
    }
}

/// What `check` says, as JSON: the running version and channel, whether a
/// newer one is available (or why that could not be known), the version
/// kept for a rollback, and the last update.
fn check_json(
    install: &Install,
    data_dir: &Path,
    settings: &Settings,
    url: &str,
    system: Option<&SystemCopy>,
) {
    let channel = settings.channel();
    let (available, error) = match plan(data_dir, channel, url) {
        Ok(Decision::Current { .. }) => (None, None),
        Ok(Decision::Install { manifest, .. }) => (Some(manifest.version), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    let last = Settings::load(data_dir).last.map(|last| {
        serde_json::json!({
            "from": last.from,
            "to": last.to,
            "at": last.at,
            "outcome": last.outcome,
            "describe": last.describe(),
        })
    });
    let report = serde_json::json!({
        "version": VERSION,
        "channel": channel.to_string(),
        "stable_exists": TRUSTED_KEYS.iter().any(|k| k.stable),
        "test_keys": pace_update::TEST_KEYS,
        "dir": install.dir,
        "appimage": install.appimage.as_ref().map(|_| install.place()),
        "bundle": install.bundle.as_ref().map(|_| install.place()),
        "loses_permissions": loses_permissions(),
        "managed": pace_update::managed(),
        "service": crate::service::installed() || system.is_some(),
        "system_service": system.map(|copy| {
            let separate = !copy.is_at(&install.dir);
            serde_json::json!({
                "place": copy.program.parent().unwrap_or(&copy.program),
                "version": copy.version,
                "packaged": copy.packaged,
                "separate": separate,
                "behind": separate && copy.version.as_deref().is_some_and(|v| v != VERSION),
            })
        }),
        "available": available,
        "error": error,
        "previous": install.previous_version(),
        "last": last,
        "auto": settings.auto,
        "auto_says": settings.auto.describe(),
    });
    println!("{report:#}");
}

fn update(
    install: &Install,
    data_dir: &Path,
    channel: Channel,
    url: &str,
    manifest_setting: Option<&str>,
    separate: Option<&SystemCopy>,
) -> anyhow::Result<()> {
    let (manifest, artifact) = match plan(data_dir, channel, url) {
        Ok(Decision::Current { .. }) => {
            println!("Already current: {VERSION} is the newest {channel} build.");
            // An earlier update may have left the service's copy behind.
            if let Some(copy) = separate
                && copy.version.as_deref().is_some_and(|v| v != VERSION)
            {
                return update_system_copy(data_dir, copy, manifest_setting, VERSION);
            }
            return Ok(());
        }
        Ok(Decision::Install { manifest, artifact }) => (manifest, artifact),
        Err(e) => {
            return Err(e.context("Nothing was installed"));
        }
    };
    let lock = install.lock()?;
    let to = manifest.version;
    record(data_dir, VERSION, &to, Outcome::InProgress);
    println!("Updating from {VERSION} to {to} ({channel}).");
    if loses_permissions() {
        println!(
            "Warning: this host is not signed with a lasting identity, so macOS treats the \
             new version as a different program. Its Screen Recording and Accessibility \
             permissions will have to be granted again, in System Settings at this Mac \
             (Privacy & Security), before it can show or control the screen. Until then \
             viewers can connect but see nothing."
        );
    }
    let installed = (|| -> anyhow::Result<()> {
        let bytes = fetch::get(&artifact.url, artifact.size.min(fetch::ARCHIVE_LIMIT))?;
        artifact.check(&bytes)?;
        let staged = install.stage(&bytes, &lock)?;
        install.swap(staged, VERSION, &lock)?;
        Ok(())
    })();
    if let Err(e) = installed {
        record(
            data_dir,
            VERSION,
            &to,
            Outcome::Failed {
                why: format!("{e:#}"),
            },
        );
        bail!("The update to {to} failed and nothing changed: {e:#}");
    }
    println!(
        "Installed {to} {} {}; kept {VERSION} as the previous version.",
        if install.appimage.is_some() || install.bundle.is_some() {
            "as"
        } else {
            "in"
        },
        install.place().display()
    );
    note_installed_version(&to);
    // The service runs from elsewhere: this copy is done whatever happens
    // to that one, and is not rolled back for it.
    let result = match (separate, crate::service::task_copy_elsewhere(&install.dir)) {
        (Some(copy), _) => update_system_copy(data_dir, copy, manifest_setting, &to),
        (None, Some(program)) => update_task_copy(&program, data_dir, manifest_setting, &to),
        (None, None) => restart_and_confirm(install, data_dir, &to),
    };
    drop(lock);
    result
}

/// A Windows sign-in task that runs from another folder has a copy of its
/// own: that copy's program updates itself, restarting the task and
/// watching it come up. This copy stays updated either way.
fn update_task_copy(
    program: &Path,
    data_dir: &Path,
    manifest: Option<&str>,
    to: &str,
) -> anyhow::Result<()> {
    println!(
        "The sign-in task runs its own copy in {}: updating that too.",
        program.parent().unwrap_or(program).display()
    );
    let mut command = std::process::Command::new(program);
    command.arg("update").stdin(std::process::Stdio::null());
    if let Some(url) = manifest {
        command.args(["--manifest-url", url]);
    }
    match command.output() {
        Ok(out) if out.status.success() => {
            println!("Updated to {to}: this copy and the sign-in task's both run it.");
            Ok(())
        }
        Ok(out) => {
            let said = String::from_utf8_lossy(&out.stderr);
            let why = said
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map_or_else(|| format!("it ended with {}", out.status), str::to_owned);
            record(
                data_dir,
                VERSION,
                to,
                Outcome::ServiceBehind { why: why.clone() },
            );
            println!(
                "This copy runs {to}. The sign-in task's copy didn't update: {why}. To update it: \
                 \"{}\" update",
                program.display()
            );
            Ok(())
        }
        Err(e) => {
            let why = format!("it couldn't be started: {e}");
            record(
                data_dir,
                VERSION,
                to,
                Outcome::ServiceBehind { why: why.clone() },
            );
            println!("This copy runs {to}. The sign-in task's copy didn't update: {why}.");
            Ok(())
        }
    }
}

/// Restarts the service on what is installed now, `to`, and waits for it
/// to come up. If it does not, puts the previous version back.
fn restart_and_confirm(install: &Install, data_dir: &Path, to: &str) -> anyhow::Result<()> {
    let before = crate::service::reported(data_dir).map(|s| s.pid);
    let restarted = crate::service::restart(data_dir);
    match restarted {
        Ok(false) => {
            record(data_dir, VERSION, to, Outcome::NeedsRestart);
            println!(
                "The host is not installed as a service, so a running host still runs \
                 {VERSION}. Restart `pace share now` to start {to}."
            );
            return Ok(());
        }
        Ok(true) => println!("Restarted the service; waiting for {to} to come up."),
        Err(ref e) => println!("Could not restart the service: {e:#}"),
    }
    let why = match restarted.and_then(|_| confirm(data_dir, to, before)) {
        Ok(()) => {
            let mut settings = Settings::load(data_dir);
            settings.stopped_cleanly = false;
            let _ = settings.save(data_dir);
            record(
                data_dir,
                VERSION,
                to,
                Outcome::OnTrial {
                    until: now() + TRIAL,
                },
            );
            println!(
                "Updated to {to}: the service runs it. If its host stops in the next {} \
                 minutes, {VERSION} is put back.",
                TRIAL / 60
            );
            return Ok(());
        }
        Err(why) => format!("{why:#}"),
    };
    println!("{to} didn't come up: {why}. Putting {VERSION} back.");
    let back = install
        .rollback()
        .map_err(anyhow::Error::from)
        .and_then(|_| {
            note_installed_version(VERSION);
            let before = crate::service::reported(data_dir).map(|s| s.pid);
            crate::service::restart(data_dir)?;
            confirm(data_dir, VERSION, before)
        });
    record(
        data_dir,
        VERSION,
        to,
        Outcome::RolledBack { why: why.clone() },
    );
    match back {
        Ok(()) => bail!("Rolled back to {VERSION}, which runs again: {to} didn't come up ({why})"),
        Err(e) => bail!(
            "{to} didn't come up ({why}), and putting {VERSION} back didn't bring the service \
             back either: {e:#}. See `pace share`"
        ),
    }
}

/// Waits until the service reports `version` and its host has stayed up a
/// little while. `before` is the supervisor that ran before the restart.
fn confirm(data_dir: &Path, version: &str, before: Option<u32>) -> anyhow::Result<()> {
    let started = Instant::now();
    let mut last = None;
    while started.elapsed() < CONFIRM_WITHIN {
        std::thread::sleep(Duration::from_secs(1));
        let Some(state) = crate::service::reported(data_dir) else {
            continue;
        };
        let fresh = Some(state.pid) != before
            && state.version == version
            && crate::service::alive(state.pid);
        if fresh
            && state.restarts == 0
            && state.host_up
            && now().saturating_sub(state.since) >= STAY_UP
        {
            return Ok(());
        }
        last = fresh.then_some(state);
    }
    match last {
        Some(state) if state.restarts > 0 => bail!(
            "its host stopped {} within {} seconds, last because {}",
            pace_protocol::text::count(state.restarts, "time"),
            CONFIRM_WITHIN.as_secs(),
            state.last_exit.as_deref().unwrap_or("it exited")
        ),
        Some(_) => bail!(
            "its host didn't stay up for {STAY_UP} seconds within {} seconds",
            CONFIRM_WITHIN.as_secs()
        ),
        None => bail!(
            "the service didn't report version {version} within {} seconds",
            CONFIRM_WITHIN.as_secs()
        ),
    }
}

fn rollback(
    install: &Install,
    data_dir: &Path,
    separate: Option<&SystemCopy>,
) -> anyhow::Result<()> {
    let lock = install.lock()?;
    let previous = install
        .previous_version()
        .context("there is no previous version to go back to: no update has replaced one here")?;
    println!("Going back from {VERSION} to {previous}.");
    install.rollback()?;
    record(data_dir, &previous, VERSION, Outcome::RolledBackByHand);
    note_installed_version(&previous);
    if let Some(copy) = separate {
        println!(
            "Put {previous} back in this copy. The system service runs its own copy and was \
             left as it is{}.",
            if copy.packaged {
                String::new()
            } else {
                format!(
                    ": to roll it back too, {}",
                    copy.command("update --rollback")
                )
            }
        );
        return Ok(());
    }
    let before = crate::service::reported(data_dir).map(|s| s.pid);
    if !crate::service::restart(data_dir)? {
        println!(
            "Put {previous} back. The host is not installed as a service: restart \
             `pace share now` to start it."
        );
        return Ok(());
    }
    println!("Restarted the service; waiting for {previous} to come up.");
    confirm(data_dir, &previous, before)
        .with_context(|| format!("{previous} is back in place but didn't come up"))?;
    drop(lock);
    println!("Back on {previous}: the service runs it.");
    Ok(())
}

/// Keeps the version Windows lists for Pace Remote, under Installed Apps,
/// the one that is installed: the installer wrote it once. Only an
/// administrator can, and only the installer's own folder has an entry.
#[cfg(windows)]
fn note_installed_version(version: &str) {
    use std::os::windows::process::CommandExt;
    const KEY: &str = r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\PaceRemote";
    const NO_WINDOW: u32 = 0x0800_0000;
    let reg = |args: &[&str]| {
        std::process::Command::new("reg.exe")
            .args(args)
            .creation_flags(NO_WINDOW)
            .output()
    };
    let Ok(listed) = reg(&["query", KEY, "/v", "InstallLocation", "/reg:64"]) else {
        return;
    };
    let listed = String::from_utf8_lossy(&listed.stdout).to_ascii_lowercase();
    let here = Install::of_running_program()
        .map(|i| i.dir.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if here.is_empty() || !listed.contains(&here) {
        return;
    }
    match reg(&[
        "add",
        KEY,
        "/v",
        "DisplayVersion",
        "/t",
        "REG_SZ",
        "/d",
        version,
        "/f",
        "/reg:64",
    ]) {
        Ok(out) if out.status.success() => {}
        _ => tracing::debug!("could not note version {version} in Windows' list of programs"),
    }
}

#[cfg(not(windows))]
fn note_installed_version(_version: &str) {}

/// Where this host writes down how updates went.
fn record_dir(data_dir: &Path) -> PathBuf {
    let dir = pace_network::machine::service_dir(data_dir);
    #[cfg(target_os = "macos")]
    if crate::system::in_service() {
        return crate::system::Places::system().state().join("host");
    }
    dir
}

/// This program again, with the arguments it was given, now that the
/// files on disk are another version's. `exe` was read before they changed.
fn run_again(exe: &Path) -> ! {
    let exe = PathBuf::from(
        exe.to_string_lossy()
            .trim_end_matches(" (deleted)")
            .to_owned(),
    );
    let mut again = std::process::Command::new(&exe);
    again.args(std::env::args_os().skip(1));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = again.exec();
        tracing::error!("cannot start {} again: {e}", exe.display());
        std::process::exit(1);
    }
    #[cfg(not(unix))]
    match again.spawn() {
        Ok(_) => std::process::exit(0),
        Err(e) => {
            tracing::error!("cannot start {} again: {e}", exe.display());
            std::process::exit(1);
        }
    }
}

/// The program to start again after putting a version back: an AppImage's
/// own file, since this process runs from inside its old mount.
fn this_program(install: &Install) -> Option<PathBuf> {
    match &install.appimage {
        Some(_) => Some(install.place()),
        None => std::env::current_exe().ok(),
    }
}

/// At every start of `pace-host`: an update that stopped part way, in a
/// power cut say, left some programs of each version. The previous version
/// is put back whole, and this program started again from it.
pub fn settle_interrupted(data_dir: &Path) {
    let Ok(install) = Install::of_running_program() else {
        return;
    };
    if !install.interrupted() {
        return;
    }
    let exe = this_program(&install);
    match install.undo_interrupted() {
        Ok(Some(version)) => {
            tracing::warn!("an update stopped part way: {version} was put back");
            let dir = record_dir(data_dir);
            let to = Settings::load(&dir)
                .last
                .map_or_else(|| VERSION.to_owned(), |last| last.to);
            record(
                &dir,
                &version,
                &to,
                Outcome::RolledBack {
                    why: "the update stopped part way, in a power cut or a crash".to_owned(),
                },
            );
            note_installed_version(&version);
            if version != VERSION
                && let Some(exe) = exe
            {
                run_again(&exe);
            }
        }
        Ok(None) => {}
        Err(e) => tracing::error!("an update stopped part way and could not be undone: {e}"),
    }
}

/// The environment variable a supervisor sets on the host it runs: that
/// host's ending is the supervisor's to judge ([`trial_failed`]).
pub const SUPERVISED: &str = "PACE_SUPERVISED";

/// As a host with no supervisor of ours starts (a system service, which
/// the system restarts). While a new version is on trial, one that starts
/// without the last having been asked to stop means that one died: the
/// previous version is put back and this program started again from it.
pub fn begin_run(data_dir: &Path) {
    if std::env::var_os(SUPERVISED).is_some() {
        return;
    }
    let dir = record_dir(data_dir);
    let mut settings = Settings::load(&dir);
    if !on_trial(&mut settings, &dir) {
        return;
    }
    if settings.stopped_cleanly {
        settings.stopped_cleanly = false;
        let _ = settings.save(&dir);
        return;
    }
    roll_back_trial(settings, &dir);
}

/// A supervisor saw its host fail. If this version is on trial, the
/// previous one is put back and the supervisor started again from it.
pub fn trial_failed(data_dir: &Path) {
    let dir = record_dir(data_dir);
    let mut settings = Settings::load(&dir);
    if on_trial(&mut settings, &dir) {
        roll_back_trial(settings, &dir);
    }
}

/// Whether this very version is on trial now. A trial that has run its
/// time is written down as a plain update.
fn on_trial(settings: &mut Settings, dir: &Path) -> bool {
    let Some(last) = settings.last.clone() else {
        return false;
    };
    let Outcome::OnTrial { until } = last.outcome else {
        return false;
    };
    if now() >= until {
        settings.last = Some(Record {
            outcome: Outcome::Updated,
            ..last
        });
        settings.stopped_cleanly = false;
        let _ = settings.save(dir);
        return false;
    }
    last.to == VERSION
}

fn roll_back_trial(mut settings: Settings, dir: &Path) {
    let Ok(install) = Install::of_running_program() else {
        return;
    };
    let exe = this_program(&install);
    let lock = match install.lock() {
        Ok(lock) => lock,
        Err(e) => {
            tracing::warn!("cannot take this version off trial: {e}");
            return;
        }
    };
    match install.rollback() {
        Ok(version) => {
            drop(lock);
            let why = format!(
                "its host stopped during the {} minutes after it came up",
                TRIAL / 60
            );
            tracing::error!("{VERSION} {why}: {version} was put back");
            settings.last = Some(Record {
                from: version.clone(),
                to: VERSION.to_owned(),
                at: now(),
                outcome: Outcome::RolledBack { why },
            });
            settings.stopped_cleanly = false;
            let _ = settings.save(dir);
            note_installed_version(&version);
            if let Some(exe) = exe {
                run_again(&exe);
            }
        }
        Err(e) => tracing::error!("{VERSION} failed its trial and cannot be undone: {e}"),
    }
}

/// As a host stops because it was asked to: it did not die, so the next
/// start counts for nothing against a version on trial.
pub fn end_run(data_dir: &Path) {
    let dir = record_dir(data_dir);
    let mut settings = Settings::load(&dir);
    if matches!(
        settings.last.as_ref().map(|l| &l.outcome),
        Some(Outcome::OnTrial { .. })
    ) {
        settings.stopped_cleanly = true;
        let _ = settings.save(&dir);
    }
}

/// What minute of the day it is on this computer's clock.
fn local_minute() -> u16 {
    #[cfg(unix)]
    {
        // SAFETY: `time` is given no pointer; `localtime_r` writes into a
        // local struct that is valid for it, and reads a local time value.
        unsafe {
            let at = libc::time(std::ptr::null_mut());
            let mut parts: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&at, &mut parts).is_null() {
                return 0;
            }
            (parts.tm_hour * 60 + parts.tm_min) as u16
        }
    }
    #[cfg(windows)]
    {
        // SAFETY: takes no arguments and returns the time by value.
        let at = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        at.wHour * 60 + at.wMinute
    }
}

/// How often the check runs, shortened for trying it in a test-keys build.
fn intervals() -> (Duration, u64) {
    if pace_update::TEST_KEYS
        && let Some(secs) = std::env::var("PACE_UPDATE_TICK_SECS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
    {
        return (Duration::from_secs(secs), secs);
    }
    (TICK, CHECK_EVERY)
}

/// While a host runs: the computer's own check for updates, as it was told
/// to (`pace update --auto`). It reads the manifest every few hours, and
/// with `on` starts `pace-host update` inside its window. A version that
/// was tried and did not stay is not tried again by itself.
pub fn watch(data_dir: PathBuf) {
    let spawned = std::thread::Builder::new()
        .name("update-check".into())
        .spawn(move || {
            let (tick, every) = intervals();
            loop {
                std::thread::sleep(tick);
                if let Err(e) = check_by_itself(&data_dir, every) {
                    tracing::warn!("this computer's own check for updates failed: {e:#}");
                }
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("cannot start the check for updates: {e}");
    }
}

fn check_by_itself(data_dir: &Path, every: u64) -> anyhow::Result<()> {
    let dir = record_dir(data_dir);
    let settings = Settings::load(&dir);
    if settings.auto.mode == AutoMode::Off {
        return Ok(());
    }
    if now().saturating_sub(settings.checked) >= every {
        let url = manifest_url(&settings);
        let found = plan(&dir, settings.channel(), &url);
        let mut settings = Settings::load(&dir);
        settings.checked = now();
        let result = match found {
            Ok(Decision::Current { .. }) => {
                settings.available = None;
                Ok(())
            }
            Ok(Decision::Install { manifest, .. }) => {
                if settings.available.as_ref() != Some(&manifest.version) {
                    tracing::info!("version {} is available", manifest.version);
                }
                settings.available = Some(manifest.version);
                Ok(())
            }
            Err(e) => Err(e),
        };
        settings.save(&dir).context("can't note the check")?;
        result?;
    }
    let settings = Settings::load(&dir);
    let Some(version) = settings.available.clone() else {
        return Ok(());
    };
    if settings.auto.mode != AutoMode::Install
        || pace_update::managed().is_some()
        || loses_permissions()
        || !settings.auto.in_window(local_minute())
        || settings.last.as_ref().is_some_and(|l| l.to == version)
    {
        return Ok(());
    }
    tracing::info!("installing version {version}, as this computer was told to");
    install_by_itself(data_dir, &dir)
}

/// Starts `pace-host update`, on its own: the restart it asks for ends
/// this process and must not end it.
fn install_by_itself(data_dir: &Path, dir: &Path) -> anyhow::Result<()> {
    let exe = Install::of_running_program()
        .ok()
        .as_ref()
        .and_then(this_program)
        .context("can't find this program")?;
    let log = std::fs::File::create(dir.join("update-auto.log"))
        .context("can't write the update's log")?;
    let mut update = std::process::Command::new(exe);
    update
        .arg("--data-dir")
        .arg(data_dir)
        .args(["update", "--unattended"])
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and touches only the child.
        unsafe {
            update.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        update.creation_flags(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB);
    }
    update.spawn().context("can't start the update")?;
    Ok(())
}

/// For `doctor`: whether updates are in order, what to say, and the fix.
pub fn summary(data_dir: &Path) -> (bool, String, Option<String>) {
    let settings = Settings::load(data_dir);
    let mut detail = format!("{VERSION}, {} channel", settings.channel());
    if pace_update::TEST_KEYS {
        detail.push_str(", TEST KEYS build (never for release)");
    }
    match &settings.last {
        None => {
            detail.push_str("; no update recorded");
            (true, detail, None)
        }
        Some(last) => {
            detail.push_str("; last update ");
            detail.push_str(&last.describe());
            let ok = matches!(
                last.outcome,
                Outcome::Updated | Outcome::RolledBackByHand | Outcome::OnTrial { .. }
            ) || (last.outcome == Outcome::InProgress
                && now().saturating_sub(last.at) < STALE);
            let fix = match &last.outcome {
                Outcome::NeedsRestart => Some(format!(
                    "Restart `pace share now` to start {} (or install the service: \
                     pace share on)",
                    last.to
                )),
                Outcome::ServiceBehind { .. } => Some(
                    "Run `pace update` again and approve the administrator's prompt, or, for a \
                     package, install the newer package"
                        .to_owned(),
                ),
                Outcome::RolledBack { .. } | Outcome::Failed { .. } => {
                    Some("See `pace update --check`; the service's log has the details".to_owned())
                }
                _ => None,
            };
            (ok, detail, fix)
        }
    }
}
