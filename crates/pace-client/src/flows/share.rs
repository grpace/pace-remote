//! This Computer: one Share switch, and only what needs fixing.
//!
//! Only a computer can be opened, so only a desktop's app draws this (a
//! phone or tablet opens computers; it is never opened). The app runs
//! `pace-host` and the system's service manager (`native::Host`); what
//! each answer means is said here.

use crate::{
    Device,
    flow::{
        Block, CodeLook, DisclosureLine, Effect, Flow, FlowButton, LampKind, Out, Problem, Screen,
        Steps, Toggle, Tone,
    },
    native::{Host, HostChange, HostChanged, HostCheck, HostFacts, HostFailed},
    runtime,
};
use pace_network::fleet::Role;
use std::sync::Arc;

/// The action the doctor names for a missing software encoder.
const GET_OPENH264: &str = "get-openh264";
const ADD_SCREENS: &str = "add-screens";
const REMOVE_SCREENS: &str = "remove-screens";

/// A join code being shown, and when it runs out.
type ShownCode = (String, std::time::Instant);

struct Share {
    /// Open to the Internet was switched on and waits for its person to
    /// read what that means and say yes.
    opening: bool,
    /// The change being made now.
    doing: Option<HostChange>,
    /// Waiting to join as a computer the fleet can open: the code, once
    /// there is one, and what stops the wait.
    joining: Option<(Option<ShownCode>, Arc<tokio::sync::Notify>)>,
    /// Fallback terminal command shown only inside a collapsed Disclosure if
    /// the system's graphical administrator prompt could not open.
    manual_command: Option<String>,
}

pub(crate) fn is_permission_check(name: &str) -> bool {
    matches!(
        name,
        "Screen Recording" | "Accessibility" | "Screen-Sharing Consent"
    )
}

pub(super) fn start(device: Arc<Device>) -> Arc<Flow> {
    Flow::begin(
        device,
        Share {
            opening: false,
            doing: None,
            joining: None,
            manual_command: None,
        },
        |_, out| {
            // While This Computer is open and any OS screen/input permission is
            // missing, gently re-check every 4s so granting permission in System
            // Settings turns the checklist green automatically.
            out.work(|device, later| {
                while later.alive() {
                    std::thread::sleep(std::time::Duration::from_secs(4));
                    if !later.alive() {
                        break;
                    }
                    let Some(desk) = device.desk.as_ref() else {
                        break;
                    };
                    let host = desk.host();
                    let missing_perm = matches!(
                        host.facts().checks,
                        Some(Ok(ref checks))
                            if checks.iter().any(|c| !c.ok && is_permission_check(&c.name))
                    );
                    host.recheck_permissions();
                    if missing_perm {
                        host.recheck_quietly();
                        later.then(|_, _| {});
                    }
                }
            });
        },
    )
}

/// What a change that did not happen is called, and why.
pub(super) fn failed(change: HostChange, why: &HostFailed) -> Problem {
    let title = match change {
        HostChange::Start => "Couldn't start sharing",
        HostChange::Stop => "Couldn't stop sharing",
        HostChange::AtSignIn(true) if cfg!(windows) => "Couldn't install the service",
        HostChange::AtSignIn(true) => "Couldn't install the system service",
        HostChange::AtSignIn(false) => "Couldn't stop sharing",
        HostChange::GetOpenH264 => "Couldn't get OpenH264",
        HostChange::RemoveOpenH264 => "Couldn't remove OpenH264",
        HostChange::DisplayDriver(true) => "Couldn't add the display driver",
        HostChange::DisplayDriver(false) => "Couldn't remove the display driver",
        HostChange::Launcher(true) => "Couldn't add Pace Remote to the launcher",
        HostChange::Launcher(false) => "Couldn't take Pace Remote out of the launcher",
        HostChange::LocalNetwork(_) => "Couldn't change Local Network",
        HostChange::LocalNetworkIfNoTailnet => "Couldn't open Local Network",
        HostChange::OpenToInternet(_) => "Couldn't change Open to the Internet",
        HostChange::AskConsent => "Couldn't save screen-sharing consent",
        HostChange::ResetPermissions => "Couldn't reset permissions",
        HostChange::GameControllers(_) => "Couldn't change Game Controllers",
        HostChange::AgentMarks(_) => "Couldn't change Show What Agents Do",
    };
    let detail = match why {
        HostFailed::NotApproved if cfg!(windows) => {
            "Administrator approval was canceled or did not complete. Nothing changed.".to_owned()
        }
        HostFailed::NotApproved => {
            "Administrator approval was canceled. Nothing changed.".to_owned()
        }
        HostFailed::NoPrompt { why, .. } => format!(
            "Couldn't open the system administrator prompt ({why}). Open Manual Command below if \
             you want to run it yourself."
        ),
        HostFailed::NoProgram(why) => format!(
            "Pace Remote's background host helper isn't available next to this app ({why})."
        ),
        HostFailed::Said(said) => pace_ssh::words::sentence(said),
    };
    Problem::new(title, detail)
}

