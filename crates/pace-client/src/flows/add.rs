//! Add: the code a new machine shows under Join a Fleet, typed or scanned,
//! and what it becomes. A computer that shares its screen is added as one
//! the fleet's devices open; a device that does not, as an admin device
//! unless Admin Device is off. For a computer, a first check that it
//! answers follows.

use super::words::{self, This};
use crate::{
    Device, FleetRole,
    flow::{
        Block, ButtonRole, CodeLook, Effect, Field, FieldKind, Flow, FlowButton, LampKind, Out,
        Problem, Scan, Screen, SegmentOption, Steps, Tone,
    },
    runtime,
};
use pace_cli::AddError;
use pace_network::{
    NetError,
    join::{Choices, CodeError, JoinCode, PendingJoin},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// How long a computer that just joined gets to start sharing before the
/// check says it hasn't.
const START: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Eq)]
enum AddMode {
    /// Show a single-use pairing QR code for a phone or tablet to scan.
    ShowQr,
    /// Scan or type a join code shown on another computer or server.
    EnterCode,
}

enum InviteState {
    Idle,
    Starting {
        stop: Arc<tokio::sync::Notify>,
    },
    Showing {
        code: String,
        uri: String,
        expires: Instant,
        stop: Arc<tokio::sync::Notify>,
    },
    Pending {
        pending: PendingJoin,
        name: String,
        role: FleetRole,
        replace: bool,
        reply: Option<tokio::sync::oneshot::Sender<Option<Choices>>>,
        approving: bool,
        stop: Arc<tokio::sync::Notify>,
    },
    Expired,
    Failed(Problem),
}

impl InviteState {
    fn stop(&mut self) {
        match self {
            Self::Starting { stop } | Self::Showing { stop, .. } => stop.notify_one(),
            Self::Pending { reply, stop, .. } => {
                if let Some(tx) = reply.take() {
                    let _ = tx.send(None);
                }
                stop.notify_one();
            }
            Self::Idle | Self::Expired | Self::Failed(_) => {}
        }
    }
}

struct Add {
    mode: AddMode,
    invite: InviteState,
    /// Monotonic generation for `start_qr`; stale worker callbacks ignore themselves.
    qr_gen: u64,
    /// Monotonic generation for `ask()`; Check Again supersedes the prior poller.
    ask_gen: Arc<AtomicU64>,
    code: String,
    name: String,
    /// The role it joins with.
    role: FleetRole,
    busy: bool,
    problem: Option<Problem>,
    /// A member already has the name the machine asked for: that name.
    taken: Option<String>,
    /// The Replace step is showing.
    replacing: bool,
    /// The computer that was added: the check that it answers.
    added: Option<Added>,
}

struct Added {
    /// Its name in the fleet: what opens it.
    name: String,
    /// What a person reads as its name: what they typed.
    shown: String,
    views: bool,
    /// Admin Device was chosen, and a computer that shares its screen is
    /// never given management access automatically here.
    not_admin: bool,
    since: Instant,
    /// How it answered, once it did: "Answered in 12 ms".
    answered: Option<String>,
    /// Last diagnostic reason why the check hasn't succeeded yet.
    last_error: Option<String>,
}

pub(super) fn start(device: Arc<Device>) -> Arc<Flow> {
    let default_mode = if device.desk.is_some() {
        AddMode::ShowQr
    } else {
        AddMode::EnterCode
    };
    Flow::begin(
        device,
        Add {
            mode: default_mode,
            invite: InviteState::Idle,
            qr_gen: 0,
            ask_gen: Arc::new(AtomicU64::new(0)),
            code: String::new(),
            name: String::new(),
            role: FleetRole::Standard,
            busy: false,
            problem: None,
            taken: None,
            replacing: false,
            added: None,
        },
        |me, out| {
            if me.mode == AddMode::ShowQr {
                me.start_qr(out);
            }
        },
    )
}

/// How adding ended when it did not add.
enum NotAdded {
    /// A member has the name: nothing changed, and the machine waits on.
    Taken {
        name: String,
        problem: Problem,
    },
    Failed(Problem),
}

/// What Add put in.
struct Put {
    name: String,
    shown: String,
    computer: bool,
    views: bool,
    not_admin: bool,
    notice: Effect,
}

impl Add {
    fn parsed(&self) -> Result<JoinCode, CodeError> {
        JoinCode::parse(&self.code)
    }

