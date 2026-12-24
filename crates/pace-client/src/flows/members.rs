//! A device's role, Remove, Rename and Make Admin: each asked first, in words that
//! say what it does and what it does not.

use super::words::{self, This};
use crate::{
    Device, FleetRole,
    flow::{
        Block, DisclosureLine, Effect, Field, Flow, FlowButton, FlowKind, LampKind, Out, Problem,
        Screen, Steps, Tone,
    },
    manage::Done,
    runtime,
};
use std::{sync::Arc, time::Instant};

// ---- Device Access ----

/// What a member may do, and the choice of another role: picking one says
/// what changes, and the button under it makes the change.
struct Permissions {
    name: String,
    /// The role picked, until it is the member's.
    picked: Option<FleetRole>,
    busy: bool,
    problem: Option<Problem>,
}

pub(super) fn permissions(device: Arc<Device>, name: String) -> Arc<Flow> {
    Flow::begin(
        device,
        Permissions {
            name,
            picked: None,
            busy: false,
            problem: None,
        },
        |_, _| {},
    )
}

/// What came of [`change_role`].
enum Changed {
    Done(Done),
    /// It may hold the fleet key now, which Make Admin offers it.
    OfferKey,
}

/// Gives the member `name` the role `to`, and tells every computer that
/// answers.
fn change_role(device: &Arc<Device>, name: &str, to: FleetRole) -> Result<Changed, Problem> {
    let _key = device.key_use();
    device.catch_up();
    let shown = device.shown_name(name.to_owned());
    let failed = |e: &anyhow::Error| device.problem(format!("Couldn't change {shown}"), e);
    let was = device
        .fleet_dir()
        .load()
        .ok()
        .flatten()
        .and_then(|f| f.roster.member(name).map(FleetRole::of));
    let done = |title: String, detail: String| {
        let missed = device.spread(None);
        Ok(Changed::Done(device.done(title, detail, missed)))
    };
    match (was, to) {
        (_, FleetRole::Admin) => Ok(Changed::OfferKey),
        (Some(FleetRole::Admin), FleetRole::Standard) => {
            stop_admin(device, name).map(Changed::Done)
        }
        (_, FleetRole::Standard) => {
            pace_cli::set_host_only(&device.paths(), name, false).map_err(|e| failed(&e))?;
            done(
                format!("{shown} can open your computers"),
                "It opens their screens, terminals and files.".into(),
            )
        }
        (_, FleetRole::HostOnly) => {
            pace_cli::set_host_only(&device.paths(), name, true).map_err(|e| failed(&e))?;
            done(
                format!("{shown} is host only"),
                "Your devices can open it. It can't open them or change your fleet.".into(),
            )
        }
    }
}

/// What changing `name` from `was` to `to` does, in sentences. `me`: it is
/// this device.
fn consequences(name: &str, was: FleetRole, to: FleetRole, me: bool) -> Vec<String> {
    let lost = format!(
        "If {name} may be lost or in the wrong hands, that isn't enough: use your recovery code to \
         remove it and replace the fleet key."
    );
    match (was, to) {
        (_, FleetRole::Admin) => vec![format!(
            "{name} gets a copy of the fleet key, so you can manage your fleet from it too."
        )],
        (FleetRole::Admin, FleetRole::Standard) if me => vec![format!(
            "{name} deletes its copy of the fleet key. Another admin device can make it an admin \
             again."
        )],
        (FleetRole::Admin, FleetRole::Standard) => {
            vec![format!("{name} deletes its copy of the fleet key."), lost]
        }
        (FleetRole::Admin, FleetRole::HostOnly) => vec![
            format!(
                "What {name} has open on your other computers ends, and it deletes its copy of the \
                 fleet key."
            ),
            lost,
        ],
        (_, FleetRole::HostOnly) => {
            vec![format!(
                "What {name} has open on your other computers ends."
            )]
        }
        (_, FleetRole::Standard) => vec![format!(
            "{name} can open your other computers' screens, terminals and files again."
        )],
    }
}