/// What a change that happened means: a notice's title and what it says.
pub(super) fn changed_words(changed: &HostChanged) -> (String, String) {
    let sharing = "Sharing this computer".to_owned();
    match changed {
        // A Mac's host asks for its permissions as it starts: say so as
        // the prompts appear, not that it is already open to the fleet.
        HostChanged::Started if cfg!(target_os = "macos") => (
            sharing,
            "Sharing starts at each sign-in. If macOS asks for Screen Recording or Accessibility, \
             turn it on in System Settings (Privacy & Security), then turn Share This Computer \
             off and on. Until both are on, your devices connect but see nothing."
                .into(),
        ),
        HostChanged::Started => (
            sharing,
            "Your devices can open it now and after a restart.".into(),
        ),
        HostChanged::StartedAtSignInOnly => (
            sharing,
            "Administrator approval wasn't allowed, so this computer shares while you're signed \
             in. Turn on Keep Sharing at the Sign-In and Lock Screen anytime to try again."
                .into(),
        ),
        HostChanged::StartedDemo => (
            sharing,
            "Your devices can open it while this app runs: a stand-in's host, not a service."
                .into(),
        ),
        HostChanged::Stopped => (
            "Stopped sharing this computer".into(),
            "This computer no longer shares its screen.".into(),
        ),
        HostChanged::StoppedSystemService => (
            "Stopped sharing this computer".into(),
            "The system service is off, and this computer's key is yours again.".into(),
        ),
        HostChanged::AtSignIn(true) if cfg!(windows) => (
            sharing,
            "This computer now shares as soon as Windows starts, so after a restart it opens at \
             the sign-in screen. Shells and files still run as whoever is signed in."
                .into(),
        ),
        HostChanged::AtSignIn(true) => (
            sharing,
            "This computer now shares as soon as it starts, so after a restart it opens at the \
             sign-in screen, and you can unlock it from your devices. Shells and files still run \
             as you."
                .into(),
        ),
        HostChanged::AtSignIn(false) => {
            (sharing, "This computer now shares once you sign in.".into())
        }
        HostChanged::GotOpenH264 => (
            "OpenH264 is in place".into(),
            "Downloaded from Cisco and checked. This computer uses it from the next connection."
                .into(),
        ),
        HostChanged::RemovedOpenH264 => (
            "OpenH264 is removed".into(),
            "The copy from Cisco is gone. This Computer offers it again if it's needed.".into(),
        ),
        HostChanged::DisplayDriver(true) => (
            "This computer can add screens".into(),
            "Pace Remote's display driver is installed. A device that opens this computer can ask \
             for a screen of its own."
                .into(),
        ),
        HostChanged::DisplayDriver(false) => (
            "The display driver is removed".into(),
            "The driver and its certificate are gone from this computer.".into(),
        ),
        HostChanged::Launcher(lines) => ("Your launcher".into(), format!("{}.", lines.join(". "))),
        HostChanged::LocalNetwork(true) => (
            "On your local network".into(),
            "Your devices on the same network can find and open this computer without Tailscale."
                .into(),
        ),
        HostChanged::LocalNetwork(false) => (
            "Off your local network".into(),
            "This computer no longer listens on your local network.".into(),
        ),
        HostChanged::LocalNetworkForNoTailnet => (
            "On your local network".into(),
            "Tailscale isn't in use here, so Local Network is on. Your devices on the same \
             network can open this computer once it shares its screen. To reach it from anywhere, \
             sign in to Tailscale."
                .into(),
        ),
        HostChanged::WaysKept => (String::new(), String::new()),
        HostChanged::OpenToInternet(true) => (
            "Open to the internet".into(),
            "This computer now answers on every address. Forward its port from your router and \
             give your devices its public address."
                .into(),
        ),
        HostChanged::OpenToInternet(false) => (
            "Closed to the internet".into(),
            "This computer no longer answers on every address. Remove the port forward from \
             your router too."
                .into(),
        ),
        HostChanged::GameControllers(true) => (
            "Game controllers can play here".into(),
            "Your devices' controllers reach this computer from their next session.".into(),
        ),
        HostChanged::GameControllers(false) => (
            "Game controllers are off here".into(),
            "Your devices' controllers no longer reach this computer.".into(),
        ),
        HostChanged::AgentMarks(true) => (
            "Agents' outline and pointer show here".into(),
            "While an AI agent uses this computer, you see what it looks at and where it acts."
                .into(),
        ),
        HostChanged::AgentMarks(false) => (
            "Agents' outline and pointer are off here".into(),
            "An agent using this computer still shows its name and Stop at the top of the screen."
                .into(),
        ),
        HostChanged::ResetPermissions => (
            "Permissions reset".into(),
            "macOS forgot Pace Remote's switches, and sharing started again. When macOS asks for \
             Screen Recording and Accessibility, allow both."
                .into(),
        ),
        HostChanged::AskedConsent => (
            "Screen sharing allowed".into(),
            "Your desktop remembered screen-sharing consent for unattended connections.".into(),
        ),
    }
}

/// Before a computer shares: with no tailnet in use nobody could reach it,
/// so Local Network comes on (`pace-host settings without-tailnet`, which
/// leaves a choice its person made). What that came to is said once,
/// beside what sharing says.
pub(super) fn way_in(host: &dyn Host) -> Result<HostChanged, HostFailed> {
    host.change(HostChange::LocalNetworkIfNoTailnet)
}

/// Says what [`way_in`] did, when it did anything.
pub(super) fn say_way_in<S: Steps>(way: Result<HostChanged, HostFailed>, out: &mut Out<S>) {
    match way {
        Ok(HostChanged::WaysKept) => {}
        Ok(changed) => {
            let (title, detail) = changed_words(&changed);
            out.notice(Tone::Good, title, detail);
        }
        Err(why) => out.effect(failed(HostChange::LocalNetworkIfNoTailnet, &why).notice()),
    }
}

/// Whether this computer is in its fleet's list as a computer to open.
pub(crate) fn shared_here(device: &Device) -> bool {
    let Some(fleet) = device.fleet_dir().load().ok().flatten() else {
        return false;
    };
    let own = device.own_keys();
    device.desk.is_some()
        && fleet
            .roster
            .members
            .iter()
            .any(|m| m.host.is_some() && m.keys().iter().any(|k| own.contains(k)))
}

/// After Create a Fleet: a computer created with Share This Computer's
/// Screen on is in its roster as a computer, and its host starts now.
/// `None` for any other device.
pub(super) fn start_if_added(device: &Device) -> Option<Result<HostChanged, HostFailed>> {
    if !shared_here(device) {
        return None;
    }
    let host = device.desk.as_ref()?.host();
    let started = host.change(HostChange::Start);
    host.check_again();
    Some(started)
}

