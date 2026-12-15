//! Permissions: each permission Pace Remote needs on this device right
//! now, as measured, and what fixes it (`crate::permissions`). Opened from
//! Settings, from a notice when one is missing, and at the end of first
//! run where one is needed.

use super::words::This;
use crate::{
    Device,
    flow::{Block, Effect, Flow, FlowButton, FlowKind, Out, Screen, Steps},
    native::HostChange,
    permissions::{self, Found, Holder, Press},
};
use std::{sync::Arc, time::Duration};

struct Permissions {
    first_run: bool,
    /// Asking the desktop for its consent (Linux).
    consenting: bool,
}

pub(super) fn start(device: Arc<Device>, first_run: bool) -> Arc<Flow> {
    Flow::begin(
        device,
        Permissions {
            first_run,
            consenting: false,
        },
        |_, out| {
            // Measured again while the page shows: a switch turned on in
            // the system's settings turns its row green by itself.
            out.work(|device, later| {
                let mut seen = device.permissions_seen();
                let mut tick = 0u32;
                while later.alive() {
                    if tick.is_multiple_of(6)
                        && let Some(desk) = device.desk.as_ref()
                    {
                        desk.host().recheck_permissions();
                    }
                    tick += 1;
                    std::thread::sleep(Duration::from_millis(500));
                    let now = device.permissions_seen();
                    if now != seen || tick.is_multiple_of(2) {
                        seen = now;
                        later.then(|_, _| {});
                    }
                }
            });
        },
    )
}