impl Steps for Permissions {
    fn screen(&self, device: &Arc<Device>) -> Screen {
        let fleet = device.fleet_dir().load().ok().flatten();
        let Some(fleet) = fleet else {
            return Screen {
                title: "Device Access".into(),
                blocks: vec![Block::text("This device isn't in a fleet.")],
                buttons: vec![FlowButton::done("Close")],
                ..Default::default()
            };
        };
        let Some(member) = fleet.roster.member(&self.name).cloned() else {
            return Screen {
                title: "Device Access".into(),
                blocks: vec![Block::text(format!(
                    "{} is no longer in your fleet.",
                    device.shown_name(self.name.clone())
                ))],
                buttons: vec![FlowButton::done("Close")],
                ..Default::default()
            };
        };
        let own = device.own_keys();
        let me = member.keys().iter().any(|k| own.contains(k));
        let i_manage = device.paths().holds_root_key();
        let other_admins = fleet
            .roster
            .members
            .iter()
            .any(|m| m.admin && m.name != member.name);
        let role = FleetRole::of(&member);
        let picked = self.picked.unwrap_or(role);
        let last = role == FleetRole::Admin && !other_admins;
        // Host Only is a computer's: a device with no screen to share has
        // no such choice.
        let roles: &[FleetRole] = if member.host.is_some() {
            &[FleetRole::Admin, FleetRole::Standard, FleetRole::HostOnly]
        } else {
            &[FleetRole::Admin, FleetRole::Standard]
        };
        let may = |to: FleetRole| {
            !self.busy && i_manage && (to == role || !last) && !(me && to == FleetRole::HostOnly)
        };

        let mut blocks = vec![
            Block::heading("Role"),
            FleetRole::choice(roles, picked, Some((role, "Current")), may),
        ];
        if !i_manage {
            blocks.push(Block::small("Only an admin device can change roles."));
        } else if last {
            blocks.push(Block::small(
                "It's the only device holding your fleet key. Make another device an admin before \
                 changing this one.",
            ));
        } else if me && member.host.is_some() {
            blocks.push(Block::small(
                "To make this device host only, use another admin device.",
            ));
        }
        if picked != role {
            blocks.extend(
                consequences(member.shown(), role, picked, me)
                    .into_iter()
                    .map(Block::text),
            );
        }
        blocks.extend(self.problem.as_ref().map(Block::problem));

        let mut tech_lines = vec![
            DisclosureLine {
                label: "Fleet ID".into(),
                value: words::in_fours(&fleet.id()),
                lamp: None,
                code: true,
            },
            DisclosureLine {
                label: "Fleet List Version".into(),
                value: fleet.roster.version.to_string(),
                lamp: None,
                code: true,
            },
        ];
        // Where the name it is reached by shows: its own words are above.
        if member.label.is_some() {
            tech_lines.push(DisclosureLine {
                label: "Address Name".into(),
                value: member.name.clone(),
                lamp: None,
                code: true,
            });
        }
        if let Some(addr) = &member.address {
            tech_lines.push(DisclosureLine {
                label: "Address".into(),
                value: addr.clone(),
                lamp: None,
                code: true,
            });
        }
        if let Some(host) = member.host {
            tech_lines.push(DisclosureLine {
                label: "Host Key".into(),
                value: words::fingerprint(&host),
                lamp: None,
                code: true,
            });
        }
        if let Some(viewer) = member.viewer.or(member.host_only) {
            tech_lines.push(DisclosureLine {
                label: "Device Key".into(),
                value: words::fingerprint(&viewer),
                lamp: None,
                code: true,
            });
        }
        blocks.push(Block::Divider);
        blocks.push(Block::Disclosure {
            id: format!("tech-{}", member.name),
            title: "Technical Details".into(),
            summary: String::new(),
            lines: tech_lines,
            code: None,
            button: None,
        });

        // One header on every dialog: the act, then whose.
        let buttons = if picked == role {
            vec![FlowButton::done("Close")]
        } else {
            let label = format!("Make {}", picked.label());
            // Taking something away wears the danger look.
            let go = if picked == FleetRole::HostOnly || role == FleetRole::Admin {
                FlowButton::danger("change", label)
            } else {
                FlowButton::primary("change", label)
            };
            vec![
                go.busy(self.busy, "Changing…"),
                FlowButton::close("Cancel").enabled(!self.busy),
            ]
        };
        Screen {
            title: "Device Access".into(),
            subtitle: if me {
                format!("{} \u{b7} You're Here", member.shown())
            } else {
                member.shown().to_owned()
            },
            blocks,
            buttons,
            busy: self.busy,
            ..Default::default()
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        if self.busy {
            return;
        }
        if let Some(role) = FleetRole::pressed(id) {
            self.picked = Some(role);
            self.problem = None;
            return;
        }
        let (Some(to), "change") = (self.picked, id) else {
            return;
        };
        self.busy = true;
        self.problem = None;
        let name = self.name.clone();
        out.run(
            move |device| change_role(device, &name, to),
            |me, result, out| {
                me.busy = false;
                out.effect(Effect::Reload);
                match result {
                    Ok(Changed::Done(done)) => {
                        out.effect(done.notice(Tone::Good));
                        out.finish();
                    }
                    Ok(Changed::OfferKey) => {
                        out.effect(Effect::Start {
                            flow: FlowKind::MakeAdmin {
                                name: me.name.clone(),
                            },
                        });
                        out.finish();
                    }
                    Err(problem) => me.problem = Some(problem),
                }
            },
        );
    }
}

// ---- Remove ----

struct Remove {
    name: String,
    busy: bool,
    problem: Option<Problem>,
}

pub(super) fn remove(device: Arc<Device>, name: String) -> Arc<Flow> {
    Flow::begin(
        device,
        Remove {
            name,
            busy: false,
            problem: None,
        },
        |_, _| {},
    )
}

/// Takes `name` out of the fleet, and tells it and every computer that
/// answers.
fn remove_member(device: &Arc<Device>, name: &str) -> Result<Done, Problem> {
    let _key = device.key_use();
    device.catch_up();
    let removed = pace_cli::remove(&device.paths(), name)
        .map_err(|e| device.problem(format!("Couldn't remove {name}"), &e))?;
    // The machine itself learns at once through its host, when it has one
    // that answers; otherwise the next time it meets a member.
    let told = device.tell_removed(&removed.member);
    let missed = device.spread(None);
    let name = removed.member.shown();
    let mut detail = String::from("Its keys no longer work in your fleet.");
    if told {
        detail.push_str(&format!(" {name} heard of it directly."));
    }
    if !missed.is_empty() {
        detail.push_str(&format!(
            " Until every computer hears, some still let {name} in."
        ));
    }
    Ok(device.done(
        format!("{name} was removed from your fleet"),
        detail,
        missed,
    ))
}

impl Steps for Remove {
    fn screen(&self, device: &Arc<Device>) -> Screen {
        let member = device
            .fleet_dir()
            .load()
            .ok()
            .flatten()
            .and_then(|f| f.roster.member(&self.name).cloned());
        let name = member.as_ref().map_or(self.name.as_str(), |m| m.shown());
        let mut blocks = Vec::new();
        if let Some(m) = &member {
            if m.host.is_some() {
                blocks.push(Block::text(format!(
                    "Your devices won't be able to open {name}."
                )));
            }
            if m.viewer.is_some() {
                blocks.push(Block::text(format!(
                    "{name} won't be able to open your computers."
                )));
            }
        }
        blocks.push(Block::text(
            "Computers online now are told at once, the rest the next time one of your devices \
             connects. Its sessions end within seconds on each computer told.",
        ));
        blocks.push(Block::text(format!(
            "To bring {name} back, add it again with a new code. A removed key never works again."
        )));
        blocks.extend(self.problem.as_ref().map(Block::problem));
        Screen {
            title: format!("Remove {name}?"),
            blocks,
            buttons: vec![
                FlowButton::danger("remove", format!("Remove {name}"))
                    .busy(self.busy, format!("Removing {name}…")),
                FlowButton::close("Cancel").enabled(!self.busy),
            ],
            busy: self.busy,
            ..Default::default()
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        if id != "remove" || self.busy {
            return;
        }
        self.busy = true;
        self.problem = None;
        let name = self.name.clone();
        out.run(
            move |device| remove_member(device, &name),
            |me, result, out| {
                me.busy = false;
                out.effect(crate::flow::Effect::Reload);
                match result {
                    Ok(done) => {
                        out.effect(done.notice(Tone::Good));
                        out.finish();
                    }
                    Err(problem) => me.problem = Some(problem),
                }
            },
        );
    }
}

// ---- Rename ----

struct Rename {
    /// Its name in the fleet.
    was: String,
    /// What is typed.
    name: String,
    /// What it shows as now.
    shown: String,
    busy: bool,
    problem: Option<Problem>,
}

pub(super) fn rename(device: Arc<Device>, name: String) -> Arc<Flow> {
    // The field starts with the words the person reads.
    let shown = device.shown_name(name.clone());
    Flow::begin(
        device,
        Rename {
            was: name,
            name: shown.clone(),
            shown,
            busy: false,
            problem: None,
        },
        |_, _| {},
    )
}

impl Rename {
    /// The name it gets: what was typed, made a valid name.
    fn to(&self) -> String {
        crate::fleet::member_name(&self.name).unwrap_or_default()
    }

