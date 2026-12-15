//! The Mac's checks: Screen Recording and Accessibility, the clipboard's
//! keeper, the firewall and the microphone for viewers.

use super::*;

/// Screen capture and input on macOS: the two privacy permissions, and
/// whether the capture actually starts.
/// What to do when a switch is on and the host still lacks the grant.
const RESET: &str = "Turned on and still not allowed (a switch an earlier copy left counts for \
                     nothing), or macOS no longer asks? Run `pace doctor reset-permissions`, \
                     or Reset Permissions in the app: it clears Pace Remote's own entries and \
                     restarts sharing, so macOS asks again.";

pub(super) fn screen_and_input(screen: &Screen, data_dir: &Path) -> Vec<Check> {
    use crate::{
        macos::{ACCESSIBILITY_PANE, SCREEN_RECORDING_PANE, accessibility_allowed},
        platform::{Capture, ScreenCapture},
    };
    let purpose = "Seeing the screen";
    // macOS grants these per program, and a host started by launchd is one
    // of its own: while one runs, its grants are the ones that matter, not
    // those of the app or terminal running this check.
    if let Some(host) = crate::macos::grants::of_running_host(data_dir) {
        let who = format!("the running host ({})", host.program);
        let check = |name, purpose, ok, yes: &str, no: &str, pane: &str, list: &str| Check {
            name,
            purpose,
            ok,
            required: name == "Screen Recording",
            detail: format!("{} for {who}", if ok { yes } else { no }),
            fix: (!ok).then(|| {
                format!(
                    "In System Settings, open Privacy & Security, then {list}, and turn on {}; \
                     add it with the + button if it isn't listed. Then restart sharing. To open \
                     that pane: `open \"{pane}\"`. {RESET}",
                    host.program
                )
            }),
        };
        return vec![
            check(
                "Screen Recording",
                purpose,
                host.screen,
                "allowed",
                "not allowed",
                SCREEN_RECORDING_PANE,
                "Screen & System Audio Recording",
            ),
            check(
                "Accessibility",
                "Mouse and keyboard from the device",
                host.accessibility,
                "allowed; input is posted with CGEvent",
                "not allowed, so Pace Remote is view-only,",
                ACCESSIBILITY_PANE,
                "Accessibility",
            ),
            mac_clipboard(),
        ];
    }
    // Inside the app, macOS lists the app; elsewhere, whatever started
    // the program is the one asked.
    let who = match crate::macos::listed_as() {
        "pace-host" => {
            "the program pace-host is started from (Terminal, iTerm, or sshd-keygen-wrapper for a remote shell)"
        }
        _ => "Pace Remote",
    };
    let screen_fix = format!(
        "In System Settings, open Privacy & Security, then Screen & System Audio Recording, and \
            turn on {who}; add it with the + button if it isn't listed. Then quit and restart it. \
            To open that pane: `open \"{SCREEN_RECORDING_PANE}\"`. {RESET}"
    );
    let capture = if crate::macos::screen_recording_allowed() {
        match Capture::for_screen(screen) {
            Ok(c) => Check {
                name: "Screen Recording",
                purpose,
                ok: true,
                required: true,
                detail: format!("allowed; {}, {}x{}", c.describe(), c.width(), c.height()),
                fix: None,
            },
            Err(e) => Check {
                name: "Screen Recording",
                purpose,
                ok: false,
                required: true,
                detail: format!("allowed, but the capture wouldn't start: {e:#}"),
                fix: Some(
                    "Run pace-host as the user signed in at the Mac's screen, with the screen \
                     unlocked."
                        .to_owned(),
                ),
            },
        }
    } else {
        Check {
            name: "Screen Recording",
            purpose,
            ok: false,
            required: true,
            detail: "not allowed for this program".to_owned(),
            fix: Some(screen_fix),
        }
    };
    let allowed = accessibility_allowed();
    let input = Check {
        name: "Accessibility",
        purpose: "Mouse and keyboard from the device",
        ok: allowed,
        required: false,
        detail: if allowed {
            "allowed; input is posted with CGEvent".to_owned()
        } else {
            "not allowed for this program, so Pace Remote is view-only".to_owned()
        },
        fix: (!allowed).then(|| {
            format!(
                "In System Settings, open Privacy & Security, then Accessibility, and turn on \
                    {who}; add it with the + button if it isn't listed. To open that pane: `open \
                    \"{ACCESSIBILITY_PANE}\"`. {RESET}"
            )
        }),
    };
    vec![capture, input, mac_clipboard()]
}

