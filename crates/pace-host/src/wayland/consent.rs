//! The desktop's consent, for the portal route only.
//!
//! On KDE Plasma and GNOME the host normally goes straight to the compositor
//! (`sharing`), where nothing asks: installing the host and turning sharing
//! on is the owner's consent. When that route is not there, the portal lets
//! no program see the screen until a person says so in a dialog on that
//! screen, and a person who is away cannot. So the host then asks when it is
//! set up, which is when someone is there: for the computer's own screens
//! and for a screen added for a device, each once. The desktop gives a token
//! (`portal`), and no later session shows a dialog. Asked once by itself;
//! `pace share consent` asks again.

use super::{
    Desktop, desktop, portal,
    sharing::{self, Want},
};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

/// Says the host has asked by itself, so a person who declined is not
/// asked again at every sign-in.
const ASKED: &str = "wayland-consent-asked";

/// The size of the screen made to get its consent, which goes at once.
const TRIAL: (u32, u32) = (1280, 800);

/// `pace-host consent`: asks for what this desktop has not been given.
/// With `once`, only if the host has not asked by itself before.
pub fn ask_now(data_dir: &Path, once: bool) -> anyhow::Result<()> {
    if once && data_dir.join(ASKED).exists() {
        return Ok(());
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_none()
        || !matches!(desktop(), Desktop::Kde | Desktop::Gnome)
    {
        println!("This desktop asks for nothing: Pace Remote can open it while you are away.");
        return Ok(());
    }
    if let Some(route) = sharing::direct() {
        // Nothing is marked as asked: should this route go away in a later
        // version of the desktop, the host still asks then.
        println!(
            "Nothing to allow: Pace Remote reaches this desktop through {}, with no dialog. \
             This command is for a desktop where it has to use the portal.",
            route.words()
        );
        return Ok(());
    }
    let wants = [
        (Want::Own, "this computer's screens"),
        (Want::Made(TRIAL.0, TRIAL.1), "a screen added for a device"),
    ];
    let mut refused = None;
    for (want, what) in wants {
        if portal::consent_saved(data_dir, want) {
            continue;
        }
        println!("Allow {what} in the dialog on this screen, and keep Remember ticked.");
        match sharing::acquire(Some(data_dir), sharing::WAIT_FOR_OWNER, want, None) {
            // Dropped at once: the token is what was wanted.
            Ok(session) => drop(session),
            Err(e) => {
                refused = Some(format!("{e:#}"));
                break;
            }
        }
        // The session before has to close before the next one asks.
        std::thread::sleep(Duration::from_millis(500));
    }
    if once {
        let _ = std::fs::write(data_dir.join(ASKED), "");
    }
    match refused {
        Some(why) => {
            println!("Not allowed: {why}. To be asked again: pace share consent");
            Ok(())
        }
        None => {
            println!("Allowed. Your devices can open this computer with nobody here.");
            Ok(())
        }
    }
}

/// Asks once, from a process of its own, as soon as a desktop is there.
/// `environment` is that desktop's, for a helper that started without one.
pub fn ask_once_in_background(data_dir: PathBuf, environment: fn() -> Vec<(String, String)>) {
    if pace_network::standin::only() || data_dir.join(ASKED).exists() {
        return;
    }
    let started = std::thread::Builder::new()
        .name("consent".into())
        .spawn(move || {
            // A desktop can take a while to tell its session manager.
            for _ in 0..24 {
                let env = environment();
                if env.iter().any(|(name, _)| name == "WAYLAND_DISPLAY")
                    || std::env::var_os("WAYLAND_DISPLAY").is_some()
                {
                    let Ok(exe) = std::env::current_exe() else {
                        return;
                    };
                    let asked = Command::new(exe)
                        .arg("consent")
                        .arg("--once")
                        .arg("--data-dir")
                        .arg(&data_dir)
                        .envs(env)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    if let Err(e) = asked {
                        tracing::warn!("could not ask this desktop for its consent: {e}");
                    }
                    return;
                }
                std::thread::sleep(Duration::from_secs(5));
            }
        });
    if let Err(e) = started {
        tracing::warn!("could not ask this desktop for its consent: {e}");
    }
}
