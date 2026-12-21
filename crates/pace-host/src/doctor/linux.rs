//! Linux's checks: reading the screen and typing on X11, on Wayland
//! through a portal or a compositor of its own, and as the system service.

use super::*;

/// How a viewer's DualShock 4 is made: through the kernel's driver, or
/// with less through uinput. Only flagged as needing attention after a
/// PlayStation controller was actually tried and fell back to uinput.
pub(super) fn playstation_pads(data_dir: &Path) -> Check {
    let status = crate::uhid::status();
    if status.through_driver {
        crate::uhid::clear_fallback_in(data_dir);
        return Check {
            name: "DualShock 4 for Games",
            purpose: "Giving SDL's games a device's motion, touchpad and light",
            ok: true,
            required: false,
            detail: status.detail,
            fix: None,
        };
    }
    if !crate::uhid::fallback_recorded(data_dir) {
        return Check {
            name: "DualShock 4 for Games",
            purpose: "Optional; gives games a DualShock 4's motion, touchpad and light",
            ok: true,
            required: false,
            detail: "not configured (only needed if you connect a DualShock 4 controller and want \
                     motion, touchpad and light)"
                .into(),
            fix: None,
        };
    }
    Check {
        name: "DualShock 4 for Games",
        purpose: "Giving games a DualShock 4's motion, touchpad and light",
        ok: false,
        required: false,
        detail: status.detail,
        fix: status.fix.map(str::to_owned),
    }
}

/// Whether Wi-Fi sleeps between packets; nothing on a computer that is on
/// a cable. Said and never changed: on a laptop's battery it may be worth it.
pub(super) fn wifi() -> Option<Check> {
    let found = crate::linux::wifi::power_saving();
    let (name, saving) = found.iter().find(|(_, saving)| *saving).or(found.first())?;
    Some(Check {
        name: "Wi-Fi Power Saving",
        purpose: "Keeping the picture and input even: a radio that sleeps between packets hears \
                  a click late",
        ok: !saving,
        required: false,
        detail: if *saving {
            format!(
                "on for {name}: input and pictures can wait tens of milliseconds for the radio \
                 to wake"
            )
        } else {
            format!("off for {name}")
        },
        fix: saving.then(|| {
            format!(
                "Until the next restart: sudo iw dev {name} set power_save off. To keep it off \
                 where NetworkManager runs Wi-Fi: nmcli connection modify NETWORK \
                 802-11-wireless.powersave 2, with your network's name, then connect again. A \
                 cable is better still."
            )
        }),
    })
}

/// Screen capture and input through X11, or on Wayland through the
/// desktop portal.
pub(super) fn screen_and_input(screen: &Screen) -> Vec<Check> {
    use crate::platform::{Capture, Input, InputInjector, ScreenCapture};
    if let Some(status) = crate::system::install::status() {
        return system_screen(&status);
    }
    if screen.backend() == crate::linux::Backend::Wayland {
        return wayland(screen);
    }
    let mut checks = vec![];
    let captured = Capture::for_screen(screen);
    checks.push(match &captured {
        Ok(capture) => {
            let wayland = std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland")
                && screen.display.is_none();
            Check {
                name: "Screen Capture",
                purpose: "Seeing the screen",
                ok: true,
                required: true,
                detail: format!("X display, {}x{}", capture.width(), capture.height()),
                fix: wayland.then(|| {
                    "This is a Wayland session shared through its X display, where only X11 \
                     applications are visible. Leave out --display and --backend x11 to share \
                     the whole desktop through the screen-sharing portal."
                        .to_owned()
                }),
            }
        }
        Err(e) => Check {
            name: "Screen Capture",
            purpose: "Seeing the screen",
            ok: false,
            required: true,
            detail: format!("{e:#}"),
            fix: Some(
                "Run Pace Remote inside a graphical session, or pass --display for the X display \
                 to share."
                    .to_owned(),
            ),
        },
    });

    let area = captured.as_ref().map_or(
        crate::platform::DesktopArea {
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
        },
        |c| c.area(),
    );
    drop(captured);
    checks.push(match Input::for_screen(screen, area) {
        Ok(_) => Check {
            name: "Input",
            purpose: "Mouse and keyboard from the device",
            ok: true,
            required: false,
            detail: "XTEST available".to_owned(),
            fix: None,
        },
        Err(e) => Check {
            name: "Input",
            purpose: "Mouse and keyboard from the device",
            ok: false,
            required: false,
            detail: format!("{e:#}"),
            fix: Some(
                "Without it Pace Remote is view-only. Share an X server that has the XTEST \
                 extension, as most do."
                    .to_owned(),
            ),
        },
    });
    checks
}

