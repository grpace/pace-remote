use super::{Health, last_problem};
use anyhow::{Context, bail};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// The unit's name: `pace-host.service`, or a test service's.
fn unit() -> String {
    format!("{}.service", super::name())
}

/// The desktop session the host is given: `DISPLAY` and `XAUTHORITY`
/// (an X session, or XWayland on a Wayland one), and `WAYLAND_DISPLAY`
/// on Wayland, where the host shares the screen through the portal,
/// with what says which desktop it is and how to reach Sway's or
/// Hyprland's own commands (a new session of either is a new display).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    x: Option<String>,
    xauthority: Option<String>,
    wayland: Option<String>,
    desktop: Option<String>,
    sway: Option<String>,
    hyprland: Option<String>,
}

pub fn describe_display(d: &Display) -> String {
    match (&d.wayland, &d.x) {
        (Some(w), _) => format!("Wayland {w} (from the desktop session)"),
        (None, Some(x)) => format!("{x} (from the desktop session)"),
        (None, None) => "none".to_owned(),
    }
}

fn unit_path() -> anyhow::Result<PathBuf> {
    Ok(dirs::config_dir()
        .context("can't find the user's configuration directory")?
        .join("systemd/user")
        .join(unit()))
}

fn systemctl(args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .context("can't run systemctl (is this a systemd system?)")?;
    if !out.status.success() {
        bail!(
            "systemctl --user {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Quotes one word for a unit file's command line.
pub fn quote(word: &str) -> String {
    format!(
        "\"{}\"",
        word.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$")
    )
}

pub fn install(exe: &Path, args: &[String], _data_dir: &Path, say: bool) -> anyhow::Result<()> {
    let mut command = quote(&exe.to_string_lossy());
    for arg in args {
        command.push(' ');
        command.push_str(&quote(arg));
    }
    // An AppImage is one file a person moves or deletes like any
    // other: when it is gone the service is skipped, not started and
    // failed every few seconds for good. And systemd stops a service
    // by ending every process in it at once, the AppImage's own mount
    // among them, which leaves that mount dead in the temporary
    // folder: the service tidies it once it has stopped.
    let (condition, tidy) = match pace_update::appimage::running() {
        None => (String::new(), String::new()),
        Some(app) => {
            let mut tidy = quote(&exe.to_string_lossy());
            let own = pace_update::appimage::Lasting::of_this_program("pace-host")
                .context("can't find this program's own path")?;
            for arg in own.args.iter().map(|a| a.to_string_lossy()) {
                tidy.push(' ');
                tidy.push_str(&quote(&arg));
            }
            (
                format!(
                    "# The AppImage this host runs from. When it is moved or deleted, \
                     nothing starts.\n\
                     ConditionPathExists={}\n",
                    app.file.display().to_string().replace('%', "%%")
                ),
                // Unpacked for the run, there is no mount to tidy.
                if app.mounted {
                    format!("ExecStopPost=-{tidy} \"service\" \"tidy\"\n")
                } else {
                    String::new()
                },
            )
        }
    };
    let text = format!(
        "[Unit]\n\
         Description=Pace Remote host: shares this computer's screen with your devices\n\
         # Keep restarting however often it fails.\n\
         StartLimitIntervalSec=0\n\
         {condition}\
         \n\
         [Service]\n\
         ExecStart={command}\n\
         {tidy}\
         # Only the host is told to stop. It ends what it started, and\n\
         # the watcher over blanked monitors must outlive it to put them\n\
         # back.\n\
         KillMode=process\n\
         Restart=always\n\
         RestartSec=5\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    );
    let path = unit_path()?;
    std::fs::create_dir_all(path.parent().expect("the unit path has a parent"))
        .with_context(|| format!("can't create {}", path.display()))?;
    std::fs::write(&path, text).with_context(|| format!("can't write {}", path.display()))?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", &unit()])?;
    // Restart, so a reinstall with new options takes effect.
    systemctl(&["restart", &unit()])?;
    if !say {
        return Ok(());
    }
    println!("Installed {} and started it.", path.display());
    println!("It starts whenever you sign in, and restarts if it stops.");
    if !lingering() {
        println!(
            "To start it at boot, before anyone signs in, turn on lingering:\n  \
             loginctl enable-linger {}\n\
             Until someone signs in to a desktop there is no screen to share: the host \
             listens and tells a viewer so.",
            user()
        );
    }
    println!("Logs: journalctl --user -u {}", unit());
    println!("Check on it: pace share");
    Ok(())
}

pub fn uninstall(_data_dir: &Path) -> anyhow::Result<()> {
    // A desktop made for the host to share goes with it.
    if !super::test_service() && crate::headless::remove() {
        println!("Stopped the headless desktop and removed it.");
    }
    let path = unit_path()?;
    if !path.exists() {
        println!("The service is not installed.");
        return Ok(());
    }
    // Stopping fails harmlessly when it is not running.
    let _ = systemctl(&["disable", "--now", &unit()]);
    std::fs::remove_file(&path).with_context(|| format!("can't remove {}", path.display()))?;
    // A service manager that cannot be reached (nobody signed in) has
    // nothing to read again.
    let _ = systemctl(&["daemon-reload"]);
    println!("Stopped and removed {}.", path.display());
    Ok(())
}

fn user() -> String {
    std::env::var("USER").unwrap_or_else(|_| "$USER".to_owned())
}

fn lingering() -> bool {
    Command::new("loginctl")
        .args(["show-user", &user(), "--property=Linger", "--value"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "yes")
}

pub fn installed() -> bool {
    unit_path().is_ok_and(|p| p.exists())
}

/// Unmounts what a stopped service left of the AppImage this runs
/// from. Stopping a service ends the AppImage's mount process with
/// everything else, before it can unmount: the mount stays in the
/// list, dead, and every look at it fails ("Transport endpoint is not
/// connected"). Only dead mounts of this very file are touched.
pub fn tidy() {
    let Some(app) = pace_update::appimage::running() else {
        return;
    };
    let Some(name) = app.file.file_name().map(|n| n.to_string_lossy()) else {
        return;
    };
    let Ok(mounts) = std::fs::read_to_string("/proc/self/mounts") else {
        return;
    };
    // The list writes a space in a name as \040.
    let plain = |field: &str| field.replace("\\040", " ");
    for line in mounts.lines() {
        let mut fields = line.split(' ');
        let (Some(source), Some(point), Some(kind)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let point = PathBuf::from(plain(point));
        let ours = kind.starts_with("fuse.")
            && plain(source) == name
            && point
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(".mount_"));
        let dead =
            std::fs::metadata(&point).is_err_and(|e| e.raw_os_error() == Some(libc::ENOTCONN));
        if !ours || !dead {
            continue;
        }
        for tool in ["fusermount3", "fusermount"] {
            let unmounted = Command::new(tool)
                .args(["-u", "-z", "--"])
                .arg(&point)
                .output()
                .is_ok_and(|o| o.status.success());
            if unmounted {
                let _ = std::fs::remove_dir(&point);
                break;
            }
        }
    }
}

/// The AppImage the installed service starts, when it starts one.
/// Every word of the installed service's command, the program first.
pub fn installed_words() -> Option<Vec<String>> {
    let unit = std::fs::read_to_string(unit_path().ok()?).ok()?;
    let line = unit.lines().find_map(|l| l.strip_prefix("ExecStart="))?;
    Some(unquote(line))
}

/// The words of a command line [`quote`] wrote.
pub fn unquote(line: &str) -> Vec<String> {
    let mut words = vec![];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut word = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => word.extend(chars.next()),
                '"' => break,
                c => word.push(c),
            }
        }
        words.push(word.replace("%%", "%").replace("$$", "$"));
    }
    words
}

/// The journal is the service's log, where its own lines already say
/// what happened.
pub fn note(_data_dir: &Path, _line: &str) {}

pub fn restart(_data_dir: &Path) -> anyhow::Result<bool> {
    if !installed() {
        return Ok(false);
    }
    systemctl(&["restart", &unit()])?;
    Ok(true)
}

/// Running, and not a zombie waiting to be reaped.
pub fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(") ")
            .is_some_and(|(_, rest)| !rest.starts_with('Z'))
    })
}

