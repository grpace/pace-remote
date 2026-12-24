//! The fleet's groups on the Fleet page: a filter beside the search, the
//! chosen group's Connect All and its menu, and a computer's Groups in
//! its menu. What each starts is a flow (`crate::flow`), which names,
//! renames and deletes a group and puts a computer in or out of one.
//!
//! Groups live in the fleet's signed roster
//! (`pace_network::fleet::Roster::groups`), so every device of the fleet
//! shows the same ones, and only an admin device changes them.

use crate::{
    app::App,
    fleet::Row,
    theme::{self, Type, space},
    widgets::{self, Button, Icon, IconButton, MenuRow},
};
use eframe::egui::{self, Id, Ui};
use pace_client::{FlowKind, MemberMenu};

fn filter_id() -> Id {
    Id::unique("fleet-group-filter")
}

/// The group the Fleet page shows, when one is chosen.
pub fn chosen(ctx: &egui::Context) -> Option<String> {
    ctx.data_mut(|d| d.get_persisted::<Option<String>>(filter_id()))
        .flatten()
}

pub fn choose(ctx: &egui::Context, group: Option<String>) {
    ctx.data_mut(|d| d.insert_persisted(filter_id(), group));
}

impl App {
    fn groups(&self) -> &[pace_network::fleet::Group] {
        self.snap.as_ref().map_or(&[], |s| s.groups.as_slice())
    }

    /// The group the page shows, while the roster still has it.
    pub fn shown_group(&self, ctx: &egui::Context) -> Option<pace_network::fleet::Group> {
        let name = chosen(ctx)?;
        self.groups()
            .iter()
            .find(|g| g.name.eq_ignore_ascii_case(&name))
            .cloned()
    }

    /// Whether `row` is a computer of `group`.
    pub fn in_group(row: &Row, group: &pace_network::fleet::Group) -> bool {
        row.member
            .host
            .is_some_and(|k| group.computers.contains(&k))
    }

    /// The group filter beside the search: All Computers, or one group.
    /// Nothing when the fleet has no groups.
    /// How wide the group filter beside the search is, with its gap:
    /// nothing while the fleet has no groups.
    pub fn group_filter_width(&self, ui: &Ui) -> f32 {
        let groups = self.groups();
        let Some(device) = self.device.as_ref().filter(|_| !groups.is_empty()) else {
            return 0.0;
        };
        let all = device.group_menu(String::new()).all_computers;
        let mut labels: Vec<&str> = vec![all.as_str()];
        labels.extend(groups.iter().map(|g| g.name.as_str()));
        widgets::select_width(ui, &labels) + space::S2
    }

    pub fn group_filter(&mut self, ui: &mut Ui) {
        let groups = self.groups().to_vec();
        let Some(device) = self.device.as_ref().filter(|_| !groups.is_empty()) else {
            return;
        };
        let current = self.shown_group(ui.ctx());
        let mut labels = vec![device.group_menu(String::new()).all_computers];
        labels.extend(groups.iter().map(|g| g.name.clone()));
        let choices: Vec<(usize, &str)> = labels
            .iter()
            .enumerate()
            .map(|(i, l)| (i, l.as_str()))
            .collect();
        let mut at = current
            .as_ref()
            .and_then(|c| groups.iter().position(|g| g.name == c.name))
            .map_or(0, |i| i + 1);
        if widgets::Select::new("Group").show(ui, &choices, &mut at) {
            choose(ui.ctx(), (at > 0).then(|| groups[at - 1].name.clone()));
        }
    }

    /// The chosen group's heading: its name and count, Connect All, and its
    /// menu (Rename, Delete).
    pub fn group_head(&mut self, ui: &mut Ui, group: &pace_network::fleet::Group, rows: &[&Row]) {
        let p = theme::palette(ui.ctx());
        let Some(menu) = self
            .device
            .as_ref()
            .map(|d| d.group_menu(group.name.clone()))
        else {
            return;
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S2;
            widgets::section_title(ui, &group.name);
            widgets::text(ui, rows.len().to_string(), Type::Label, p.faint);
            ui.add_space(space::S2);
            let none = !rows.iter().any(|r| r.openable() && !r.barred);
            if Button::secondary(&menu.connect_all)
                .icon(Icon::ArrowRight)
                .disabled_because(none, &menu.connect_all_none)
                .show(ui)
                .clicked()
            {
                self.connect_all(&group.name, rows);
            }
            let more = IconButton::new(Icon::More, &format!("More for {}", group.name)).show(ui);
            widgets::menu(&more).show(|ui| {
                let mut chosen = None;
                if widgets::menu_row(
                    ui,
                    MenuRow::new(&menu.rename.label)
                        .disabled_because(!menu.rename.enabled, &menu.rename.why),
                )
                .clicked()
                {
                    chosen = Some(menu.rename.flow.clone());
                }
                widgets::menu_divider(ui);
                if widgets::menu_row(
                    ui,
                    MenuRow::new(&menu.delete.label)
                        .icon(Icon::Close)
                        .danger()
                        .disabled_because(!menu.delete.enabled, &menu.delete.why),
                )
                .clicked()
                {
                    chosen = Some(menu.delete.flow.clone());
                }
                if let Some(kind) = chosen {
                    self.start_entry(kind);
                    ui.close();
                }
            });
        });
        widgets::gap(ui, space::S1);
    }

    /// Connect All: every computer of the group that answers opens, each
    /// in a tab, shown side by side (`App::open_computers`); the flow says
    /// which could not be.
    pub fn connect_all(&mut self, group: &str, rows: &[&Row]) {
        let (mut ready, mut not_ready) = (Vec::new(), Vec::new());
        for row in rows.iter().filter(|r| r.openable()) {
            if row.status.in_session() || row.opens() {
                ready.push(row.member.name.clone());
            } else {
                let (_, word) = row.shown(false);
                not_ready.push(format!("{} ({})", row.member.name, word.to_lowercase()));
            }
        }
        self.start_quiet(FlowKind::ConnectAll {
            group: group.to_owned(),
            ready,
            not_ready,
        });
    }

    /// A computer's Groups, in its menu: a check for each group it is in,
    /// and New Group. Returns what the row chosen starts.
    pub fn groups_menu(ui: &mut Ui, entries: &MemberMenu) -> Option<FlowKind> {
        if entries.groups_title.is_empty() {
            return None;
        }
        let p = theme::palette(ui.ctx());
        widgets::menu_divider(ui);
        ui.horizontal(|ui| {
            ui.add_space(space::S2);
            widgets::text(ui, &entries.groups_title, Type::Small, p.muted);
        });
        let mut chosen = None;
        for entry in &entries.groups {
            if widgets::menu_row(
                ui,
                MenuRow::new(&entry.label)
                    .check(entry.checked.unwrap_or(false))
                    .disabled_because(!entry.enabled, &entry.why),
            )
            .clicked()
            {
                chosen = Some(entry.flow.clone());
            }
        }
        if let Some(entry) = &entries.new_group
            && widgets::menu_row(
                ui,
                MenuRow::new(&entry.label)
                    .icon(Icon::Plus)
                    .disabled_because(!entry.enabled, &entry.why),
            )
            .clicked()
        {
            chosen = Some(entry.flow.clone());
        }
        chosen
    }
}
