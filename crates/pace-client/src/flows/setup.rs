//! First run, on a device in no fleet: Tailscale, a name, then create a
//! fleet or join one. Creating goes on to the new fleet's recovery code
//! (`flows::recovery`); joining shows this device's join code, as text and
//! as a QR code, and waits for an admin device to type or scan it, or
//! takes the code an admin device shows.

use super::words::{self, This};
use crate::{
    Device,
    flow::{
        Block, CodeLook, Effect, Field, FieldKind, Flow, FlowButton, FlowKind, Out, Problem, Scan,
        Screen, StepState, Steps, Toggle, Tone,
    },
    native::{HostChange, HostChanged},
    runtime,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

const TAILSCALE_DOWNLOAD: &str = "https://tailscale.com/download";

struct Setup {
    name: String,
    /// Whether the person typed a name: until then, a desktop's name on
    /// its tailnet replaces the computer's own.
    touched: bool,
    /// Step 1 confirmed: locks in the device name and saves it as the
    /// built-in Tailscale hostname before Step 2 starts.
    name_confirmed: bool,
    /// Join a Fleet's one choice, on a computer: share its screen.
    share: bool,
    /// Step 2 explicitly completed via Local Network Only.
    without_tailscale: bool,
    /// Started directly from a `paceremote://pair/…` deep link as a modal sheet.
    standalone_invite: bool,
    /// Already in a fleet when a pairing deep link was opened.
    already_in_fleet: bool,
    stage: Stage,
    problem: Option<Problem>,
    /// The wait for a code ended by itself: its banner offers a new one.
    renew: bool,
}

enum Stage {
    Choose,
    Creating,
    /// Scanning or entering a pairing QR/code shown on an admin device.
    JoinInvite {
        code: String,
        connecting: bool,
        waiting_approval: bool,
        /// Exact TLS device-key fingerprint presented to the admin device (`host_key`
        /// when sharing a desktop without a service vouch, else `viewer`).
        waiting_key: Option<pace_network::Fingerprint>,
        problem: Option<Problem>,
    },
    /// Getting a join code; then waiting with it, until it runs out.
    Joining {
        code: Option<(String, Instant)>,
        share: bool,
        stop: Arc<tokio::sync::Notify>,
        /// The code was typed and checked: what is left is this device's
        /// own confirmation (keeping the fleet key) and the last step.
        accepted: bool,
        /// A wrong code was typed for it elsewhere: the tries left.
        wrong: Option<u32>,
    },
}

pub(super) fn start(device: Arc<Device>, name: String) -> Arc<Flow> {
    // A desktop computer asks to be opened by default; a laptop is mostly
    // what someone opens their computers from, and a phone or tablet
    // shares no screen.
    let share = device.desk.is_some() && !is_laptop();
    // The name the person gave this device before (a fleet left, or
    // started by mistake) over the system's.
    let chosen = device.chosen_name();
    let touched = chosen.is_some();
    Flow::begin(
        device,
        Setup {
            name: chosen.unwrap_or(name),
            touched,
            name_confirmed: false,
            share,
            without_tailscale: false,
            standalone_invite: false,
            already_in_fleet: false,
            stage: Stage::Choose,
            problem: None,
            renew: false,
        },
        |_, _| {},
    )
}

/// Starts Setup directly on the pairing-invite confirmation step from a
/// `paceremote://pair/…` deep link (system camera scan or clicked link).
/// Never dials automatically and keeps screen sharing off by default on desktop
/// so an unsolicited deep link cannot join a fleet or share a screen without
/// explicit confirmation.
pub(super) fn start_with_invite(device: Arc<Device>, name: String, code: String) -> Arc<Flow> {
    let in_fleet = device.paths().fleet.load().ok().flatten().is_some();
    Flow::begin(
        device,
        Setup {
            name,
            touched: false,
            name_confirmed: true,
            share: false,
            without_tailscale: false,
            standalone_invite: true,
            already_in_fleet: in_fleet,
            stage: Stage::JoinInvite {
                code,
                connecting: false,
                waiting_approval: false,
                waiting_key: None,
                problem: in_fleet.then(|| {
                    Problem::new(
                        "This device is already in a fleet",
                        "Leave your current fleet first if you want to join another.",
                    )
                }),
            },
            problem: None,
            renew: false,
        },
        |_, _| {},
    )
}

/// Whether this computer is a laptop, as its firmware says: asked once.
fn is_laptop() -> bool {
    static LAPTOP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *LAPTOP.get_or_init(|| {
        pace_network::wake::local::chassis() == pace_protocol::wake::Chassis::Laptop
    })
}

/// What Share This Computer's Screen says under it at first run: what it
/// does, and why it starts the way it does on this computer.
fn share_hint() -> &'static str {
    match (is_laptop(), cfg!(target_os = "macos")) {
        (true, true) => {
            "Lets your other devices open this Mac. Off, since a laptop is mostly what you connect \
             from; turned on, macOS asks for Screen Recording and Accessibility."
        }
        (true, false) => {
            "Lets your other devices open this laptop. Off, since a laptop is mostly what you \
             connect from; turn it on here, or on This Computer any time."
        }
        (false, true) => {
            "Lets your other devices open this Mac right away, and asks macOS for Screen \
             Recording and Accessibility. Turn off for a Mac you only connect from."
        }
        (false, false) => {
            "Lets your other devices open this computer right away. Turn off for a computer you \
             only connect from."
        }
    }
}