/// The screen and input of a computer whose host is a system service:
/// read at the console, whatever is drawn there, by the service itself.
/// What it last managed is in the file it keeps for every account to
/// read.
fn system_screen(status: &crate::system::install::Status) -> Vec<Check> {
    let (ok, detail, fix) = match status.said.as_ref().map(|s| &s.screen) {
        Some(Ok(how)) => (
            true,
            format!(
                "{how}, by the system service: the sign-in screen, the lock screen and the \
                 desktop alike, with no desktop's leave asked"
            ),
            None,
        ),
        Some(Err(why)) if why.starts_with("no viewer has") => (
            true,
            "read at the console by the system service (no device has opened it since the service \
             started)"
                .to_owned(),
            Some(
                "To check what it can read of this computer's screens now: sudo pace-host \
                 console"
                    .to_owned(),
            ),
        ),
        Some(Err(why)) => (
            false,
            format!("the system service couldn't read the screen: {why}"),
            Some("`sudo pace doctor console` says what it can read, screen by screen.".to_owned()),
        ),
        None => (
            false,
            "the system service isn't running, so nothing reads the screen".to_owned(),
            Some("See `pace share`.".to_owned()),
        ),
    };
    vec![
        Check {
            name: "Screen Capture",
            purpose: "Seeing the screen",
            ok,
            required: true,
            detail,
            fix,
        },
        Check {
            name: "Input",
            purpose: "Mouse and keyboard from the device",
            ok: true,
            required: false,
            detail: "a keyboard and a mouse of the kernel's (uinput), made by the system \
                     service: they type at whatever has the screen"
                .to_owned(),
            fix: None,
        },
        Check {
            name: "Screen Lock",
            purpose: "Opening it while nobody is at it",
            ok: true,
            required: false,
            detail: "a locked screen is shown, and unlocked from a device by typing the password, \
                     as at the keyboard"
                .to_owned(),
            fix: None,
        },
    ]
}

/// What keeps PipeWire from carrying the screen, as the check's detail and
/// its fix: the library missing, or the daemon not running. `hands` is who
/// passes the screen to it.
fn pipewire_problem(hands: &str) -> Option<(String, String)> {
    use crate::wayland::{sharing, stream};
    if let Err(e) = stream::available() {
        return Some((
            format!("Wayland, but PipeWire can't be used: {e:#}"),
            format!(
                "Install PipeWire (pipewire-libs on Fedora, libpipewire-0.3-0 on Debian and \
                 Ubuntu): {hands} the screen over through it."
            ),
        ));
    }
    if let Err(e) = sharing::pipewire_running() {
        return Some((
            format!("Wayland, but PipeWire isn't running: {e:#}"),
            format!(
                "Start it with `systemctl --user start pipewire.socket wireplumber`, or sign \
                 out and back in: {hands} the screen over through it."
            ),
        ));
    }
    None
}