    /// Said once the code is long enough to judge.
    fn code_error(&self, device: &Device) -> Option<String> {
        let typed = self
            .code
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .count();
        match self.parsed() {
            Err(e) if typed >= 10 && !matches!(e, CodeError::Length) => {
                Some(device.sentence(&e.to_string()))
            }
            Err(_) if typed > 16 => Some(device.sentence(&CodeError::Length.to_string())),
            _ => None,
        }
    }

    fn name_ok(&self) -> bool {
        self.name.trim().is_empty() || crate::fleet::member_name(&self.name).is_some()
    }

    /// A name like `taken`, as a person reads it, that no member has:
    /// "Mom's PC 2", "Mom's PC 3"… (moms-pc-2 in the fleet).
    fn free_name(device: &Device, taken: &str) -> String {
        let roster = device.fleet_dir().load().ok().flatten().map(|f| f.roster);
        Self::free_name_in(roster.as_ref(), taken)
    }

    fn free_name_in(roster: Option<&pace_network::fleet::Roster>, taken: &str) -> String {
        let names: Vec<String> = roster
            .map(|r| r.members.iter().map(|m| m.name.to_lowercase()).collect())
            .unwrap_or_default();
        let shown = roster
            .and_then(|r| r.member(taken))
            .map_or(taken.trim(), |m| m.shown());
        let base: String = shown.chars().take(28).collect();
        (2u32..100)
            .map(|n| format!("{base} {n}"))
            .find(|c| {
                crate::fleet::member_name(c).is_some_and(|n| !names.contains(&n.to_lowercase()))
            })
            .unwrap_or(base)
    }

    fn go(&mut self, name: Option<String>, replace: bool, out: &mut Out<Self>) {
        if self.busy || self.parsed().is_err() || !self.name_ok() {
            return;
        }
        self.busy = true;
        self.problem = None;
        let code = self.code.trim().to_owned();
        let typed = pace_cli::named(Some(self.name.clone()))
            .ok()
            .filter(|_| !self.name.trim().is_empty());
        let label = match &name {
            Some(_) => None,
            None => typed.as_ref().and_then(|(_, label)| label.clone()),
        };
        let choices = Choices {
            name: name.or(typed.map(|(name, _)| name)),
            label,
            replace,
            no_admin: self.role != FleetRole::Admin,
            host_only: self.role == FleetRole::HostOnly,
            door: None,
        };
        out.run(
            move |device| add(device, &code, &choices),
            |me, result, out| {
                me.busy = false;
                match result {
                    Ok(put) => {
                        me.taken = None;
                        me.replacing = false;
                        out.effect(Effect::Reload);
                        if put.computer {
                            // A computer: stay, and show that it answers.
                            me.added = Some(Added {
                                name: put.name,
                                shown: put.shown,
                                views: put.views,
                                not_admin: put.not_admin,
                                since: Instant::now(),
                                answered: None,
                                last_error: None,
                            });
                            me.ask(out);
                        } else {
                            out.effect(put.notice);
                            out.finish();
                        }
                    }
                    Err(NotAdded::Taken { name, problem }) => {
                        me.taken = Some(name);
                        me.replacing = false;
                        me.problem = Some(problem);
                    }
                    Err(NotAdded::Failed(problem)) => {
                        me.replacing = false;
                        me.problem = Some(problem);
                    }
                }
            },
        );
    }

