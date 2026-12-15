//! macOS: a launch agent, `pace-host`, in the user's
//! `~/Library/LaunchAgents`. launchd starts it in the user's GUI session
//! (capture and input only work there) at login, and again if it exits.
//! Logs go to `host.log` in the data directory.

use super::{Health, last_problem};
use anyhow::{Context, bail};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// The launch agent's label: `pace-host`, or a test service's name.
fn label() -> String {
    super::name()
}

pub type Display = ();

pub fn describe_display(_: &Display) -> String {
    "the main display".to_owned()
}

pub fn display_now(_: &[String]) -> Option<Display> {
    None
}

pub fn log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("host.log")
}

fn plist_path() -> anyhow::Result<PathBuf> {
    Ok(dirs::home_dir()
        .context("can't find the home folder")?
        .join("Library/LaunchAgents")
        .join(format!("{}.plist", label())))
}

/// The user's GUI session, which launch agents are loaded into.
fn domain() -> String {
    // SAFETY: getuid cannot fail.
    format!("gui/{}", unsafe { libc::getuid() })
}

fn launchctl(args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new("launchctl")
        .args(args)
        .output()
        .context("can't run launchctl")?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        bail!(
            "launchctl {} failed: {}{}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim(),
            text.trim()
        );
    }
    Ok(text)
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn install(exe: &Path, args: &[String], data_dir: &Path, say: bool) -> anyhow::Result<()> {
    // The launch agent names this program by its path. From the disk
    // image, or from the hidden read-only copy macOS runs a downloaded
    // app from until it is moved, that path is gone by the next login.
    let place = exe.to_string_lossy();
    if place.starts_with("/Volumes/") || place.contains("/AppTranslocation/") {
        bail!(
            "Pace Remote is running from its disk image, not from this Mac: sharing would \
             stop at the next login. Drag Pace Remote to the Applications folder, open it \
             from there, and start sharing again"
        );
    }
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("can't create {}", data_dir.display()))?;
    // launchd refuses a job whose log path is relative.
    let log = log_path(&super::absolute(data_dir)?);
    let arguments: String = std::iter::once(exe.to_string_lossy().into_owned())
        .chain(args.iter().cloned())
        .map(|a| format!("        <string>{}</string>\n", xml(&a)))
        .collect();
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
<key>Label</key>
<string>{label}</string>
<key>ProgramArguments</key>
<array>
{arguments}    </array>
<key>RunAtLoad</key>
<true/>
<key>KeepAlive</key>
<true/>
<key>LimitLoadToSessionType</key>
<string>Aqua</string>
<key>ProcessType</key>
<string>Interactive</string>
<key>StandardOutPath</key>
<string>{log}</string>
<key>StandardErrorPath</key>
<string>{log}</string>
</dict>
</plist>
"#,
        log = xml(&log.to_string_lossy()),
        label = xml(&label()),
    );
    let path = plist_path()?;
    std::fs::create_dir_all(path.parent().expect("the plist path has a parent"))
        .with_context(|| format!("can't create {}", path.display()))?;
    // Unload an earlier copy first, so a reinstall with new options
    // takes effect.
    let _ = launchctl(&["bootout", &format!("{}/{}", domain(), label())]);
    std::fs::write(&path, plist).with_context(|| format!("can't write {}", path.display()))?;
    launchctl(&["bootstrap", &domain(), &path.to_string_lossy()])?;
    if !say {
        return Ok(());
    }
    println!("Installed {} and started it.", path.display());
    println!("It starts whenever you log in, and restarts if it stops.");
    println!(
        "The first time it runs, macOS asks to let pace-host record the screen and \
         control the computer: allow both in System Settings (Privacy & Security), \
         then it picks them up by itself."
    );
    println!("Logs: {}", log.display());
    println!("Check on it: pace share");
    Ok(())
}

pub fn installed() -> bool {
    plist_path().is_ok_and(|p| p.exists())
}

/// Every word of the installed launch agent's command, the program
/// first.
pub fn installed_words() -> Option<Vec<String>> {
    let path = plist_path().ok()?;
    if !path.exists() {
        return None;
    }
    let out = Command::new("plutil")
        .args(["-extract", "ProgramArguments", "json", "-o", "-"])
        .arg(&path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

/// Writes one line to the service's log, which launchd keeps for it.
pub fn note(data_dir: &Path, line: &str) {
    use std::io::Write;
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path(data_dir))
    {
        let _ = writeln!(log, "{line}");
    }
}

pub fn restart(_data_dir: &Path) -> anyhow::Result<bool> {
    // As root, the system service: its daemon and helpers.
    // SAFETY: geteuid has no arguments and cannot fail.
    if unsafe { libc::geteuid() } == 0
        && let Some(marker) = crate::system::installed()
    {
        crate::system::mac::restart_jobs(marker.owner_uid)?;
        return Ok(true);
    }
    if !installed() {
        return Ok(false);
    }
    launchctl(&["kickstart", "-k", &format!("{}/{}", domain(), label())])?;
    Ok(true)
}

pub fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

pub fn uninstall(_data_dir: &Path) -> anyhow::Result<()> {
    let path = plist_path()?;
    let loaded = launchctl(&["bootout", &format!("{}/{}", domain(), label())]).is_ok();
    let existed = path.exists();
    if existed {
        std::fs::remove_file(&path).with_context(|| format!("can't remove {}", path.display()))?;
    }
    if loaded || existed {
        println!("Stopped sharing and removed {}.", path.display());
    } else {
        println!("The service was not installed.");
    }
    Ok(())
}

pub fn health(data_dir: &Path) -> Health {
    let installed = plist_path().is_ok_and(|p| p.exists());
    let print = launchctl(&["print", &format!("{}/{}", domain(), label())]).unwrap_or_default();
    let field = |name: &str| {
        print.lines().find_map(|l| {
            l.trim()
                .strip_prefix(name)?
                .trim_start()
                .strip_prefix("= ")
                .map(str::to_owned)
        })
    };
    let running = installed && field("state").as_deref() == Some("running");
    let mut notes = vec![];
    if installed && !running {
        notes.push(match field("state") {
            Some(state) => format!(
                "launchd says: {state}, last exit code {}",
                field("last exit code").unwrap_or_else(|| "unknown".to_owned())
            ),
            None => {
                "launchd hasn't loaded it; log out and in, or run `pace share on` again".to_owned()
            }
        });
    }
    if installed {
        notes.push("Starts when you log in.".to_owned());
    }
    let log = log_path(data_dir);
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    Health {
        installed,
        running,
        notes,
        logs: log.display().to_string(),
        last_error: last_problem(text.lines()),
    }
}

pub fn prepare_child(_: &mut Command, _: &[String], _: &Path) -> Option<Display> {
    // launchd holds the log open, so it is not rotated here.
    None
}

pub fn adopt(_: &std::process::Child) {}