/// KDE Plasma or GNOME reached directly: what the host uses there, and that
/// nothing asks. Read without opening anything.
fn wayland_direct(
    route: crate::wayland::sharing::Direct,
    desk: crate::wayland::Desktop,
) -> Vec<Check> {
    use crate::wayland::Desktop;
    let mut checks = vec![match pipewire_problem("the desktop hands") {
        None => Check {
            name: "Screen Capture",
            purpose: "Seeing the screen",
            ok: true,
            required: true,
            detail: format!(
                "Wayland on {}, straight from {} and PipeWire: every monitor, with no dialog",
                desk.name(),
                route.words()
            ),
            fix: None,
        },
        Some((detail, fix)) => Check {
            name: "Screen Capture",
            purpose: "Seeing the screen",
            ok: false,
            required: true,
            detail,
            fix: Some(fix),
        },
    }];
    checks.push(Check {
        name: "Input",
        purpose: "Mouse and keyboard from the device",
        ok: true,
        required: false,
        detail: format!("straight through {}", route.words()),
        fix: None,
    });
    if desk == Desktop::Gnome
        && let Some(check) = gnome_screen_lock()
    {
        checks.push(check);
    }
    checks.push(Check {
        name: "Screen-Sharing Consent",
        purpose: "Opening without a dialog on this screen",
        ok: true,
        required: false,
        detail: "nothing to allow: turning sharing on is your consent, and the connected sign \
                 shows who is in. If a desktop update closes this route, Pace Remote goes back to \
                 the desktop's portal, which asks once"
            .to_owned(),
        fix: None,
    });
    checks
}