/// Says how [`start_if_added`] went.
pub(super) fn say_started<S: Steps>(started: Result<HostChanged, HostFailed>, out: &mut Out<S>) {
    match started {
        Ok(changed @ HostChanged::StartedAtSignInOnly) => {
            let (title, detail) = changed_words(&changed);
            out.notice(Tone::Warning, title, detail);
        }
        Ok(changed) => {
            let (_, detail) = changed_words(&changed);
            out.notice(Tone::Live, "This computer is in your fleet", detail);
        }
        Err(why) => out.effect(failed(HostChange::Start, &why).notice()),
    }
}

/// How this computer stands, read from the fleet and the host's facts.
struct Standing {
    /// Its name in the fleet: what `ssh` and its address use.
    name: String,
    /// What a person reads as its name: what they typed.
    shown: String,
    in_fleet: bool,
    in_roster: bool,
    admin: bool,
    facts: HostFacts,
    service: Option<HostCheck>,
    at_sign_in: bool,
    demo: bool,
    shared: bool,
    by_hand: bool,
}

fn standing(device: &Device, host: &dyn Host) -> Standing {
    let fleet = device.fleet_dir().load().ok().flatten();
    let own = device.own_keys();
    let me = fleet.as_ref().and_then(|f| {
        f.roster
            .members
            .iter()
            .find(|m| m.keys().iter().any(|k| own.contains(k)))
            .cloned()
    });
    let facts = host.facts();
    let service = match &facts.checks {
        Some(Ok(checks)) => checks.iter().find(|c| c.name == "Service").cloned(),
        _ => None,
    };
    let installed = service
        .as_ref()
        .is_some_and(|s| !s.detail.starts_with("not installed"));
    let at_sign_in = service.as_ref().is_some_and(|s| {
        s.detail.contains("system service") || s.detail.contains("Pace Remote Host")
    });
    let in_roster = me.as_ref().is_some_and(|m| m.host.is_some());
    let demo = facts.demo == Some(true);
    Standing {
        name: me
            .as_ref()
            .map_or_else(pace_cli::hostname, |m| m.name.clone()),
        shown: me
            .as_ref()
            .map_or_else(pace_cli::hostname, |m| m.shown().to_owned()),
        in_fleet: fleet.is_some(),
        in_roster,
        admin: device.paths().holds_root_key(),
        shared: in_roster && (installed || demo || facts.running.is_some()),
        by_hand: in_roster && !installed && !demo && facts.running.is_some(),
        at_sign_in,
        demo,
        service,
        facts,
    }
}

impl Share {
    fn change(&mut self, change: HostChange, out: &mut Out<Self>) {
        if self.doing.is_some() {
            return;
        }
        self.doing = Some(change);
        out.run(
            move |device| {
                let host = device.desk.as_ref().map(|d| d.host());
                host.map(|h| {
                    let way = (change == HostChange::Start).then(|| way_in(h.as_ref()));
                    let result = h.change(change);
                    h.check_again();
                    (way, result)
                })
            },
            move |me, result, out| {
                me.doing = None;
                let (way, result) = match result {
                    Some((way, result)) => (way, Some(result)),
                    None => (None, None),
                };
                if let Some(way) = way {
                    say_way_in(way, out);
                }
                match result {
                    Some(Ok(changed)) => {
                        me.manual_command = None;
                        let (title, detail) = changed_words(&changed);
                        let tone = match changed {
                            HostChanged::Stopped
                            | HostChanged::StoppedSystemService
                            | HostChanged::GotOpenH264
                            | HostChanged::RemovedOpenH264
                            | HostChanged::DisplayDriver(_)
                            | HostChanged::LocalNetwork(_)
                            | HostChanged::LocalNetworkForNoTailnet
                            | HostChanged::WaysKept
                            | HostChanged::OpenToInternet(false)
                            | HostChanged::GameControllers(_)
                            | HostChanged::AgentMarks(_)
                            | HostChanged::Launcher(_) => Tone::Good,
                            HostChanged::StartedAtSignInOnly
                            | HostChanged::OpenToInternet(true) => Tone::Warning,
                            _ => Tone::Live,
                        };
                        out.notice(tone, title, detail);
                    }
                    Some(Err(why)) => {
                        if let HostFailed::NoPrompt { command, .. } = &why {
                            me.manual_command = Some(command.clone());
                        }
                        out.effect(failed(change, &why).notice());
                    }
                    None => {}
                }
                out.effect(Effect::Reload);
            },
        );
    }

