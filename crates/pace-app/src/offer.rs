//! The sessions this app started, listed with Focus and Disconnect, and
//! how the last one ended.

use crate::{
    app::App,
    fleet, ops,
    theme::{self, Type, size, space},
    widgets::{self, Button, Lamp},
};
use eframe::egui::{self, Ui, vec2};

impl App {
    /// Ends the session this app started for `member`, in a tab or in a
    /// window of its own.
    pub fn disconnect(&mut self, member: &str) {
        if let Some(index) = self.work.screen_of(member) {
            return self.close_tab(index, false);
        }
        if let Some(session) = self.sessions.get(member) {
            // Closing a session another device disconnected leaves who
            // did, with Open Again.
            if let ops::SessionState::TakenOver(by) = &session.state {
                self.taken_over = Some((member.to_owned(), by.clone()));
            }
            session.stop.notify_one();
        }
    }

    /// The screens in windows of their own (Pop Out), one row each with
    /// what the session itself last said (its lamp, and the Meter while it
    /// shows a picture), Bring Back, Focus and Disconnect; and how the
    /// last of them ended when it was not the person's choice. Screens in
    /// tabs are in the strip above the page.
    pub fn sessions_list(&mut self, ui: &mut Ui) {
        use crate::ops::SessionState as S;
        let p = theme::palette(ui.ctx());
        let mut open: Vec<(String, crate::app::Session)> = self
            .sessions
            .iter()
            .map(|(name, s)| (name.clone(), s.clone()))
            .collect();
        open.sort_by_key(|s| s.1.started);
        let mut disconnect = None;
        let mut focus = None;
        let mut back = None;
        if !open.is_empty() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S2;
                widgets::section_title(ui, "In Their Own Windows");
                widgets::text(ui, open.len().to_string(), Type::Code, p.faint);
            });
            widgets::gap(ui, space::S1);
            widgets::card(ui.ctx())
                .inner_margin(egui::Margin::symmetric(space::S4 as i8, space::S1 as i8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (i, (name, session)) in open.iter().enumerate() {
                        if i > 0 {
                            widgets::divider(ui);
                        }
                        let ended = session.state.over();
                        let row_h = theme::density(ui.ctx()).row.max(size::ICON_BUTTON) + space::S2;
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width(), row_h),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = space::S3;
                                let lamp = match &session.state {
                                    S::Live => Lamp::Live,
                                    S::NoPicture => Lamp::Attention,
                                    S::Ended(_) => Lamp::Failed,
                                    // Not a failure: someone chose it.
                                    S::TakenOver(_) => Lamp::Idle,
                                    _ => Lamp::Working,
                                };
                                widgets::status(ui, lamp, name);
                                // The buttons first, from the right, so the
                                // words take the room that is left.
                                let words = match &session.state {
                                    S::Connecting => "Connecting…".to_owned(),
                                    S::AskingOwner(words) => ops::sentence(words),
                                    S::Waiting => format!("Waiting for {name}…"),
                                    S::Reconnecting(why) => {
                                        format!("Reconnecting. {}", ops::sentence(why))
                                    }
                                    S::NoPicture => format!("No picture from {name}"),
                                    S::Ended(why) => format!("Ended. {}", ops::sentence(why)),
                                    S::TakenOver(by) => format!(
                                        "Disconnected by {}",
                                        if by.is_empty() { "another device" } else { by }
                                    ),
                                    S::Live => format!(
                                        "Open for {}",
                                        since(session.live_since.unwrap_or(session.started))
                                    ),
                                };
                                if let (S::Live, Some((lit, delay))) =
                                    (&session.state, session.meter)
                                {
                                    ui.spacing_mut().item_spacing.x = space::S2;
                                    widgets::meter(ui, lit);
                                    widgets::text(ui, meter_word(lit), Type::Status, p.text);
                                    widgets::delay(ui, &fleet::ms(delay), p.text);
                                    ui.spacing_mut().item_spacing.x = space::S3;
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = space::S2;
                                        // An ended session is not connected:
                                        // its button closes the window that
                                        // says why.
                                        let leave = if ended { "Close" } else { "Disconnect" };
                                        if Button::secondary(leave).show(ui).clicked() {
                                            disconnect = Some(name.clone());
                                        }
                                        if Button::secondary("Show Screen")
                                            .icon(widgets::Icon::Focus)
                                            .show(ui)
                                            .clicked()
                                        {
                                            focus = Some(name.clone());
                                        }
                                        if !ended
                                            && Button::secondary("Bring Back").show(ui).clicked()
                                        {
                                            back = Some(name.clone());
                                        }
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                let g = widgets::elided(
                                                    ui,
                                                    &words,
                                                    Type::Small,
                                                    p.muted,
                                                    ui.available_width(),
                                                );
                                                let (r, _) = ui.allocate_exact_size(
                                                    g.size(),
                                                    egui::Sense::hover(),
                                                );
                                                ui.painter().galley(r.min, g, p.muted);
                                            },
                                        );
                                    },
                                );
                            },
                        );
                    }
                });
            widgets::gap(ui, space::S6);
        }
        if let Some(name) = disconnect {
            self.disconnect(&name);
        }
        if let Some(name) = focus {
            self.focus_session(&name);
        }
        if let Some(name) = back {
            self.bring_back(&name);
        }
        // A computer this app tried to open has as many devices on it as
        // can be: who, and Disconnect Others, which ends their sessions
        // (the person's choice, here).
        if let Some((name, holder)) = self.in_use.clone() {
            let who = if holder.is_empty() {
                "other devices".to_owned()
            } else {
                holder
            };
            let press = widgets::banner(
                ui,
                widgets::Tone::Attention,
                &format!("{name} is open on {who}"),
                "That's the most devices it can have open at once. Disconnect Others ends their \
                 sessions, and each is told this device did it.",
                Some("Disconnect Others"),
                true,
            );
            if press.dismissed {
                self.in_use = None;
            }
            if press.button
                && let Some(member) = self.member(&name)
            {
                self.open_as(&member, true);
            }
            widgets::gap(ui, space::S6);
        }
        // This app's session that another of the person's devices
        // disconnected: who, and Open Again, which joins it there.
        if let Some((name, by)) = self.taken_over.clone() {
            let (who, there) = if by.is_empty() {
                ("Another device".to_owned(), "another device".to_owned())
            } else {
                (by.clone(), by)
            };
            let reopen = !self.sessions.contains_key(&name);
            let press = widgets::banner(
                ui,
                widgets::Tone::Attention,
                &format!("{who} disconnected this device from {name}"),
                &format!("Your session there ended. Open Again joins {there} on {name}."),
                reopen.then_some("Open Again"),
                true,
            );
            if press.dismissed {
                self.taken_over = None;
            }
            if press.button
                && let Some(member) = self.member(&name)
            {
                self.open_as(&member, false);
            }
            widgets::gap(ui, space::S6);
        }
        if let Some((name, problem)) = self.last_ending.clone() {
            let reopen = !self.sessions.contains_key(&name);
            let press = widgets::banner(
                ui,
                widgets::Tone::Failed,
                &problem.title,
                &fleet::plain(&problem.detail),
                reopen.then_some("Open Again"),
                true,
            );
            if press.dismissed {
                self.last_ending = None;
            }
            if press.button
                && let Some(member) = self.member(&name)
            {
                self.open(&member);
            }
            widgets::gap(ui, space::S6);
        }
    }
}

impl App {
    /// The fleet's member called `name`.
    pub fn member(&self, name: &str) -> Option<pace_network::fleet::Member> {
        self.snap
            .as_ref()
            .and_then(|s| s.members.iter().find(|m| m.name == name).cloned())
    }
}

/// The Meter's word for its lit bars, as the viewer's bar says it.
fn meter_word(lit: u8) -> &'static str {
    match lit {
        4 => "Excellent",
        3 => "Good",
        2 => "Fair",
        _ => "Poor",
    }
}

/// `4 min` or `1 h 05 min` since `start`.
fn since(start: std::time::Instant) -> String {
    let mins = start.elapsed().as_secs() / 60;
    match mins {
        0 => "less than a minute".to_owned(),
        m if m < 60 => format!("{m} min"),
        m => format!("{} h {:02} min", m / 60, m % 60),
    }
}
