//! `pace doctor`: checks everything the host depends on and says, in
//! words, what works, what does not, and what to do about it. The same
//! checks back the setup checklist in the app, `--json` makes them
//! readable to a script or an agent here, and `--for-ai` says what is
//! wrong with no names or addresses, to paste elsewhere.

use crate::{
    encode::{EncoderConfig, Found, OpenH264, hardware_hint},
    platform::Screen,
};
use serde::Serialize;
use std::path::Path;

mod encoders;
mod keys;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod network;
mod permissions;
#[cfg(windows)]
mod windows;

use encoders::*;
use keys::*;
#[cfg(target_os = "linux")]
use linux::*;
#[cfg(target_os = "macos")]
use macos::*;
use network::*;
pub use permissions::print as print_permissions;
#[cfg(windows)]
use windows::*;

/// Warnings about who can get into this machine or the fleet. In `--json`
/// they carry `"security": true`, and the app never lets them be hidden:
/// what they report can grow worse later (SSH turned on) with nothing new
/// to see.
const SECURITY: &[&str] = &["Fleet Key on a Shared Computer", "Tailscale Tags"];

#[derive(Serialize)]
struct Check {
    name: &'static str,
    /// What this is needed for.
    purpose: &'static str,
    ok: bool,
    /// Whether the host can run at all without it.
    required: bool,
    detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    fix: Option<String>,
}

/// The fleet a host is in, as far as the doctor reports it.
pub struct FleetSummary {
    pub id: String,
    pub version: u64,
    /// Devices the roster lets view.
    pub viewers: usize,
    /// Whether this machine's fleet directory holds the root key.
    pub root_key_here: bool,
    /// The roster removed this host: what happened, in words.
    pub removed: Option<String>,
}

/// Outside a fleet nobody may connect.
fn no_fleet() -> Check {
    Check {
        name: "Fleet",
        purpose: "Deciding which devices may connect",
        ok: false,
        required: false,
        detail: "this computer is in no fleet, so no device may connect yet".to_owned(),
        fix: Some(
            "Create a fleet (`pace create`, or Create a Fleet in the app), or join one: \
             `pace join --share`, and type the code it shows on an admin device."
                .to_owned(),
        ),
    }
}

/// How the checks are printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Print {
    /// A line each, with what fixes it, for the person here.
    Words,
    /// Everything, for a script or an agent on this computer.
    Json,
    /// What is wrong, with no names or addresses, to paste into an
    /// assistant or a bug report (`pace_cli::for_ai`).
    ForAi,
}

impl Print {
    /// As the command's flags ask.
    pub fn of(json: bool, for_ai: bool) -> Self {
        match (for_ai, json) {
            (true, _) => Self::ForAi,
            (_, true) => Self::Json,
            _ => Self::Words,
        }
    }
}

