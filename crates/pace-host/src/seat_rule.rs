//! `pace share controllers on|off`: the udev rule that lets the person at
//! this computer create virtual controllers (Linux).
//!
//! A host that is not the system service makes a viewer's controller
//! through `/dev/uinput`, and a DualShock 4 through `/dev/uhid`, which
//! only root may open unless a rule gives them to someone. The rule here
//! tags both `uaccess`, so the system gives them to whoever holds the
//! active seat session. That grant reaches every account that signs in
//! at this computer, Pace Remote's or not, and a program that opened
//! either device keeps it after its owner signs out or switches away:
//! the system takes back only the right to open it again. So no package
//! installs this rule: an administrator turns it on, here, for a
//! computer whose controllers are shared. The system service needs none
//! of it (its root keeper hands it the devices for the owner's session
//! alone), and the packaged rule (60-pace-remote-controllers.rules)
//! touches only the devices a host has made.

use anyhow::{Context, bail};
use std::path::{Path, PathBuf};

/// The rule's file in the folder of rules an administrator adds.
const FILE: &str = "60-pace-remote-seat.rules";

const RULE: &str = "\
# Pace Remote (`pace share controllers on`): lets whoever holds the active
# seat session create virtual game controllers (/dev/uinput) and the
# DualShock 4 a viewer's controller becomes (/dev/uhid), so a host that is
# not the system service can offer viewers' controllers to games here.
# Every account that signs in at this computer gets the same right, and a
# program that opened either device keeps it after its account signs out
# or switches away. `pace share controllers off` removes this file.
KERNEL==\"uinput\", SUBSYSTEM==\"misc\", TAG+=\"uaccess\", OPTIONS+=\"static_node=uinput\"
KERNEL==\"uhid\", SUBSYSTEM==\"misc\", TAG+=\"uaccess\", OPTIONS+=\"static_node=uhid\"
# The same as the packages' 60-pace-remote-controllers.rules, for a copy
# that has none (the AppImage): the devices a host made, and only those.
SUBSYSTEM==\"hidraw\", ATTRS{uevent}==\"*HID_PHYS=paceremote/virtual-gamepad*\", TAG+=\"uaccess\"
SUBSYSTEM==\"input\", KERNEL==\"event*\", ENV{ID_INPUT_ACCELEROMETER}==\"1\", ATTRS{uevent}==\"*HID_PHYS=paceremote/virtual-gamepad*\", TAG+=\"uaccess\"
SUBSYSTEM==\"input\", ATTRS{phys}==\"paceremote/virtual-gamepad\", ENV{LIBINPUT_IGNORE_DEVICE}=\"1\"
SUBSYSTEM==\"input\", ATTRS{uevent}==\"*HID_PHYS=paceremote/virtual-gamepad*\", ENV{LIBINPUT_IGNORE_DEVICE}=\"1\"
";

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Switch {
    /// Install the rule.
    On,
    /// Remove it.
    Off,
    /// Say whether it is installed, and whether this account can make
    /// controllers.
    Status,
}

/// Where the rule goes: the system's folder, or, for a change under the
/// stand-in guard, only the folder a trial names.
fn folder(trial: Option<&Path>, changes: bool) -> anyhow::Result<PathBuf> {
    match (
        std::env::var_os("PACE_STANDIN_ONLY").is_some() && changes,
        trial,
    ) {
        (_, Some(dir)) => Ok(dir.to_owned()),
        (true, None) => bail!(
            "refused with PACE_STANDIN_ONLY set: this changes the computer's own device rules. \
             For a trial, name a folder with --rules-dir"
        ),
        (false, None) => Ok(PathBuf::from("/etc/udev/rules.d")),
    }
}

pub fn command(switch: Switch, trial: Option<&Path>) -> anyhow::Result<()> {
    let dir = folder(trial, switch != Switch::Status)?;
    let path = dir.join(FILE);
    let real = trial.is_none();
    if switch != Switch::Status && real && crate::system::my_uid() != 0 {
        let word = if switch == Switch::On { "on" } else { "off" };
        bail!(
            "this changes the computer's device rules, which takes an administrator: run \
             `sudo pace share controllers {word}`"
        );
    }
    match switch {
        Switch::On => {
            let part = dir.join(format!(".{FILE}.part"));
            std::fs::write(&part, RULE)
                .with_context(|| format!("can't write {}", part.display()))?;
            std::fs::rename(&part, &path)
                .with_context(|| format!("can't put {} in place", path.display()))?;
            if real {
                reload();
            }
            println!(
                "Controllers: on. Whoever is signed in at this computer may now create virtual \
                 controllers, so a host that is not the system service offers viewers' \
                 controllers to games here ({}). Every account that signs in here gets the \
                 same right; `sudo pace share controllers off` takes it away.",
                path.display()
            );
        }
        Switch::Off => {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    println!("Controllers: already off (there is no {}).", path.display());
                    return Ok(());
                }
                Err(e) => {
                    return Err(e).with_context(|| format!("can't remove {}", path.display()));
                }
            }
            if real {
                reload();
            }
            println!(
                "Controllers: off. Removed {}: from the next restart nobody signed in here is \
                 given the devices (a right already given lasts until then). The system \
                 service's controllers are not affected.",
                path.display()
            );
        }
        Switch::Status => {
            let installed = path.is_file();
            println!(
                "The rule for controllers: {}",
                if installed {
                    format!("on ({})", path.display())
                } else {
                    "off".to_owned()
                }
            );
            let can = |device: &str| {
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(device)
                    .is_ok()
            };
            println!(
                "This account can create controllers: {} (/dev/uinput), {} (/dev/uhid)",
                if can("/dev/uinput") { "yes" } else { "no" },
                if can("/dev/uhid") { "yes" } else { "no" },
            );
        }
    }
    Ok(())
}

/// Makes the change take effect now, as far as the system lets it: a
/// step that fails (no udev in a container) is left.
fn reload() {
    let run = |args: &[&str]| {
        let _ = std::process::Command::new("udevadm")
            .args(args)
            .stdin(std::process::Stdio::null())
            .status();
    };
    for module in ["uinput", "uhid"] {
        let _ = std::process::Command::new("modprobe")
            .arg(module)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    run(&["control", "--reload"]);
    run(&["trigger", "--name-match=uinput", "--name-match=uhid"]);
}