/// Screen capture, input and the owner's consent on Wayland, read without
/// starting a session, so no dialog opens.
pub(super) fn wayland(screen: &Screen) -> Vec<Check> {
    use crate::wayland::{Desktop, desktop, direct, portal, sharing};
    let desk = desktop();
    if desk == Desktop::Wlroots || (desk == Desktop::Other && direct::offered()) {
        return wlroots();
    }
    if let Some(route) = sharing::direct() {
        return wayland_direct(route, desk);
    }
    let mut checks = vec![];
    if matches!(desk, Desktop::Kde | Desktop::Gnome) {
        checks.push(Check {
            name: "Direct Screen Sharing",
            purpose: "Opening with no dialog at all",
            ok: false,
            required: false,
            detail: if sharing::portal_forced() {
                "off: PACE_WAYLAND_CAPTURE=portal sends Pace Remote through the desktop's portal"
                    .to_owned()
            } else {
                format!(
                    "{} doesn't offer its own screen sharing to this program, so Pace Remote uses \
                     the desktop's portal, which asks once at the screen",
                    desk.name()
                )
            },
            fix: (!sharing::portal_forced()).then(|| match desk {
                Desktop::Kde => "On Plasma before 6.8, KWin opens its screen sharing only to a \
                     program whose desktop entry names it: install the .rpm or .deb, which adds \
                     that entry, then sign out and back in. An AppImage can't add one, and uses \
                     the portal."
                    .to_owned(),
                _ => "Run Pace Remote in the desktop session, outside a sandbox. A version of \
                     GNOME that changed its private interfaces also lands here; the portal keeps \
                     working."
                    .to_owned(),
            }),
        });
    }
    let install = format!(
        "Install xdg-desktop-portal and {}, then sign out and back in.",
        desk.portal_package()
    );
    let probe = portal::probe();
    let backends = match &probe {
        Ok(p) if !p.backends.is_empty() => format!(" (portal backends: {})", p.backends.join(", ")),
        _ => String::new(),
    };
    let pipewire = pipewire_problem("the portal hands");
    checks.push(match (&probe, &pipewire) {
        (Err(e), _) => Check {
            name: "Screen Capture",
            purpose: "Seeing the screen",
            ok: false,
            required: true,
            detail: format!("Wayland, but the desktop session's D-Bus can't be reached: {e}"),
            fix: Some(
                "Run Pace Remote inside the desktop session (the service does), or force X11 with \
                 --backend x11 --display :N."
                    .to_owned(),
            ),
        },
        (Ok(p), _) if p.screencast.is_err() => Check {
            name: "Screen Capture",
            purpose: "Seeing the screen",
            ok: false,
            required: true,
            detail: format!(
                "Wayland on {}, but the desktop portal has no screen sharing{backends}: {}",
                desk.name(),
                p.screencast.as_ref().err().map_or("", String::as_str)
            ),
            fix: Some(install.clone()),
        },
        (Ok(_), Some((detail, fix))) => Check {
            name: "Screen Capture",
            purpose: "Seeing the screen",
            ok: false,
            required: true,
            detail: detail.clone(),
            fix: Some(fix.clone()),
        },
        (Ok(p), None) => {
            let (version, _) = p.screencast.clone().unwrap_or_default();
            Check {
                name: "Screen Capture",
                purpose: "Seeing the screen",
                ok: true,
                required: true,
                detail: format!(
                    "Wayland on {}, through the desktop portal (ScreenCast {version}) and \
                     PipeWire{backends}",
                    desk.name()
                ),
                fix: None,
            }
        }
    });

    let remote = probe.as_ref().ok().map(|p| p.remote.clone());
    checks.push(match remote {
        Some(Ok((version, devices))) if devices & 3 == 3 => Check {
            name: "Input",
            purpose: "Mouse and keyboard from the device",
            ok: true,
            required: false,
            detail: format!("through the desktop portal (RemoteDesktop {version})"),
            fix: None,
        },
        Some(Ok((_, devices))) => Check {
            name: "Input",
            purpose: "Mouse and keyboard from the device",
            ok: false,
            required: false,
            detail: format!(
                "the desktop portal offers only {}",
                match devices & 3 {
                    1 => "the keyboard",
                    2 => "the pointer",
                    _ => "no input devices",
                }
            ),
            fix: Some("Without both, part of the device's input is ignored.".to_owned()),
        },
        _ => Check {
            name: "Input",
            purpose: "Mouse and keyboard from the device",
            ok: false,
            required: false,
            detail: format!(
                "the desktop portal on {} has no remote control (RemoteDesktop){backends}",
                desk.name()
            ),
            fix: Some(match desk {
                Desktop::Wlroots => "The screen is shared view-only: the portal of wlroots \
                     desktops (Sway, Hyprland and others) offers no remote control. Sign in to an \
                     X11 session for a computer the device can also control."
                    .to_owned(),
                _ => format!("Without it Pace Remote is view-only. {install}"),
            }),
        },
    });

    let rd_version = probe
        .as_ref()
        .ok()
        .and_then(|p| p.remote.as_ref().ok())
        .map(|&(v, _)| v);
    let saved = screen.data_dir.as_deref().and_then(portal::token_saved);
    let sc_version = probe
        .as_ref()
        .ok()
        .and_then(|p| p.screencast.as_ref().ok())
        .map(|&(v, _)| v);
    let remembers = match rd_version {
        Some(v) => v >= 2,
        None => sc_version.is_some_and(|v| v >= 4),
    };
    if desk == Desktop::Gnome
        && let Some(check) = gnome_screen_lock()
    {
        checks.push(check);
    }
    checks.push(match (saved, remembers) {
        (_, false) => Check {
            name: "Screen-Sharing Consent",
            purpose: "Opening without a dialog on this screen",
            ok: false,
            required: false,
            detail: "this desktop's portal can't remember consent".to_owned(),
            fix: Some(
                "Each device that connects makes a dialog appear here, which someone at this \
                 screen must accept."
                    .to_owned(),
            ),
        },
        (Some(when), true) => Check {
            name: "Screen-Sharing Consent",
            purpose: "Opening without a dialog on this screen",
            ok: true,
            required: false,
            detail: format!(
                "given {} and kept until it is revoked",
                match when.elapsed().map_or(0, |d| d.as_secs() / 86_400) {
                    0 => "today".to_owned(),
                    1 => "yesterday".to_owned(),
                    n => format!("{n} days ago"),
                }
            ),
            fix: None,
        },
        (None, true) => Check {
            name: "Screen-Sharing Consent",
            purpose: "Opening without a dialog on this screen",
            ok: false,
            required: false,
            detail: "not given yet".to_owned(),
            fix: Some(format!(
                "Run `pace share consent` at this computer, so nobody has to answer a dialog \
                 here while you are away. {} It's asked once: Pace Remote keeps the answer until \
                 it is revoked.",
                match desk {
                    Desktop::Kde =>
                        "KDE asks \"Allow an unidentifiable application to gain \
                         remote control privileges?\": click Allow, leaving \"Allow the \
                         application to do this without asking next time\" ticked.",
                    Desktop::Gnome =>
                        "GNOME's Remote Desktop dialog asks: turn on Allow Remote \
                         Interaction (it starts off, and without it your devices only \
                         watch), leave Remember This Selection ticked, and click Share.",
                    _ => "Choose the screen to share and allow remote control.",
                }
            )),
        },
    });
    checks
}