/// Runs every check and prints the result. Returns whether everything the
/// host requires is in place.
pub fn run(
    screen: &Screen,
    data_dir: &Path,
    fleet: Option<FleetSummary>,
    fleet_dir: &pace_network::fleet::FleetDir,
    own: Option<pace_network::Fingerprint>,
    print: Print,
) -> anyhow::Result<bool> {
    // Which Tailscale this computer uses is its folder's choice: the
    // app's, or the one built into Pace Remote.
    pace_network::tailnet::set_home(
        pace_network::machine::admin_tailnet()
            .unwrap_or_else(|| pace_network::tailnet::home_beside(fleet_dir.path())),
    );
    let mut checks = tailscale(data_dir)?;
    checks.push(reached(data_dir));
    checks.push(guests_on_ipv6());
    #[cfg(target_os = "macos")]
    checks.extend(screen_and_input(screen, data_dir));
    #[cfg(not(target_os = "macos"))]
    checks.extend(screen_and_input(screen));
    #[cfg(windows)]
    checks.push(firewall_check(data_dir));
    #[cfg(target_os = "macos")]
    checks.push(mac_firewall(data_dir));
    #[cfg(target_os = "linux")]
    checks.push(linux_firewall(data_dir));
    #[cfg(target_os = "linux")]
    checks.extend(wifi());
    #[cfg(windows)]
    checks.push(marks());
    let (encoder_checks, gpu_encoders) = encoders();
    checks.extend(encoder_checks);
    checks.push(audio());
    #[cfg(target_os = "macos")]
    checks.push(mac_microphone());
    checks.push(gamepads());
    #[cfg(target_os = "linux")]
    checks.push(playstation_pads(data_dir));
    checks.extend(screens(screen));
    #[cfg(windows)]
    checks.push(display_driver());

    // The roster decides who connects.
    if let Some(fleet) = fleet {
        if fleet.root_key_here
            && let Some(check) = root_key_exposure(data_dir, fleet_dir)
        {
            checks.push(check);
        }
        if let Some(removed) = &fleet.removed {
            checks.push(Check {
                name: "Fleet",
                purpose: "Deciding which devices may connect",
                ok: false,
                required: true,
                detail: format!(
                    "{removed}. Its keys no longer share or open anything in that fleet: every \
                     device turns them away, and this computer turns away every connection"
                ),
                fix: Some(
                    "To share again, join as a new device: `pace leave`, then `pace join --share`, \
                     and type the code it shows on an admin device. Or leave the fleet's files \
                     behind with `pace leave` alone."
                        .to_owned(),
                ),
            });
        } else {
            checks.push(Check {
                name: "Fleet",
                purpose: "Deciding which devices may connect",
                ok: fleet.viewers > 0,
                required: false,
                detail: format!(
                    "in fleet {} (list version {}), {} may connect",
                    fleet.id,
                    fleet.version,
                    match fleet.viewers {
                        0 => "no viewing device yet".to_owned(),
                        1 => "1 viewing device".to_owned(),
                        n => format!("{n} viewing devices"),
                    }
                ),
                fix: (fleet.viewers == 0).then(|| {
                    "On the device to add, choose Join a Fleet in the app (or run `pace \
                 join`), and type the code it shows on an admin device (Add, or `pace add`)."
                        .to_owned()
                }),
            });
        }
    } else {
        checks.push(no_fleet());
    }

    #[cfg(windows)]
    if let pace_network::machine::Folder::Untrusted { path, why } = pace_network::machine::folder()
    {
        // (A folder this account may not read is another account's.)
        checks.push(Check {
            name: "Service Folder",
            purpose: "Holding the key and fleet of a host installed as a service",
            ok: false,
            required: false,
            detail: format!(
                "{} looks like a service's folder, but {why}, so nothing here uses it: this \
                 computer's programs keep to their own folders",
                path.display()
            ),
            fix: Some(
                "If you didn't make it, another account may have: an administrator can look at it \
                 and delete it. `pace share on` sets it aside before it makes its own."
                    .to_owned(),
            ),
        });
    }
    checks.push(device_key(data_dir));
    checks.extend(key_storage(data_dir));
    checks.extend(fleet_key(fleet_dir));
    checks.push(service(data_dir));
    checks.push(kept_shells(fleet_dir));
    checks.extend(unattended(fleet_dir, own));
    checks.push(updates(data_dir));

    let healthy = checks.iter().all(|c| c.ok || !c.required);
    if print == Print::ForAi {
        use pace_cli::for_ai;
        let report = for_ai::Report {
            findings: Some(
                checks
                    .iter()
                    .filter(|c| !c.ok)
                    .filter_map(|c| for_ai::Finding::of(c.name, &c.detail, c.required))
                    .collect(),
            ),
            ..for_ai::Report::new(for_ai::Doing::Sharing, None)
        };
        print!("{}", report.text());
    } else if print == Print::Json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "healthy": healthy,
                "checks": checks
                    .iter()
                    .map(|c| {
                        let mut value = serde_json::to_value(c)?;
                        value["security"] = SECURITY.contains(&c.name).into();
                        // Every GPU encoder found, the driver it ran on,
                        // and how each format fared when tried just now.
                        if c.name == "Hardware Encoder" {
                            value["encoders"] = gpu_encoders.iter().map(encoder_json).collect();
                        }
                        // A missing software encoder has one action, which
                        // the app makes a button; the rest of the fix is
                        // what it says beside it.
                        let get = crate::codec::how_to_get();
                        if let Some(rest) = c.fix.as_deref().and_then(|f| f.strip_prefix(&get))
                            && c.name == "Software Encoder"
                        {
                            value["action"] = "get-openh264".into();
                            value["alternatives"] = rest.trim().into();
                        }
                        // A copy downloaded from Cisco can be removed,
                        // beside the button that got it.
                        if c.name == "Software Encoder" && crate::codec::downloaded() {
                            value["removable"] = true.into();
                        }
                        // The optional driver: the app's one button, and
                        // what to read before pressing it.
                        #[cfg(windows)]
                        if c.name == DISPLAY_DRIVER {
                            use crate::windows::display_driver as driver;
                            if driver::state() == driver::State::Absent {
                                value["action"] = "add-screens".into();
                                value["alternatives"] = driver::GUIDANCE.into();
                            } else {
                                value["action"] = "remove-screens".into();
                            }
                        }
                        Ok(value)
                    })
                    .collect::<Result<Vec<_>, serde_json::Error>>()?,
            }))?
        );
    } else {
        for check in &checks {
            let mark = match (check.ok, check.required) {
                (true, _) => "ok  ",
                (false, true) => "FAIL",
                (false, false) => "warn",
            };
            println!("[{mark}] {}: {}", check.name, check.detail);
            if check.name == "Hardware Encoder" {
                for found in &gpu_encoders {
                    println!("       {}", found.words());
                }
            }
            if let Some(fix) = &check.fix {
                println!("       {fix}");
            }
        }
        println!(
            "{}",
            if healthy {
                "Pace Remote can share this computer."
            } else {
                "Pace Remote can't share this computer until the failed checks are fixed."
            }
        );
    }
    Ok(healthy)
}

