//! Windows' checks: the display driver, reading the screen and typing, and
//! the firewall.

use super::*;

/// The name of the check on Pace Remote's optional display driver.
pub(super) const DISPLAY_DRIVER: &str = "Display Driver";

/// Whether the stream's packets can be marked (`pace_network::mark`).
pub(super) fn marks() -> Check {
    let available = pace_network::mark::flows::available();
    Check {
        name: "Network Priority",
        purpose: "Having Wi-Fi carry the stream ahead of downloads",
        ok: available.is_ok(),
        required: false,
        detail: match &available {
            Ok(()) => "Windows can mark the stream's packets as video".to_owned(),
            Err(why) => format!(
                "Windows can't mark the stream's packets as video ({why}): they travel as any \
                 others do"
            ),
        },
        fix: available.is_err().then(|| {
            "Windows Server has this as a feature: Install-WindowsFeature qWave, as an \
             administrator. Elsewhere, check that the service \"Quality Windows Audio Video \
             Experience\" isn't disabled."
                .to_owned()
        }),
    }
}

/// Whether Pace Remote's display driver is here. Without it nothing is
/// wrong: only a driver that is installed and not running needs fixing.
pub(super) fn display_driver() -> Check {
    use crate::windows::display_driver::{State, describe, state};
    let broken = matches!(state(), State::Stopped(_));
    Check {
        name: DISPLAY_DRIVER,
        purpose: "Optional. Lets this computer add a screen for a device that opens it.",
        ok: !broken,
        required: false,
        detail: describe(),
        fix: broken.then(|| {
            "Remove it and install it again, as administrator: pace share screens --remove, \
             then pace share screens --install"
                .to_owned()
        }),
    }
}

/// Screen capture and input on Windows.
pub(super) fn screen_and_input(_: &Screen) -> Vec<Check> {
    use crate::{
        platform::ScreenCapture,
        windows::{
            capture::{Backend, WinCapture},
            desktop::{self as desk, InputDesktop},
        },
    };
    let mut checks = vec![];
    let purpose = "Seeing the screen";
    let session = desk::session_id();
    let service = crate::windows::winservice::installed();
    if session == Some(0) && service {
        checks.push(Check {
            name: "Screen Capture",
            purpose,
            ok: true,
            required: true,
            detail: "this program runs in session 0, which has no desktop; the service \
                     reads the screen through a helper in the session at the console, \
                     the sign-in screen included"
                .to_owned(),
            fix: None,
        });
    } else if session == Some(0) {
        checks.push(Check {
            name: "Screen Capture",
            purpose,
            ok: false,
            required: true,
            detail: "this program runs in session 0 (as a service, or from a remote \
                     shell), which has no desktop to capture"
                .to_owned(),
            fix: Some(
                "Install Pace Remote as a service, which reaches the screen from here (`pace \
                 share on` from an administrator's prompt), or run pace-host in the signed-in \
                 user's session."
                    .to_owned(),
            ),
        });
    } else {
        checks.push(
            match WinCapture::open_backend(Backend::DesktopDuplication) {
                Ok(c) => Check {
                    name: "Screen Capture",
                    purpose,
                    ok: true,
                    required: true,
                    detail: format!("{}, {}x{}", c.backend(), c.width(), c.height()),
                    fix: None,
                },
                Err(dupl) => match WinCapture::open_backend(Backend::Gdi) {
                    Ok(c) => Check {
                        name: "Screen Capture",
                        purpose,
                        ok: true,
                        required: true,
                        detail: format!("{}, {}x{}", c.backend(), c.width(), c.height()),
                        fix: Some(format!(
                            "Desktop Duplication is unavailable ({dupl:#}), so capture copies the \
                         whole screen each frame, which is slower. The display adapter's own \
                         driver usually supports Desktop Duplication."
                        )),
                    },
                    Err(gdi) => Check {
                        name: "Screen Capture",
                        purpose,
                        ok: false,
                        required: true,
                        detail: format!("Desktop Duplication: {dupl:#}. GDI: {gdi:#}"),
                        fix: Some("Run pace-host on the signed-in user's desktop.".to_owned()),
                    },
                },
            },
        );
    }

    let purpose = "Mouse and keyboard from the device";
    let elevated = desk::is_elevated();
    checks.push(match desk::input_desktop() {
        InputDesktop::Default => Check {
            name: "Input",
            purpose,
            ok: true,
            required: false,
            detail: format!(
                "SendInput, session {}{}",
                session.unwrap_or_default(),
                if elevated { ", elevated" } else { "" }
            ),
            fix: (!elevated && !service).then(|| {
                "Windows keeps input from programs running as administrator unless Pace Remote is \
                 installed as a service (`pace share on` from an administrator's prompt)."
                    .to_owned()
            }),
        },
        InputDesktop::Secure(name) if service => Check {
            name: "Input",
            purpose,
            ok: true,
            required: false,
            detail: format!(
                "the {name} desktop has the input (sign-in, lock or UAC screen); the \
                 service's helper follows it there"
            ),
            fix: None,
        },
        InputDesktop::Secure(name) => Check {
            name: "Input",
            purpose,
            ok: false,
            required: false,
            detail: format!("the {name} desktop has the input (sign-in, lock or UAC screen)"),
            fix: Some(
                "Input and capture resume when it is dismissed. To see and use that screen from a \
                 device, install Pace Remote as a service: `pace share on` from an \
                 administrator's prompt."
                    .to_owned(),
            ),
        },
        InputDesktop::Unavailable(_) if service => Check {
            name: "Input",
            purpose,
            ok: true,
            required: false,
            detail: "this program can't open the desktop that has the input (the sign-in, lock or \
                     UAC screen, or a session with no desktop); the service's helper can, and \
                     follows it"
                .to_owned(),
            fix: None,
        },
        InputDesktop::Unavailable(e) => Check {
            name: "Input",
            purpose,
            ok: false,
            required: false,
            detail: format!("can't open the desktop that has the input: {e}"),
            fix: Some(
                "The sign-in, lock or UAC screen may be showing (input resumes when it is \
                 dismissed), or this isn't the signed-in user's session."
                    .to_owned(),
            ),
        },
    });

    checks
}