/// The Mac's microphone for viewers: whether an administrator added it,
/// macOS loaded it, and this account's host may play into it.
pub(super) fn mac_microphone() -> Check {
    use crate::macos::microphone_driver as driver;
    let name = "Microphone";
    let purpose = "Letting a device's microphone be a microphone on this Mac";
    if !driver::allowed() {
        return Check {
            name,
            purpose,
            ok: false,
            required: false,
            detail: "not used on a stand-in machine".to_owned(),
            fix: None,
        };
    }
    let status = driver::status();
    Check {
        name,
        purpose,
        ok: status.ready(),
        required: false,
        detail: status.words(),
        fix: (!status.ready()).then(|| driver::FIX.to_owned()),
    }
}

/// Whether macOS lets this program read the clipboard on its own, which
/// sending what is copied on the Mac needs (macOS 15.4 and later ask).
fn mac_clipboard() -> Check {
    use crate::macos::clipboard::{Access, PASTE_PANE, access};
    let state = access();
    let (ok, detail) = match state {
        Access::Allowed => (true, "allowed both ways".to_owned()),
        Access::NotAsked => (
            true,
            "not asked yet: the first time a device shares the clipboard, macOS asks whether \
             pace-host may paste from other apps"
                .to_owned(),
        ),
        Access::Ask => (
            false,
            "macOS asks before every read, so what is copied here isn't sent; what a device \
             copies still arrives"
                .to_owned(),
        ),
        Access::Denied => (
            false,
            "macOS denies reading it, so what is copied here isn't sent; what a device copies \
             still arrives"
                .to_owned(),
        ),
    };
    Check {
        name: "Clipboard",
        purpose: "Sending what is copied on this Mac to the device",
        ok,
        required: false,
        detail,
        fix: (!ok).then(|| format!("Set pace-host to Always Allow in {PASTE_PANE}.")),
    }
}

/// Whether the macOS application firewall lets your devices reach this
/// program. It goes by program, not by address, so what it does to the
/// tailnet it does to the local network and an open port too. It is read
/// with Apple's own `socketfilterfw`, which needs no elevation to report.
pub(super) fn mac_firewall(data_dir: &Path) -> Check {
    use crate::macos::firewall::State;
    let name = "macOS Firewall";
    let purpose = "Letting your devices reach Pace Remote";
    let (lan, open, _) = other_ways(data_dir);
    // Who a block keeps out, by the ways that are on.
    let kept_out = match (lan, open) {
        (_, true) => ", so no device can reach it, on your local network or from the internet",
        (true, false) => ", so devices on your local network can't reach it",
        _ => ", so your devices can't reach it",
    };
    let check = |ok: bool, detail: String, fix: Option<String>| Check {
        name,
        purpose,
        ok,
        required: false,
        detail,
        fix,
    };
    let settings = "In System Settings, open Network, then Firewall, then Options, and set \
                    pace-host to Allow incoming connections.";
    match crate::macos::firewall::state() {
        State::Unknown => check(false, "can't be checked".to_owned(), None),
        State::Off => check(
            true,
            "turned off, so nothing blocks Pace Remote".to_owned(),
            None,
        ),
        State::BlockAll => check(
            false,
            format!("on, and blocking all incoming connections{kept_out}"),
            Some(format!(
                "Turn off Block all incoming connections. {settings}"
            )),
        ),
        State::Allowed => check(
            true,
            "on; this program may accept incoming connections".to_owned(),
            None,
        ),
        State::Blocked => check(
            false,
            format!("on, and blocking this program{kept_out}"),
            Some(settings.to_owned()),
        ),
        State::NoRule => check(
            false,
            format!("on, and this program has no rule yet{kept_out} until it is allowed"),
            Some(format!(
                "The first time a device connects, macOS asks whether pace-host may accept \
                 incoming network connections: click Allow. {settings} A rebuilt or moved \
                 program is asked about again."
            )),
        ),
    }
}