    fn start_qr(&mut self, out: &mut Out<Self>) {
        self.invite.stop();
        self.qr_gen = self.qr_gen.wrapping_add(1);
        let generation = self.qr_gen;
        let stop = Arc::new(tokio::sync::Notify::new());
        self.invite = InviteState::Starting { stop: stop.clone() };
        self.problem = None;
        out.work(move |device, later| {
            let paths = device.paths();
            let listen = match device.join_listen() {
                Ok(addr) => addr,
                Err(problem) => {
                    later.then(move |me, _| {
                        if me.qr_gen == generation {
                            me.invite = InviteState::Failed(problem);
                        }
                    });
                    return;
                }
            };
            let hosting = match runtime().block_on(pace_cli::host_invite(&paths, listen)) {
                Ok(h) => h,
                Err(e) => {
                    let problem = device.problem("Couldn't make a join code", &e);
                    later.then(move |me, _| {
                        if me.qr_gen == generation {
                            me.invite = InviteState::Failed(problem);
                        }
                    });
                    return;
                }
            };
            let code = hosting.code();
            let uri = hosting.uri();
            let expires = hosting.expires();
            let stop_for_state = stop.clone();
            let (code_show, uri_show) = (code.clone(), uri.clone());
            later.then(move |me, _| {
                if me.qr_gen == generation && me.mode == AddMode::ShowQr {
                    me.invite = InviteState::Showing {
                        code: code_show,
                        uri: uri_show,
                        expires,
                        stop: stop_for_state,
                    };
                }
            });
            let later_pending = later.clone();
            let stop_pending = stop.clone();
            let later_auth = later.clone();
            let stop_auth = stop.clone();
            let (code_auth, uri_auth) = (code, uri);
            let device_auth = device.clone();
            let device_pending = device.clone();
            let before_roster: Arc<std::sync::Mutex<Option<pace_network::fleet::Roster>>> =
                Arc::new(std::sync::Mutex::new(None));
            let before_pending = before_roster.clone();
            let waited = runtime().block_on(hosting.wait(
                async move { stop.notified().await },
                move |pending, reply| {
                    *before_pending.lock().unwrap_or_else(|p| p.into_inner()) = device_pending
                        .fleet_dir()
                        .load()
                        .ok()
                        .flatten()
                        .map(|f| f.roster);
                    let stop_p = stop_pending.clone();
                    later_pending.then(move |me, _| {
                        if me.qr_gen != generation {
                            let _ = reply.send(None);
                            return;
                        }
                        // What the person typed there, to edit here.
                        let default_name = pending.label.clone().unwrap_or(pending.name.clone());
                        me.problem = None;
                        me.invite = InviteState::Pending {
                            pending,
                            name: default_name,
                            role: FleetRole::Standard,
                            replace: false,
                            reply: Some(reply),
                            approving: false,
                            stop: stop_p,
                        };
                    });
                },
                move |err| {
                    let stop_a = stop_auth.clone();
                    let code_a = code_auth.clone();
                    let uri_a = uri_auth.clone();
                    let detail = format!(
                        "{} Scan the QR code again to try again.",
                        device_auth.sentence(&err)
                    );
                    later_auth.then(move |me, _| {
                        if me.qr_gen != generation {
                            return;
                        }
                        me.problem = Some(Problem::new("Couldn't approve the device", detail));
                        me.invite = InviteState::Showing {
                            code: code_a,
                            uri: uri_a,
                            expires,
                            stop: stop_a,
                        };
                    });
                },
            ));
            match waited {
                Ok(Some(added)) => {
                    if let Some(old) = &added.replaced
                        && let Some(member) = before_roster
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .as_ref()
                            .and_then(|r| r.member(&old.name))
                    {
                        device.tell_removed(member);
                    }
                    let missed = device.spread(added.host);
                    let this = This::of(&device).lower();
                    let name = added.name.clone();
                    let shown = shown_of(&added);
                    let detail = match &added.replaced {
                        Some(_) => "It replaced the device that had that name. The old device's \
                                    keys are refused, which ends its sessions."
                            .to_owned(),
                        None if added.host.is_some() && added.viewer.is_some() => {
                            "Your devices can open it, and it can open your computers.".to_owned()
                        }
                        None if added.host.is_some() => words::ADDED_HOST_ONLY.to_owned(),
                        None if added.admin => format!(
                            "It's an admin device: it holds a copy of the fleet key and can add \
                             and remove devices, as {this} can."
                        ),
                        None => "It can open your computers.".to_owned(),
                    };
                    let done = device.done(format!("{shown} is in your fleet"), detail, missed);
                    let computer = added.host.is_some();
                    let views = added.viewer.is_some();
                    let notice = done.notice(Tone::Good);
                    later.then(move |me, out| {
                        if me.qr_gen != generation {
                            return;
                        }
                        me.invite = InviteState::Idle;
                        me.problem = None;
                        out.effect(Effect::Reload);
                        if computer {
                            me.added = Some(Added {
                                name,
                                shown,
                                views,
                                not_admin: false,
                                since: Instant::now(),
                                answered: None,
                                last_error: None,
                            });
                            me.ask(out);
                        } else {
                            out.effect(notice);
                            out.finish();
                        }
                    });
                }
                Ok(None) => {
                    later.then(move |me, _| {
                        if me.qr_gen == generation
                            && matches!(
                                me.invite,
                                InviteState::Showing { .. } | InviteState::Pending { .. }
                            )
                        {
                            me.invite = InviteState::Expired;
                        }
                    });
                }
                Err(e) => {
                    let problem = match not_added(&device, &e) {
                        NotAdded::Taken { problem, .. } | NotAdded::Failed(problem) => problem,
                    };
                    later.then(move |me, _| {
                        if me.qr_gen == generation {
                            me.invite = InviteState::Failed(problem);
                        }
                    });
                }
            }
        });
    }