/// Tailscale here, as the first step says it.
enum Tailscale {
    Checking,
    On(Option<String>),
    Off,
}

fn tailscale(device: &Device) -> Tailscale {
    match &device.desk {
        Some(desk) => match desk.tailnet() {
            None => Tailscale::Checking,
            Some(Ok(t)) => Tailscale::On(Some(t.name).filter(|n| !n.is_empty())),
            Some(Err(_)) => Tailscale::Off,
        },
        None => match device.tailnet_ip() {
            Some(_) => Tailscale::On(None),
            None => Tailscale::Off,
        },
    }
}

/// How joining ended, said once: the notice's title and what it says.
fn joined_words(device: &Device, joined: &pace_cli::Joined) -> (String, String) {
    let given = joined
        .fleet
        .roster
        .member(&joined.name)
        .map_or(joined.name.as_str(), |m| m.shown());
    // The name is in the title; the sentence says only what is new.
    let named = if joined.name.eq_ignore_ascii_case(&joined.asked) {
        String::new()
    } else {
        "The device that added it chose that name. ".to_owned()
    };
    let what = if let Some(why) = &joined.key_not_kept {
        format!(
            "It was made an admin device but couldn't keep the fleet key: {} An admin device can \
             offer it again with Make Admin.",
            device.sentence(why)
        )
    } else if joined.shares && joined.views {
        "It can open your computers, and starts sharing its screen now.".to_owned()
    } else if joined.shares {
        "It's host only: your devices can open it, and it can't open them. It starts sharing its \
         screen now."
            .to_owned()
    } else if joined.admin {
        "It can add and remove devices.".to_owned()
    } else {
        "Open your computers from Fleet.".to_owned()
    };
    (
        format!("{given} joined your fleet"),
        format!("{named}{what}"),
    )
}

impl Setup {
    /// The name as the field shows it: until the person types one, a
    /// desktop's own name on its tailnet replaces the computer's.
    fn typed(&self, device: &Device) -> String {
        if !self.touched
            && let Some(desk) = &device.desk
            && let Some(Ok(t)) = desk.tailnet()
            && pace_network::fleet::valid_name(&t.name)
        {
            // Tailscale lowercases a name: the computer's own spelling of
            // the same name is the one to offer.
            let own = self.name.trim();
            return if own.eq_ignore_ascii_case(&t.name) {
                own.to_owned()
            } else {
                t.name.to_lowercase()
            };
        }
        self.name.clone()
    }

    /// The name the fleet gets: what was typed, made a valid name ("Sam's
    /// iPhone" is sams-iphone); empty when nothing typed makes one.
    fn name(&self, device: &Device) -> String {
        crate::fleet::member_name(&self.typed(device)).unwrap_or_default()
    }

    fn name_ok(&self, device: &Device) -> bool {
        !self.name(device).is_empty()
    }

    /// The name field, as every step that asks for it draws it.
    fn name_field(&self, device: &Device, label: &str, usual: &str, enabled: bool) -> Block {
        let typed = self.typed(device);
        let (hint, error) = words::name_note(&typed, usual);
        let placeholder = words::name_placeholder(device);
        // On a phone the name offered is usually kept, so the keyboard waits
        // for a tap; with nothing offered, or on a desktop (whose keyboard
        // covers nothing), the field takes the keyboard at once, so typing
        // and Enter go somewhere.
        let field = Field::new("name", label)
            .value(&typed)
            .placeholder(&placeholder)
            .hint(hint)
            .error(error)
            .enabled(enabled);
        if enabled && (typed.trim().is_empty() || device.desk.is_some()) {
            field.focus().block()
        } else {
            field.block()
        }
    }

