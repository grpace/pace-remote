//! Whether this computer can be left alone: it stays awake, and after a
//! restart (an update, a power cut) it comes back to a desktop the host
//! can share, with nobody at the machine to type a password.
//!
//! Nothing reaches a sleeping computer through Tailscale: it is opened
//! later only if it stays awake, or if another computer of the fleet on
//! its network can wake it with Wake-on-LAN (`pace_network::wake`). Each
//! answer comes from the system's own settings, read without root; what
//! cannot be read is said, not guessed.

use std::process::Command;

use pace_network::{Fingerprint, fleet::FleetDir};
use pace_protocol::wake::{AdapterKind, WakeOn};

/// What a check found.
pub struct Finding {
    pub ok: bool,
    pub detail: String,
    pub fix: Option<String>,
}

/// Powering on after a power cut is a firmware setting nothing here can
/// read.
#[cfg(any(target_os = "linux", windows))]
const POWER: &str = "Also set the firmware to power on after a power cut.";

/// A program's standard output, when it ran and succeeded. Never opens a
/// console window on Windows.
fn output(program: &str, args: &[&str]) -> Option<String> {
    // A stand-in machine reads nothing of the real one's services or
    // desktop settings.
    if pace_network::standin::only() && matches!(program, "systemctl" | "gsettings") {
        return None;
    }
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The user the host runs as, whose desktop it shares.
fn user() -> String {
    std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).unwrap_or_default()
}

/// "15 minutes" from seconds.
fn after(seconds: u64) -> String {
    match seconds {
        s if s >= 7200 && s % 3600 == 0 => format!("{} hours", s / 3600),
        3600 => "1 hour".to_owned(),
        60..120 => "1 minute".to_owned(),
        s if s >= 60 => format!("{} minutes", s / 60),
        s => pace_protocol::text::count(s, "second"),
    }
}

/// `key=value` lines under `[section]` headers, as `(section, key, value)`.
#[cfg(target_os = "linux")]
fn ini(text: &str) -> Vec<(String, String, String)> {
    let mut section = String::new();
    let mut out = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        // KDE writes nested groups as `[AC][SuspendAndShutdown]`.
        if line.starts_with('[') && line.ends_with(']') {
            section = line.to_owned();
        } else if let Some((key, value)) = line.split_once('=') {
            out.push((
                section.clone(),
                key.trim().to_owned(),
                value.trim().to_owned(),
            ));
        }
    }
    out
}

/// The files of a configuration, in the order they are read: drop-in
/// directories sorted by name, then the main files.
#[cfg(target_os = "linux")]
fn files(dirs: &[&str], mains: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for dir in dirs {
        let mut found: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "conf"))
            .collect();
        found.sort();
        out.extend(found.iter().filter_map(|p| std::fs::read_to_string(p).ok()));
    }
    out.extend(mains.iter().filter_map(|m| std::fs::read_to_string(m).ok()));
    out
}

/// The last value of `key` in `section` across `texts`.
#[cfg(target_os = "linux")]
fn setting(texts: &[String], section: &str, key: &str) -> Option<String> {
    texts
        .iter()
        .flat_map(|t| ini(t))
        .filter(|(s, k, _)| s == section && k == key)
        .map(|(_, _, v)| v)
        .next_back()
}