/// What a wlroots desktop (Sway, Hyprland and others) offers the host, one
/// check for each thing it needs, naming what is missing there and how to
/// get it. Read from the compositor's list of protocols, so nothing opens.
fn wlroots() -> Vec<Check> {
    use crate::{
        display::desk,
        wayland::{self, portal},
    };
    let name = wayland::compositor_name();
    let Some(globals) = wayland::globals() else {
        return vec![Check {
            name: "Screen Capture",
            purpose: "Seeing the screen",
            ok: false,
            required: true,
            detail: format!("{name}, but its Wayland socket can't be reached"),
            fix: Some(
                "Run Pace Remote inside the desktop session, where WAYLAND_DISPLAY is set."
                    .to_owned(),
            ),
        }];
    };
    let has = |protocol: &str| globals.iter().any(|g| g == protocol);
    let probe = portal::probe().ok();
    let portal_shares = probe.as_ref().is_some_and(|p| p.screencast.is_ok());
    let portal_controls = probe
        .as_ref()
        .is_some_and(|p| matches!(p.remote, Ok((_, devices)) if devices & 3 == 3));
    let backend = match desk::tiling() {
        Some(desk::Tiling::Hyprland) => "xdg-desktop-portal-hyprland",
        _ => "xdg-desktop-portal-wlr",
    };
    let mut checks = Vec::new();

    let forced_portal = std::env::var("PACE_WAYLAND_CAPTURE").is_ok_and(|v| v == "portal");
    let screencopy = has("zwlr_screencopy_manager_v1") && has("zxdg_output_manager_v1");
    let gated = desk::hyprland_gates_capture();
    checks.push(if screencopy && !forced_portal && gated {
        let exe = std::env::current_exe()
            .map_or("/path/to/pace-host".to_owned(), |p| p.display().to_string());
        Check {
            name: "Screen Capture",
            purpose: "Seeing the screen",
            ok: false,
            required: true,
            detail: format!(
                "{name} has `ecosystem:enforce_permissions` on, so it refuses Pace Remote the \
                 screen unless told otherwise"
            ),
            fix: Some(format!(
                "Add to your Hyprland config: hl.permission({{ binary = \"{exe}\", type = \
                 \"screencopy\", mode = \"allow\" }}) (before Hyprland's Lua config: \
                 `permission = {exe}, screencopy, allow`)."
            )),
        }
    } else if screencopy && !forced_portal {
        Check {
            name: "Screen Capture",
            purpose: "Seeing the screen",
            ok: true,
            required: true,
            detail: format!(
                "Wayland on {name}, read straight from the compositor (wlr-screencopy): every \
                 monitor, with no dialog"
            ),
            fix: None,
        }
    } else if portal_shares {
        Check {
            name: "Screen Capture",
            purpose: "Seeing the screen",
            ok: true,
            required: true,
            detail: format!(
                "Wayland on {name}, through the desktop portal and PipeWire: one monitor, \
                 chosen at this screen"
            ),
            fix: (!forced_portal).then(|| {
                format!(
                    "{name} has no wlr-screencopy, so a device sees only the monitor picked here, \
                     and someone must be here to pick it."
                )
            }),
        }
    } else {
        Check {
            name: "Screen Capture",
            purpose: "Seeing the screen",
            ok: false,
            required: true,
            detail: format!("{name} offers neither wlr-screencopy nor a screen-sharing portal"),
            fix: Some(format!(
                "Install xdg-desktop-portal and {backend}, then sign out and back in."
            )),
        }
    });

    let pointer = has("zwlr_virtual_pointer_manager_v1");
    let keyboard = has("zwp_virtual_keyboard_manager_v1");
    checks.push(if pointer && keyboard {
        Check {
            name: "Input",
            purpose: "Mouse and keyboard from the device",
            ok: true,
            required: false,
            detail: "a virtual keyboard and pointer of the compositor's".to_owned(),
            fix: None,
        }
    } else if portal_controls {
        Check {
            name: "Input",
            purpose: "Mouse and keyboard from the device",
            ok: true,
            required: false,
            detail: "through the desktop portal (RemoteDesktop)".to_owned(),
            fix: None,
        }
    } else {
        let missing = match (pointer, keyboard) {
            (false, false) => "wlr-virtual-pointer and virtual-keyboard",
            (false, true) => "wlr-virtual-pointer",
            _ => "virtual-keyboard",
        };
        Check {
            name: "Input",
            purpose: "Mouse and keyboard from the device",
            ok: false,
            required: false,
            detail: format!("{name} doesn't offer {missing}, and its portal has no remote control"),
            fix: Some(format!(
                "The screen is shared view-only until {name} offers {missing}: update it, or \
                 sign in to an X11 session."
            )),
        }
    });

    let data_control = has("zwlr_data_control_manager_v1");
    let xwayland = std::env::var_os("DISPLAY").is_some();
    checks.push(Check {
        name: "Clipboard",
        purpose: "Copy and paste between this computer and the device",
        ok: data_control || xwayland,
        required: false,
        detail: if data_control {
            "the compositor's own clipboard (wlr-data-control)".to_owned()
        } else if xwayland {
            "through XWayland: only what X11 programs copy".to_owned()
        } else {
            format!("{name} offers no wlr-data-control, and there is no XWayland")
        },
        fix: (!data_control && !xwayland)
            .then(|| format!("Update {name}, or turn on XWayland, to share the clipboard.")),
    });

    let bus = zbus::blocking::Connection::session().ok();
    let bus_names = bus
        .as_ref()
        .and_then(|c| zbus::blocking::fdo::DBusProxy::new(c).ok());
    let on_bus = |name: &str| {
        bus_names.as_ref().is_some_and(|b| {
            let known = |list: Result<Vec<zbus::names::OwnedBusName>, zbus::fdo::Error>| {
                list.is_ok_and(|l| l.iter().any(|n| n.as_str() == name))
            };
            known(b.list_names()) || known(b.list_activatable_names())
        })
    };
    let atspi = on_bus("org.a11y.Bus");
    checks.push(Check {
        name: "Focus Hints",
        purpose: "Bringing up a phone's keyboard when a text field has the focus",
        ok: atspi,
        required: false,
        detail: if atspi {
            "through the accessibility bus (AT-SPI), from programs that speak on it".to_owned()
        } else {
            "this session has no accessibility bus".to_owned()
        },
        fix: (!atspi).then(|| {
            "Install at-spi2-core. Without it, open a phone's keyboard by hand.".to_owned()
        }),
    });

    let tray = bus.as_ref().is_some_and(|c| {
        c.call_method(
            Some("org.kde.StatusNotifierWatcher"),
            "/StatusNotifierWatcher",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(
                "org.kde.StatusNotifierWatcher",
                "IsStatusNotifierHostRegistered",
            ),
        )
        .ok()
        .and_then(|reply| {
            let value: zbus::zvariant::OwnedValue = reply.body().deserialize().ok()?;
            bool::try_from(&*value).ok()
        })
        .unwrap_or(false)
    });
    let notifications = on_bus("org.freedesktop.Notifications");
    checks.push(Check {
        name: "Connected Sign",
        purpose: "Showing who is connected, with a Disconnect, at this screen",
        ok: tray || notifications,
        required: false,
        detail: if tray {
            "an icon in the bar's tray".to_owned()
        } else if notifications {
            "a notification: no bar here hosts a tray".to_owned()
        } else {
            "nowhere: this session has no tray and no notification service".to_owned()
        },
        fix: (!tray).then(|| {
            if notifications {
                "For an icon with a Disconnect menu, add the `tray` module to Waybar.".to_owned()
            } else {
                "Run a notification daemon (mako or dunst), or Waybar with its `tray` module, \
                 so the person at this screen can see who is connected."
                    .to_owned()
            }
        }),
    });
    checks
}

