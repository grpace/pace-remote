//! The fleet operations: creating a fleet, adding hosts and viewing
//! devices, removing them, and passing the roster on. The `pace` command
//! and the desktop app (`pace-remote`) both call these; they only differ in
//! how they show the results.
//!
//! Hosts are spoken to only over the tailnet (or this machine's loopback),
//! with this machine's viewer key: there is no server in between.

pub mod activity;
pub mod for_ai;
pub mod guests;
#[cfg(target_os = "linux")]
pub mod launcher;
pub mod pictures;
pub mod reach;
pub mod recovery;
pub mod ssh_setup;
pub mod tailnet;
pub mod wake;

use anyhow::{Context, bail};
use pace_network::{
    Fingerprint, Identity,
    exchange::{self, HostStanding},
    fleet::{Fleet, FleetDir, Member, Role, RootKey, Roster, valid_name},
};
use pace_protocol::control::Purpose;
use std::{
    future::Future,
    net::SocketAddr,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    time::Duration,
};

pub use pace_update::appimage::Lasting;

mod door;
mod groups;
mod join;
mod paths;
mod resolve;
mod root_key;
mod setup;
mod sync;

pub use door::*;
pub use groups::*;
pub use join::*;
pub use paths::*;
pub use resolve::*;
pub use root_key::*;
pub use setup::*;
pub use sync::*;

/// Now, in seconds since the Unix epoch.
pub fn now_secs() -> u64 {
    pace_protocol::now_micros() / 1_000_000
}

/// A member name: the one given, or this computer's name.
pub fn member_name(name: Option<String>) -> anyhow::Result<String> {
    let name = name.unwrap_or_else(hostname);
    anyhow::ensure!(
        valid_name(&name),
        "{name:?} can't name a device; choose one with --name (1 to 32 letters, digits, '.', '-' \
         or '_')"
    );
    Ok(name)
}

/// The fleet's name for what a person typed: as typed when it is already a
/// valid name ("Workstation"), else made one ("Sam's iPhone" becomes
/// sams-iphone). `None` when nothing in it can make a name.
pub fn slug(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if valid_name(typed) {
        return Some(typed.to_owned());
    }
    let mut name: String = typed
        .chars()
        // "Sam's" is sams, not sam-s.
        .filter(|c| !matches!(c, '\'' | '\u{2019}'))
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    // "iPad Pro 13-inch (M5)" becomes ipad-pro-13-inch-m5, not ...--m5.
    while name.contains("--") {
        name = name.replace("--", "-");
    }
    let name: String = name.trim_matches('-').chars().take(32).collect();
    let name = name.trim_end_matches('-').to_owned();
    valid_name(&name).then_some(name)
}

/// What a person typed as a device's name, as the fleet keeps it: its name
/// (what addresses and `ssh` use) and, when the typed words say more, the
/// label every app shows ("Mom's iPhone", moms-iphone). `None` gives this
/// computer's name and no label.
pub fn named(typed: Option<String>) -> anyhow::Result<(String, Option<String>)> {
    let Some(typed) = typed.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()) else {
        return Ok((member_name(None)?, None));
    };
    let name = slug(&typed).ok_or_else(|| {
        anyhow::anyhow!(
            "{typed:?} can't name a device; use letters or digits (up to 32 of them in its \
             address)"
        )
    })?;
    let label = pace_network::fleet::valid_label(&typed)
        .then_some(typed)
        .filter(|t| *t != name);
    Ok((name, label))
}

/// The address to keep for a device: its IPv4 tailnet address, else its
/// first.
pub fn tailnet_ip(addresses: &[std::net::IpAddr]) -> Option<std::net::IpAddr> {
    addresses
        .iter()
        .find(|a| a.is_ipv4())
        .or(addresses.first())
        .copied()
}

/// This device's own tailnet address, from its Tailscale (the app's or
/// the one built in), when it runs.
pub async fn own_tailnet_ip() -> Option<std::net::IpAddr> {
    let api = pace_network::tailscale::here()?;
    let status = api.status().await.ok()?;
    status
        .running
        .then(|| tailnet_ip(&status.me.addresses))
        .flatten()
}