/// Capturing what the speakers play, for sessions with sound.
/// Where this computer's kept shells are held: apart from the host, so
/// they outlive its restarts, or in the host itself, where they end with
/// it. Asked of whatever answers at the holder's place now.
fn kept_shells(fleet_dir: &pace_network::fleet::FleetDir) -> Check {
    use pace_ssh::Standing;
    let standing = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map(|runtime| runtime.block_on(pace_ssh::shell_holder(fleet_dir.path())));
    let purpose = "Terminals that keep running through Pace Remote's restarts and updates";
    let how = if cfg!(target_os = "linux") {
        "a unit of its own in your service manager, or a process of its own where there is none"
    } else {
        "a process of its own, outside Pace Remote's service"
    };
    match standing {
        Ok(Standing::Apart { holder, shells }) => Check {
            name: "Running Terminals",
            purpose,
            ok: true,
            required: false,
            detail: format!(
                "{} held apart from Pace Remote, by process {} (version {}): {} an update, a \
                 restart of Pace Remote and a crash, and {} when the computer restarts or you \
                 sign out",
                match shells {
                    0 => "none now;".to_owned(),
                    1 => "1,".to_owned(),
                    n => format!("{n},"),
                },
                holder.pid,
                holder.version,
                if shells == 1 {
                    "it outlives"
                } else {
                    "they outlive"
                },
                if shells == 1 { "ends" } else { "end" },
            ),
            fix: None,
        },
        Ok(Standing::Nothing) => Check {
            name: "Running Terminals",
            purpose,
            ok: true,
            required: false,
            detail: format!(
                "none now. The first one starts a holder for them ({how}), so they outlive Pace \
                 Remote's restarts"
            ),
            fix: None,
        },
        Ok(Standing::InHost { why }) => Check {
            name: "Running Terminals",
            purpose,
            ok: false,
            required: false,
            detail: format!(
                "held in Pace Remote itself, so they end whenever it restarts (an update, its \
                 service starting again): {why}"
            ),
            fix: Some(
                "Restart Pace Remote once what stopped the holder is put right; `pace-host \
                 doctor` then says where the shells are held."
                    .to_owned(),
            ),
        },
        Ok(Standing::Wrong { why }) => Check {
            name: "Running Terminals",
            purpose,
            ok: false,
            required: false,
            detail: format!("the holder of this computer's kept shells can't be asked: {why}"),
            fix: None,
        },
        Err(e) => Check {
            name: "Running Terminals",
            purpose,
            ok: false,
            required: false,
            detail: format!("couldn't ask: {e}"),
            fix: None,
        },
    }
}