/// Whether first run shows the page on this device: where something needs
/// the person, by the measure the Fleet page's notice reads
/// ([`permissions::wanting`]), and on a phone the prompts it needs answered
/// before anything is used (Local Network, notifications). A computer that
/// shares asks its host now, which blocks: a Mac's host that has just
/// started is given a few seconds to say, and opens the page if it hasn't.
pub(super) fn wanted_after_setup(device: &Device) -> bool {
    if let Some(desk) = &device.desk {
        if !super::share::shared_here(device) {
            return false;
        }
        let host = desk.host();
        for _ in 0..if cfg!(target_os = "macos") { 4 } else { 1 } {
            let measured = host.measure_permissions().unwrap_or_default();
            if !measured.is_empty() {
                return permissions::wanting(&measured)
                    || measured.iter().any(|m| m.found == Found::Unknown);
            }
            if cfg!(target_os = "macos") {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        return cfg!(target_os = "macos");
    }
    // Only what is needed now: what reaches computers. A phone's camera,
    // microphone and notifications are asked for where they are used.
    device.measured_permissions().iter().any(wanted_now)
}

/// Whether first run asks for `m`: one Pace Remote needs that is off, or
/// one it needs that the system hasn't asked yet (an iPhone's Local
/// Network, which reaches the computers).
fn wanted_now(m: &crate::permissions::Measured) -> bool {
    permissions::needed(m)
        || (m.found == Found::NotAsked
            && !permissions::optional(m.grant)
            && m.holder == Holder::App)
}

/// At the end of first run: the Permissions page next, where
/// [`wanted_after_setup`] said so.
pub(super) fn after_setup<S: Steps>(wanted: bool, out: &mut Out<S>) {
    if wanted {
        out.effect(Effect::Start {
            flow: FlowKind::SystemPermissions { first_run: true },
        });
    }
}

impl Steps for Permissions {
    fn screen(&self, device: &Arc<Device>) -> Screen {
        let this = This::of(device);
        let called = if device.desk.is_some() {
            "this computer".to_owned()
        } else {
            this.lower()
        };
        // At first run, only what is needed now: the rest is asked for
        // where it is used, and Settings lists everything.
        let measured: Vec<_> = device
            .measured_permissions()
            .into_iter()
            .filter(|m| !self.first_run || wanted_now(m) || m.found == Found::Allowed)
            .collect();
        let mut blocks = Vec::new();
        let desk_waiting = device
            .desk
            .as_ref()
            .is_some_and(|d| d.host().facts().permissions.is_none());
        if measured.is_empty() && desk_waiting {
            blocks.push(Block::working("Checking with each program…"));
        } else if measured.is_empty() {
            blocks.push(Block::text(format!(
                "Pace Remote needs nothing from the system on {called} right now."
            )));
        } else {
            let mut main_used = false;
            let mut first = true;
            for m in &measured {
                if !first {
                    blocks.push(Block::Divider);
                }
                first = false;
                blocks.push(permissions::block(m, &called, &mut main_used));
            }
        }
        if let Some(reset) = permissions::reset_block(&measured) {
            blocks.push(reset);
        }
        if device.desk.is_some() && measured.is_empty() && !desk_waiting {
            blocks.push(Block::small(
                "Sharing's own permissions are checked while sharing is on.",
            ));
        }
        blocks.push(Block::small(if cfg!(target_os = "macos") {
            "Each answer is the program's own, asked just now. System Settings can show a switch \
             on for a copy an update replaced; this page can't be fooled that way."
        } else {
            "Each answer is the system's, asked just now."
        }));
        // First run is for allowing them, not yet for asking why not.
        if !self.first_run && crate::for_ai::permissions(&measured).is_some() {
            blocks.push(Block::button(
                FlowButton::quiet(crate::for_ai::PRESS, pace_cli::for_ai::LABEL),
                "",
            ));
        }
        let main = if self.first_run {
            FlowButton::done("Continue")
        } else {
            FlowButton::done("Done")
        };
        Screen {
            title: "Permissions".into(),
            subtitle: format!("What the system allows Pace Remote on {called}."),
            blocks,
            buttons: vec![main],
            back: Some(crate::flow::CLOSE.to_owned()),
            ..Default::default()
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        let measured = out.device.measured_permissions();
        if id == crate::for_ai::PRESS {
            if let Some(report) = crate::for_ai::permissions(&measured) {
                crate::for_ai::copy(&report, out);
            }
            return;
        }
        if id == permissions::RESET {
            if self.consenting {
                return;
            }
            self.consenting = true;
            out.run(
                |device| {
                    device
                        .desk
                        .as_ref()
                        .map(|d| d.host().change(HostChange::ResetPermissions))
                },
                |me, result, out| {
                    me.consenting = false;
                    match result {
                        Some(Err(why)) => {
                            let problem = super::share::failed(HostChange::ResetPermissions, &why);
                            out.effect(problem.notice());
                        }
                        Some(Ok(changed)) => {
                            let (title, detail) = super::share::changed_words(&changed);
                            out.notice(crate::flow::Tone::Good, title, detail);
                        }
                        None => {}
                    }
                    if let Some(desk) = out.device.desk.as_ref() {
                        desk.host().recheck_permissions();
                    }
                },
            );
            return;
        }
        let Some(press) = permissions::press(&measured, id) else {
            return;
        };
        match press {
            Press::Open { grant, url } => out.effect(Effect::OpenSettings { grant, url }),
            Press::Ask(grant) => out.effect(Effect::AskPermission { grant }),
            Press::Reveal(path) => out.effect(Effect::Reveal { path }),
            Press::Link(url) => out.effect(Effect::OpenLink { url }),
            Press::ThisComputer => out.effect(Effect::Start {
                flow: FlowKind::ThisComputer,
            }),
            Press::Consent => {
                if self.consenting {
                    return;
                }
                self.consenting = true;
                out.run(
                    |device| {
                        device
                            .desk
                            .as_ref()
                            .map(|d| d.host().change(HostChange::AskConsent))
                    },
                    |me, result, out| {
                        me.consenting = false;
                        if let Some(Err(why)) = result {
                            let problem = super::share::failed(HostChange::AskConsent, &why);
                            out.effect(problem.notice());
                        }
                        if let Some(desk) = out.device.desk.as_ref() {
                            desk.host().recheck_permissions();
                        }
                    },
                );
            }
        }
    }
}