#[cfg(target_os = "linux")]
pub fn sleep() -> Finding {
    let masked = |unit: &str| {
        output("systemctl", &["show", unit, "-p", "LoadState", "--value"])
            .is_some_and(|s| s.trim() == "masked")
    };
    if masked("sleep.target") || masked("suspend.target") {
        return Finding {
            ok: true,
            detail: "sleep is off for the whole machine".to_owned(),
            fix: None,
        };
    }
    let leaves = |action: &str| {
        matches!(
            action,
            "suspend" | "hibernate" | "hybrid-sleep" | "suspend-then-hibernate" | "poweroff"
        )
    };
    // Each thing that puts it to sleep: who, after how long, and what to
    // change.
    let mut found: Vec<(String, String)> = Vec::new();

    let logind = files(
        &[
            "/usr/lib/systemd/logind.conf.d",
            "/etc/systemd/logind.conf.d",
        ],
        &["/etc/systemd/logind.conf"],
    );
    if let Some(action) = setting(&logind, "[Login]", "IdleAction").filter(|a| leaves(a)) {
        let secs = setting(&logind, "[Login]", "IdleActionSec")
            .and_then(|s| s.trim_end_matches('s').parse::<u64>().ok())
            .unwrap_or(30 * 60);
        found.push((
            format!("logind goes to {action} after {} idle", after(secs)),
            "Set IdleAction=ignore in /etc/systemd/logind.conf.".to_owned(),
        ));
    }

    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_uppercase();
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".config")));
    let kde_file = config.as_ref().map(|c| c.join("powerdevilrc"));
    if desktop.contains("KDE") || kde_file.as_ref().is_some_and(|f| f.exists()) {
        // Plasma 6 sleeps after 15 minutes idle on AC unless told not to.
        let text: Vec<String> = kde_file
            .and_then(|f| std::fs::read_to_string(f).ok())
            .into_iter()
            .collect();
        let section = "[AC][SuspendAndShutdown]";
        let action = setting(&text, section, "AutoSuspendAction")
            .and_then(|a| a.parse::<u32>().ok())
            .unwrap_or(1);
        let secs = setting(&text, section, "AutoSuspendIdleTimeoutSec")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(15 * 60);
        // 1 sleep, 2 hibernate, 4 hybrid sleep, 8 shut down.
        if action & 0b1111 != 0 {
            found.push((
                format!("KDE Plasma sleeps after {} idle", after(secs)),
                "In System Settings, Power Management, set When Inactive (on AC) to Do Nothing."
                    .to_owned(),
            ));
        }
    }
    if desktop.contains("GNOME") || desktop.contains("UNITY") {
        let schema = "org.gnome.settings-daemon.plugins.power";
        let kind = output("gsettings", &["get", schema, "sleep-inactive-ac-type"]);
        let secs = output("gsettings", &["get", schema, "sleep-inactive-ac-timeout"])
            .and_then(|s| s.split_whitespace().last()?.parse::<u64>().ok());
        if let (Some(kind), Some(secs)) = (kind, secs) {
            let kind = kind.trim().trim_matches('\'');
            if secs > 0 && leaves(kind) {
                found.push((
                    format!("GNOME sleeps after {} idle", after(secs)),
                    "In Settings, Power, turn off Automatic Suspend when plugged in.".to_owned(),
                ));
            }
        }
    }

    if found.is_empty() {
        return Finding {
            ok: true,
            detail: "doesn't sleep on its own".to_owned(),
            fix: None,
        };
    }
    let (whats, fixes): (Vec<String>, Vec<String>) = found.into_iter().unzip();
    Finding {
        ok: false,
        detail: whats.join("; "),
        fix: Some(fixes.join(" ")),
    }
}

/// The user the display manager signs in by itself, and how to turn that
/// on in it.
#[cfg(target_os = "linux")]
fn autologin() -> (Option<String>, &'static str) {
    let active = std::fs::read_link("/etc/systemd/system/display-manager.service")
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let nonempty = |v: Option<String>| v.filter(|v| !v.is_empty());
    let sddm = || {
        nonempty(setting(
            &files(
                &["/usr/lib/sddm/sddm.conf.d", "/etc/sddm.conf.d"],
                &["/etc/sddm.conf"],
            ),
            "[Autologin]",
            "User",
        ))
    };
    let plasma = || {
        nonempty(setting(
            &files(&["/etc/plasmalogin.conf.d"], &["/etc/plasmalogin.conf"]),
            "[Autologin]",
            "User",
        ))
    };
    let gdm = || {
        let texts = files(&[], &["/etc/gdm/custom.conf", "/etc/gdm3/custom.conf"]);
        setting(&texts, "[daemon]", "AutomaticLoginEnable")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"))
            .then(|| nonempty(setting(&texts, "[daemon]", "AutomaticLogin")))
            .flatten()
    };
    let lightdm = || {
        let texts = files(
            &["/etc/lightdm/lightdm.conf.d"],
            &["/etc/lightdm/lightdm.conf"],
        );
        nonempty(setting(&texts, "[Seat:*]", "autologin-user"))
            .or_else(|| nonempty(setting(&texts, "[SeatDefaults]", "autologin-user")))
    };
    const KDE: &str = "In System Settings, Login Screen, turn on automatic login.";
    if active.contains("plasmalogin") {
        (plasma(), KDE)
    } else if active.contains("sddm") {
        (sddm(), KDE)
    } else if active.contains("gdm") {
        (gdm(), "In Settings, Users, turn on Automatic Login.")
    } else if active.contains("lightdm") {
        (
            lightdm(),
            "Set autologin-user under [Seat:*] in /etc/lightdm/lightdm.conf.",
        )
    } else {
        (
            plasma().or_else(sddm).or_else(gdm).or_else(lightdm),
            "Turn on automatic login in your login screen's settings.",
        )
    }
}