    fn valid(&self) -> bool {
        !self.to().is_empty() && self.name.trim() != self.shown
    }
}

impl Steps for Rename {
    fn screen(&self, _device: &Arc<Device>) -> Screen {
        let (hint, error) = words::name_note(&self.name, "");
        let mut blocks = vec![
            Block::text("All your devices show the new name. Nothing else changes."),
            Field::new("name", "Name")
                .value(&self.name)
                .placeholder("e.g. Family PC")
                .hint(hint)
                .error(error)
                .enabled(!self.busy)
                .focus()
                .block(),
        ];
        blocks.extend(self.problem.as_ref().map(Block::problem));
        Screen {
            title: format!("Rename {}", self.shown),
            blocks,
            buttons: vec![
                FlowButton::primary("save", "Rename")
                    .enabled(self.valid())
                    .busy(self.busy, "Renaming…"),
                FlowButton::close("Cancel").enabled(!self.busy),
            ],
            busy: self.busy,
            ..Default::default()
        }
    }

    fn set_text(&mut self, id: &str, text: String) {
        if id == "name" {
            self.name = text;
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        if id != "save" || self.busy || !self.valid() {
            return;
        }
        self.busy = true;
        self.problem = None;
        let (was, shown) = (self.was.clone(), self.shown.clone());
        let to = self.name.trim().to_owned();
        out.run(
            move |device| {
                let _key = device.key_use();
                device.catch_up();
                pace_cli::rename_member(&device.paths(), &was, &to)
                    .map_err(|e| device.problem(format!("Couldn't rename {shown}"), &e))?;
                let missed = device.spread(None);
                Ok::<_, Problem>(device.done(
                    format!("{shown} is called {to} now"),
                    "All your devices show the new name.",
                    missed,
                ))
            },
            |me, result, out| {
                me.busy = false;
                out.effect(crate::flow::Effect::Reload);
                match result {
                    Ok(done) => {
                        out.effect(done.notice(Tone::Good));
                        out.finish();
                    }
                    Err(problem) => me.problem = Some(problem),
                }
            },
        );
    }
}

// ---- No Longer an Admin ----

/// Whether the member `name` is this device.
fn is_me(device: &Device, name: &str) -> bool {
    device.fleet_name().eq_ignore_ascii_case(name)
}

/// Makes the member `name` stop being an admin device. For this device,
/// its copy of the key is deleted at once; another device deletes its copy
/// the next time it takes the fleet's list.
fn stop_admin(device: &Arc<Device>, name: &str) -> Result<Done, Problem> {
    let _key = device.key_use();
    device.catch_up();
    let me = is_me(device, name);
    let fleet = pace_cli::stop_admin(&device.paths(), name)
        .map_err(|e| device.problem(format!("Couldn't change {name}"), &e))?;
    let missed = device.spread(None);
    let shown = fleet
        .roster
        .member(name)
        .map_or(name.to_owned(), |m| m.shown().to_owned());
    Ok(if me {
        device.done(
            format!("{} is no longer an admin device", This::of(device).upper()),
            "Its copy of the fleet key is deleted. It can still open your computers.",
            missed,
        )
    } else {
        device.done(
            format!("{shown} is no longer an admin device"),
            format!(
                "It deletes its copy of the fleet key the next time it updates your fleet's list. \
                 If {shown} may be in the wrong hands, that isn't enough: use the recovery code \
                 and remove {shown} there."
            ),
            missed,
        )
    })
}

// ---- Make Admin ----

/// Make Admin: the fleet's key offered to one device of the fleet, open
/// while the flow is. The person said yes in Device Access, so it offers
/// at once.
struct MakeAdmin {
    name: String,
    stage: Offer,
    /// Devices turned away while it waited, newest last.
    refused: Vec<String>,
}

enum Offer {
    /// It wasn't taken, or couldn't be offered: why, and Offer Again.
    Failed(Problem),
    /// Signing the offer.
    Opening,
    Waiting {
        until: Instant,
        stop: Arc<tokio::sync::Notify>,
    },
    /// The device took the key: what to say.
    Taken(String),
}

pub(super) fn make_admin(device: Arc<Device>, name: String) -> Arc<Flow> {
    Flow::begin(
        device,
        MakeAdmin {
            name,
            stage: Offer::Opening,
            refused: Vec::new(),
        },
        |me, out| me.offer(out),
    )
}

impl MakeAdmin {
    fn offer(&mut self, out: &mut Out<Self>) {
        self.stage = Offer::Opening;
        self.refused.clear();
        let slug = self.name.clone();
        out.work(move |device, later| {
            let name = device.shown_name(slug.clone());
            let failed = |problem: Problem| {
                later.then(|me, out| {
                    me.stage = Offer::Failed(problem);
                    out.effect(crate::flow::Effect::Reload);
                })
            };
            let listen = match device.join_listen() {
                Ok(listen) => listen,
                Err(_) => {
                    return failed(words::tailscale_off(
                        "The fleet key is offered only on your tailnet.",
                    ));
                }
            };
            let key = device.key_use();
            let paths = device.paths();
            // Only a device that opens the others may hold the key.
            let host_only = paths
                .fleet
                .load()
                .ok()
                .flatten()
                .and_then(|f| f.roster.member(&slug).map(FleetRole::of))
                == Some(FleetRole::HostOnly);
            if host_only {
                device.catch_up();
                if let Err(e) = pace_cli::set_host_only(&paths, &slug, false) {
                    return failed(device.problem(format!("Couldn't change {name}"), &e));
                }
            }
            // `offer_root_key` takes a newer roster first itself.
            let open = runtime().block_on(pace_cli::offer_root_key(
                &paths,
                &slug,
                listen,
                pace_network::handover::LIFETIME,
                Some(device.resolver()),
            ));
            let open = match open {
                Ok(open) => open,
                Err(e) => {
                    return failed(
                        device.problem(format!("Couldn't offer {name} the fleet key"), &e),
                    );
                }
            };
            let stop = Arc::new(tokio::sync::Notify::new());
            let until = Instant::now() + open.time_left();
            {
                let stop = stop.clone();
                later.then(move |me, out| {
                    me.stage = Offer::Waiting { until, stop };
                    out.effect(crate::flow::Effect::Reload);
                });
            }
            let told = later.clone();
            let turned = device.clone();
            let handed =
                runtime().block_on(open.wait(async move { stop.notified().await }, move |why| {
                    let why = turned.sentence(why);
                    told.then(|me, _| me.refused.push(why));
                }));
            drop(key);
            let this = This::of(&device).lower();
            let result = match handed {
                Ok(Some(handed)) => Ok(match &handed.unfinished {
                    None => format!(
                        "{name} has the fleet key: it's an admin device and can add and remove \
                         devices, as {this} can."
                    ),
                    Some(why) => format!(
                        "{name} is an admin device in your fleet's list, but may not hold the \
                         key: {} Make Admin offers it again.",
                        device.sentence(why)
                    ),
                }),
                Ok(None) => Err(Problem::new(
                    format!("{name} didn't come for the key"),
                    format!(
                        "{name} can still only open your computers. Open Pace Remote on {name} \
                         while the key is offered, and it takes it."
                    ),
                )),
                Err(e) => Err(device.problem("The offer closed", &e)),
            };
            later.then(|me, out| {
                out.effect(crate::flow::Effect::Reload);
                match result {
                    Ok(said) => {
                        out.notice(
                            Tone::Live,
                            format!(
                                "{} is an admin device",
                                out.device.shown_name(me.name.clone())
                            ),
                            said.clone(),
                        );
                        me.stage = Offer::Taken(said);
                    }
                    Err(problem) => me.stage = Offer::Failed(problem),
                }
            });
        });
    }