/// GNOME shares no picture of a locked screen: it refuses a new
/// screen-sharing session and pauses a running one until someone unlocks
/// it at the computer. Its default locks the screen after five minutes
/// idle. `None` when the settings cannot be read.
fn gnome_screen_lock() -> Option<Check> {
    let get = |schema: &str, key: &str| {
        let out = std::process::Command::new("gsettings")
            .args(["get", schema, key])
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let locks = get("org.gnome.desktop.screensaver", "lock-enabled")? == "true";
    let idle = get("org.gnome.desktop.session", "idle-delay")?
        .split_whitespace()
        .last()?
        .parse::<u64>()
        .ok()?;
    let locks_by_itself = locks && idle > 0;
    Some(Check {
        name: "Screen Lock",
        purpose: "Opening it while nobody is at it",
        ok: !locks_by_itself,
        required: false,
        detail: if locks_by_itself {
            format!(
                "locks after {} idle, and GNOME shares no picture of a locked screen until \
                 someone unlocks it here",
                match idle {
                    s if s % 60 == 0 && s >= 60 => format!("{} min", s / 60),
                    s => format!("{s} s"),
                }
            )
        } else {
            "doesn't lock on its own".to_owned()
        },
        fix: locks_by_itself.then(|| {
            "In Settings, Privacy & Security, Screen Lock, turn off Automatic Screen Lock. Anyone \
             at the computer then gets your desktop when you leave it."
                .to_owned()
        }),
    })
}

/// Whether this computer's own firewall lets callers from outside reach
/// the ports that face them: the guest port, which a guest elsewhere
/// calls (a router is asked to open it only when this says nothing
/// blocks it), and the host's port when the local network or the
/// internet is one of its ways. Tailscale lets its own traffic in.
pub(super) fn linux_firewall(data_dir: &Path) -> Check {
    use crate::linux::firewall::{Verdict, udp_from_outside};
    let file = crate::settings::load(data_dir).unwrap_or_default();
    let settings = crate::settings::Resolved::new(&file, &crate::settings::Values::new());
    let (lan, open, port) = other_ways(data_dir);
    let mut ports = vec![(settings.number("guest-port") as u16, "the guest port")];
    if lan || open {
        ports.push((port, "the port your devices call"));
    }
    let mut check = Check {
        name: "Firewall",
        purpose: "Letting guests elsewhere and your devices on other ways reach Pace Remote",
        ok: true,
        required: false,
        detail: String::new(),
        fix: None,
    };
    let mut said = Vec::new();
    let mut fixes = Vec::new();
    for (port, what) in ports {
        match udp_from_outside(port) {
            Verdict::Allows(why) => said.push(format!("{what} (UDP {port}) is let in: {why}")),
            Verdict::Blocks { why, fix } => {
                check.ok = false;
                said.push(format!("{what} (UDP {port}) is not let in: {why}"));
                fixes.push(fix);
            }
            Verdict::Unknown(why) => {
                check.ok = false;
                said.push(format!("{what} (UDP {port}) can't be checked: {why}"));
            }
        }
    }
    check.detail = said.join("; ");
    if !fixes.is_empty() {
        fixes.dedup();
        check.fix = Some(fixes.join(" "));
    }
    check
}