/// A screen made for a viewer, and the privacy screen: read, not tried
/// (`pace doctor screen` tries them).
fn screens(screen: &Screen) -> [Check; 2] {
    let report = crate::display::report(screen);
    let check = |name, purpose, how: Result<String, String>| {
        let ok = how.is_ok();
        Check {
            name,
            purpose,
            ok,
            required: false,
            detail: match how {
                Ok(how) => format!("Yes, {how}"),
                Err(why) => format!("No: {why}"),
            },
            fix: (!ok).then(|| {
                "Devices see this computer's own screen instead. `pace doctor screen` tries it \
                 for a few seconds and says what happened."
                    .to_owned()
            }),
        }
    };
    // On Windows the driver is a choice: a PC without it is not at fault.
    #[cfg(windows)]
    let optional = matches!(&report.made, Err(why) if why == crate::display::windows::NO_DRIVER);
    #[cfg(not(windows))]
    let optional = false;
    let mut made = check(
        "A Screen for the Device",
        "Giving a device a screen of its own size, and a computer with no monitor a screen at all",
        report.made,
    );
    if optional {
        made.ok = true;
        made.fix = None;
        made.detail = made.detail.replacen("No: ", "Optional, and not added: ", 1);
    }
    [
        made,
        check(
            "Privacy Screen",
            "Blanking this computer's own monitors while a device has it open",
            report.blank,
        ),
    ]
}

fn audio() -> Check {
    let (ok, detail) = match crate::audio::probe() {
        Ok(described) => (true, described),
        Err(e) => (false, format!("{e:#}")),
    };
    Check {
        name: "Sound",
        purpose: "Sending what this computer plays to the device",
        ok,
        required: false,
        detail,
        fix: (!ok).then(|| crate::audio::FIX.to_owned()),
    }
}

/// Virtual game controllers, for viewers' controllers.
fn gamepads() -> Check {
    let (ok, detail) = match crate::gamepad::probe() {
        Ok(described) => (true, described),
        Err(e) => (false, format!("{e:#}")),
    };
    Check {
        name: "Game Controllers",
        purpose: "Letting a device's game controller play games here",
        ok,
        required: false,
        detail,
        fix: (!ok).then(|| crate::gamepad::FIX.to_owned()),
    }
}

/// How a date some seconds away reads to a person.
fn days_from_now(unix_seconds: u64) -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    (unix_seconds as i64 - now as i64).div_euclid(86_400)
}

/// Whether the computer can be left alone: it stays awake, and comes back
/// to a desktop after a restart with nobody there.
fn unattended(
    fleet: &pace_network::fleet::FleetDir,
    own: Option<pace_network::Fingerprint>,
) -> [Check; 2] {
    let check = |name, purpose, f: crate::unattended::Finding| Check {
        name,
        purpose,
        ok: f.ok,
        required: false,
        detail: f.detail,
        fix: f.fix,
    };
    [
        check(
            "Sleep",
            "Staying reachable: a sleeping computer drops off the tailnet until something wakes \
             it",
            crate::unattended::sleep_and_wake(fleet, own),
        ),
        check(
            "After a Restart",
            "Coming back by itself after an update or a power cut",
            crate::unattended::after_restart(),
        ),
    ]
}