    fn create(&mut self, out: &mut Out<Self>) {
        self.stage = Stage::Creating;
        self.problem = None;
        // As typed: the fleet keeps the words to show, and makes its name.
        let name = self.typed(&out.device);
        let share = self.share;
        out.run(
            move |device| {
                let _key = device.key_use();
                // A device that cannot keep the key (a phone with no
                // passcode) makes no fleet.
                device.can_keep_root_key().map_err(Problem::from)?;
                let paths = device.paths();
                // Its own tailnet address goes in the roster, so the
                // fleet's other devices find it whatever it is called
                // there.
                // The person's one answer covers the walk: signing this
                // computer in, the recovery code and its own service's key.
                // The recovery code's step ends it.
                match pace_cli::init_for_walk(&paths, Some(name), device.tailnet_ip()) {
                    Ok(_) => {}
                    // Their Cancel: nothing was made, and there's nothing
                    // to report.
                    Err(e) if pace_cli::was_declined(&e) => return Ok(None),
                    Err(e) => return Err(device.problem("Couldn't create the fleet", &e)),
                }
                // A computer set up to share, with no tailnet to be
                // reached on, is ready on its local network, and signs
                // itself in as a computer of its new fleet, then starts
                // sharing right away.
                let shared = device.desk.as_ref().filter(|_| share).map(|desk| {
                    let host = desk.host();
                    let way = super::share::way_in(host.as_ref());
                    let added = pace_cli::share_this_device(&paths, &host.address())
                        .map(|_| ())
                        .map_err(|e| device.problem("Couldn't add this computer", &e));
                    let started = if added.is_ok() {
                        super::share::start_if_added(device)
                    } else {
                        None
                    };
                    (way, added, started)
                });
                Ok(Some(shared))
            },
            |me, result: Result<_, Problem>, out| {
                me.stage = Stage::Choose;
                match result {
                    Ok(None) => {}
                    Ok(Some(shared)) => {
                        if let Some((way, added, started)) = shared {
                            super::share::say_way_in(way, out);
                            if let Err(problem) = added {
                                out.effect(problem.notice());
                            }
                            if let Some(started) = started {
                                super::share::say_started(started, out);
                            }
                        }
                        out.effect(Effect::Reload);
                        // Its recovery code next, shown once: then
                        // Permissions, where wanted.
                        out.effect(Effect::Start {
                            flow: FlowKind::MakeRecoveryCode { fresh: true },
                        });
                        out.finish();
                    }
                    Err(problem) => me.problem = Some(problem),
                }
            },
        );
    }