/// On an admin device, keeps its own tailnet address in its roster entry,
/// so the fleet's other devices find it in Tailscale's list whatever it is
/// called there. Signs a new roster only when the address is new. Returns
/// whether it did.
pub fn note_own_tailnet(paths: &Paths, ip: std::net::IpAddr) -> anyhow::Result<bool> {
    let fleet = paths.fleet()?;
    // Something this device does by itself never asks the person for the
    // root key: where the key asks, the address is noted only while a
    // change of theirs has it open.
    if !paths.fleet.root_key_opens_unasked() {
        return Ok(false);
    }
    let own = paths.viewer()?.fingerprint();
    let Some(me) = fleet.roster.member_with(&own) else {
        return Ok(false);
    };
    if me.tailnet == Some(ip) {
        return Ok(false);
    }
    let name = me.name.clone();
    let noted = resign_unasked(paths, |roster| {
        roster.set_tailnet(&name, ip);
        Ok(())
    })?;
    Ok(noted.is_some())
}

/// The engine program beside this one, or by name on the PATH.
pub fn engine_program(name: &str) -> PathBuf {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(&file)))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from(file))
}

/// A date for people, from seconds since the Unix epoch (UTC).
pub fn date(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

/// This computer's name, the default name in the fleet.
pub fn hostname() -> String {
    pace_network::hostname().unwrap_or_else(|| "device".to_owned())
}

/// `text` as a QR code drawn with Unicode half blocks, dark on light, with
/// its quiet zone, for a terminal.
pub fn qr_text(text: &str) -> anyhow::Result<String> {
    use qrcode::{EcLevel, QrCode, render::unicode::Dense1x2};
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::L)?;
    Ok(code
        .render::<Dense1x2>()
        .dark_color(Dense1x2::Light)
        .light_color(Dense1x2::Dark)
        .quiet_zone(true)
        .build())
}

