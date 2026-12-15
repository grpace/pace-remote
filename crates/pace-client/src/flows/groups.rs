//! The fleet's groups (Home, Lab): naming one, renaming, deleting, a
//! computer put in or taken out, and Connect All.
//!
//! Groups live in the fleet's signed roster, so every device of the fleet
//! shows the same ones, and only an admin device changes them: each change
//! is signed like any other, then passed to every computer.

use super::words;
use crate::{
    Device,
    flow::{Block, Effect, Field, Flow, FlowButton, Out, Problem, Screen, Steps, Tone},
    manage::Done,
};
use std::sync::Arc;

/// A change to the groups, made and passed on.
fn change(
    device: &Arc<Device>,
    failed: String,
    sign: impl FnOnce(&pace_cli::Paths) -> anyhow::Result<Option<(String, String)>>,
) -> Result<Done, Problem> {
    let _key = device.key_use();
    device.catch_up();
    match sign(&device.paths()).map_err(|e| device.problem(failed, &e))? {
        None => Ok(device.done(
            "Nothing to change",
            "Your fleet says so already.",
            Vec::new(),
        )),
        Some((title, detail)) => Ok(device.done(title, detail, device.spread(None))),
    }
}

/// Reports a change's end: the notice, and the fleet read again.
fn report<S: Steps>(result: &Result<Done, Problem>, out: &mut Out<S>) {
    out.effect(Effect::Reload);
    match result {
        Ok(done) => out.effect(done.notice(Tone::Good)),
        Err(problem) => out.effect(problem.notice()),
    }
}

// ---- New Group, Rename ----

pub(super) enum Naming {
    /// A new group, with this computer its first.
    New {
        computer: String,
    },
    Rename {
        group: String,
    },
}

struct Name {
    naming: Naming,
    name: String,
    busy: bool,
    problem: Option<Problem>,
}

pub(super) fn name(device: Arc<Device>, naming: Naming) -> Arc<Flow> {
    let name = match &naming {
        Naming::New { .. } => String::new(),
        Naming::Rename { group } => group.clone(),
    };
    Flow::begin(
        device,
        Name {
            naming,
            name,
            busy: false,
            problem: None,
        },
        |_, _| {},
    )
}

impl Name {
    fn valid(&self) -> bool {
        pace_network::fleet::valid_group_name(self.name.trim())
    }
}