    fn join(&mut self, out: &mut Out<Self>) {
        let share = self.share && out.device.desk.is_some();
        let stop = Arc::new(tokio::sync::Notify::new());
        self.stage = Stage::Joining {
            code: None,
            share,
            stop: stop.clone(),
            accepted: false,
            wrong: None,
        };
        self.problem = None;
        self.renew = false;
        let name = self.typed(&out.device);
        out.work(move |device, later| {
            // In no fleet until the join ends, the fleet key kept: the
            // Reload at its end shows the fleet as it then stands.
            let joining = crate::Joining::start(device.clone());
            let failed = |problem: Problem| {
                later.then(|me, _| {
                    me.stage = Stage::Choose;
                    me.problem = Some(problem);
                })
            };
            // A device added from here is made an admin device by
            // default: only one that can keep the key waits, so none is
            // named an admin device holding nothing.
            if let Err(e) = device.can_keep_root_key() {
                return failed(e.into());
            }
            let listen = match device.join_listen() {
                Ok(listen) => listen,
                Err(problem) => return failed(problem),
            };
            let host = device.desk.as_ref().filter(|_| share).map(|d| d.host());
            let host_at = host.as_ref().map(|h| h.address());
            let paths = device.paths();
            let waiting = match runtime().block_on(pace_cli::wait_to_join(
                &paths,
                Some(name),
                host_at,
                listen,
            )) {
                Ok(waiting) => waiting,
                Err(e) => return failed(device.problem("Couldn't wait to join", &e)),
            };
            let code = waiting.code().to_string();
            let expires = Instant::now() + pace_cli::JOIN_CODE_LIFETIME;
            later.then(move |me, _| {
                if let Stage::Joining { code: shown, .. } = &mut me.stage {
                    *shown = Some((code, expires));
                }
            });
            let told = later.clone();
            let this = This::of(&device).upper();
            // The code works for as long as `pace join`'s does, whether or
            // not the app is in front meanwhile.
            let ran_out = Arc::new(AtomicBool::new(false));
            let joined = runtime().block_on(waiting.wait(
                super::join_code_lasts(stop, ran_out.clone()),
                |news| {
                    tracing::info!("waiting to join: {news}");
                    match news {
                        pace_cli::WaitNews::CodeAccepted => told.then(|me, _| {
                            if let Stage::Joining { accepted, .. } = &mut me.stage {
                                *accepted = true;
                            }
                        }),
                        // Declined at the system's prompt: nothing joined,
                        // and the same code still works.
                        pace_cli::WaitNews::KeyNotKept(reason) => {
                            let title = format!("{this} didn't join");
                            let reason = pace_protocol::text::sentence(&reason);
                            told.then(move |me, out| {
                                if let Stage::Joining { accepted, .. } = &mut me.stage {
                                    *accepted = false;
                                }
                                out.notice(
                                    Tone::Warning,
                                    title,
                                    format!(
                                        "It didn't keep the fleet key: {reason} Type the code \
                                         on the admin device to try again."
                                    ),
                                );
                            });
                        }
                        // Said on the code's own card: a wrong code typed
                        // elsewhere spends one of its tries.
                        pace_cli::WaitNews::WrongCode { left } => told.then(move |me, _| {
                            if let Stage::Joining { wrong, .. } = &mut me.stage {
                                *wrong = Some(left);
                            }
                        }),
                        pace_cli::WaitNews::Note(_) => {}
                    }
                },
            ));
            let joined = match joined {
                Ok(Some(joined)) => joined,
                // Stopped on purpose: nothing more to say. Enter a Code
                // stops the wait too, and has moved on already. Run out:
                // said, with the next code a tap away.
                Ok(None) => {
                    let ran_out = ran_out.load(Ordering::Relaxed);
                    return later.then(move |me, _| {
                        if matches!(me.stage, Stage::Joining { .. }) {
                            me.stage = Stage::Choose;
                            if ran_out {
                                me.problem = Some(super::words::join_code_ran_out());
                                me.renew = true;
                            }
                        }
                    });
                }
                Err(e) => {
                    let problem = device.problem("Stopped waiting to join", &e);
                    return later.then(|me, _| {
                        me.stage = Stage::Choose;
                        me.problem = Some(problem);
                        me.renew = true;
                    });
                }
            };
            // Joined, and the fleet key kept or declined: in the fleet now.
            drop(joining);
            let (title, detail) = joined_words(&device, &joined);
            // Asking to be opened is asking to share: its host starts
            // now, as Share This Computer would start it.
            let started = match &host {
                Some(host) if joined.shares => {
                    let way = super::share::way_in(host.as_ref());
                    Some((way, host.change(HostChange::Start)))
                }
                _ => None,
            };
            let (way, started) = match started {
                Some((way, started)) => (Some(way), Some(started)),
                None => (None, None),
            };
            let wanted = super::permissions::wanted_after_setup(&device);
            later.then(move |_, out| {
                out.effect(Effect::Reload);
                out.notice(Tone::Live, title, detail);
                if let Some(way) = way {
                    super::share::say_way_in(way, out);
                }
                match started {
                    Some(Err(why)) => {
                        out.effect(super::share::failed(HostChange::Start, &why).notice())
                    }
                    Some(Ok(HostChanged::StartedAtSignInOnly)) => {
                        let (title, detail) =
                            super::share::changed_words(&HostChanged::StartedAtSignInOnly);
                        out.notice(Tone::Warning, title, detail);
                    }
                    _ => {}
                }
                super::permissions::after_setup(wanted, out);
                out.finish();
            });
        });
    }

    fn dial_invite(&mut self, out: &mut Out<Self>) {
        let Stage::JoinInvite {
            code,
            connecting,
            waiting_approval,
            waiting_key,
            problem,
        } = &mut self.stage
        else {
            return;
        };
        if *connecting {
            return;
        }
        let parsed = match pace_network::join::JoinCode::parse_invite(code) {
            Ok(c) => c,
            Err(e) => {
                *problem = Some(Problem::new(
                    "That code doesn't work",
                    out.device.sentence(&e.to_string()),
                ));
                return;
            }
        };
        *connecting = true;
        *waiting_approval = false;
        *waiting_key = None;
        *problem = None;
        let name = self.typed(&out.device);
        let share = out.device.desk.is_some() && self.share;
        out.work(move |device, later| {
            // In no fleet until the join finishes and any root key is saved:
            // prevents Fleet state from flashing "Key Is Gone" mid-join.
            let joining = crate::Joining::start(device.clone());
            let paths = device.paths();
            let host = device.desk.as_ref().filter(|_| share).map(|d| d.host());
            let share_at = host.as_ref().map(|h| h.address());
            let waiting_later = later.clone();
            let res = runtime().block_on(pace_cli::dial_invite(
                &paths,
                &parsed,
                Some(name),
                share_at,
                move |peer_fp| {
                    waiting_later.then(move |me, _| {
                        if let Stage::JoinInvite {
                            waiting_approval,
                            waiting_key,
                            ..
                        } = &mut me.stage
                        {
                            *waiting_approval = true;
                            *waiting_key = Some(peer_fp);
                        }
                    });
                },
            ));
            let joined = match res {
                Ok(joined) => joined,
                Err(e) => {
                    drop(joining);
                    let p = super::words::join_failed(&device, &e, super::words::JoinSide::Joining);
                    later.then(|me, _| {
                        if let Stage::JoinInvite {
                            connecting,
                            waiting_approval,
                            waiting_key,
                            problem,
                            ..
                        } = &mut me.stage
                        {
                            *connecting = false;
                            *waiting_approval = false;
                            *waiting_key = None;
                            *problem = Some(p);
                        }
                    });
                    return;
                }
            };
            drop(joining);
            let (title, detail) = joined_words(&device, &joined);
            let started = match &host {
                Some(host) if joined.shares => {
                    let way = super::share::way_in(host.as_ref());
                    Some((way, host.change(HostChange::Start)))
                }
                _ => None,
            };
            let (way, started) = match started {
                Some((way, started)) => (Some(way), Some(started)),
                None => (None, None),
            };
            let wanted = super::permissions::wanted_after_setup(&device);
            later.then(move |_, out| {
                out.effect(Effect::Reload);
                out.notice(Tone::Live, title, detail);
                if let Some(way) = way {
                    super::share::say_way_in(way, out);
                }
                match started {
                    Some(Err(why)) => {
                        out.effect(super::share::failed(HostChange::Start, &why).notice())
                    }
                    Some(Ok(HostChanged::StartedAtSignInOnly)) => {
                        let (title, detail) =
                            super::share::changed_words(&HostChanged::StartedAtSignInOnly);
                        out.notice(Tone::Warning, title, detail);
                    }
                    _ => {}
                }
                super::permissions::after_setup(wanted, out);
                out.finish();
            });
        });
    }

