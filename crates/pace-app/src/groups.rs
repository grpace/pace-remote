//! The fleet's groups: the menu of a group's chip (Rename, Delete), and a
//! computer's Groups in its menu. What each starts is a flow
//! (`crate::flow`), which names, renames and deletes a group and puts a
//! computer in or out of one.
//!
//! Groups live in the fleet's signed roster
//! (`pace_network::fleet::Roster::groups`), so every device of the fleet
//! shows the same ones, and only an admin device changes them.

use crate::{
    app::App,
    theme::{self, Type, space},
    widgets::{self, Icon, MenuRow},
};
use eframe::egui::Ui;
use pace_client::{FlowKind, MemberMenu};

impl App {
    /// A group's own menu, under a secondary click on its chip. `group` is
    /// its name; a chip that is no group's has none.
    pub fn chip_menu(&mut self, chip: &eframe::egui::Response, group: &str) {
        let known = self
            .snap
            .as_ref()
            .is_some_and(|s| s.groups.iter().any(|g| g.name == group));
        let Some(device) = self.device.clone().filter(|_| known) else {
            return;
        };
        let mut chosen = None;
        widgets::context_menu(chip).show(|ui| {
            let menu = device.group_menu(group.to_owned());
            let rename = MenuRow::new(&menu.rename.label)
                .icon(Icon::Pencil)
                .disabled_because(!menu.rename.enabled, &menu.rename.why);
            if widgets::menu_row(ui, rename).clicked() {
                chosen = Some(menu.rename.flow.clone());
                ui.close();
            }
            widgets::menu_divider(ui);
            let delete = MenuRow::new(&menu.delete.label)
                .icon(Icon::Close)
                .danger()
                .disabled_because(!menu.delete.enabled, &menu.delete.why);
            if widgets::menu_row(ui, delete).clicked() {
                chosen = Some(menu.delete.flow.clone());
                ui.close();
            }
        });
        if let Some(kind) = chosen {
            self.start_entry(kind);
        }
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