impl Steps for Name {
    fn screen(&self, _device: &Arc<Device>) -> Screen {
        let (title, sentence, button, saying) = match &self.naming {
            Naming::New { computer } => (
                "New Group".to_owned(),
                format!(
                    "A name for computers you open together, like Home or Lab. {computer} is the \
                     first; add others from their menus."
                ),
                "Make Group",
                "Making the group…",
            ),
            Naming::Rename { group } => (
                format!("Rename {group}"),
                "All your devices show the new name.".to_owned(),
                "Rename",
                "Renaming…",
            ),
        };
        let bad = !self.name.trim().is_empty() && !self.valid();
        let mut blocks = vec![
            Block::text(sentence),
            Field::new("name", "Name")
                .value(&self.name)
                .placeholder("Lab")
                .error(bad.then(|| words::GROUP_RULE.to_owned()))
                .enabled(!self.busy)
                .focus()
                .block(),
        ];
        blocks.extend(self.problem.as_ref().map(Block::problem));
        Screen {
            title,
            blocks,
            buttons: vec![
                FlowButton::primary("save", button)
                    .enabled(self.valid())
                    .busy(self.busy, saying),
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
        let to = self.name.trim().to_owned();
        let (new, of) = match &self.naming {
            Naming::New { computer } => (true, computer.clone()),
            Naming::Rename { group } => (false, group.clone()),
        };
        let work = move |device: &Arc<Device>| {
            if new {
                return set_in_group(device, &to, &of, true);
            }
            change(device, format!("Couldn't rename {of}"), |paths| {
                pace_cli::rename_group(paths, &of, &to)?;
                Ok(Some((
                    format!("{of} is called {to} now"),
                    "All your devices show the new name.".to_owned(),
                )))
            })
        };
        let renamed = match &self.naming {
            Naming::Rename { group } => Some((group.clone(), self.name.trim().to_owned())),
            Naming::New { .. } => None,
        };
        out.run(work, move |me, result, out| {
            me.busy = false;
            out.effect(Effect::Reload);
            match result {
                Ok(done) => {
                    if let Some((from, to)) = renamed {
                        out.effect(Effect::GroupRenamed { from, to });
                    }
                    out.effect(done.notice(Tone::Good));
                    out.finish();
                }
                Err(problem) => me.problem = Some(problem),
            }
        });
    }
}

// ---- Delete ----

struct Delete {
    group: String,
    busy: bool,
    problem: Option<Problem>,
}

pub(super) fn delete(device: Arc<Device>, group: String) -> Arc<Flow> {
    Flow::begin(
        device,
        Delete {
            group,
            busy: false,
            problem: None,
        },
        |_, _| {},
    )
}

impl Steps for Delete {
    fn screen(&self, _device: &Arc<Device>) -> Screen {
        let group = &self.group;
        let mut blocks = vec![Block::text("Its computers stay in your fleet.")];
        blocks.extend(self.problem.as_ref().map(Block::problem));
        Screen {
            title: format!("Delete {group}?"),
            blocks,
            buttons: vec![
                FlowButton::danger("delete", format!("Delete {group}"))
                    .busy(self.busy, "Deleting…"),
                FlowButton::close("Cancel").enabled(!self.busy),
            ],
            busy: self.busy,
            ..Default::default()
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        if id != "delete" || self.busy {
            return;
        }
        self.busy = true;
        self.problem = None;
        let group = self.group.clone();
        out.run(
            move |device| {
                change(device, format!("Couldn't delete {group}"), |paths| {
                    pace_cli::delete_group(paths, &group)?;
                    Ok(Some((
                        format!("{group} was deleted"),
                        "Its computers stay in your fleet.".to_owned(),
                    )))
                })
            },
            |me, result, out| {
                me.busy = false;
                out.effect(Effect::Reload);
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

// ---- A computer in or out of a group; Connect All ----

/// A flow with nothing to draw: its effects say everything.
struct Quiet;

impl Steps for Quiet {
    fn screen(&self, _device: &Arc<Device>) -> Screen {
        Screen::default()
    }
    fn press(&mut self, _id: &str, _out: &mut Out<Self>) {}
}

/// Puts the computer `computer` in the group `group` (made when there is
/// none by that name), or takes it out; a group left with no computers is
/// gone.
fn set_in_group(
    device: &Arc<Device>,
    group: &str,
    computer: &str,
    inside: bool,
) -> Result<Done, Problem> {
    let group = group.trim();
    change(device, format!("Couldn't change {group}"), |paths| {
        let Some(fleet) = pace_cli::set_in_group(paths, group, &[computer], inside)? else {
            return Ok(None);
        };
        let shown = fleet
            .roster
            .group(group)
            .map_or(group.to_owned(), |g| g.name.clone());
        Ok(Some(if inside {
            (
                format!("{computer} is in {shown}"),
                "All your devices show it.".to_owned(),
            )
        } else if fleet.roster.group(group).is_none() {
            (
                format!("{computer} is out of {shown}"),
                format!("{shown} had no other computers, so it is gone."),
            )
        } else {
            (
                format!("{computer} is out of {shown}"),
                "All your devices show it.".to_owned(),
            )
        }))
    })
}

pub(super) fn set(device: Arc<Device>, group: String, computer: String, inside: bool) -> Arc<Flow> {
    Flow::begin(device, Quiet, |_, out| {
        out.run(
            move |device| set_in_group(device, &group, &computer, inside),
            |_, result, out| {
                report(&result, out);
                out.finish();
            },
        );
    })
}

/// Connect All: opens every computer of the group that answers, and says
/// which could not be.
pub(super) fn connect_all(
    device: Arc<Device>,
    group: String,
    ready: Vec<String>,
    not_ready: Vec<String>,
) -> Arc<Flow> {
    Flow::begin(device, Quiet, |_, out| {
        let and = pace_cli::wake::and_list;
        match (ready.is_empty(), not_ready.is_empty()) {
            (false, true) => out.notice(
                Tone::Live,
                format!("Opening {group}"),
                format!("{}.", and(&ready)),
            ),
            (false, false) => out.notice(
                Tone::Warning,
                format!("Opening {group}"),
                format!(
                    "{}. Not ready to open: {}.",
                    and(&ready),
                    not_ready.join(", ")
                ),
            ),
            (true, false) => out.notice(
                Tone::Danger,
                format!("No computer in {group} is ready"),
                format!(
                    "{}. Turn them on, or wake them from their menus.",
                    not_ready.join(", ")
                ),
            ),
            (true, true) => out.notice(
                Tone::Danger,
                format!("{group} has no computers"),
                "Add one from a computer's menu, under Groups.",
            ),
        }
        if !ready.is_empty() {
            out.effect(Effect::OpenAll {
                group,
                computers: ready,
            });
        }
        out.finish();
    })
}
