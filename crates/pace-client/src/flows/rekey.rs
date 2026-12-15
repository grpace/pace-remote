//! Approve New Key: what `pace rekey` does, from the Fleet page. A
//! computer's system service made a key of its own and goes on answering
//! with the old one until an admin device signs the new one in, which
//! removes the old one from the fleet for good (`pace_network::rekey`).

use super::{FleetNotice, FlowEntry, words};
use crate::{
    Device,
    flow::{Block, Effect, Flow, FlowButton, FlowKind, Out, Problem, Screen, Steps, Tone},
    manage::Done,
    runtime,
};
use pace_network::Fingerprint;
use std::sync::Arc;

/// The Fleet page's notice for each computer with a new key waiting. It
/// stays until the key is signed in: a copy of the old key works till then.
pub(super) fn notices(device: &Device) -> Vec<FleetNotice> {
    let Ok(Some(fleet)) = device.fleet_dir().load() else {
        return Vec::new();
    };
    let own = pace_cli::own_service_new_key(&device.paths());
    fleet
        .roster
        .members
        .iter()
        .filter(|m| {
            m.host
                .as_ref()
                .is_some_and(|h| pace_network::rekey::waiting(h).is_some())
        })
        .map(|m| {
            // This computer's own service, which this person turned on:
            // expected, and one press from done.
            let own = own.as_ref().is_some_and(|(name, _)| *name == m.name);
            let (title, text) = if own {
                (
                    "Approve this computer's new key".to_owned(),
                    "Its system service made a new key when you turned it on. Approve it to \
                     finish."
                        .to_owned(),
                )
            } else {
                (
                    format!("{} has a new key", m.name),
                    format!(
                        "Pace Remote's system service on {name} made a new key. Until an admin \
                         device approves it, a copy of {name}'s old key still works.",
                        name = m.name
                    ),
                )
            };
            FleetNotice {
                tone: Tone::Warning,
                title,
                text,
                action: Some(FlowEntry::new(
                    FlowKind::SignInNewKey {
                        computer: m.name.clone(),
                    },
                    "Approve New Key…",
                )),
                dismiss_as: None,
            }
        })
        .collect()
}

/// A key as the person compares it: its first eight bytes, in fours, as
/// the start of what `pace status` and the host's log print in full.
fn shown(key: &Fingerprint) -> String {
    let text = key.to_string();
    let hex = text.strip_prefix("sha256:").unwrap_or(&text);
    words::in_fours(&hex[..16])
}

struct SignIn {
    computer: String,
    /// The key this device was shown, and the one the person approves.
    keys: Option<(Fingerprint, Fingerprint)>,
    busy: bool,
    problem: Option<Problem>,
}

pub(super) fn start(device: Arc<Device>, computer: String) -> Arc<Flow> {
    let keys = device
        .fleet_dir()
        .load()
        .ok()
        .flatten()
        .and_then(|f| f.roster.member(&computer)?.host)
        .and_then(|old| Some((old, pace_network::rekey::waiting(&old)?)));
    Flow::begin(
        device,
        SignIn {
            computer,
            keys,
            busy: false,
            problem: None,
        },
        |_, _| {},
    )
}

/// Signs in the key the person was shown, and tells the fleet.
fn sign_in(device: &Arc<Device>, computer: &str, new: Fingerprint) -> Result<Done, Problem> {
    let failed = || format!("Couldn't approve {computer}'s new key");
    let _key = device.key_use();
    device.catch_up();
    let done = runtime()
        .block_on(pace_cli::rekey_to(
            &device.paths(),
            computer,
            new,
            device.resolver(),
        ))
        .map_err(|e| device.problem(failed(), &e))?;
    let Some(changed) = done.into_iter().next() else {
        return Err(Problem::new(
            failed(),
            format!("{computer} has no new key waiting."),
        ));
    };
    Ok(device.done(
        format!("{}'s new key is approved", changed.name),
        "Its old key stops working. It restarts with the new one in a few seconds.",
        changed.not_told,
    ))
}

impl Steps for SignIn {
    fn screen(&self, device: &Arc<Device>) -> Screen {
        let name = &device.shown_name(self.computer.clone());
        let Some((old, new)) = &self.keys else {
            return Screen {
                title: "No New Key".into(),
                subtitle: name.clone(),
                blocks: vec![Block::text(format!(
                    "{name} has no new key waiting to be approved."
                ))],
                buttons: vec![FlowButton::done("Close")],
                ..Default::default()
            };
        };
        let mut blocks = vec![
            Block::text(format!(
                "Pace Remote's system service on {name} made this key when it took over sharing \
                 {name}. Approving it removes the old key from your fleet, so any copy of \
                 it stops working. {name} restarts with the new key in a few seconds."
            )),
            Block::Change {
                label: "Key".into(),
                was: shown(old),
                now: shown(new),
            },
        ];
        // The record of this computer's own service names this very key:
        // the question below has its answer.
        let own = pace_cli::own_service_new_key(&device.paths())
            .is_some_and(|(owner, key)| owner == *name && key == *new);
        if !own {
            blocks.push(Block::warning(format!(
                "Do this only if you installed or updated the service on {name}. If you didn't, \
                 someone may hold its old key: remove {name} from your fleet instead."
            )));
        }
        blocks.extend(self.problem.as_ref().map(Block::problem));
        Screen {
            title: format!("Approve {name}'s New Key?"),
            blocks,
            buttons: vec![
                FlowButton::primary("sign", "Approve New Key").busy(self.busy, "Approving…"),
                FlowButton::close("Cancel").enabled(!self.busy),
            ],
            busy: self.busy,
            ..Default::default()
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        let Some((old, new)) = self.keys else { return };
        if id != "sign" || self.busy {
            return;
        }
        self.busy = true;
        self.problem = None;
        let computer = self.computer.clone();
        out.run(
            move |device| {
                sign_in(device, &computer, new).map_err(|problem| {
                    // What it offers now, for the person to look at before
                    // pressing again.
                    (problem, pace_network::rekey::waiting(&old))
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
                    Err((problem, now)) => {
                        me.problem = Some(problem);
                        if let (Some((_, new)), Some(now)) = (&mut me.keys, now) {
                            *new = now;
                        }
                    }
                }
            },
        );
    }
}
