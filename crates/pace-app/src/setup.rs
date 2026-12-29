//! First run (the flow every app draws: Tailscale, a name, then create a
//! fleet or join one), and the page of a machine its fleet removed.

use crate::{
    app::App,
    fleet::plain,
    ops::{self, Action},
    theme::{self, Type, size, space},
    widgets::{self, Button, Lamp},
};
use eframe::egui::Ui;

impl App {
    /// First run: the Setup flow, as a page.
    pub fn first_run(&mut self, ui: &mut Ui) {
        // Joining as a guest: the dialog is the only thing to read, over
        // neither setup nor the last visit's end.
        if matches!(&self.dialog, Some(crate::app::Dialog::Flow(walk)) if walk.joins) {
            centered(ui, 480.0, |ui| {
                widgets::lockup(ui, space::S8);
            });
            return;
        }
        // A guest's visit that ended here comes first: what happened, and
        // Join Again while the invite lasts.
        if let Some((ended, link)) = self.visit_ended.clone() {
            let p = theme::palette(ui.ctx());
            let mut again = false;
            let mut done = false;
            centered(ui, 480.0, |ui| {
                widgets::lockup(ui, space::S8);
                widgets::gap(ui, space::S8);
                widgets::page_title(ui, &ended.title, None);
                widgets::gap(ui, space::S2);
                widgets::text(ui, &ended.detail, Type::Body, p.muted);
                widgets::gap(ui, space::S6);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::S2;
                    if ended.join_again
                        && Button::primary("Join Again")
                            .min_width(size::BUTTON_MIN)
                            .show(ui)
                            .clicked()
                    {
                        again = true;
                    }
                    let other = if ended.join_again {
                        Button::secondary("Set Up This Computer")
                    } else {
                        Button::primary("Set Up This Computer")
                    };
                    if other.min_width(size::BUTTON_MIN).show(ui).clicked() {
                        done = true;
                    }
                });
            });
            if again {
                // Cancel comes back here: the visit's end is what this
                // device last did.
                self.start_flow(pace_client::FlowKind::JoinAsGuest { link });
            } else if done {
                self.visit_ended = None;
            }
            return;
        }
        if self.setup.is_none()
            && let Some(device) = self.device.clone()
        {
            let name = self.rejoin_as.take().unwrap_or_else(pace_cli::hostname);
            let walk = crate::flow::Walk::start(
                &device,
                pace_client::FlowKind::Setup { name },
                &self.env.ctx,
            );
            // Join Again, on a machine the fleet removed: it goes on at
            // once, with a new code.
            if std::mem::take(&mut self.rejoin_now) {
                walk.flow.press("join".into());
            }
            self.setup = Some(walk);
        }
        centered(ui, 480.0, |ui| {
            widgets::lockup(ui, space::S8);
            widgets::gap(ui, space::S8);
            match &mut self.setup {
                Some(walk) => walk.page(ui, false),
                None => {
                    widgets::sentence(
                        ui,
                        "Pace Remote couldn't open this device's key, so it can't set up here. \
                         Its log says why.",
                    );
                }
            }
        });
        // Over, by creating or joining: a new walk the next time this
        // device is in no fleet.
        if self.setup.as_mut().is_some_and(|w| w.finished()) {
            self.setup = None;
        }
    }

    /// A machine the fleet removed or replaced: what happened and when it
    /// learned it, that its keys open and share nothing there now, and the
    /// ways on: join again (first run's own choices, which an admin device must approve), or leave the fleet behind.
    pub fn removed(&mut self, ui: &mut Ui, removal: &pace_network::fleet::Removal) {
        let p = theme::palette(ui.ctx());
        let snap = self.snap.clone().unwrap_or_default();
        let computer = snap.host_key.is_some();
        let noun = if computer { "computer" } else { "device" };
        let leaving = self.busy.contains(&Action::LeaveFleet);
        let fleet = crate::app::short_id(&removal.fleet);
        let when = removal
            .learned
            .and_then(|t| chrono::DateTime::from_timestamp(t as i64, 0))
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format(" on %b %-d, %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        let taken = removal.taken_over.as_ref();
        let who = removal
            .name
            .clone()
            .unwrap_or_else(|| format!("This {noun}"));
        let (title, what) = match (&removal.name, removal.replaced) {
            _ if taken.is_some() => (
                "Removed From Your Fleet",
                format!(
                    "{who} was left out of fleet {fleet} when it was taken over with its \
                     recovery code. This {noun} learned of it{when}."
                ),
            ),
            (Some(name), true) => (
                "Replaced in Your Fleet",
                format!(
                    "Another computer took {name}'s place in fleet {fleet}. This {noun} learned \
                     of it{when}."
                ),
            ),
            (Some(name), false) => (
                "Removed From Your Fleet",
                format!(
                    "{name} was removed from fleet {fleet} by an admin device. This \
                     {noun} learned of it{when}."
                ),
            ),
            (None, _) => (
                "Removed From Your Fleet",
                format!(
                    "This {noun} was removed from fleet {fleet} by an admin device, \
                     and learned of it{when}."
                ),
            ),
        };
        centered(ui, 480.0, |ui| {
            widgets::lockup(ui, space::S8);
            widgets::gap(ui, space::S8);
            widgets::page_title(ui, title, Some(&what));
            widgets::gap(ui, space::S6);
            widgets::card(ui.ctx()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = space::S2;
                widgets::status(ui, Lamp::Failed, "Not in Your Fleet");
                widgets::sentence(
                    ui,
                    if computer {
                        "Its keys no longer work in that fleet, and it isn't sharing its screen."
                    } else {
                        "Its key no longer works in that fleet."
                    },
                );
                widgets::text(
                    ui,
                    if taken.is_some() {
                        "Removed using your recovery code. This device can no longer connect to \
                         that fleet."
                    } else {
                        "Removed by an admin device. This device can no longer connect to that \
                         fleet."
                    },
                    Type::Small,
                    p.muted,
                );
                if snap.admin && taken.is_none() {
                    widgets::text(
                        ui,
                        "This device still holds the fleet key, so removing it can't take that \
                         back. If it may be in the wrong hands, start a new fleet.",
                        Type::Small,
                        p.warning_text,
                    );
                }
            });
            widgets::gap(ui, space::S6);
            // A removal the owner did not make: the fleet's root key is in
            // other hands, and the recovery code outranks it.
            widgets::section_title(ui, "If It Wasn't You");
            widgets::sentence(
                ui,
                match taken {
                    Some(t) if t.new_code => {
                        "Only the recovery code takes over a fleet, so whoever did has it, and \
                         made a new one. The code you have no longer works. Start a new fleet."
                    }
                    Some(_) => {
                        "Only the recovery code takes over a fleet, so whoever did has it. Yours \
                         still works: this device takes the fleet back as its admin device, with \
                         a new key."
                    }
                    None => {
                        "Only a device with the fleet key can remove one. If none of yours did, \
                         someone else has that key. With the recovery code, this device takes the \
                         fleet back with a new key, and the old one stops working."
                    }
                },
            );
            widgets::gap(ui, space::S4);
            if !taken.is_some_and(|t| t.new_code)
                && Button::secondary("Use Recovery Code…")
                    .enabled(!leaving)
                    .show(ui)
                    .clicked()
            {
                self.start_flow(pace_client::FlowKind::UseRecoveryCode);
            }
            widgets::gap(ui, space::S6);
            widgets::section_title(ui, "Join Again");
            widgets::sentence(
                ui,
                "Coming back takes new keys, since a fleet never admits a removed key again. An \
                 admin device then types the code this one shows, as for any new computer.",
            );
            widgets::gap(ui, space::S4);
            // Each way on first sets the old fleet aside, then goes on as
            // at first run.
            let mut choice = None;
            if (widgets::ChoiceRow {
                label: "Join Again",
                text: "Sets the old fleet aside, then shows a new code for an admin device to type.",
                look: widgets::ChoiceLook::Primary,
                icon: None,
                enabled: !leaving,
                why_disabled: "",
                busy: (leaving && self.rejoin_now).then_some("Leaving…"),
            })
            .show(ui)
            .clicked()
            {
                choice = Some(true);
            }
            // Leaving is no way back: apart, under a divider.
            widgets::gap(ui, space::S4);
            widgets::divider(ui);
            widgets::gap(ui, space::S4);
            if (widgets::ChoiceRow {
                label: "Leave the Fleet",
                text: "Stops sharing and sets the fleet's files aside, without deleting them, so \
                       you can start or join another.",
                look: widgets::ChoiceLook::Secondary,
                icon: None,
                enabled: !leaving,
                why_disabled: "",
                busy: (leaving && !self.rejoin_now).then_some("Leaving…"),
            })
            .show(ui)
            .clicked()
            {
                choice = Some(false);
            }
            if let Some(join) = choice {
                self.rejoin_now = join;
                // The name it had, unless another machine has it now.
                self.rejoin_as = removal.name.clone().filter(|_| !removal.replaced);
                self.start(Action::LeaveFleet, ops::leave_fleet);
            }
            if let Some(Err(problem)) = self.outcomes.get(&Action::LeaveFleet) {
                widgets::banner(
                    ui,
                    widgets::Tone::Failed,
                    &problem.title,
                    &ops::sentence(&plain(&problem.detail)),
                    None,
                    false,
                );
            }
            widgets::gap(ui, space::S6);
            self.tailnet_status(ui);
        });
    }

    fn tailnet_status(&self, ui: &mut Ui) {
        let (lamp, word) = match &self.tailnet {
            None => (Lamp::Idle, "Checking Tailscale".to_owned()),
            Some(Ok(devices)) => (
                Lamp::Live,
                match devices.iter().find(|d| d.me) {
                    Some(me) => format!("Tailscale On, as {}", me.short),
                    None => "Tailscale On".to_owned(),
                },
            ),
            Some(Err(why)) => (
                Lamp::Attention,
                ops::sentence(why).trim_end_matches('.').to_owned(),
            ),
        };
        widgets::status(ui, lamp, &word);
    }
}

/// A column of `width`, centered in the space.
pub fn centered(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    let avail = ui.available_width();
    let w = width.min(avail - space::S8 * 2.0);
    ui.horizontal(|ui| {
        ui.add_space(((avail - w) / 2.0).max(0.0));
        ui.vertical(|ui| {
            ui.set_width(w);
            ui.spacing_mut().item_spacing.y = space::S2;
            add(ui);
        });
    });
}