    /// Asks the computer just added whether it answers, every two seconds
    /// while the flow is open, until it does. Supersedes any earlier poller.
    fn ask(&mut self, out: &mut Out<Self>) {
        let Some(added) = &self.added else { return };
        let name = added.name.clone();
        let generation = self.ask_gen.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        let current = self.ask_gen.clone();
        out.work(move |device, later| {
            while later.alive() && current.load(Ordering::SeqCst) == generation {
                match answers(&device, &name) {
                    Ok(answer) => {
                        if current.load(Ordering::SeqCst) != generation {
                            return;
                        }
                        later.then(|me, out| {
                            if let Some(added) = &mut me.added {
                                added.answered = Some(answer);
                                added.last_error = None;
                            }
                            out.effect(Effect::Reload);
                        });
                        return;
                    }
                    Err(why) => {
                        if current.load(Ordering::SeqCst) != generation {
                            return;
                        }
                        later.then(move |me, _| {
                            if let Some(added) = &mut me.added {
                                added.last_error = Some(why);
                            }
                        });
                    }
                }
                std::thread::sleep(Duration::from_secs(2));
                if current.load(Ordering::SeqCst) != generation {
                    return;
                }
                // The waiting line changes to Not Answering Yet in time.
                later.then(|_, _| {});
            }
        });
    }
}

/// Whether the computer `name` answers a sync, and how, in words.
fn answers(device: &Device, name: &str) -> Result<String, String> {
    let paths = device.paths();
    let fleet = paths
        .fleet
        .load()
        .ok()
        .flatten()
        .ok_or_else(|| "Fleet list isn't loaded yet.".to_owned())?;
    let member = fleet
        .roster
        .member(name)
        .cloned()
        .ok_or_else(|| format!("{name} isn't in the fleet list yet."))?;
    let (Some(host), Some(address)) = (member.host, member.address) else {
        return Err(format!("{name} hasn't reported an address yet."));
    };
    let resolver = device.resolver();
    let synced = runtime()
        .block_on(async {
            let target = resolver(address).await?;
            pace_cli::sync_one(paths.fleet.clone(), paths.viewer()?, host, target).await
        })
        .map_err(|e| device.said(&e))?;
    Ok(format!("Answered in {} ms", synced.rtt.as_millis().max(1)))
}

/// What a person reads as the added machine's name: what they typed.
fn shown_of(added: &pace_network::join::Added) -> String {
    added
        .fleet
        .roster
        .member(&added.name)
        .map_or_else(|| added.name.clone(), |m| m.shown().to_owned())
}

/// Adds the machine waiting with `code`, and passes the new list on.
fn add(device: &Arc<Device>, code: &str, choices: &Choices) -> Result<Put, NotAdded> {
    let code = JoinCode::parse(code).map_err(|e| {
        NotAdded::Failed(Problem::new(
            "That code doesn't work",
            device.sentence(&e.to_string()),
        ))
    })?;
    let _key = device.key_use();
    // Signed on the newest roster, so another admin device's change made
    // meanwhile is not dropped.
    device.catch_up();
    let paths = device.paths();
    let before = paths.fleet.load().ok().flatten().map(|f| f.roster);
    let added = runtime()
        .block_on(pace_cli::add(&paths, &code, choices))
        .map_err(|e| not_added(device, &e))?;
    // The machine it replaced learns now, through its own host.
    if let Some(old) = &added.replaced
        && let Some(member) = before.as_ref().and_then(|r| r.member(&old.name))
    {
        device.tell_removed(member);
    }
    let missed = device.spread(added.host);
    let this = This::of(device).lower();
    let shown = shown_of(&added);
    let detail = match &added.replaced {
        Some(_) => "It replaced the device that had that name. The old device's keys are refused, \
                    which ends its sessions."
            .to_owned(),
        None if added.host.is_some() && added.viewer.is_some() => {
            "Your devices can open it, and it can open your computers.".to_owned()
        }
        None if added.host.is_some() => words::ADDED_HOST_ONLY.to_owned(),
        None if added.admin => format!(
            "It's an admin device: it holds a copy of the fleet key and can add and remove \
             devices, as {this} can."
        ),
        None => "It can open your computers.".to_owned(),
    };
    let done = device.done(format!("{shown} is in your fleet"), detail, missed);
    Ok(Put {
        name: added.name.clone(),
        shown,
        computer: added.host.is_some(),
        views: added.viewer.is_some(),
        not_admin: !choices.no_admin && added.host.is_some() && !added.admin,
        notice: done.notice(Tone::Good),
    })
}