    fn stop(&mut self) {
        if let Offer::Waiting { stop, .. } = &self.stage {
            stop.notify_one();
        }
    }
}

impl Steps for MakeAdmin {
    fn screen(&self, device: &Arc<Device>) -> Screen {
        let name = &device.shown_name(self.name.clone());
        let this = This::of(device).lower();
        let mut blocks = vec![Block::text(format!(
            "{name} gets the fleet key and becomes an admin device: it can add and remove \
             devices, as {this} can. If it's lost or stolen, remove it from another admin device."
        ))];
        let mut buttons = Vec::new();
        let mut busy = false;
        match &self.stage {
            Offer::Failed(problem) => {
                blocks.push(Block::problem(problem));
                buttons.push(FlowButton::primary("offer", "Offer Again"));
                buttons.push(FlowButton::close("Cancel"));
            }
            Offer::Opening => {
                busy = true;
                blocks.push(Block::working("Offering the key…"));
                buttons.push(FlowButton::close("Cancel").enabled(false));
            }
            Offer::Waiting { until, .. } => {
                let left = until.saturating_duration_since(Instant::now()).as_secs();
                blocks.push(Block::text(format!(
                    "On {name}, open Pace Remote. It takes the fleet key while this stays open."
                )));
                blocks.push(Block::Working {
                    text: format!("Waiting for {name} to take the fleet key, for"),
                    clock: Some(format!("{}:{:02}", left / 60, left % 60)),
                });
                if let Some(why) = self.refused.last() {
                    blocks.push(Block::warning(format!("Turned a device away: {why}")));
                }
                buttons.push(FlowButton::close("Stop Offering"));
            }
            Offer::Taken(said) => {
                blocks.push(Block::Status {
                    name: "Fleet Key".into(),
                    lamp: LampKind::Live,
                    word: "Taken".into(),
                    text: said.clone(),
                    working: false,
                });
                buttons.push(FlowButton::done("Done"));
            }
        }
        Screen {
            title: format!("Make {name} an Admin"),
            blocks,
            buttons,
            busy,
            ..Default::default()
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        match id {
            "offer" if matches!(self.stage, Offer::Failed(_)) => self.offer(out),
            crate::flow::CLOSE => self.stop(),
            _ => {}
        }
    }

    fn closed(&mut self, _device: &Arc<Device>) {
        self.stop();
    }
}
