//! Adding this copy of Pace Remote to a Linux desktop, and taking it out
//! again: `pace launcher`, and Add to Launcher in the app's Settings.
//!
//! A package puts these in `/usr`. An AppImage is one file a person runs
//! from wherever they keep it, and so is a folder of the programs
//! unpacked from one: nothing tells the desktop it is there. Adding it
//! writes, in the person's own folders and nowhere else:
//!
//! | Path | What |
//! |---|---|
//! | `~/.local/share/applications/pace-remote.desktop` | The launcher entry |
//! | `~/.local/share/applications/com.paceremote.host.desktop` | The host's own entry, hidden from menus, by which a desktop's screen-sharing dialog names Pace Remote |
//! | `~/.local/share/icons/hicolor/<size>/apps/pace-remote.png` | The icon, at three sizes |
//! | `~/.local/bin/pace-remote`, `pace`, `pace-host`, `pace-viewer` | The commands, each a two-line script that starts the program |
//!
//! Each of them names the file as it is now. An AppImage that is moved
//! afterwards leaves them pointing at nothing, and so does the service
//! that shares the computer: [`status`] sees both, and [`add`] points
//! them at where the file is.
//!
//! The rule that lets game controllers reach this computer
//! (`/etc/udev/rules.d`) is not written here: only root can, and
//! `pace doctor` gives the command.

use anyhow::{Context, bail};
use pace_update::appimage::{self, Lasting};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// The four programs, the app first.
const PROGRAMS: [&str; 4] = ["pace-remote", "pace", "pace-host", "pace-viewer"];
/// The desktop entry the packages install, made to name this copy.
const ENTRY: &str = include_str!("../../pace-app/assets/pace-remote.desktop");
const ENTRY_NAME: &str = "pace-remote.desktop";
/// The host's own entry, which the portal reads its name from
/// (`pace-host`'s `wayland::portal::APP_ID`).
const HOST_ENTRY: &str = include_str!("../../../packaging/linux/com.paceremote.host.desktop");
const HOST_ENTRY_NAME: &str = "com.paceremote.host.desktop";
/// The kit's icon (`brand/icon/png/`), at the sizes launchers ask for.
const ICONS: [(u32, &[u8]); 3] = [
    (
        48,
        include_bytes!("../../../brand/icon/png/app-icon-48.png"),
    ),
    (
        128,
        include_bytes!("../../../brand/icon/png/app-icon-128.png"),
    ),
    (
        256,
        include_bytes!("../../../brand/icon/png/app-icon-256.png"),
    ),
];
/// The second line of every command script written here: how one is
/// known to be this module's, and so safe to replace or delete.
const MARK: &str = "# Written by Pace Remote (Add to Launcher).";
/// The unit `pace-host service install` writes
/// (`crates/pace-host/src/service.rs`).
const UNIT: &str = "pace-host.service";

/// The folders the entry, the icons and the commands go in.
struct Places {
    data: PathBuf,
    bin: PathBuf,
    unit: PathBuf,
}

impl Places {
    fn new() -> anyhow::Result<Self> {
        let home = dirs::home_dir().context("can't find your home folder")?;
        Ok(Self {
            data: dirs::data_dir().context("can't find your data folder")?,
            bin: home.join(".local/bin"),
            unit: dirs::config_dir()
                .context("can't find your configuration folder")?
                .join("systemd/user")
                .join(UNIT),
        })
    }

    fn entry(&self) -> PathBuf {
        self.data.join("applications").join(ENTRY_NAME)
    }

    fn host_entry(&self) -> PathBuf {
        self.data.join("applications").join(HOST_ENTRY_NAME)
    }

    fn icon(&self, size: u32) -> PathBuf {
        self.data
            .join(format!("icons/hicolor/{size}x{size}/apps/pace-remote.png"))
    }
}

/// What a launcher entry or a service starts, and whether it is still
/// there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The file it starts.
    pub file: PathBuf,
    /// The file is where the entry says.
    pub exists: bool,
    /// It is this copy.
    pub here: bool,
}

impl Target {
    fn of(file: PathBuf, here: &Path) -> Self {
        Self {
            exists: file.exists(),
            here: file == here,
            file,
        }
    }
}

/// How this copy stands with the desktop.
#[derive(Debug, Clone)]
pub struct Status {
    /// The file everything written here names: the AppImage, or the app's
    /// program in a folder of them.
    pub here: PathBuf,
    /// This copy is an AppImage.
    pub appimage: bool,
    /// The launcher entry, when there is one in the person's own folder.
    pub entry: Option<Target>,
    /// The AppImage the sharing service starts, when it starts one that
    /// is gone: the file was moved or deleted after sharing was turned on.
    pub service_lost: Option<PathBuf>,
    /// Where the commands go, and whether a shell finds them there.
    pub bin: PathBuf,
    /// Whether a shell finds the commands in `bin`: it is on `PATH`.
    pub bin_on_path: bool,
}