/// Why adding a machine failed, in words: a name another member has is
/// its own case, with Replace; every other way is the shared join words.
fn not_added(device: &Device, e: &anyhow::Error) -> NotAdded {
    if let Some(AddError::Pairing(NetError::NameTaken(clash))) = e.downcast_ref::<AddError>() {
        let shown = device.shown_name(clash.name.clone());
        return NotAdded::Taken {
            name: clash.name.clone(),
            problem: Problem::new(
                format!("Another device is called {shown}"),
                format!(
                    "{shown} is already in your fleet, with {keys}. Using that name would replace \
                     it, and it could no longer open or be opened. Choose another name, or \
                     replace {shown} if this is the same device set up again. The new device \
                     keeps waiting with the same code.",
                    keys = clash.different(),
                ),
            ),
        };
    }
    NotAdded::Failed(words::join_failed(device, e, words::JoinSide::Adding))
}

impl Steps for Add {
    fn screen(&self, device: &Arc<Device>) -> Screen {
        if let Some(added) = &self.added {
            return self.check(added);
        }
        if let (true, Some(taken)) = (self.replacing, &self.taken) {
            let taken = device.shown_name(taken.clone());
            return Screen {
                title: format!("Replace {taken}?"),
                blocks: vec![
                    Block::text(format!(
                        "{taken}'s keys stop working: it can no longer open or be opened, and its \
                         sessions end."
                    )),
                    Block::text(format!(
                        "Choose this only if the device showing this code is {taken}, set up \
                         again."
                    )),
                ],
                buttons: vec![
                    FlowButton::danger("replace", format!("Replace {taken}"))
                        .busy(self.busy, format!("Replacing {taken}…")),
                    FlowButton::secondary("back", "Back").enabled(!self.busy),
                    FlowButton::close("Cancel").enabled(!self.busy),
                ],
                busy: self.busy,
                ..Default::default()
            };
        }

        // Approval card once a phone/tablet scans the desktop's QR code.
        if let InviteState::Pending {
            pending,
            name,
            role,
            replace,
            approving,
            ..
        } = &self.invite
        {
            let chosen = crate::fleet::member_name(name).unwrap_or_default();
            let trimmed = chosen.as_str();
            let name_valid = !chosen.is_empty();
            let (name_hint, name_error) = words::name_note(name, "Shown in your fleet list.");
            let roster = device.fleet_dir().load().ok().flatten().map(|f| f.roster);
            let existing = name_valid
                .then(|| {
                    roster
                        .as_ref()
                        .and_then(|r| r.member(trimmed).map(|m| m.name.clone()))
                })
                .flatten();
            let existing_shown = existing.as_ref().map(|e| {
                roster
                    .as_ref()
                    .and_then(|r| r.member(e))
                    .map_or(e.clone(), |m| m.shown().to_owned())
            });
            let own_key = device.identity().fingerprint();
            let own_name = roster
                .as_ref()
                .and_then(|r| r.member_with(&own_key))
                .map(|m| m.name.as_str())
                .unwrap_or("");
            let is_own_name = existing
                .as_deref()
                .is_some_and(|e| own_name.eq_ignore_ascii_case(e));
            // As the person typed it there ("Sam's Tablet").
            let shown_pending =
                pace_protocol::text::shown(pending.label.as_deref().unwrap_or(&pending.name))
                    .into_owned();
            let mut blocks = vec![
                Block::text(format!(
                    "\"{shown_pending}\" wants to join your fleet. Check that the key below \
                     matches the key shown on {shown_pending}."
                )),
                Block::code(
                    super::words::fingerprint(&pending.peer),
                    CodeLook::Fingerprint,
                ),
                Field::new("pending-name", "Device Name")
                    .value(name)
                    .focus()
                    .hint(name_hint)
                    .error(
                        name_error.or_else(|| (!name_valid).then(|| "Give it a name.".to_owned())),
                    )
                    .enabled(!approving)
                    .block(),
            ];
            if let (Some(clash), Some(clash_name)) = (&existing, &existing_shown) {
                let suggested = Self::free_name_in(roster.as_ref(), clash);
                if is_own_name {
                    blocks.push(Block::banner_with(
                        Tone::Danger,
                        format!("{clash_name} is this device"),
                        "A new device cannot reuse this device's name. Choose another name below.",
                        [
                            FlowButton::secondary("pending-use-free", format!("Use {suggested}"))
                                .enabled(!approving),
                        ],
                    ));
                } else {
                    blocks.push(Block::banner_with(
                        Tone::Warning,
                        format!("Another device is called {clash_name}"),
                        format!(
                            "Choose a different name such as {suggested}, or replace {clash_name} \
                             if this is the same device set up again."
                        ),
                        [
                            FlowButton::secondary("pending-use-free", format!("Use {suggested}"))
                                .enabled(!approving),
                        ],
                    ));
                    blocks.push(Block::Toggle {
                        id: "pending-replace".into(),
                        label: format!("Replace Existing {clash_name}"),
                        on: *replace,
                        detail: format!(
                            "{clash_name}'s old keys stop working and its sessions end."
                        ),
                        enabled: !approving,
                        why: String::new(),
                        badge: String::new(),
                        look: crate::flow::ToggleLook::Switch,
                        pending: false,
                    });
                }
            }
            // A computer that shares its screen never joins holding the fleet
            // key, and only one that shares can be host only.
            blocks.push(Block::heading("Role"));
            blocks.push(FleetRole::choice(
                if pending.shares {
                    &[FleetRole::Standard, FleetRole::HostOnly]
                } else {
                    &[FleetRole::Standard, FleetRole::Admin]
                },
                *role,
                None,
                |_| !approving,
            ));
            let can_approve = name_valid && !is_own_name && (existing.is_none() || *replace);
            let typed = name.trim();
            let target_label = if typed.is_empty() {
                shown_pending.as_str()
            } else {
                typed
            };
            let approve_button = if existing.is_some() && *replace {
                FlowButton::danger(
                    "approve-invite",
                    format!(
                        "Replace {}",
                        existing_shown.as_deref().unwrap_or(target_label)
                    ),
                )
                .enabled(can_approve)
                .busy(*approving, "Replacing…")
            } else {
                FlowButton::primary("approve-invite", format!("Add {target_label}"))
                    .enabled(can_approve)
                    .busy(*approving, "Adding…")
            };
            return Screen {
                title: "Approve New Device".into(),
                blocks,
                buttons: vec![
                    approve_button,
                    FlowButton::quiet("decline-invite", "Cancel").enabled(!approving),
                ],
                busy: *approving,
                ..Default::default()
            };
        }

        let is_desktop = device.desk.is_some();
        let tab_options = if is_desktop {
            vec![
                SegmentOption {
                    id: "tab:qr".into(),
                    label: "Show Join Code".into(),
                    enabled: !self.busy,
                },
                SegmentOption {
                    id: "tab:code".into(),
                    label: "Enter Join Code".into(),
                    enabled: !self.busy,
                },
            ]
        } else {
            vec![
                SegmentOption {
                    id: "tab:code".into(),
                    label: "Enter Join Code".into(),
                    enabled: !self.busy,
                },
                SegmentOption {
                    id: "tab:qr".into(),
                    label: "Show Join Code".into(),
                    enabled: !self.busy,
                },
            ]
        };
        let mut blocks = vec![Block::Segmented {
            id: "add-mode".into(),
            selected: match self.mode {
                AddMode::ShowQr => "tab:qr",
                AddMode::EnterCode => "tab:code",
            }
            .into(),
            options: tab_options,
        }];

        if self.mode == AddMode::ShowQr {
            match &self.invite {
                // Pending has a screen of its own, drawn above.
                InviteState::Idle | InviteState::Starting { .. } | InviteState::Pending { .. } => {
                    blocks.push(Block::working("Making a join code…"));
                }
                InviteState::Showing {
                    code, uri, expires, ..
                } => {
                    let secs = expires.saturating_duration_since(Instant::now()).as_secs();
                    let clock = format!("{}:{:02}", secs / 60, secs % 60);
                    if let Some(problem) = &self.problem {
                        blocks.push(Block::problem(problem));
                    }
                    blocks.push(Block::text(words::JOIN_BY_ITS_CODE));
                    blocks.push(Block::QrPair {
                        payload: uri.clone(),
                        code: code.clone(),
                        status: "Waiting for a device \u{b7} Works once".into(),
                        clock: Some(clock),
                        note: String::new(),
                        large: crate::kit::large_pairing(
                            uri,
                            code,
                            "Works once, for 5 minutes from when it was made.",
                        ),
                    });
                }
                InviteState::Expired => {
                    blocks.push(Block::banner_with(
                        Tone::Warning,
                        "That join code ran out",
                        "A join code works for 5 minutes, so an old one can't be used later.",
                        [FlowButton::primary("retry-qr", "Make a New Join Code")],
                    ));
                }
                InviteState::Failed(problem) => {
                    blocks.push(Block::banner_with(
                        Tone::Danger,
                        &problem.title,
                        &problem.detail,
                        [FlowButton::secondary("retry-qr", "Try Again")],
                    ));
                }
            }
            return Screen {
                title: words::ADD_A_DEVICE.into(),
                blocks,
                buttons: vec![FlowButton::close("Cancel")],
                ..Default::default()
            };
        }

        let ready = self.parsed().is_ok() && self.name_ok();
        // Why Add can't be pressed yet, said under it.
        let why = if self.code.trim().is_empty() {
            "Type the join code the new device shows first."
        } else if self.parsed().is_err() {
            "Finish the join code first."
        } else if !self.name_ok() {
            "Fix the name first."
        } else {
            ""
        };
        blocks.extend([
            Block::text(words::join_by_their_code(!is_desktop)),
            Field::new("code", "Join Code")
                .value(&self.code)
                .placeholder(words::CODE_PLACEHOLDER)
                .kind(FieldKind::Code)
                .error(self.code_error(device))
                .enabled(!self.busy)
                .focus()
                .scan(Scan {
                    label: "Scan QR Code".into(),
                    wrong_title: "Not a Join Code".into(),
                    wrong_text: "Scan the QR code the new device shows under Join a Fleet.".into(),
                    takes: crate::guest::ScanKind::JoinCode,
                })
                .block(),
            Field::new("name", "Name in Your Fleet")
                .value(&self.name)
                .placeholder("Its own name")
                .hint(words::name_note(&self.name, "Leave empty to keep the name it asks for.").0)
                .error(words::name_note(&self.name, "").1)
                .enabled(!self.busy)
                .block(),
            Block::heading("Role"),
            FleetRole::choice(
                &[FleetRole::Standard, FleetRole::Admin, FleetRole::HostOnly],
                self.role,
                None,
                |_| !self.busy,
            ),
        ]);
        if let Some(problem) = &self.problem {
            blocks.push(Block::banner(
                if self.taken.is_some() {
                    Tone::Warning
                } else {
                    Tone::Danger
                },
                &problem.title,
                &problem.detail,
            ));
        }
        let mut buttons = Vec::new();
        match &self.taken {
            Some(taken) => {
                let other = Self::free_name(device, taken);
                let own = device.fleet_name();
                let ours = own.eq_ignore_ascii_case(taken);
                let taken = device.shown_name(taken.clone());
                buttons.push(
                    FlowButton::primary("add-as", format!("Add as {other}"))
                        .enabled(ready)
                        .why(why)
                        .busy(self.busy, format!("Adding {other}…")),
                );
                if !ours {
                    let mut replace =
                        FlowButton::secondary("replace?", format!("Replace {taken}…"))
                            .enabled(ready && !self.busy);
                    replace.role = ButtonRole::Destructive;
                    buttons.push(replace);
                }
            }
            None => buttons.push(
                FlowButton::primary("add", "Add")
                    .enabled(ready)
                    .why(why)
                    .busy(self.busy, "Adding…"),
            ),
        }
        buttons.push(FlowButton::close("Cancel").enabled(!self.busy));
        Screen {
            title: words::ADD_A_DEVICE.into(),
            blocks,
            buttons,
            busy: self.busy,
            ..Default::default()
        }
    }