    fn join_invite_screen(
        &self,
        device: &Device,
        code: &str,
        connecting: bool,
        waiting_approval: bool,
        waiting_key: Option<pace_network::Fingerprint>,
        problem: &Option<Problem>,
    ) -> Screen {
        if self.already_in_fleet {
            return Screen {
                title: "Join a Fleet".into(),
                blocks: problem.iter().map(Block::problem).collect(),
                buttons: vec![FlowButton::done("Done")],
                ..Default::default()
            };
        }
        let parsed = pace_network::join::JoinCode::parse_invite(code).ok();
        let ready = parsed.is_some();
        let name_ok = self.name_ok(device);
        let mut blocks = Vec::new();
        if self.standalone_invite {
            blocks.push(Block::text(
                "Review the details below before connecting. Only join a fleet you own.",
            ));
            if let Some(parsed) = &parsed {
                blocks.push(Block::small(format!(
                    "Admin device address: {}",
                    parsed.addr()
                )));
            }
            blocks.push(self.name_field(
                device,
                "Device Name",
                "How this device appears in your fleet.",
                !connecting,
            ));
            blocks.push(
                Field::new("invite-code", "Join Code")
                    .value(code)
                    .placeholder(words::CODE_PLACEHOLDER)
                    .kind(FieldKind::Code)
                    .enabled(!connecting)
                    .block(),
            );
            if device.desk.is_some() {
                blocks.push(
                    Toggle::check("share", "Share This Computer's Screen", self.share)
                        .detail(
                            "Off by default for join links. Turn on only if you want your fleet \
                             to view and control this computer.",
                        )
                        .enabled(!connecting)
                        .block(),
                );
            }
        } else {
            blocks.push(Block::text(words::JOIN_WITH_ADMIN_CODE));
            blocks.push(
                Field::new("invite-code", "Join Code")
                    .value(code)
                    .placeholder(words::CODE_PLACEHOLDER)
                    .kind(FieldKind::Code)
                    .enabled(!connecting)
                    .focus()
                    .scan(Scan {
                        label: "Scan QR Code".into(),
                        wrong_title: "Not a Join Code".into(),
                        wrong_text: "Scan the QR code under Add, Show Join Code, on an admin \
                                     device in your fleet."
                            .into(),
                        takes: crate::guest::ScanKind::PairInvite,
                    })
                    .block(),
            );
        }
        if waiting_approval {
            blocks.push(Block::working(
                "Code verified. Confirm on your other device to finish.",
            ));
            let shown_key = waiting_key.unwrap_or_else(|| device.identity().fingerprint());
            blocks.push(Block::small(
                "Check that this key matches what your other device shows:",
            ));
            blocks.push(Block::code(
                words::fingerprint(&shown_key),
                CodeLook::Fingerprint,
            ));
        } else if connecting {
            blocks.push(Block::working("Connecting to your admin device…"));
        }
        if let Some(p) = problem {
            blocks.push(Block::problem(p));
        }
        if !self.standalone_invite {
            blocks.push(Block::button(
                FlowButton::quiet("show-join-code", "Show a Join Code Instead")
                    .enabled(!connecting),
                "",
            ));
        }
        let back_button = if self.standalone_invite {
            FlowButton::close("Cancel").enabled(!connecting)
        } else {
            FlowButton::quiet("back-choose", "Back").enabled(!connecting)
        };
        Screen {
            title: "Join a Fleet".into(),
            blocks,
            back: (!self.standalone_invite && !connecting).then(|| "back-choose".to_owned()),
            buttons: vec![
                FlowButton::primary("dial-invite", "Join")
                    .enabled(ready && name_ok && !connecting)
                    .busy(
                        connecting,
                        if waiting_approval {
                            "Waiting for Approval…"
                        } else {
                            "Joining…"
                        },
                    ),
                back_button,
            ],
            busy: connecting,
            ..Default::default()
        }
    }