pub fn health(_data_dir: &Path) -> Health {
    let installed = installed();
    let show = systemctl(&[
        "show",
        &unit(),
        "--property=ActiveState,SubState,NRestarts,ExecMainStatus",
    ])
    .unwrap_or_default();
    let prop = |name: &str| {
        show.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix('='))
            .unwrap_or("")
            .to_owned()
    };
    let active = prop("ActiveState");
    let running = installed && active == "active";
    let mut notes = vec![];
    if installed && !running {
        notes.push(format!(
            "systemd says: {} ({}), last exit status {}",
            active,
            prop("SubState"),
            prop("ExecMainStatus")
        ));
    }
    if crate::headless::installed() {
        notes
            .push("Shares a headless desktop (`pace share headless --off` removes it).".to_owned());
    }
    if installed {
        notes.push(if lingering() {
            "Starts at boot (lingering is on).".to_owned()
        } else {
            format!(
                "Starts when you sign in. To start it at boot: loginctl enable-linger {}",
                user()
            )
        });
    }
    let journal = Command::new("journalctl")
        .args([
            "--user",
            "-u",
            &unit(),
            "-n",
            "300",
            "-o",
            "cat",
            "--no-pager",
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    Health {
        installed,
        running,
        notes,
        logs: format!("journalctl --user -u {}", unit()),
        last_error: last_problem(journal.lines()),
    }
}

/// The display named on the command line, if any.
fn explicit(run_args: &[String]) -> bool {
    run_args
        .iter()
        .any(|a| a == "--display" || a.starts_with("--display="))
}

/// The desktop session's display, from the service manager's
/// environment, which a graphical login fills in. `None` when the
/// command line names one, or when no desktop has one.
pub fn display_now(run_args: &[String]) -> Option<Display> {
    if explicit(run_args) || pace_network::standin::only() {
        return None;
    }
    let env = systemctl(&["show-environment"]).ok()?;
    let var = |name: &str| {
        env.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix('='))
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    let display = Display {
        x: var("DISPLAY"),
        xauthority: var("XAUTHORITY"),
        wayland: var("WAYLAND_DISPLAY"),
        desktop: var("XDG_CURRENT_DESKTOP"),
        sway: var("SWAYSOCK"),
        hyprland: var("HYPRLAND_INSTANCE_SIGNATURE"),
    };
    (display.x.is_some() || display.wayland.is_some()).then_some(display)
}

/// Gives the host the desktop's display, unless the command line names
/// one. Returns the display given.
pub fn prepare_child(cmd: &mut Command, run_args: &[String], _: &Path) -> Option<Display> {
    if explicit(run_args) {
        return None;
    }
    let display = display_now(run_args);
    match &display {
        Some(d) => {
            tracing::info!(
                "sharing the desktop session's display {}",
                describe_display(d)
            );
            for (name, value) in [
                ("DISPLAY", &d.x),
                ("XAUTHORITY", &d.xauthority),
                ("WAYLAND_DISPLAY", &d.wayland),
                ("XDG_CURRENT_DESKTOP", &d.desktop),
                ("SWAYSOCK", &d.sway),
                ("HYPRLAND_INSTANCE_SIGNATURE", &d.hyprland),
            ] {
                match value {
                    Some(v) => cmd.env(name, v),
                    None => cmd.env_remove(name),
                };
            }
        }
        None => {
            tracing::info!("no desktop session has a display yet; the host will wait for one");
            cmd.env_remove("DISPLAY")
                .env_remove("XAUTHORITY")
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("SWAYSOCK")
                .env_remove("HYPRLAND_INSTANCE_SIGNATURE");
        }
    }
    display
}

/// Has the host end when the supervisor does. Under systemd the whole
/// service is stopped together anyway; this covers a supervisor killed
/// on its own.
pub fn adopt_on_spawn(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: prctl is async-signal-safe and touches only the child.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
}

pub fn adopt(_: &std::process::Child) {}