/// Whether the host is installed to start by itself, and is running.
fn updates(data_dir: &Path) -> Check {
    let (ok, detail, fix) = crate::update::summary(data_dir);
    Check {
        name: "Updates",
        purpose: "Keeping this computer on its channel's newest version",
        ok,
        required: false,
        detail,
        fix,
    }
}

fn service(data_dir: &Path) -> Check {
    #[cfg(unix)]
    if !crate::service::test_service()
        && let Some(status) = crate::system::install::status()
    {
        let purpose = "Starting Pace Remote by itself and keeping it running";
        return Check {
            name: "Service",
            purpose,
            // The screen is served with or without the owner's helper.
            ok: status.running,
            required: false,
            detail: match (status.running, status.helper) {
                (true, true) => format!(
                    "the system service is installed and running, for {}: it starts with \
                     the computer, before anyone signs in",
                    status.owner
                ),
                (true, false) => format!(
                    "the system service is installed and running, for {}: it starts with the \
                     computer, before anyone signs in. Their helper isn't answering yet: the \
                     screen is served; shells, files, the clipboard and sound wait for it",
                    status.owner
                ),
                (false, _) => format!(
                    "the system service is installed, for {}, and not running",
                    status.owner
                ),
            },
            fix: match (status.running, status.helper) {
                (true, true) => None,
                (true, false) if cfg!(target_os = "macos") => Some(format!(
                    "The helper starts when {} signs in; its log is \
                     /Library/Logs/Pace Remote/helper.log.",
                    status.owner
                )),
                (true, false) => Some(format!(
                    "As {}: systemctl --user status {}",
                    status.owner,
                    crate::system::install::HELPER_UNIT
                )),
                (false, _) if cfg!(target_os = "macos") => Some(
                    "See `pace share` and its log, /Library/Logs/Pace Remote/host.log.".to_owned(),
                ),
                (false, _) => Some(
                    "See `pace share` and its logs (journalctl -u \
                     pace-host-system.service)."
                        .to_owned(),
                ),
            },
        };
    }
    let health = crate::service::health(data_dir);
    let mut detail = match (health.installed, health.running) {
        (false, _) => "not installed: Pace Remote runs only while `pace share now` does".to_owned(),
        (true, true) => "installed and running".to_owned(),
        (true, false) => "installed, not running".to_owned(),
    };
    for note in &health.notes {
        detail.push_str(". ");
        detail.push_str(note.trim_end_matches('.'));
    }
    // A service that starts another copy: the app moves it to the copy
    // it is opened from, unless this one can't stay where it is.
    let other = crate::service::other_copy();
    let fix = match (health.installed, health.running) {
        _ if other.is_some() => Some(follow_fix()),
        (false, _) => Some("To start Pace Remote by itself: pace share on".to_owned()),
        (true, true) => None,
        (true, false) => Some(format!(
            "See `pace share` and the logs ({}). Last error: {}",
            health.logs,
            health.last_error.as_deref().unwrap_or("none logged")
        )),
    };
    Check {
        name: "Service",
        purpose: "Starting Pace Remote by itself and keeping it running",
        ok: health.installed && health.running && other.is_none(),
        required: false,
        detail,
        fix,
    }
}

/// How a service that starts another copy is pointed at this one.
fn follow_fix() -> String {
    if cfg!(target_os = "macos") {
        "Open Pace Remote from the Applications folder (drag it there from the disk image \
         first): it moves the service to itself. Or run `pace share on` with the copy you keep."
            .to_owned()
    } else {
        "Open Pace Remote from the copy you keep: it moves the service to itself. Or run \
         `pace share on` with that copy."
            .to_owned()
    }
}