    fn stop(&mut self) {
        if let Stage::Joining { stop, .. } = &self.stage {
            stop.notify_one();
        }
    }

    /// This device waits to join: its code, to type on an admin device,
    /// and the same code as a QR code, for a phone to scan.
    fn waiting(
        &self,
        device: &Device,
        code: &Option<(String, Instant)>,
        share: bool,
        accepted: bool,
        wrong: Option<u32>,
    ) -> Screen {
        let mut blocks = vec![
            Block::step(1, "Type This Code There", StepState::Current),
            Block::text(words::JOIN_WITH_OWN_CODE),
        ];
        match code {
            // Typed and checked there: only this device's own yes is left.
            Some(_) if accepted => {
                blocks.push(Block::working(if device.desk.is_some() {
                    "Code accepted. Joining…".to_owned()
                } else {
                    format!(
                        "Code accepted. Confirm on {} to finish.",
                        This::of(device).lower()
                    )
                }));
            }
            Some((code, expires)) => {
                // What ends the wait, said before it does, and its clock:
                // the app may be put away meanwhile, and it keeps waiting.
                let stops = "It works for 15 minutes, until three wrong codes.";
                let secs = expires.saturating_duration_since(Instant::now()).as_secs();
                // The code with its QR code and Copy, as Add's own Show
                // Join Code shows one; the wait is part of the step.
                blocks.push(Block::QrPair {
                    payload: code.clone(),
                    code: code.clone(),
                    status: if share {
                        "Waiting for the code. Once it's typed, this computer joins and starts \
                         sharing its screen."
                    } else {
                        "Waiting for the code. Once it's typed, this device joins."
                    }
                    .into(),
                    clock: Some(format!("{}:{:02}", secs / 60, secs % 60)),
                    note: stops.into(),
                    large: crate::kit::large_pairing(code, code, stops),
                });
                if let Some(left) = wrong {
                    blocks.push(Block::banner(
                        Tone::Warning,
                        "A wrong code was typed for this one",
                        format!(
                            "Check the code on the admin device. {}",
                            match left {
                                1 => "One more wrong code and this one stops working.".to_owned(),
                                n => format!("{n} more wrong codes and this one stops working."),
                            }
                        ),
                    ));
                }
            }
            None => blocks.push(Block::working("Getting a code…")),
        }
        if !accepted {
            blocks.push(Block::stack([
                FlowButton::quiet("stop", "Stop Waiting"),
                FlowButton::quiet("enter-invite", "Enter Join Code Instead"),
            ]));
        }
        blocks.push(Block::step(
            2,
            if share {
                "Join and Share This Computer"
            } else {
                "Join and Open Your Computers"
            },
            StepState::Later,
        ));
        Screen {
            title: "Join a Fleet".into(),
            blocks,
            back: Some("stop".into()),
            busy: true,
            ..Default::default()
        }
    }
}