impl Status {
    /// Whether [`add`] has something to put right: an entry or a service
    /// that names a file that is not this one.
    pub fn stale(&self) -> bool {
        self.service_lost.is_some() || self.entry.as_ref().is_some_and(|e| !e.here)
    }
}

/// Why a copy the system's package manager installed is left alone.
fn refuse_packaged() -> anyhow::Result<()> {
    if matches!(pace_update::PACKAGE, Some("rpm" | "deb")) {
        bail!(
            "this copy of Pace Remote was installed as a package, which already put it in \
             the launcher and its commands in /usr/bin: there is nothing to add or remove"
        );
    }
    Ok(())
}

/// The file a launcher entry's `TryExec` names.
fn entry_target(entry: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(entry).ok()?;
    let value = text.lines().find_map(|l| l.strip_prefix("TryExec="))?;
    Some(PathBuf::from(value.replace("\\\\", "\\")))
}

/// The AppImage the installed service starts (its `ConditionPathExists`).
fn unit_target(unit: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(unit).ok()?;
    let value = text
        .lines()
        .find_map(|l| l.strip_prefix("ConditionPathExists="))?;
    Some(PathBuf::from(value.replace("%%", "%")))
}

/// How this copy stands with the desktop now: its launcher entry, what
/// the sharing service starts, and where its commands are.
pub fn status() -> anyhow::Result<Status> {
    let places = Places::new()?;
    let here = Lasting::of("pace-remote")
        .context("can't find the pace-remote program of this copy")?
        .file;
    let on_path = std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir == places.bin));
    Ok(Status {
        appimage: appimage::running().is_some(),
        entry: entry_target(&places.entry()).map(|file| Target::of(file, &here)),
        service_lost: unit_target(&places.unit).filter(|file| !file.exists()),
        bin_on_path: on_path,
        bin: places.bin,
        here,
    })
}