    fn set_text(&mut self, id: &str, text: String) {
        match id {
            "code" => {
                // A whole code, however it was typed, reads as it is shown.
                let text = words::tidy_code(text);
                if text != self.code {
                    self.problem = None;
                    self.taken = None;
                }
                self.code = text;
            }
            "name" => self.name = text,
            "pending-name" => {
                if let InviteState::Pending { name, replace, .. } = &mut self.invite {
                    *name = text;
                    *replace = false;
                }
            }
            _ => {}
        }
    }

    fn set_on(&mut self, id: &str, on: bool, _out: &mut Out<Self>) {
        if id == "pending-replace"
            && let InviteState::Pending { replace, .. } = &mut self.invite
        {
            *replace = on;
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        if let Some(picked) = FleetRole::pressed(id) {
            match &mut self.invite {
                InviteState::Pending { role, .. } => *role = picked,
                _ => self.role = picked,
            }
            return;
        }
        match id {
            "tab:qr" if self.mode != AddMode::ShowQr => {
                self.mode = AddMode::ShowQr;
                self.start_qr(out);
            }
            "tab:code" if self.mode != AddMode::EnterCode => {
                self.invite.stop();
                self.qr_gen = self.qr_gen.wrapping_add(1);
                self.invite = InviteState::Idle;
                self.mode = AddMode::EnterCode;
            }
            "retry-qr" => self.start_qr(out),
            "pending-use-free" => {
                if let InviteState::Pending { name, replace, .. } = &mut self.invite {
                    let free = Self::free_name(&out.device, name.trim());
                    *name = free;
                    *replace = false;
                }
            }
            "approve-invite" => {
                if let InviteState::Pending {
                    name,
                    role,
                    replace,
                    reply,
                    approving,
                    ..
                } = &mut self.invite
                    && let Some(chosen_name) = crate::fleet::member_name(name)
                    && let Some(tx) = reply.take()
                {
                    *approving = true;
                    let label = pace_cli::named(Some(name.clone()))
                        .ok()
                        .and_then(|(_, label)| label);
                    let _ = tx.send(Some(Choices {
                        name: Some(chosen_name),
                        label,
                        replace: *replace,
                        no_admin: *role != FleetRole::Admin,
                        host_only: *role == FleetRole::HostOnly,
                        door: None,
                    }));
                }
            }
            "decline-invite" => {
                if let InviteState::Pending { reply, .. } = &mut self.invite {
                    if let Some(tx) = reply.take() {
                        let _ = tx.send(None);
                    }
                    self.start_qr(out);
                }
            }
            // A scanned code adds at once, as pressing Add would.
            "add" | "scanned" => self.go(None, false, out),
            // The name typed for it, as a person reads it: the fleet's
            // name follows from it.
            "add-as" => {
                if let Some(taken) = &self.taken {
                    self.name = Self::free_name(&out.device, taken);
                    self.go(None, false, out);
                }
            }
            "replace?" => self.replacing = self.taken.is_some(),
            "back" => self.replacing = false,
            "replace" => {
                if let Some(taken) = self.taken.clone() {
                    self.go(Some(taken), true, out);
                }
            }
            "recheck" => {
                if let Some(added) = &mut self.added {
                    added.since = Instant::now();
                    added.last_error = None;
                }
                self.ask(out);
            }
            "open" => {
                if let Some(added) = &self.added {
                    out.effect(Effect::Open {
                        computer: added.name.clone(),
                    });
                    out.finish();
                }
            }
            _ => {}
        }
    }

    fn closed(&mut self, _device: &Arc<Device>) {
        self.invite.stop();
    }
}

impl Add {
    /// After Add put a computer in: a check that it answers. A computer
    /// that joined from its own app starts sharing by itself once its code
    /// is accepted, so the check waits for that and says so, and keeps
    /// asking while the flow is open.
    fn check(&self, added: &Added) -> Screen {
        let name = &added.shown;
        let (lamp, word, text, working) = match &added.answered {
            Some(answer) => (LampKind::Live, "Answers", answer.clone(), false),
            None if added.since.elapsed() < START => (
                LampKind::Idle,
                "Waiting",
                format!("Waiting for {name} to start sharing its screen."),
                true,
            ),
            None => {
                let diag = match &added.last_error {
                    Some(why) => format!(
                        "Still asking ({why}). On {name}, This Computer says what it needs."
                    ),
                    None => {
                        format!("Still asking. On {name}, This Computer says what it needs.")
                    }
                };
                (LampKind::Warning, "Not Answering Yet", diag, false)
            }
        };
        let mut buttons = vec![
            FlowButton::primary("open", format!("Open {name}")).enabled(added.answered.is_some()),
        ];
        // Asking again is offered only once the check has given up waiting.
        if added.answered.is_none() && added.since.elapsed() >= START {
            buttons.push(FlowButton::secondary("recheck", "Check Again"));
        }
        buttons.push(FlowButton::done("Done"));
        Screen {
            title: format!("Added {name}"),
            blocks: vec![
                Block::Status {
                    name: String::new(),
                    lamp: LampKind::Good,
                    word: "In Your Fleet".into(),
                    text: format!(
                        "{}{}",
                        if added.views {
                            "Your devices can open it, and it can open your computers."
                        } else {
                            words::ADDED_HOST_ONLY
                        },
                        if added.not_admin {
                            " It joined as Standard: a computer that shares its screen is made an \
                             admin in its Device Access."
                        } else {
                            ""
                        }
                    ),
                    working: false,
                },
                Block::Status {
                    name: "Its Screen".into(),
                    lamp,
                    word: word.into(),
                    text,
                    working,
                },
            ],
            buttons,
            ..Default::default()
        }
    }
}