impl Steps for Setup {
    fn screen(&self, device: &Arc<Device>) -> Screen {
        if let Stage::JoinInvite {
            code,
            connecting,
            waiting_approval,
            waiting_key,
            problem,
        } = &self.stage
        {
            return self.join_invite_screen(
                device,
                code,
                *connecting,
                *waiting_approval,
                *waiting_key,
                problem,
            );
        }
        if let Stage::Joining {
            code,
            share,
            accepted,
            wrong,
            ..
        } = &self.stage
        {
            return self.waiting(device, code, *share, *accepted, *wrong);
        }
        let this = This::of(device);
        let busy = matches!(self.stage, Stage::Creating);
        let mut blocks = Vec::new();
        let mut back = None;

        // Someone holding an invite needs none of the steps: no name, no
        // network, no fleet.
        blocks.push(Block::choices([(
            FlowButton::secondary("guest", "Join as a Guest").enabled(!busy),
            "Got an invite to someone's computer? Join it, no setup needed.".into(),
        )]));
        blocks.push(Block::Divider);

        // Step 1: Name This Device (ALWAYS first so Built-In Tailscale registers
        // under the user's chosen name instead of raw "iPhone" or model codes).
        let name = self.typed(device).trim().to_owned();
        let name_ok = self.name_ok(device);
        let step1_done = self.name_confirmed && name_ok;
        let step1_state = if step1_done {
            StepState::Done
        } else {
            StepState::Current
        };
        let step1_title = if step1_done {
            format!("Named {name}")
        } else {
            format!("Name {}", this.titled())
        };
        blocks.push(Block::step(1, step1_title, step1_state));
        if step1_done {
            blocks.push(Block::beside(
                FlowButton::quiet("edit-name", "Edit Name").enabled(!busy),
            ));
            // Back reopens the step before the current one.
            back = (!busy).then(|| "edit-name".to_owned());
        } else {
            blocks.push(self.name_field(
                device,
                "",
                "How this device appears to your other devices.",
                !busy,
            ));
            blocks.push(Block::button(
                FlowButton::primary("confirm-name", "Continue").enabled(name_ok && !busy),
                "",
            ));
        }

        // Step 2: Connect Your Devices (auto-skipped when Tailscale is already connected!).
        let found = tailscale(device);
        let tailscale_on = matches!(found, Tailscale::On(_));
        let step2_done = step1_done && (tailscale_on || self.without_tailscale);
        let step2_state = if !step1_done {
            StepState::Later
        } else if step2_done {
            StepState::Done
        } else {
            StepState::Current
        };
        let step2_title = match (&found, step2_done) {
            (Tailscale::On(Some(tname)), true) => format!("Connected With Tailscale ({tname})"),
            (Tailscale::On(None), true) => "Connected With Tailscale".to_owned(),
            (_, true) => "On Your Wi-Fi for Now".to_owned(),
            _ => "Connect Your Devices".to_owned(),
        };
        blocks.push(Block::step(2, step2_title, step2_state));
        // A computer others will open, once Tailscale is connected: its
        // key expiry, which would drop it off the tailnet unless it is off.
        if step2_state == StepState::Done
            && tailscale_on
            && self.share
            && let Some(desk) = &device.desk
            && let Some(Ok(t)) = desk.tailnet()
        {
            let own_server = pace_network::tailnet::Settings::load(&device.paths().tailnet_home())
                .control_url
                .is_some();
            blocks.extend(super::tailnet::key_expiry(t.key_expires, own_server));
        }
        if step2_state == StepState::Done && !tailscale_on {
            blocks.push(Block::beside(
                FlowButton::quiet("change-reach", "Change").enabled(!busy),
            ));
            back = (!busy).then(|| "change-reach".to_owned());
        } else if step2_state == StepState::Current {
            blocks.push(Block::text(
                "On the same Wi-Fi, your devices find each other right away. To reach them from \
                 anywhere, Pace Remote uses Tailscale, a free account it signs in to.",
            ));
            // Each way on is its own row, its press the act: a choice
            // and then a button that repeats it said the same thing twice.
            blocks.push(Block::choices([
                (
                    FlowButton::primary("built-in", "Sign In to Tailscale Here").enabled(!busy),
                    "Use or make a free Tailscale account, inside Pace Remote. No other app \
                     needed."
                        .into(),
                ),
                (
                    FlowButton::secondary("get-tailscale", "Use the Tailscale App").enabled(!busy),
                    "Already have it? Open it and connect.".into(),
                ),
                (
                    FlowButton::secondary("without", "Set Up Later").enabled(!busy),
                    "Use the same Wi-Fi for now. Tailscale is in Settings whenever you want it."
                        .into(),
                ),
            ]));
        }

        // Step 3: Start or Join a Fleet.
        let step3_state = if step2_done {
            StepState::Current
        } else {
            StepState::Later
        };
        let enabled = step2_done && name_ok && !busy;
        blocks.push(Block::step(3, "Start or Join a Fleet", step3_state));
        if step3_state == StepState::Current {
            if device.desk.is_some() {
                blocks.push(
                    Toggle::check("share", "Share This Computer's Screen", self.share)
                        .detail(share_hint())
                        .enabled(!busy)
                        .block(),
                );
            }
            // What failed stands above the choices, so they stay one list.
            // A wait that ended by itself offers the next code in one tap.
            blocks.extend(self.problem.as_ref().map(|p| match self.renew {
                true => Block::banner_with(
                    Tone::Warning,
                    &p.title,
                    &p.detail,
                    [FlowButton::secondary("renew", "Show a New Join Code").enabled(enabled)],
                ),
                false => Block::problem(p),
            }));
            // Starting and joining look alike: neither is the one to
            // press without reading. A second computer that started a
            // fleet of its own would leave the person's other devices
            // behind, so the question they answer is asked in words.
            blocks.push(Block::text(
                "Is this the first device you've set up with Pace Remote?",
            ));
            let create = (
                FlowButton::secondary("create", "Start a New Fleet")
                    .enabled(enabled)
                    .busy(busy, "Creating…"),
                format!(
                    "Yes, it's my first. {} starts your fleet, and your other devices join it.",
                    this.upper()
                ),
            );
            let join = (
                FlowButton::secondary("join", "Join a Fleet").enabled(enabled),
                format!(
                    "No, I set up another device already. {} joins its fleet.",
                    this.upper()
                ),
            );
            let recover = (
                FlowButton::quiet("recover", "Use Recovery Code").enabled(!busy),
                "Get back a fleet whose admin devices were lost.".to_owned(),
            );
            // The usual one first: starting a fleet on a computer, joining
            // one on a phone.
            blocks.push(Block::choices(if device.desk.is_some() {
                [create, join, recover]
            } else {
                [join, create, recover]
            }));
        }
        Screen {
            title: format!("Set Up {}", this.titled()),
            subtitle: "Your fleet is your computers and the devices you open them from.".into(),
            blocks,
            back,
            busy,
            ..Default::default()
        }
    }