/// One word of a desktop entry's `Exec`: quoted, with the characters the
/// Desktop Entry Specification reserves escaped. A backslash is escaped
/// once for the quoting and once more as a string value's.
fn exec_word(word: &str) -> String {
    let mut out = String::from("\"");
    for c in word.chars() {
        match c {
            '\\' => out.push_str("\\\\\\\\"),
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// One word of a shell command, single-quoted.
fn shell_word(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

fn text(word: &std::ffi::OsStr) -> anyhow::Result<&str> {
    word.to_str()
        .with_context(|| format!("{word:?} isn't text, so it can't be written down"))
}

/// Tells the desktop its entries changed. Not every system has the tool;
/// most desktops look again by themselves.
fn refresh(places: &Places) {
    let _ = Command::new("update-desktop-database")
        .arg(places.data.join("applications"))
        .output();
}

fn write(path: &Path, bytes: &[u8], mode: u32) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = path.parent().context("a file has a folder")?;
    fs::create_dir_all(dir).with_context(|| format!("can't create {}", dir.display()))?;
    fs::write(path, bytes).with_context(|| format!("can't write {}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .with_context(|| format!("can't set the permissions of {}", path.display()))
}

/// Whether the file at `path` is a command script written here.
fn ours(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|text| text.lines().nth(1) == Some(MARK))
}

/// Adds this copy to the launcher, or points an entry that names another
/// file at this one. Returns what was done, a line each.
pub fn add() -> anyhow::Result<Vec<String>> {
    refuse_packaged()?;
    pace_network::standin::own_files(
        "add Pace Remote to your own launcher",
        "Run it as a stand-in machine, whose home folder is its own: `scripts/standin.sh as \
         studio <command>`",
    )?;
    let places = Places::new()?;
    let app = Lasting::of("pace-remote")?;
    let mut done = vec![];

    let mut exec = String::new();
    for word in app.words() {
        exec.push_str(&exec_word(text(&word)?));
        exec.push(' ');
    }
    // `%u`: a paceremote:// link that was clicked, handed to the app
    // after `--`, so that nothing in a link is ever read as an option.
    let entry = ENTRY.replace(
        "Exec=pace-remote -- %u\n",
        &format!(
            "Exec={} -- %u\nTryExec={}\n",
            exec.trim_end(),
            text(app.file.as_os_str())?.replace('\\', "\\\\")
        ),
    );
    if !entry.contains("TryExec=") {
        bail!("the desktop entry has no Exec line to point at this copy");
    }
    write(&places.entry(), entry.as_bytes(), 0o644)?;
    let host = Lasting::of("pace-host")?;
    let mut host_exec = String::new();
    for word in host.words() {
        host_exec.push_str(&exec_word(text(&word)?));
        host_exec.push(' ');
    }
    let host_entry = HOST_ENTRY.replace(
        "Exec=/usr/bin/pace-host\n",
        &format!("Exec={}\n", host_exec.trim_end()),
    );
    write(&places.host_entry(), host_entry.as_bytes(), 0o644)?;
    for (size, png) in ICONS {
        write(&places.icon(size), png, 0o644)?;
    }
    refresh(&places);
    done.push(format!(
        "Pace Remote is in your launcher: {}",
        places.entry().display()
    ));

    let mut written = vec![];
    for name in PROGRAMS {
        let path = places.bin.join(name);
        if path.symlink_metadata().is_ok() && !ours(&path) {
            done.push(format!(
                "{} is something else's, so it was left alone: the command {name} isn't this \
                    copy's",
                path.display()
            ));
            continue;
        }
        let program = Lasting::of(name)?;
        let mut line = String::from("exec");
        for word in program.words() {
            line.push(' ');
            line.push_str(&shell_word(text(&word)?));
        }
        let script = format!("#!/bin/sh\n{MARK}\n{line} \"$@\"\n");
        write(&path, script.as_bytes(), 0o755)?;
        written.push(name);
    }
    if !written.is_empty() {
        done.push(format!(
            "The commands {} are in {}",
            written.join(", "),
            places.bin.display()
        ));
    }

    // The service that shares this computer, when the AppImage it starts
    // is gone: the same file, moved.
    if let Some(app) = appimage::running()
        && let Some(lost) = unit_target(&places.unit).filter(|file| !file.exists())
    {
        let unit = fs::read_to_string(&places.unit)
            .with_context(|| format!("can't read {}", places.unit.display()))?;
        let (lost, now) = (text(lost.as_os_str())?, text(app.file.as_os_str())?);
        // The path is written twice: once as the condition, once quoted
        // in the command.
        let unit = unit
            .replace(&lost.replace('%', "%%"), &now.replace('%', "%%"))
            .replace(&unit_word(lost), &unit_word(now));
        fs::write(&places.unit, unit)
            .with_context(|| format!("can't write {}", places.unit.display()))?;
        let restarted = ["daemon-reload", "restart"].iter().all(|verb| {
            let mut cmd = Command::new("systemctl");
            cmd.args(["--user", verb]);
            if *verb == "restart" {
                cmd.arg(UNIT);
            }
            cmd.output().is_ok_and(|o| o.status.success())
        });
        done.push(if restarted {
            format!("The service that shares this computer starts {now} now, and was restarted")
        } else {
            format!(
                "The service that shares this computer names {now} now, but couldn't be \
                 restarted: see `pace share`"
            )
        });
    }
    Ok(done)
}

/// A path as `pace-host service install` quotes it in a unit's command.
fn unit_word(word: &str) -> String {
    word.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$")
}

/// Takes out what [`add`] wrote. Returns what was done, a line each.
pub fn remove() -> anyhow::Result<Vec<String>> {
    refuse_packaged()?;
    pace_network::standin::own_files(
        "change your own launcher",
        "Run it as a stand-in machine, whose home folder is its own: `scripts/standin.sh as \
         studio <command>`",
    )?;
    let places = Places::new()?;
    let mut done = vec![];
    let entry = places.entry();
    if entry.exists() {
        fs::remove_file(&entry).with_context(|| format!("can't remove {}", entry.display()))?;
        let _ = fs::remove_file(places.host_entry());
        for (size, _) in ICONS {
            let _ = fs::remove_file(places.icon(size));
        }
        refresh(&places);
        done.push("Pace Remote is out of your launcher".to_owned());
    }
    let mut removed = vec![];
    for name in PROGRAMS {
        let path = places.bin.join(name);
        if ours(&path) {
            fs::remove_file(&path).with_context(|| format!("can't remove {}", path.display()))?;
            removed.push(name);
        }
    }
    if !removed.is_empty() {
        done.push(format!(
            "Removed the commands {} from {}",
            removed.join(", "),
            places.bin.display()
        ));
    }
    if done.is_empty() {
        done.push("Pace Remote wasn't in your launcher: nothing to remove".to_owned());
    }
    Ok(done)
}
