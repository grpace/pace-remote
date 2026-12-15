//! `pace doctor --permissions`: each permission this computer's host needs
//! right now, as the program that holds it found it, for the app's
//! Permissions page (`pace_client::permissions`, which reads this JSON).
//!
//! Only what sharing needs while it is on: a computer that shares nothing
//! needs nothing. On a Mac each answer is the running program's own
//! (`crate::macos::grants`), never System Settings' switch, which can show
//! on for a build an update replaced.

use super::*;
use serde::Serialize;

#[derive(Serialize)]
struct Measured {
    grant: &'static str,
    holder: &'static str,
    found: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    program: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    detail: String,
}

fn measured(grant: &'static str, holder: &'static str, found: &'static str) -> Measured {
    Measured {
        grant,
        holder,
        found,
        program: String::new(),
        detail: String::new(),
    }
}

/// From one of the doctor's checks: allowed or missing, with its detail
/// when missing.
fn from_check(grant: &'static str, holder: &'static str, check: &Check) -> Measured {
    let mut m = measured(grant, holder, if check.ok { "allowed" } else { "missing" });
    if !check.ok {
        m.detail = check.detail.clone();
    }
    m
}

/// Whether this computer shares now, or is set to: a host running from
/// this folder, or installed to start by itself.
#[cfg(not(target_os = "macos"))]
fn shares(data_dir: &Path) -> bool {
    if crate::settings::running_flags(data_dir).is_some() {
        return true;
    }
    #[cfg(unix)]
    if crate::system::install::status().is_some() {
        return true;
    }
    let health = crate::service::health(data_dir);
    health.installed || health.running
}

/// Whether the devices' game controllers are to play here.
#[cfg(not(target_os = "macos"))]
fn controllers_on(data_dir: &Path) -> bool {
    let file = crate::settings::load(data_dir).unwrap_or_default();
    crate::settings::Resolved::new(&file, &crate::settings::Values::new()).bool("gamepads")
}

/// Prints them as JSON.
pub fn print(screen: &Screen, data_dir: &Path) -> anyhow::Result<()> {
    let list = measure(screen, data_dir);
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({ "permissions": list }))?
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn measure(_: &Screen, data_dir: &Path) -> Vec<Measured> {
    let mut out = vec![];
    let service = crate::system::install::status();
    let bin = "/Library/Application Support/Pace Remote/bin/";
    match crate::macos::grants::of_running_host(data_dir) {
        Some(g) => {
            let holder = if g.program.starts_with(bin) {
                "system-service"
            } else {
                "host"
            };
            // What System Settings lists: the app, for a program in its
            // bundle; the program itself otherwise.
            let program = pace_update::bundle::of_program(std::path::Path::new(&g.program))
                .map(|(app, _)| app.display().to_string())
                .unwrap_or_else(|| g.program.clone());
            let one = |grant, ok, voided| Measured {
                grant,
                holder,
                found: match (ok, voided) {
                    (true, _) => "allowed",
                    (false, true) => "not-counted",
                    (false, false) => "missing",
                },
                program: program.clone(),
                detail: String::new(),
            };
            out.push(one("screen-recording", g.screen, g.screen_voided));
            out.push(one(
                "accessibility",
                g.accessibility,
                g.accessibility_voided,
            ));
        }
        // The service is on, and its helper hasn't said: it runs, and asks
        // macOS, once its owner is signed in.
        None if service.is_some() => {
            for grant in ["screen-recording", "accessibility"] {
                let mut m = measured(grant, "system-service", "unknown");
                m.program = format!("{bin}pace-host");
                m.detail = "The system service's helper says once you're signed in.".to_owned();
                out.push(m);
            }
        }
        None => return out,
    }
    let firewall = mac_firewall(data_dir);
    let mut m = from_check("firewall", "host", &firewall);
    if !firewall.ok && firewall.detail.contains("no rule yet") {
        m.found = "not-asked";
    }
    if !firewall.detail.starts_with("can't") {
        out.push(m);
    }
    out
}

#[cfg(target_os = "linux")]
fn measure(screen: &Screen, data_dir: &Path) -> Vec<Measured> {
    let mut out = vec![];
    if !shares(data_dir) {
        return out;
    }
    if crate::system::install::status().is_none()
        && screen.backend() == crate::linux::Backend::Wayland
        && let Some(consent) = wayland(screen)
            .into_iter()
            .find(|c| c.name == "Screen-Sharing Consent")
    {
        out.push(from_check("screen-sharing", "host", &consent));
    }
    if controllers_on(data_dir) {
        out.push(from_check("controllers", "host", &gamepads()));
    }
    out
}

#[cfg(windows)]
fn measure(_: &Screen, data_dir: &Path) -> Vec<Measured> {
    let mut out = vec![];
    if !shares(data_dir) {
        return out;
    }
    out.push(from_check("service", "host", &service(data_dir)));
    let firewall = firewall_check(data_dir);
    if !firewall.detail.starts_with("can't") {
        out.push(from_check("firewall", "host", &firewall));
    }
    if controllers_on(data_dir) {
        out.push(from_check("controllers", "host", &gamepads()));
    }
    out
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn measure(_: &Screen, _: &Path) -> Vec<Measured> {
    vec![]
}