/// Whether the root file system sits on an encrypted disk that asks for a
/// passphrase at startup: `Some(device)` when it does, or when that
/// cannot be ruled out.
#[cfg(target_os = "linux")]
fn disk_passphrase() -> Option<String> {
    let source = output("findmnt", &["-no", "SOURCE", "/"])?;
    let device = source.trim().split('[').next()?.to_owned();
    let types = output("lsblk", &["-s", "-no", "NAME,TYPE", &device])?;
    let crypt = types
        .lines()
        .find(|l| l.split_whitespace().last() == Some("crypt"))?
        .split_whitespace()
        .next()?
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .to_owned();
    // An entry that unlocks by a TPM, a FIDO2 key or a key file starts by
    // itself. /etc/crypttab is often readable by root only: then the
    // answer is unknown, and said so.
    let unlocks_alone = std::fs::read_to_string("/etc/crypttab").ok().map(|t| {
        t.lines()
            .map(str::split_whitespace)
            .filter_map(|mut f| Some((f.next()?, f.next()?, f.next(), f.next())))
            .filter(|(name, ..)| *name == crypt)
            .all(|(_, _, key, opts)| {
                let opts = opts.unwrap_or("");
                opts.contains("tpm2-device")
                    || opts.contains("fido2-device")
                    || key.is_some_and(|k| k != "none" && k != "-")
            })
    });
    (unlocks_alone != Some(true)).then_some(crypt)
}

#[cfg(target_os = "linux")]
pub fn after_restart() -> Finding {
    let me = user();
    if let Some(disk) = disk_passphrase() {
        return Finding {
            ok: false,
            detail: format!("the startup disk ({disk}) may ask for its passphrase"),
            fix: Some(
                "Someone must type it after each restart, unless a TPM unlocks it \
                 (systemd-cryptenroll)."
                    .to_owned(),
            ),
        };
    }
    // A system service is there before anyone signs in, and shows the
    // sign-in screen to a viewer.
    if crate::system::installed().is_some() {
        return Finding {
            ok: true,
            detail: "opens at the sign-in screen: the system service starts with the \
                     computer, and you sign in through a viewer"
                .to_owned(),
            fix: None,
        };
    }
    let (signed_in, how) = autologin();
    match signed_in {
        Some(who) if who == me => Finding {
            ok: true,
            detail: format!("signs in to {me} by itself"),
            fix: None,
        },
        Some(who) => Finding {
            ok: false,
            detail: format!("signs in to {who} by itself, not {me}"),
            fix: Some(how.to_owned()),
        },
        None => Finding {
            ok: false,
            detail: "waits at the sign-in screen".to_owned(),
            fix: Some(format!(
                "Install the system service (Keep Sharing at the Sign-In and Lock Screen in the app, or \
                 `sudo pace share on --system`; it needs the .rpm or the .deb): \
                 it then starts with the computer and you sign in through a viewer. Automatic \
                 login is the other way, and gives your desktop to anyone at the machine. \
                 {how} {POWER}"
            )),
        },
    }
}