    /// Makes this computer one the fleet can open. An admin device signs
    /// its own host key into the roster; any other, in a fleet or not
    /// yet, waits with a join code for an admin device to type, and that
    /// one pairing admits it. Asking to be opened is asking to share:
    /// once it is in the roster its host starts.
    fn share_this_computer(&mut self, name: String, admin: bool, out: &mut Out<Self>) {
        if self.doing.is_some() || self.joining.is_some() {
            return;
        }
        if admin {
            self.doing = Some(HostChange::Start);
            out.run(
                move |device| {
                    let host = device
                        .desk
                        .as_ref()
                        .map(|d| d.host())
                        .ok_or_else(|| Problem::new("Couldn't add this computer", ""))?;
                    let _key = device.key_use();
                    let paths = device.paths();
                    let key = paths
                        .host_key_for_change()
                        .map_err(|e| device.problem("Couldn't add this computer", &e))?;
                    let address = host.address();
                    pace_cli::resign(&paths, pace_cli::SHARING_THIS, |roster| {
                        roster.enroll(
                            &name,
                            Role::Host,
                            key,
                            Some(address),
                            pace_cli::now_secs(),
                        )?;
                        Ok(())
                    })
                    .map_err(|e| device.problem("Couldn't add this computer", &e))?;
                    device.spread(None);
                    let way = way_in(host.as_ref());
                    let started = host.change(HostChange::Start);
                    host.check_again();
                    Ok((way, started))
                },
                |me, result: Result<_, Problem>, out| {
                    me.doing = None;
                    out.effect(Effect::Reload);
                    let result = result.map(|(way, started)| {
                        say_way_in(way, out);
                        started
                    });
                    match result {
                        Ok(Ok(changed)) => {
                            let (_, detail) = changed_words(&changed);
                            out.notice(Tone::Live, "This computer is in your fleet", detail);
                        }
                        Ok(Err(why)) => out.effect(failed(HostChange::Start, &why).notice()),
                        Err(problem) => out.effect(problem.notice()),
                    }
                },
            );
            return;
        }
        let stop = Arc::new(tokio::sync::Notify::new());
        self.joining = Some((None, stop.clone()));
        out.work(move |device, later| {
            let Some(host) = device.desk.as_ref().map(|d| d.host()) else {
                return;
            };
            let failed_to = |problem: Problem| {
                later.then(|me, out| {
                    me.joining = None;
                    out.effect(problem.notice());
                })
            };
            let listen = match device.join_listen() {
                Ok(listen) => listen,
                Err(problem) => return failed_to(problem),
            };
            let waiting = match runtime().block_on(pace_cli::wait_to_join(
                &device.paths(),
                Some(name),
                Some(host.address()),
                listen,
            )) {
                Ok(waiting) => waiting,
                Err(e) => return failed_to(device.problem("Couldn't wait to join", &e)),
            };
            let code = waiting.code().to_string();
            let expires = std::time::Instant::now() + pace_cli::JOIN_CODE_LIFETIME;
            later.then(move |me, _| {
                if let Some((shown, _)) = &mut me.joining {
                    *shown = Some((code, expires));
                }
            });
            let ran_out = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let joined = runtime().block_on(
                waiting.wait(super::join_code_lasts(stop, ran_out.clone()), |news| {
                    tracing::info!("waiting to join: {news}")
                }),
            );
            let joined = match joined {
                Ok(Some(joined)) => joined,
                Ok(None) if ran_out.load(std::sync::atomic::Ordering::Relaxed) => {
                    return failed_to(super::words::join_code_ran_out());
                }
                Ok(None) => return later.then(|me, _| me.joining = None),
                Err(e) => return failed_to(device.problem("Stopped waiting to join", &e)),
            };
            let way = way_in(host.as_ref());
            let started = host.change(HostChange::Start);
            host.check_again();
            later.then(move |me, out| {
                me.joining = None;
                out.effect(Effect::Reload);
                out.notice(
                    Tone::Live,
                    "This computer is in your fleet",
                    format!(
                        "It joined as {}, and starts sharing its screen now.",
                        joined
                            .fleet
                            .roster
                            .member(&joined.name)
                            .map_or(joined.name.as_str(), |m| m.shown())
                    ),
                );
                say_way_in(way, out);
                match started {
                    Err(why) => out.effect(failed(HostChange::Start, &why).notice()),
                    Ok(HostChanged::StartedAtSignInOnly) => {
                        let (title, detail) = changed_words(&HostChanged::StartedAtSignInOnly);
                        out.notice(Tone::Warning, title, detail);
                    }
                    Ok(_) => {}
                }
            });
        });
    }
}