/// Whether Windows Firewall lets your devices in by each way that is on,
/// and nobody by a way that is off.
pub(super) fn firewall_check(data_dir: &Path) -> Check {
    use crate::windows::firewall::{self, Door, Proto, RULE_NAME, Ways};
    use pace_network::reach::Way;
    let name = "Windows Firewall";
    let purpose = "Letting your devices reach Pace Remote";
    let add = "In a command prompt run as administrator, run `pace share firewall --add`.";
    let file = crate::settings::load(data_dir).unwrap_or_default();
    let settings = crate::settings::Resolved::new(&file, &crate::settings::Values::new());
    let ways = Ways::of(&settings);
    let port = settings.number("port") as u16;
    let ssh = settings
        .bool("ssh")
        .then(|| settings.number("ssh-port") as u16);
    // The address the host listens on, which rules may be limited to.
    let address = pace_network::tailscale::here().and_then(|api| {
        let status = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?
            .block_on(api.status())
            .ok()?;
        status
            .running
            .then(|| status.me.addresses.iter().find(|a| a.is_ipv4()).copied())
            .flatten()
    });
    let found = std::env::current_exe()
        .map_err(anyhow::Error::from)
        .and_then(|program| {
            Ok((
                firewall::status(&program, port, address, Proto::Udp)?,
                program,
            ))
        });
    let (status, program) = match found {
        Ok(found) => found,
        Err(e) => {
            return Check {
                name,
                purpose,
                ok: false,
                required: false,
                detail: format!("can't be checked: {e:#}"),
                fix: None,
            };
        }
    };
    let too_open: Vec<&str> = status
        .others
        .iter()
        .filter(|r| r.allow && !ways.within(&r.remote))
        .map(|r| r.name.as_str())
        .collect();
    let mut check = Check {
        name,
        purpose,
        ok: true,
        required: false,
        detail: String::new(),
        fix: None,
    };
    if status.active.is_empty() {
        check.detail =
            "turned off for the networks in use, so nothing blocks Pace Remote".to_owned();
        return check;
    }
    // The way beside the tailnet, if one is on: both its rules.
    let mut door_words = None;
    if let Some(door) = ways.door() {
        let (way, words) = match door {
            Door::Lan => (Way::Lan, "your local network"),
            Door::Internet => (Way::Open, "any address"),
        };
        let at = pace_network::reach::lan_addresses()
            .first()
            .map(|ip| std::net::IpAddr::V4(*ip));
        let closed = [(Proto::Udp, Some(port)), (Proto::Tcp, ssh)]
            .into_iter()
            .filter_map(|(proto, port)| Some((proto, port?)))
            .find_map(|(proto, port)| {
                firewall::status(&program, port, at, proto)
                    .ok()?
                    .closed_because(&program, port, way)
            });
        if let Some(why) = closed {
            check.ok = false;
            check.detail = format!(
                "on ({}): devices from {words} are kept out: {why}",
                status.active.join(", ")
            );
            check.fix = Some(format!(
                "In a command prompt run as administrator, run `{}`.",
                firewall::door_command(door)
            ));
            return check;
        }
        door_words = Some(words);
    }
    // A way that was turned off, whose rules are still there.
    if let Some(door) = firewall::stale_doors(ways).first() {
        let flag = match door {
            Door::Lan => "--local-network",
            Door::Internet => "--open-to-internet",
        };
        check.ok = false;
        check.detail = format!(
            "a rule still admits callers by a way that is off ({})",
            match door {
                Door::Lan => "Local Network",
                Door::Internet => "Open to the Internet",
            }
        );
        check.fix = Some(format!(
            "In a command prompt run as administrator, run `pace share firewall --remove {flag}`."
        ));
        return check;
    }
    // An admin device's answer about the roster, if this is one.
    let door = data_dir
        .parent()
        .and_then(|root| pace_cli::Paths::new(Some(root.to_path_buf())).ok())
        .and_then(|paths| pace_cli::door_here(&paths));
    if let Some(why) = door.and_then(|at| firewall::roster_closed(at.port())) {
        check.ok = false;
        check.detail = format!(
            "on ({}): a device added before this fleet had a computer can't get your fleet's list \
             from this admin device: {why}",
            status.active.join(", ")
        );
        check.fix = Some(add.to_owned());
        return check;
    }
    // No tailnet in use: the way beside it is the whole story.
    if let (None, Some(words)) = (address, door_words) {
        check.detail = format!("rules let your devices in from {words}");
    } else {
        if let Some(why) = status.closed_because(&program, port, Way::Tailscale) {
            check.ok = false;
            check.detail = format!("on ({}): {why}", status.active.join(", "));
            check.fix = Some(format!(
                "{add} It writes the rule and removes rules that block."
            ));
            return check;
        }
        let ours = status
            .rule
            .as_ref()
            .filter(|r| r.problems(&program, Proto::Udp).is_empty());
        check.detail = match (ours, status.general.first()) {
            (Some(rule), _) => format!(
                "the rule \"{RULE_NAME}\" lets UDP port {} in from tailnet addresses only",
                rule.ports
            ),
            (None, Some(general)) => format!(
                "no rule of its own, but \"{}\" lets traffic in to this computer's tailnet \
                 address{}",
                general.name,
                if general.name.starts_with("Tailscale") {
                    " (the Tailscale app adds it, for Domain and Private networks)"
                } else {
                    ""
                }
            ),
            (None, None) => "no rule lets devices in".to_owned(),
        };
        if let Some(words) = door_words {
            check.detail += &format!(", and rules let your devices in from {words}");
        }
        if ours.is_none() {
            check.fix = Some(format!(
                "If the tailnet's network is ever Public, or that rule is removed, devices are \
                 dropped. {add}"
            ));
        }
    }
    if !too_open.is_empty() {
        check.ok = false;
        check.detail += &format!(
            "; {} also let{} in more than the ways that are on",
            quoted(&too_open),
            if too_open.len() == 1 { "s" } else { "" }
        );
        check.fix = Some(format!(
            "To keep its port closed to other networks: {add} It removes them. If you made one \
             on purpose for a way in, turn that way on instead: Local Network or Open to the \
             Internet."
        ));
    }
    check
}

fn quoted(names: &[&str]) -> String {
    names
        .iter()
        .map(|n| format!("\"{n}\""))
        .collect::<Vec<_>>()
        .join(", ")
}
