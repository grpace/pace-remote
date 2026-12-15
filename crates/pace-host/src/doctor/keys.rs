//! Where the keys are kept: this computer's, the fleet's root key, and who
//! could read them.

use super::*;

/// What a machine that holds the root key and lets others run commands
/// here gives away, as `pace status` also says it.
pub(super) fn root_key_exposure(
    data_dir: &Path,
    fleet: &pace_network::fleet::FleetDir,
) -> Option<Check> {
    let settings = crate::settings::in_force(data_dir);
    if !settings.bool("ssh") {
        return None;
    }
    // A key that asks for its person is not taken by reading files: the
    // warning is for one that signs unasked (`fleet_key` says which).
    if fleet.root_key_presence() != Some(pace_network::keystore::Presence::Unasked) {
        return None;
    }
    Some(Check {
        name: "Fleet Key on a Shared Computer",
        purpose: "Keeping the fleet key from anyone who runs commands here",
        ok: false,
        required: false,
        detail: "this computer holds the fleet key and has SSH on: anyone who can run commands \
                 here as this user (an SSH login, an AI agent on a device of the fleet) can read \
                 it and take over the fleet"
            .to_owned(),
        fix: Some(
            "Put the key behind you (`pace admin protect`), manage the fleet from a device that \
             doesn't share, or keep SSH off on this computer (`pace share set ssh off`)."
                .to_owned(),
        ),
    })
}

/// Where this host's key is kept, when it has one of its own: a store
/// the system has for keys, or a file with the reason no store took it.
/// A copy of the disk carries a key in a file and not one a TPM or the
/// Secure Enclave seals.
pub(super) fn key_storage(data_dir: &Path) -> Option<Check> {
    let path = pace_network::machine::host_key_path(data_dir);
    let identity = pace_network::Identity::load_for(&path, pace_network::KeyUse::Host).ok()??;
    let kept = identity.kept();
    let in_file = kept.store == pace_network::Store::File;
    let name = "Key Storage";
    let purpose = "Keeping this computer's key off a copy of its disk";
    #[cfg(target_os = "macos")]
    let macs_root = crate::system::my_uid() == 0;
    #[cfg(not(target_os = "macos"))]
    let macs_root = false;
    Some(match &kept.why {
        _ if !in_file => Check {
            name,
            purpose,
            ok: true,
            required: false,
            detail: format!(
                "{} ({})",
                kept.store.name(),
                if kept.store.hardware() {
                    "a copy of this disk doesn't carry the key"
                } else {
                    "the key is encrypted for this account, and software reads it"
                }
            ),
            fix: None,
        },
        None if in_file && macs_root => Check {
            name,
            purpose,
            ok: true,
            required: false,
            detail: "a file only root can read: a Mac's system service doesn't seal its key, so \
                     that turning it off can give the key back"
                .to_owned(),
            fix: None,
        },
        // Asked for: a stand-in machine, or `PACE_KEY_STORE=file`.
        None => Check {
            name,
            purpose,
            ok: true,
            required: false,
            detail: "a file, as this computer was told to keep it".to_owned(),
            fix: None,
        },
        Some(why) => Check {
            name,
            purpose,
            ok: false,
            required: false,
            detail: format!("a file only this account can read, because {why}"),
            fix: Some(
                if cfg!(target_os = "linux") {
                    "Anyone who copies this account's files, or a backup of them, has this \
                     computer's key. Where the computer has a TPM, it seals the key once this \
                     account may use it: `sudo usermod -aG tss $USER`, then sign in again. Pace \
                     Remote's key isn't put in your keyring: a locked keyring would keep Pace \
                     Remote from starting with nobody there."
                } else {
                    "Anyone who copies this account's files, or a backup of them, has this \
                     computer's key. The key moves into the system's store by itself the next \
                     time Pace Remote starts and the store answers."
                }
                .to_owned(),
            ),
        },
    })
}