#[cfg(windows)]
pub fn sleep() -> Finding {
    // `powercfg /query` ends each setting with its AC and then its DC
    // value, as hex; the labels are translated, the numbers are not.
    let ac = |setting: &str| {
        let text = output(
            "powercfg",
            &["/query", "SCHEME_CURRENT", "SUB_SLEEP", setting],
        )?;
        let values: Vec<u64> = text
            .lines()
            .filter_map(|l| l.split("0x").nth(1))
            .filter_map(|h| u64::from_str_radix(h.trim(), 16).ok())
            .collect();
        values.len().checked_sub(2).map(|i| values[i])
    };
    let mut found = Vec::new();
    for (setting, word) in [("STANDBYIDLE", "sleep"), ("HIBERNATEIDLE", "hibernate")] {
        match ac(setting) {
            Some(0) => {}
            Some(secs) => found.push(format!("{word}s after {} idle", after(secs))),
            None if setting == "STANDBYIDLE" => {
                return Finding {
                    ok: false,
                    detail: "cannot be checked: powercfg did not answer".to_owned(),
                    fix: None,
                };
            }
            None => {}
        }
    }
    if found.is_empty() {
        return Finding {
            ok: true,
            detail: "doesn't sleep on its own".to_owned(),
            fix: None,
        };
    }
    Finding {
        ok: false,
        detail: format!("{} while plugged in", found.join(", and ")),
        fix: Some("In Settings, System, Power, set sleep to Never when plugged in.".to_owned()),
    }
}

#[cfg(windows)]
pub fn after_restart() -> Finding {
    let winlogon = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
    let value = |name: &str| {
        let text = output("reg", &["query", winlogon, "/v", name])?;
        // `    AutoAdminLogon    REG_SZ    1`
        text.lines()
            .find(|l| l.trim_start().starts_with(name))
            .and_then(|l| l.split("REG_SZ").nth(1))
            .map(|v| v.trim().to_owned())
    };
    let me = user();
    // Tailscale on Windows runs only while someone is signed in, unless
    // it is set to run unattended.
    let unattended = pace_network::tailscale::here().and_then(|api| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?
            .block_on(api.unattended())
            .ok()
            .flatten()
    });
    let tailscale = match unattended {
        Some(false) => Some(
            "Turn on Run Unattended in Tailscale's settings: without it, Tailscale stops \
             whenever nobody is signed in.",
        ),
        _ => None,
    };
    // Installed as a service, the host starts with Windows and a viewer
    // signs in at the sign-in screen: nothing has to sign in by itself.
    if crate::windows::winservice::installed() {
        return match tailscale {
            None => Finding {
                ok: true,
                detail: "opens at the sign-in screen: the service starts with Windows, and \
                         you sign in through a viewer"
                    .to_owned(),
                fix: None,
            },
            Some(tailscale) => Finding {
                ok: false,
                detail: "the service starts with Windows, but Tailscale stops when nobody is \
                         signed in"
                    .to_owned(),
                fix: Some(tailscale.to_owned()),
            },
        };
    }
    let autologon = value("AutoAdminLogon").is_some_and(|v| v == "1");
    let who = value("DefaultUserName").unwrap_or_default();
    let fix_autologon = format!(
        "Install the host as a service (`pace share on` from an administrator's \
         prompt, or Keep Sharing at the Sign-In and Lock Screen in the app): it then starts with Windows and you sign \
         in through a viewer. Automatic sign-in is the other way, and gives your desktop to \
         anyone at the machine. {POWER}"
    );
    // A Microsoft account signs in by its email, which cannot be matched to
    // the local account's name: taken as this user.
    let mine = who.eq_ignore_ascii_case(&me) || who.contains('@');
    match (autologon, mine, tailscale) {
        (true, true, None) => Finding {
            ok: true,
            detail: format!("signs in to {me} by itself"),
            fix: None,
        },
        (true, true, Some(tailscale)) => Finding {
            ok: false,
            detail: "Tailscale stops when nobody is signed in".to_owned(),
            fix: Some(tailscale.to_owned()),
        },
        (true, false, _) => Finding {
            ok: false,
            detail: format!("signs in to {who} by itself, not {me}"),
            fix: Some(fix_autologon),
        },
        (false, _, tailscale) => Finding {
            ok: false,
            detail: "waits at the sign-in screen".to_owned(),
            fix: Some(match tailscale {
                Some(t) => format!("{fix_autologon} {t}"),
                None => fix_autologon,
            }),
        },
    }
}

/// `pmset -g`'s value for `name`, such as `sleep` or `autorestart`.
#[cfg(target_os = "macos")]
fn pmset(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|l| {
        let mut words = l.split_whitespace();
        if words.next()? != name {
            return None;
        }
        words.next()?.parse().ok()
    })
}