/// `text` as a QR code's modules, row by row (`true` is dark), and its
/// width in modules, without the quiet zone: for drawing it as pixels or
/// shapes, as the desktop app does.
pub fn qr_modules(text: &str) -> anyhow::Result<(usize, Vec<bool>)> {
    use qrcode::{Color, EcLevel, QrCode};
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::L)?;
    let modules = code
        .to_colors()
        .into_iter()
        .map(|c| c == Color::Dark)
        .collect();
    Ok((code.width(), modules))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Fingerprint {
        Fingerprint::from_bytes([n; 32])
    }

    /// Who is offered the fleet's root key, and who lets go of it: a
    /// viewing device may be offered it; a computer that only shares, a
    /// removed key and this device are not. A
    /// device the roster stops calling an admin device deletes its copy,
    /// but never the last admin device; and the last admin device cannot
    /// be made to stop being one.
    #[tokio::test]
    async fn the_root_key_goes_only_to_viewing_devices_and_never_leaves_the_last_admin() {
        let dir = std::env::temp_dir().join(format!("pace-cli-admin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths::new(Some(dir.clone())).unwrap();
        init(&paths, Some("admin".into())).unwrap();
        resign(&paths, "change the fleet", |r| {
            r.enroll("phone", Role::Viewer, key(1), None, 0).unwrap();
            r.enroll("studio", Role::Host, key(3), None, 0).unwrap();
            r.enroll("old", Role::Viewer, key(4), None, 0).unwrap();
            r.removed.push(key(4));
            Ok(())
        })
        .unwrap();
        let listen = Some("127.0.0.1:0".parse().unwrap());
        let minute = Duration::from_secs(60);
        for name in ["studio", "old", "admin", "nobody"] {
            assert!(
                offer_root_key(&paths, name, listen, minute, None)
                    .await
                    .is_err(),
                "{name} was offered the key"
            );
        }
        let roster = || paths.fleet().unwrap().roster;
        assert!(roster().members.iter().all(|m| m.key_offer.is_none()));
        let offer = offer_root_key(&paths, "phone", listen, minute, None)
            .await
            .unwrap();
        assert_eq!(
            roster().member("phone").unwrap().key_offer,
            Some(offer.addr())
        );
        drop(offer);

        // The only admin device: never made to stop, never lets go.
        assert!(stop_admin(&paths, "admin").is_err());
        resign(&paths, "change the fleet", |r| {
            r.members.iter_mut().for_each(|m| m.admin = false);
            Ok(())
        })
        .unwrap();
        assert_eq!(settle_root_key(&paths).await.unwrap(), None);
        assert!(paths.holds_root_key());

        // With another admin device in the roster, this one lets go when
        // the roster stops calling it one.
        resign(&paths, "change the fleet", |r| {
            let phone = r.members.iter_mut().find(|m| m.name == "phone").unwrap();
            phone.admin = true;
            phone.key_offer = None;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            settle_root_key(&paths).await.unwrap(),
            Some(KeySettled::Dropped)
        );
        assert!(!paths.holds_root_key());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod name_tests {
    use super::*;

    /// Which address a computer is reached at must not hang on what it is
    /// called: renaming it keeps the address this device set for it,
    /// whether that was saved without the computer's key (and is moved
    /// on rename) or with it (and is found by the key), and what the person
    /// typed is kept to show beside the name its address is made of.
    #[test]
    fn a_rename_keeps_the_address_set_for_a_computer() {
        let dir = std::env::temp_dir().join(format!("pace-cli-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths::new(Some(dir.clone())).unwrap();
        init(&paths, Some("Admin Laptop".into())).unwrap();
        let me = &paths.fleet().unwrap().roster.members[0];
        assert_eq!(
            (me.name.as_str(), me.shown()),
            ("admin-laptop", "Admin Laptop")
        );
        let host = Fingerprint::from_bytes([3; 32]);
        resign(&paths, "add studio", |r| {
            r.enroll("studio", Role::Host, host, None, 0)?;
            Ok(())
        })
        .unwrap();
        // Set Address, written by name alone.
        let saved = paths.beside_fleet().join("hosts.json");
        std::fs::write(
            &saved,
            r#"[{"name":"studio","address":"192.168.1.20:47600","member":"studio"}]"#,
        )
        .unwrap();
        let address_of = |name: &str| {
            let mut fleet = paths.fleet().unwrap();
            with_set_addresses(&paths, &mut fleet);
            fleet.roster.member(name).and_then(|m| m.address.clone())
        };
        assert_eq!(address_of("studio").as_deref(), Some("192.168.1.20:47600"));

        rename_member(&paths, "studio", "Family PC").unwrap();
        let roster = paths.fleet().unwrap().roster;
        let renamed = roster.member("family-pc").unwrap();
        assert_eq!(renamed.shown(), "Family PC");
        assert_eq!(
            address_of("family-pc").as_deref(),
            Some("192.168.1.20:47600")
        );
        assert_eq!(saved_hosts(&paths)[0].host_key, Some(host));

        // Renamed by another admin device: found by its key alone.
        resign(&paths, "rename elsewhere", |r| {
            r.rename("family-pc", "den", Some("Den"))?;
            Ok(())
        })
        .unwrap();
        assert_eq!(address_of("den").as_deref(), Some("192.168.1.20:47600"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod own_service_tests {
    use super::*;
    use pace_network::machine::SystemService;

    fn key(n: u8) -> Fingerprint {
        Fingerprint::from_bytes([n; 32])
    }

    fn roster() -> Roster {
        let mut roster = Roster::new();
        roster.version = 1;
        roster
            .enroll("desk", Role::Host, key(1), Some("desk:47600".into()), 0)
            .unwrap();
        roster
    }

    fn record(host: Fingerprint, next: Option<Fingerprint>) -> SystemService {
        SystemService {
            owner_uid: 1000,
            owner: "me".into(),
            host_key: host.to_string(),
            fleet: None,
            installed: 0,
            next_key: next.map(|k| k.to_string()),
        }
    }

    /// Approving without asking rests on the record only an administrator
    /// writes: its new key, for the member holding its old key, and only
    /// what the computer offers that matches it.
    #[test]
    fn only_the_key_the_services_record_names_is_approved() {
        let roster = roster();
        let (name, old, new) =
            own_service_key(&record(key(1), Some(key(2))), &roster).expect("the record names it");
        assert_eq!((name.as_str(), old, new), ("desk", key(1), key(2)));
        assert!(offers_own_key(&key(2), &new));
        assert!(
            !offers_own_key(&key(3), &new),
            "another key is a person's to judge"
        );
        // No new key on record, a record of a key no member has, or a new
        // key the roster already holds: nothing to approve.
        assert!(own_service_key(&record(key(1), None), &roster).is_none());
        assert!(own_service_key(&record(key(9), Some(key(2))), &roster).is_none());
        assert!(own_service_key(&record(key(1), Some(key(1))), &roster).is_none());
    }
}