    fn set_text(&mut self, id: &str, text: String) {
        match id {
            "name" => {
                self.touched = true;
                self.name = text;
            }
            "invite-code" => {
                let text = words::tidy_code(text);
                if let Stage::JoinInvite { code, problem, .. } = &mut self.stage {
                    if *code != text {
                        *problem = None;
                    }
                    *code = text;
                }
            }
            _ => {}
        }
    }

    fn set_on(&mut self, id: &str, on: bool, _out: &mut Out<Self>) {
        if id == "share" {
            self.share = on;
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        match (id, &self.stage) {
            ("confirm-name", Stage::Choose) if self.name_ok(&out.device) => {
                // The words stay as typed; Tailscale takes the name made
                // from them, as a tailnet name must be.
                let chosen = self.name(&out.device);
                self.name = self.typed(&out.device).trim().to_owned();
                self.touched = true;
                self.name_confirmed = true;
                out.device.choose_name(&self.name);
                // Feed the chosen device name straight into Built-In Tailscale
                // settings so Step 2 registers under a recognizable name.
                let home = out.device.paths().tailnet_home();
                let mut settings = pace_network::tailnet::Settings::load(&home);
                settings.hostname = Some(chosen);
                let _ = settings.save(&home);
            }
            ("edit-name", Stage::Choose) => {
                self.name_confirmed = false;
            }
            ("change-reach", Stage::Choose) => self.without_tailscale = false,
            ("create", Stage::Choose) if self.name_ok(&out.device) => self.create(out),
            ("renew", Stage::Choose) if self.name_ok(&out.device) => self.join(out),
            ("join", Stage::Choose) if self.name_ok(&out.device) => {
                if out.device.desk.is_none() {
                    self.stage = Stage::JoinInvite {
                        code: String::new(),
                        connecting: false,
                        waiting_approval: false,
                        waiting_key: None,
                        problem: None,
                    };
                } else {
                    self.join(out);
                }
            }
            (
                "show-join-code",
                Stage::JoinInvite {
                    connecting: false, ..
                },
            ) => self.join(out),
            ("enter-invite", Stage::Joining { .. }) => {
                self.stop();
                self.stage = Stage::JoinInvite {
                    code: String::new(),
                    connecting: false,
                    waiting_approval: false,
                    waiting_key: None,
                    problem: None,
                };
            }
            ("dial-invite", Stage::JoinInvite { .. }) if self.name_ok(&out.device) => {
                self.dial_invite(out);
            }
            ("scanned", Stage::JoinInvite { .. })
                if !self.standalone_invite && self.name_ok(&out.device) =>
            {
                self.dial_invite(out);
            }
            (
                "back-choose",
                Stage::JoinInvite {
                    connecting: false, ..
                },
            ) => {
                self.stage = Stage::Choose;
            }
            ("stop", Stage::Joining { .. }) => self.stop(),
            ("without", _) => self.without_tailscale = true,
            ("get-tailscale", _) => out.effect(Effect::OpenLink {
                url: TAILSCALE_DOWNLOAD.into(),
            }),
            (super::tailnet::KEY_EXPIRY, _) => {
                let at = out
                    .device
                    .desk
                    .as_ref()
                    .and_then(|d| d.tailnet())
                    .and_then(|t| t.ok())
                    .and_then(|t| t.ip)
                    .map(|ip| ip.to_string());
                out.effect(Effect::OpenLink {
                    url: super::tailnet::admin_page(at.as_deref()),
                });
            }
            ("built-in", _) => out.effect(Effect::Start {
                flow: FlowKind::Tailscale,
            }),
            ("recover", Stage::Choose) => out.effect(Effect::Start {
                flow: FlowKind::UseRecoveryCode,
            }),
            ("guest", Stage::Choose) => out.effect(Effect::Start {
                flow: FlowKind::JoinAsGuest {
                    link: String::new(),
                },
            }),
            _ => {}
        }
    }

    fn closed(&mut self, _device: &Arc<Device>) {
        self.stop();
    }
}