#[cfg(target_os = "macos")]
pub fn sleep() -> Finding {
    let Some(text) = output("pmset", &["-g"]) else {
        return Finding {
            ok: false,
            detail: "cannot be checked: pmset did not answer".to_owned(),
            fix: None,
        };
    };
    // `pmset disablesleep 1` (shown as SleepDisabled) keeps the whole
    // system awake whatever the idle timer says.
    if pmset(&text, "SleepDisabled") == Some(1) {
        return Finding {
            ok: true,
            detail: "doesn't sleep: sleep is turned off for the whole system (SleepDisabled)"
                .to_owned(),
            fix: None,
        };
    }
    match pmset(&text, "sleep") {
        Some(0) => Finding {
            ok: true,
            detail: "doesn't sleep on its own".to_owned(),
            fix: None,
        },
        Some(minutes) => Finding {
            ok: false,
            detail: format!("sleeps after {} idle", after(minutes * 60)),
            fix: Some(
                "In System Settings, Energy (on a laptop, Battery, Options), turn on Prevent \
                 automatic sleeping when the display is off."
                    .to_owned(),
            ),
        },
        None => Finding {
            ok: false,
            detail: "cannot be checked: pmset did not say".to_owned(),
            fix: None,
        },
    }
}

#[cfg(target_os = "macos")]
pub fn after_restart() -> Finding {
    let me = user();
    if output("fdesetup", &["status"]).is_some_and(|s| s.contains("is On")) {
        return Finding {
            ok: false,
            detail: "FileVault asks for a password at startup".to_owned(),
            fix: Some("Someone must type it after each restart while FileVault is on.".to_owned()),
        };
    }
    let who = output(
        "defaults",
        &[
            "read",
            "/Library/Preferences/com.apple.loginwindow",
            "autoLoginUser",
        ],
    )
    .map(|s| s.trim().to_owned())
    .filter(|s| !s.is_empty());
    let power = output("pmset", &["-g"]).and_then(|t| pmset(&t, "autorestart"));
    let fix_login = "In System Settings, Users & Groups, set Automatically Log In As to this \
                     user. Anyone at the Mac then gets your desktop.";
    match who {
        Some(who) if who == me && power != Some(0) => Finding {
            ok: true,
            detail: format!("logs in to {me} by itself"),
            fix: None,
        },
        Some(who) if who == me => Finding {
            ok: false,
            detail: "stays off after a power cut".to_owned(),
            fix: Some(
                "In System Settings, Energy, turn on Start up automatically after a power \
                 failure."
                    .to_owned(),
            ),
        },
        Some(who) => Finding {
            ok: false,
            detail: format!("logs in to {who} by itself, not {me}"),
            fix: Some(fix_login.to_owned()),
        },
        None => Finding {
            ok: false,
            detail: "waits at the login window".to_owned(),
            fix: Some(fix_login.to_owned()),
        },
    }
}

/// How to turn Wake-on-LAN on for `adapter`, in this system's words.
fn turn_on(adapter: &str) -> String {
    let system = if cfg!(windows) {
        format!(
            "then in Device Manager, open {adapter}'s Properties: on Power Management, check \
             Allow this device to wake the computer and Only allow a magic packet to wake the \
             computer, and on Advanced set Wake on Magic Packet to Enabled."
        )
    } else if cfg!(target_os = "macos") {
        "then in System Settings, Energy (on a laptop, Battery, Options), turn on Wake for \
         network access."
            .to_owned()
    } else {
        format!(
            "then turn it on in Linux: `sudo ethtool -s {adapter} wol g`, kept across restarts \
             with `nmcli connection modify <connection> 802-3-ethernet.wake-on-lan magic`."
        )
    };
    format!(
        "Turn on Wake-on-LAN in the firmware (often Power, Wake on LAN or Power On by PCI-E), \
         {system}"
    )
}