/// A name in Title Case, for names that arrive as data (the doctor's
/// check names): each word capitalized but the small ones, unless first
/// or last. Words already capitalized inside, such as SSH, are kept.
fn title_case(text: &str) -> String {
    const SMALL: [&str; 12] = [
        "a", "an", "the", "and", "or", "of", "to", "on", "in", "at", "by", "for",
    ];
    let words: Vec<&str> = text.split(' ').collect();
    let last = words.len().saturating_sub(1);
    words
        .iter()
        .enumerate()
        .map(|(i, word)| {
            if i != 0 && i != last && SMALL.contains(&word.to_lowercase().as_str()) {
                word.to_lowercase()
            } else {
                let mut chars = word.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Steps for Share {
    fn screen(&self, device: &Arc<Device>) -> Screen {
        let Some(desk) = &device.desk else {
            return Screen {
                title: "This Computer".into(),
                blocks: vec![Block::text(
                    "A phone or tablet opens your computers. It can't be opened itself.",
                )],
                ..Default::default()
            };
        };
        let host = desk.host();
        let s = standing(device, host.as_ref());
        let shown = |text: &str| desk.shown(text);
        let name = &s.name;
        let starting = matches!(
            self.doing,
            Some(HostChange::Start | HostChange::AtSignIn(true))
        );
        let stopping = self.doing == Some(HostChange::Stop);

        // The answer, in one sentence under the switch.
        let line = if !s.in_roster {
            let mut line = "Lets your own devices open its screen, a terminal and its files, \
                            signed in as you."
                .to_owned();
            if !s.admin {
                line.push_str(" It shows a code to type on an admin device.");
            }
            line
        } else if starting {
            "Starting now, and at each sign-in.".to_owned()
        } else if s.demo {
            "A stand-in's host runs it while this app runs, never a service.".to_owned()
        } else if let Some(pid) = s.facts.running.filter(|_| s.by_hand) {
            format!(
                "Sharing was started by hand (process {pid}) and stops with it. Stop it to have \
                 sharing start by itself."
            )
        } else if s.shared && s.service.as_ref().is_some_and(|c| !c.ok) {
            "Set to start by itself, but not running.".to_owned()
        } else if s.shared {
            format!(
                "Your devices can open its screen, a terminal and its files (`ssh {name}`), \
                 signed in as you."
            )
        } else {
            "Your devices can't open it now.".to_owned()
        };
        let mut blocks = Vec::new();
        if s.shared && !s.by_hand {
            let (lamp, badge) = if s.service.as_ref().is_some_and(|c| !c.ok) {
                (LampKind::Warning, "Not Running")
            } else if s.at_sign_in {
                (LampKind::Live, "Sharing \u{b7} Sign-In Screen Too")
            } else {
                (LampKind::Live, "Sharing \u{b7} While Signed In")
            };
            blocks.push(Block::Status {
                name: "Sharing".into(),
                lamp,
                word: badge.into(),
                text: String::new(),
                working: starting || stopping,
            });
        }
        blocks.push(
            Toggle::switch("share", "Share This Computer", s.shared || starting)
                .detail(line)
                .enabled(!s.by_hand && self.doing.is_none() && self.joining.is_none())
                .pending(starting || stopping)
                .block(),
        );
        // A Mac asks its owner before any program sees the screen or
        // moves the pointer: say what is about to be asked, and why.
        if cfg!(target_os = "macos") && !s.shared {
            blocks.push(Block::small(format!(
                "macOS then asks twice, for {}: Screen Recording, so your devices can see this \
                 Mac, and Accessibility, so their mouse and keyboard work. Allow it in each.",
                s.facts.listed_as
            )));
        }
        // While this computer waits to join: the code to type on an
        // admin device.
        if let Some((code, _)) = &self.joining {
            match code {
                Some((code, expires)) => {
                    let secs = expires
                        .saturating_duration_since(std::time::Instant::now())
                        .as_secs();
                    blocks.push(Block::heading("The Code to Type"));
                    blocks.push(Block::code(code, CodeLook::Join));
                    blocks.push(Block::text(format!(
                        "On an admin device, choose {}, then Enter Join Code, and type this \
                         code, or scan it with a phone. Then {} starts sharing its screen.",
                        super::words::ADD_A_DEVICE,
                        s.shown
                    )));
                    blocks.push(Block::Working {
                        text: "Waiting to join. The code works for".into(),
                        clock: Some(format!("{}:{:02}", secs / 60, secs % 60)),
                    });
                }
                None => blocks.push(Block::working("Getting a code…")),
            }
            blocks.push(Block::button(
                FlowButton::quiet("stop-waiting", "Stop Waiting"),
                "",
            ));
        }
        // The service that starts with the computer, before anyone signs
        // in, in place of the one that starts at sign-in.
        if s.shared && !s.demo && !s.by_hand {
            blocks.push(Block::Divider);
            blocks.push(
                Toggle::switch(
                    "sign-in",
                    "Keep Sharing at the Sign-In and Lock Screen",
                    s.at_sign_in,
                )
                .detail(if cfg!(windows) {
                    "Runs in the background so you can unlock and sign in to this computer \
                     remotely, and see system prompts. Requires administrator permission once."
                } else {
                    "Runs in the background so you can unlock and sign in to this computer \
                     remotely after a restart. Requires administrator permission once."
                })
                .enabled(self.doing.is_none())
                .pending(matches!(self.doing, Some(HostChange::AtSignIn(_))))
                .block(),
            );
            if let Some(cmd) = &self.manual_command {
                blocks.push(Block::Disclosure {
                    id: "manual-admin-cmd".into(),
                    title: "Manual Command".into(),
                    summary: "If the administrator prompt didn't open".into(),
                    lines: Vec::new(),
                    code: Some(cmd.clone()),
                    button: None,
                });
            }
        }
        let mut primary_used = false;
        self.permissions_checklist(device, &s, &mut primary_used, &mut blocks);
        self.ways_in(&s, &mut blocks);
        self.needs_fixing(device, &s, &shown, &mut primary_used, &mut blocks);
        self.downloaded_codec(&s, &mut blocks);
        self.display_driver(&s, &mut primary_used, &mut blocks);
        Screen {
            title: "This Computer".into(),
            subtitle: if s.in_fleet {
                format!("Known to your fleet as {}", s.shown)
            } else {
                String::new()
            },
            blocks,
            back: self.joining.is_some().then(|| "stop-waiting".to_owned()),
            busy: self.doing.is_some(),
            ..Default::default()
        }
    }

    fn set_on(&mut self, id: &str, on: bool, out: &mut Out<Self>) {
        let Some(desk) = out.device.desk.clone() else {
            return;
        };
        match id {
            "share" => {
                let s = standing(&out.device, desk.host().as_ref());
                match (on, s.in_roster) {
                    (true, false) => self.share_this_computer(s.name, s.admin, out),
                    (true, true) => self.change(HostChange::Start, out),
                    (false, _) => self.change(HostChange::Stop, out),
                }
            }
            "sign-in" => self.change(HostChange::AtSignIn(on), out),
            "local-network" => self.change(HostChange::LocalNetwork(on), out),
            "gamepads" => self.change(HostChange::GameControllers(on), out),
            "agent-marks" => self.change(HostChange::AgentMarks(on), out),
            // Turning it on waits for a yes to what it means.
            "open-to-internet" if on => self.opening = true,
            "open-to-internet" => {
                self.opening = false;
                self.change(HostChange::OpenToInternet(false), out);
            }
            _ => {}
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        match id {
            "check" => {
                if let Some(desk) = &out.device.desk {
                    desk.host().check_again();
                }
            }
            crate::for_ai::PRESS => {
                let checks = out
                    .device
                    .desk
                    .as_ref()
                    .and_then(|d| d.host().facts().checks);
                let measured = out.device.measured_permissions();
                if let Some(report) = crate::for_ai::this_computer(checks.as_ref(), &measured) {
                    crate::for_ai::copy(&report, out);
                }
            }
            crate::permissions::RESET => self.change(HostChange::ResetPermissions, out),
            "all-permissions" => out.effect(Effect::Start {
                flow: crate::flow::FlowKind::SystemPermissions { first_run: false },
            }),
            _ if let Some(press) =
                crate::permissions::press(&out.device.measured_permissions(), id) =>
            {
                use crate::permissions::Press;
                match press {
                    Press::Consent => self.change(HostChange::AskConsent, out),
                    Press::Open { grant, url } => out.effect(Effect::OpenSettings { grant, url }),
                    Press::Ask(grant) => out.effect(Effect::AskPermission { grant }),
                    Press::Reveal(path) => out.effect(Effect::Reveal { path }),
                    Press::Link(url) => out.effect(Effect::OpenLink { url }),
                    Press::ThisComputer => {}
                }
            }
            "get-openh264" => self.change(HostChange::GetOpenH264, out),
            "remove-openh264" => self.change(HostChange::RemoveOpenH264, out),
            ADD_SCREENS => self.change(HostChange::DisplayDriver(true), out),
            REMOVE_SCREENS => self.change(HostChange::DisplayDriver(false), out),
            "launcher-add" => self.change(HostChange::Launcher(true), out),
            "launcher-remove" => self.change(HostChange::Launcher(false), out),
            "open-yes" => {
                self.opening = false;
                self.change(HostChange::OpenToInternet(true), out);
            }
            "open-no" => self.opening = false,
            "stop-waiting" => {
                if let Some((_, stop)) = &self.joining {
                    stop.notify_one();
                }
            }
            _ => {}
        }
    }

    fn closed(&mut self, _device: &Arc<Device>) {
        if let Some((_, stop)) = &self.joining {
            stop.notify_one();
        }
    }
}

impl Share {
    /// What the host's permissions need, when something does: the same
    /// rows as the Permissions page (`crate::permissions`), only those
    /// that need the person, and the way to the whole page.
    fn permissions_checklist(
        &self,
        device: &Device,
        s: &Standing,
        primary_used: &mut bool,
        blocks: &mut Vec<Block>,
    ) {
        if !s.in_roster {
            return;
        }
        let wanting: Vec<_> = device
            .measured_permissions()
            .into_iter()
            .filter(|m| {
                m.holder != crate::permissions::Holder::App
                    && matches!(
                        m.found,
                        crate::permissions::Found::Missing | crate::permissions::Found::NotCounted
                    )
            })
            .collect();
        if wanting.is_empty() {
            return;
        }
        blocks.push(Block::heading("Permissions"));
        for (n, m) in wanting.iter().enumerate() {
            if n > 0 {
                blocks.push(Block::Divider);
            }
            blocks.push(crate::permissions::block(m, "this computer", primary_used));
        }
        if let Some(reset) = crate::permissions::reset_block(&wanting) {
            blocks.push(reset);
        }
        blocks.push(Block::fix([(
            FlowButton::secondary("all-permissions", "All Permissions…"),
            String::new(),
        )]));
    }

    /// How this computer is reached: the ways it listens now, and the two
    /// that are its owner's to turn on beside Tailscale.
    fn ways_in(&self, s: &Standing, blocks: &mut Vec<Block>) {
        if !s.shared {
            return;
        }
        let (Some(lan), Some(open)) = (s.facts.local_network, s.facts.open_to_internet) else {
            return;
        };
        let port = s.facts.port.unwrap_or(pace_protocol::DEFAULT_PORT);
        // A heading starts a card of its own: a divider here would be a
        // line at the bottom of the card above.
        blocks.push(Block::heading("How Your Devices Reach It"));
        blocks.push(Block::small(if s.facts.reached.is_empty() {
            "Tailscale is recommended: private to you, from anywhere. Only your fleet's devices \
             get in."
                .to_owned()
        } else {
            format!(
                "Now: {}. Only your fleet's devices get in.",
                s.facts.reached.join("; ")
            )
        }));
        let busy = self.doing.is_some() || self.opening;
        blocks.push(
            Toggle::switch("local-network", "Local Network", lan || open)
                .detail(
                    "Devices on the same network can find and open this computer without \
                     Tailscale. A device's key is the only check there.",
                )
                .enabled(!busy && !open)
                .pending(matches!(self.doing, Some(HostChange::LocalNetwork(_))))
                .block(),
        );
        blocks.push(
            Toggle::switch(
                "open-to-internet",
                "Open to the Internet",
                open || self.opening,
            )
            .detail(
                "For a computer you reach through a port you forward from your router. \
                     Off unless you need it.",
            )
            .enabled(!self.doing.is_some())
            .pending(matches!(self.doing, Some(HostChange::OpenToInternet(_))))
            .block(),
        );
        blocks.push(Block::heading("What Your Devices Can Use"));
        blocks.push(Block::text(
            "Your devices' keyboard, mouse and touch always work here once they connect.",
        ));
        blocks.push(
            Toggle::switch(
                "gamepads",
                "Game Controllers",
                s.facts.gamepads.unwrap_or(true),
            )
            .detail("Your devices' game controllers, and a phone's touch controller, play here.")
            .enabled(self.doing.is_none() && s.facts.gamepads.is_some())
            .pending(matches!(self.doing, Some(HostChange::GameControllers(_))))
            .block(),
        );
        blocks.push(
            Toggle::switch(
                "agent-marks",
                "Show What Agents Do",
                s.facts.agent_marks.unwrap_or(true),
            )
            .detail(
                "While an AI agent uses this computer, outline what it looks at and mark where it \
                 acts. Its name and Stop always show.",
            )
            .enabled(self.doing.is_none() && s.facts.agent_marks.is_some())
            .pending(matches!(self.doing, Some(HostChange::AgentMarks(_))))
            .block(),
        );
        if self.opening {
            blocks.push(Block::banner_with(
                Tone::Warning,
                "Before you open it",
                format!(
                    "Anyone on the internet can reach this computer's port. Only your fleet's \
                     devices get in, and their key is the only lock: Tailscale isn't asked, here \
                     or on your tailnet. Forward UDP port {port} from your router (and TCP {} for \
                     the terminal and files, unless you changed it), and give each device this \
                     computer's public address.",
                    pace_ssh::DEFAULT_PORT
                ),
                [
                    FlowButton::danger("open-yes", "Open to the Internet"),
                    FlowButton::secondary("open-no", "Keep It Closed"),
                ],
            ));
        }
    }

    /// The copy of OpenH264 this computer downloaded, which Cisco's
    /// license asks to be removable where it was got.
    fn downloaded_codec(&self, s: &Standing, blocks: &mut Vec<Block>) {
        // Whether or not this computer is shared: a copy stays removable.
        let here =
            matches!(&s.facts.checks, Some(Ok(checks)) if checks.iter().any(|c| c.removable));
        if !here {
            return;
        }
        blocks.push(Block::heading("Software Encoder"));
        blocks.push(Block::text(
            "Cisco's OpenH264 encodes the picture when no GPU encoder works.",
        ));
        blocks.push(Block::button(
            FlowButton::quiet("remove-openh264", "Remove OpenH264")
                .enabled(self.doing.is_none() || self.doing == Some(HostChange::RemoveOpenH264))
                .busy(self.doing == Some(HostChange::RemoveOpenH264), "Removing…"),
            "OpenH264 Video Codec provided by Cisco Systems, Inc.",
        ));
    }

    /// Windows' optional display driver: what it is, and the one button
    /// that adds or removes it. Other systems make screens without one, so
    /// their hosts report no such check.
    fn display_driver(&self, s: &Standing, primary_used: &mut bool, blocks: &mut Vec<Block>) {
        let Some(Ok(checks)) = &s.facts.checks else {
            return;
        };
        let Some(check) = checks
            .iter()
            .find(|c| matches!(c.action.as_deref(), Some(ADD_SCREENS | REMOVE_SCREENS)))
        else {
            return;
        };
        let adding = check.action.as_deref() == Some(ADD_SCREENS);
        let change = HostChange::DisplayDriver(adding);
        blocks.push(Block::heading("Add Screens on This Computer"));
        if adding {
            for paragraph in check.alternatives.iter().flat_map(|a| a.split("\n\n")) {
                blocks.push(Block::text(paragraph));
            }
        } else {
            blocks.push(Block::text(
                "Pace Remote's display driver is on this computer, so a device that opens it can \
                 ask for a screen of its own. It isn't signed by Microsoft.",
            ));
        }
        let button = if adding {
            let b = if !*primary_used {
                *primary_used = true;
                FlowButton::primary(ADD_SCREENS, "Add Screens on This Computer")
            } else {
                FlowButton::secondary(ADD_SCREENS, "Add Screens on This Computer")
            };
            b.busy(self.doing == Some(change), "Installing…")
        } else {
            FlowButton::quiet(REMOVE_SCREENS, "Remove Display Driver")
                .busy(self.doing == Some(change), "Removing…")
        };
        blocks.push(Block::button(
            button.enabled(self.doing.is_none() || self.doing == Some(change)),
            "Windows asks for an administrator's approval.",
        ));
    }

    /// Calm System Health card: surfaces only required/actionable problems
    /// inline with one-click fixes, and tucks all diagnostic checks and a
    /// copyable report inside a collapsible Disclosure.
    fn needs_fixing(
        &self,
        device: &Device,
        s: &Standing,
        shown: &dyn Fn(&str) -> String,
        primary_used: &mut bool,
        blocks: &mut Vec<Block>,
    ) {
        let all_checks: &[HostCheck] = match &s.facts.checks {
            Some(Ok(checks)) if s.in_roster => checks.as_slice(),
            _ => &[],
        };
        let perms_missing = all_checks
            .iter()
            .any(|c| !c.ok && is_permission_check(&c.name));
        let actionable: Vec<&HostCheck> = all_checks
            .iter()
            .filter(|c| {
                !c.ok
                    && !is_permission_check(&c.name)
                    && (c.required || c.action.as_deref() == Some(GET_OPENH264))
            })
            .collect();
        let advisory_count = all_checks
            .iter()
            .filter(|c| {
                !c.ok
                    && !is_permission_check(&c.name)
                    && !c.required
                    && c.action.as_deref() != Some(GET_OPENH264)
            })
            .count();
        let passed_count = all_checks.iter().filter(|c| c.ok).count();
        let key_file = device.identity().kept().why.clone().map(|why| {
            format!(
                "This device's key is a file only your account can read, because {why}. A backup \
                 of your files includes it."
            )
        });
        let checking = s.in_roster && s.facts.checks.is_none();
        let launcher = s.facts.launcher.as_ref();

        if !s.in_roster && key_file.is_none() && launcher.is_none() {
            return;
        }

        blocks.push(Block::heading("System Health"));
        // One quiet way to ask someone about it, where something is wrong.
        if crate::for_ai::this_computer(s.facts.checks.as_ref(), &device.measured_permissions())
            .is_some()
        {
            blocks.push(Block::beside(FlowButton::quiet(
                crate::for_ai::PRESS,
                pace_cli::for_ai::LABEL,
            )));
        }
        if let Some(Err(why)) = &s.facts.checks {
            blocks.push(Block::banner_with(
                Tone::Danger,
                "Couldn't check this computer",
                device.sentence(&shown(why)),
                [FlowButton::secondary("check", "Check Again")],
            ));
            return;
        }
        if checking {
            blocks.push(Block::working("Checking this computer…"));
            return;
        }

        let has_inline = !actionable.is_empty() || key_file.is_some() || launcher.is_some();
        if !has_inline {
            blocks.push(Block::Status {
                name: "Diagnostics".into(),
                lamp: if perms_missing {
                    LampKind::Warning
                } else {
                    LampKind::Good
                },
                word: if perms_missing {
                    "Permissions Needed".into()
                } else {
                    "Healthy".into()
                },
                text: if perms_missing {
                    "Allow the permissions above so your devices can view and control this \
                     computer."
                        .into()
                } else if advisory_count == 0 {
                    "Everything is working normally.".into()
                } else {
                    "Everything essential is working normally.".into()
                },
                working: false,
            });
        }

        let mut first = has_inline;
        let mut next = |blocks: &mut Vec<Block>| {
            if !std::mem::take(&mut first) {
                blocks.push(Block::Divider);
            }
        };
        for check in &actionable {
            let (lamp, word) = if check.required {
                (LampKind::Failed, "Missing")
            } else {
                (LampKind::Warning, "Limited")
            };
            next(blocks);
            blocks.push(Block::Status {
                name: title_case(&check.name),
                lamp,
                word: word.into(),
                text: format!(
                    "{} {}",
                    device.sentence(&check.purpose),
                    device.sentence(&shown(&check.detail))
                ),
                working: false,
            });
            if check.action.as_deref() == Some(GET_OPENH264) {
                blocks.push(Block::small(if cfg!(windows) {
                    "One download: Cisco's OpenH264 2.6 library, checked, then kept beside the \
                     programs (Windows asks for an administrator's approval). It isn't in the \
                     installer because Cisco's H.264 patent license covers it only when your \
                     computer downloads it from Cisco."
                } else {
                    "One download: Cisco's OpenH264 2.6 library (0.6 MB), checked, then kept in \
                     your Pace Remote folder. It isn't in the package because Cisco's H.264 \
                     patent license covers it only when your computer downloads it from Cisco."
                }));
                let codec_btn = if !*primary_used {
                    *primary_used = true;
                    FlowButton::primary("get-openh264", "Get OpenH264 From Cisco")
                } else {
                    FlowButton::secondary("get-openh264", "Get OpenH264 From Cisco")
                };
                blocks.push(Block::fix([(
                    codec_btn.busy(self.doing == Some(HostChange::GetOpenH264), "Downloading…"),
                    "OpenH264 Video Codec provided by Cisco Systems, Inc.".to_owned(),
                )]));
                if let Some(other) = check.alternatives.as_ref().filter(|a| !a.is_empty()) {
                    blocks.push(Block::small(device.sentence(&shown(other))));
                }
            } else if let Some(fix) = &check.fix {
                let fix = shown(fix);
                if fix.starts_with("pace ") || fix.starts_with("sudo ") || fix.contains("--") {
                    blocks.push(Block::Disclosure {
                        id: format!("fix-{}", check.name),
                        title: "Manual Fix Command".into(),
                        summary: String::new(),
                        lines: Vec::new(),
                        code: Some(fix.trim().to_owned()),
                        button: None,
                    });
                } else {
                    blocks.push(Block::text(device.sentence(&fix)));
                }
            }
        }
        if let Some(line) = key_file {
            next(blocks);
            blocks.push(Block::Status {
                name: "Key Storage".into(),
                lamp: LampKind::Warning,
                word: "In a File".into(),
                text: line,
                working: false,
            });
        }
        if let Some(l) = launcher {
            // Where the copies are is the computer's business: the words
            // say what happens, and the paths stay out of them.
            let (sentence, button) = match (&l.entry, &l.service_lost) {
                (_, Some(_)) => (
                    "The service that shares this computer starts a copy of Pace Remote that's \
                     gone, so nothing is shared after the next sign-in."
                        .to_owned(),
                    "Use This Copy",
                ),
                (None, _) => (
                    "Puts Pace Remote in your app launcher, so it starts like any other app."
                        .to_owned(),
                    "Add to Launcher",
                ),
                (Some((_, true)), _) => (
                    "Your launcher opens another copy of Pace Remote, not this one.".to_owned(),
                    "Use This Copy",
                ),
                (Some((_, false)), _) => (
                    "Your launcher starts a copy of Pace Remote that's gone.".to_owned(),
                    "Use This Copy",
                ),
            };
            let adding = self.doing == Some(HostChange::Launcher(true));
            let removing = self.doing == Some(HostChange::Launcher(false));
            next(blocks);
            blocks.push(Block::Status {
                name: "App Launcher".into(),
                lamp: LampKind::Warning,
                word: if l.entry.is_none() {
                    "Not Set Up".into()
                } else {
                    "Moved".into()
                },
                text: sentence,
                working: false,
            });
            let launcher_btn = if !*primary_used {
                *primary_used = true;
                FlowButton::primary("launcher-add", button)
            } else {
                FlowButton::secondary("launcher-add", button)
            };
            let mut launcher_btns = vec![launcher_btn.enabled(!removing).busy(adding, "Adding…")];
            if l.entry.is_some() {
                launcher_btns.push(
                    FlowButton::secondary("launcher-remove", "Remove From Launcher")
                        .enabled(!adding)
                        .busy(removing, "Removing…"),
                );
            }
            blocks.push(Block::fix(
                launcher_btns.into_iter().map(|b| (b, String::new())),
            ));
        }
        if !all_checks.is_empty() {
            let lines: Vec<DisclosureLine> = all_checks
                .iter()
                .map(|c| DisclosureLine {
                    label: title_case(&c.name),
                    value: device.sentence(&shown(&c.detail)),
                    lamp: Some(if c.ok {
                        LampKind::Good
                    } else if c.required {
                        LampKind::Failed
                    } else {
                        LampKind::Warning
                    }),
                    code: false,
                })
                .collect();
            let diag: String = all_checks
                .iter()
                .map(|c| {
                    let status = if c.ok {
                        "OK"
                    } else if c.required {
                        "MISSING"
                    } else {
                        "NOTE"
                    };
                    format!("[{status}] {}: {}", c.name, shown(&c.detail))
                })
                .collect::<Vec<_>>()
                .join("\n");
            let summary = if advisory_count == 0 && actionable.is_empty() {
                format!("{passed_count} checks passed")
            } else {
                format!(
                    "{passed_count} passed \u{b7} {} to review",
                    advisory_count + actionable.len()
                )
            };
            blocks.push(Block::Disclosure {
                id: "system-health-details".into(),
                title: "View System Health Details".into(),
                summary,
                lines,
                code: Some(diag),
                button: Some(FlowButton::secondary("check", "Check Again")),
            });
        }
    }
}