/// On a device that manages its fleet: whether the fleet's root key
/// asks for its person before it signs. One that does not signs for any
/// program running as this account, an AI agent included.
pub(super) fn fleet_key(fleet: &pace_network::fleet::FleetDir) -> Option<Check> {
    use pace_network::keystore::Presence;
    if !fleet.has_root_key() {
        return None;
    }
    let name = "Fleet Key";
    let purpose = "Asking you before this device changes your fleet";
    let kept = fleet.root_key_kept().map_or("", |s| s.says());
    Some(match fleet.root_key_presence()? {
        Presence::System(store) => Check {
            name,
            purpose,
            ok: true,
            required: false,
            detail: format!(
                "{} asks for you each time, for Pace Remote alone ({kept})",
                store.name()
            ),
            fix: None,
        },
        Presence::Passphrase => Check {
            name,
            purpose,
            ok: true,
            required: false,
            detail: format!("your passphrase is asked for each time (kept {kept})"),
            fix: None,
        },
        Presence::Unasked => Check {
            name,
            purpose,
            ok: false,
            required: false,
            detail: format!(
                "this device signs changes to your fleet without asking you (the key is kept \
                 {kept})"
            ),
            fix: Some(
                "Anything running as this account, an AI agent included, can add a device to your \
                 fleet. Run `pace admin protect` in a terminal, or Protect the Fleet Key in the \
                 app, to put the key behind you. On a computer nobody sits at there is nobody to \
                 ask: manage the fleet from a device you carry instead."
                    .to_owned(),
            ),
        },
    })
}

pub(super) fn device_key(data_dir: &Path) -> Check {
    let path = pace_network::machine::host_key_path(data_dir);
    let purpose = "Proving this computer's identity to devices";
    // The Windows service holds it, away from its owner's programs.
    #[cfg(windows)]
    if let Some(service) = pace_network::machine::system_service()
        && pace_network::machine::dir().is_some_and(|machine| path.starts_with(machine))
    {
        return Check {
            name: "Device Key",
            purpose,
            ok: true,
            required: true,
            detail: format!(
                "{} is held by the service, in a folder only the system account and \
                 administrators can read: no program running unelevated, and no agent with a \
                 shell here, can read it or replace it",
                service.host_key
            ),
            fix: None,
        };
    }
    // A system service holds it, away from every other account.
    #[cfg(unix)]
    if !pace_network::Identity::exists(&path)
        && let Some(status) = crate::system::install::status()
    {
        return Check {
            name: "Device Key",
            purpose,
            ok: true,
            required: true,
            detail: format!(
                "{} is held by the system service, in a folder only the service can read: no \
                 program of yours, and no agent with a shell here, can read it or replace it",
                status.host_key
            ),
            fix: None,
        };
    }
    #[cfg(windows)]
    if path.exists() {
        return match pace_network::key_file_readers(&path) {
            Ok(others) if others.is_empty() => Check {
                name: "Device Key",
                purpose,
                ok: true,
                required: true,
                detail: match pace_network::machine::dir() {
                    Some(machine) if path.starts_with(&machine) => format!(
                        "{} (only the system account, administrators and the account that \
                         installed the service can read it)",
                        path.display()
                    ),
                    _ => format!("{} (only this user can read it)", path.display()),
                },
                fix: None,
            },
            Ok(others) => Check {
                name: "Device Key",
                purpose,
                ok: false,
                required: true,
                detail: format!(
                    "{} (also readable by {})",
                    path.display(),
                    others.join(", ")
                ),
                fix: Some(format!(
                    "Other accounts can read the key. In a command prompt run \
                     `icacls \"{}\" /inheritance:r /grant:r \"%USERNAME%:F\"`.",
                    path.display()
                )),
            },
            Err(e) => Check {
                name: "Device Key",
                purpose,
                ok: false,
                required: true,
                detail: format!("{}: can't read its access list: {e}", path.display()),
                fix: None,
            },
        };
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(&path) {
            let mode = meta.permissions().mode() & 0o777;
            let private = mode & 0o077 == 0;
            return Check {
                name: "Device Key",
                purpose,
                ok: private,
                required: true,
                detail: format!("{} (mode {mode:o})", path.display()),
                fix: (!private).then(|| {
                    format!(
                        "Other users can read the key. Run `chmod 600 {}`.",
                        path.display()
                    )
                }),
            };
        }
    }
    // Kept in one of the system's stores: opened, since a store that no
    // longer has the key (a folder restored onto another computer, a
    // TPM that was cleared) is what stops a host from starting.
    match pace_network::Identity::load_for(&path, pace_network::KeyUse::Host) {
        Ok(Some(identity)) => Check {
            name: "Device Key",
            purpose,
            ok: true,
            required: true,
            detail: format!(
                "{} is kept {}",
                identity.fingerprint(),
                identity.kept().store.says()
            ),
            fix: None,
        },
        Ok(None) => Check {
            name: "Device Key",
            purpose,
            ok: false,
            required: true,
            detail: format!("no key yet at {}", path.display()),
            fix: None,
        },
        Err(e) => Check {
            name: "Device Key",
            purpose,
            ok: false,
            required: true,
            detail: e.to_string(),
            fix: None,
        },
    }
}