/// The Sleep check, saying when the machine sleeps whether it can be
/// woken: Wake-on-LAN on or off for its adapters, and whether another
/// computer of the fleet (`fleet`, from the wake cards it holds) shares
/// its network to send the packet. `own` is this machine's host key.
pub fn sleep_and_wake(fleet: &FleetDir, own: Option<Fingerprint>) -> Finding {
    let mut finding = sleep();
    if finding.ok {
        return finding;
    }
    let locals = pace_network::wake::local::read();
    let connected: Vec<_> = locals.iter().filter(|l| l.address.is_some()).collect();
    let names = |list: &[&pace_network::wake::local::Local]| {
        list.iter()
            .map(|l| l.adapter.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let wakes: Vec<_> = connected
        .iter()
        .copied()
        .filter(|l| l.adapter.wake == WakeOn::On)
        .collect();
    let off: Vec<_> = connected
        .iter()
        .copied()
        .filter(|l| l.adapter.wake == WakeOn::Off && l.adapter.kind == AdapterKind::Wired)
        .collect();
    let unknown: Vec<_> = connected
        .iter()
        .copied()
        .filter(|l| l.adapter.wake == WakeOn::Unknown)
        .collect();
    let wifi_only = !connected.is_empty()
        && connected
            .iter()
            .all(|l| l.adapter.kind == AdapterKind::Wireless);
    // Who else could send the packet: the fleet's other hosts whose last
    // card puts them on a network this machine is on now.
    let candidates = if wakes.is_empty() { &unknown } else { &wakes };
    let mut helpers: Vec<String> = pace_network::wake::known(fleet)
        .into_iter()
        .filter(|k| Some(k.host) != own)
        .filter(|k| {
            k.facts.adapters.iter().any(|theirs| {
                candidates
                    .iter()
                    .any(|mine| mine.adapter.shares_network(theirs))
            })
        })
        .map(|k| k.name)
        .collect();
    helpers.sort();
    helpers.dedup();
    let helpers_text = match helpers.as_slice() {
        [] => None,
        [one] => Some(one.clone()),
        [first @ .., last] => Some(format!("{} or {last}", first.join(", "))),
    };
    let fix = finding.fix.take().unwrap_or_default();
    let (ok, wake, wake_fix) = if connected.is_empty() {
        (
            false,
            "nothing can wake it: no network adapter is connected".to_owned(),
            None,
        )
    } else if !wakes.is_empty() {
        match &helpers_text {
            Some(h) => (
                true,
                format!(
                    "Wake-on-LAN is on ({}) and {h} on its network can wake it",
                    names(&wakes)
                ),
                None,
            ),
            None => (
                false,
                format!(
                    "Wake-on-LAN is on ({}), but no other computer of the fleet is known on its \
                     network to send the packet",
                    names(&wakes)
                ),
                Some(
                    "To wake it, another computer of the fleet on the same network has to be \
                     awake (a server, a NAS, a desktop that stays on), and both have to have \
                     been opened once while awake with this version."
                        .to_owned(),
                ),
            ),
        }
    } else if wifi_only {
        (
            false,
            format!(
                "it can't be woken: it's on Wi-Fi ({}), where waking by network is {}",
                names(&connected),
                if connected.iter().any(|l| l.adapter.wake == WakeOn::Off) {
                    "off"
                } else if connected
                    .iter()
                    .all(|l| l.adapter.wake == WakeOn::Unsupported)
                {
                    "not supported"
                } else {
                    "not known to work"
                }
            ),
            Some(
                "Connect it by cable and turn on Wake-on-LAN: most computers can't be woken \
                 over Wi-Fi."
                    .to_owned(),
            ),
        )
    } else if !off.is_empty() {
        (
            false,
            format!("it can't be woken: Wake-on-LAN is off ({})", names(&off)),
            Some(turn_on(&off[0].adapter.name)),
        )
    } else if !unknown.is_empty() {
        (
            false,
            format!(
                "whether Wake-on-LAN is on ({}) can't be read without administrator rights{}",
                names(&unknown),
                match &helpers_text {
                    Some(h) => format!("; {h} shares its network to send the packet"),
                    None => "; no other computer of the fleet is known on its network".to_owned(),
                }
            ),
            Some(turn_on(&unknown[0].adapter.name)),
        )
    } else {
        (
            false,
            format!(
                "it can't be woken: its adapters ({}) don't support Wake-on-LAN",
                names(&connected)
            ),
            None,
        )
    };
    finding.ok = ok;
    finding.detail = format!("{}; {wake}", finding.detail);
    finding.fix = match (ok, wake_fix) {
        (true, _) => None,
        (false, Some(w)) if !fix.is_empty() => {
            Some(format!("{fix} Or, to wake it when it sleeps: {w}"))
        }
        (false, Some(w)) => Some(w),
        (false, None) if fix.is_empty() => None,
        (false, None) => Some(fix),
    };
    finding
}
