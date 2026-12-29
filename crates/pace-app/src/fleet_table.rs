//! The Fleet page: every device in one table, computers and what only
//! opens them, with the filters above it and what concerns the whole fleet
//! under it. The rows, their order, the filters and the words are the
//! shared core's (`pace_client::home::table`).

use crate::{
    app::App,
    fleet::Row,
    pictures::Place,
    theme::{self, Motion, Type, radius, size, space},
    widgets::{self, Icon, IconButton, MenuRow, Stand},
};
use eframe::egui::{self, Id, Rect, Sense, Ui, Vec2, pos2, vec2};
use pace_brand::{card as C, sidebar as S, table as T};
use pace_client::{CardAct, FleetChoice, FleetFilter, FleetPanel, FleetRow, FleetTable};
use std::time::Duration;

/// Under this width a row says what a device is and its role under its
/// name, and the table has two columns.
const TWO_COLUMNS_BELOW: f32 = 760.0;

/// Where a row's columns start, and how wide each is.
struct Columns {
    /// Name, device, role, status; a column that is not drawn is `None`.
    at: [Option<(f32, f32)>; 4],
}

impl Columns {
    fn of(inner: Rect) -> Self {
        let right = inner.right() - T::MENU;
        let width = right - inner.left();
        let shares: [f32; 4] = if inner.width() + T::INSET * 2.0 < TWO_COLUMNS_BELOW {
            [1.7, 0.0, 0.0, 1.0]
        } else {
            T::COLUMNS
        };
        let whole: f32 = shares.iter().sum();
        let mut x = inner.left();
        Self {
            at: shares.map(|share| {
                (share > 0.0).then(|| {
                    let w = width * share / whole;
                    x += w;
                    (x - w, w - space::S4)
                })
            }),
        }
    }

    fn narrow(&self) -> bool {
        self.at[1].is_none()
    }
}

impl App {
    pub fn fleet_page(&mut self, ui: &mut Ui) {
        let rows = self.rows();
        self.type_to_search(ui);
        let (devices, now, groups) = self.core_lists(&rows);
        let table = pace_client::home::table(
            &devices,
            &now,
            &groups,
            &FleetChoice {
                filter: self.fleet_filter.clone(),
                search: self.search.clone(),
                tries: false,
            },
        );
        widgets::page_head(ui, &table.title, None, |ui| {
            self.lock_chip(ui);
            self.add_a_device(ui);
            let more = IconButton::new(Icon::More, "More for Your Fleet")
                .place()
                .show(ui);
            widgets::menu(&more).show(|ui| self.fleet_menu(ui));
        });
        widgets::gap(ui, space::S5);
        self.fleet_banners(ui);
        let chips: Vec<(String, &str, bool)> = table
            .chips
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let key = match &c.filter {
                    FleetFilter::Group { name } => name.clone(),
                    // Not a group's: no menu, told apart by its place.
                    _ => format!("\u{0}{i}"),
                };
                (key, c.label.as_str(), c.chosen)
            })
            .collect();
        let words = pace_client::home::place_words();
        let search = table.search || self.search_open;
        let pressed = self.tools(ui, "fleet-chips", &chips, search, &words.search_devices);
        if let Some(at) = pressed.and_then(|key| chips.iter().position(|(k, ..)| *k == key)) {
            self.fleet_filter = table.chips[at].filter.clone();
        }
        if table.none_found.is_empty() {
            self.fleet_table(ui, &table, &rows);
        } else {
            widgets::sentence(ui, &table.none_found);
        }
        // Enter in the search field does what a press on the first does.
        if std::mem::take(&mut self.search_enter)
            && let Some(first) = table.rows.iter().find(|r| r.computer && !r.this_device)
        {
            self.card_act(&first.name.clone(), first.press.clone());
        }
        widgets::gap(ui, theme::density(ui.ctx()).gap);
        self.fleet_panels(ui);
    }

    /// Whether fleet changes are unlocked now, on an admin device.
    fn lock_chip(&mut self, ui: &mut Ui) {
        use pace_network::keystore;
        // A desktop asks for the person at the next change, so its Locked
        // chip only explains.
        let chip = pace_client::kit::admin_lock_chip(
            self.snap.as_ref().is_some_and(|s| s.admin),
            keystore::unlock_window() != keystore::UnlockWindow::AskEveryTime,
            keystore::is_unlocked(),
            keystore::unlock_remaining().map(|r| r.as_secs().div_ceil(60) as u32),
            false,
        );
        let Some(chip) = chip else {
            return;
        };
        if widgets::lock_chip(ui, &chip) && !chip.locked {
            keystore::lock_now();
        }
        if !chip.locked {
            ui.ctx().request_repaint_after(Duration::from_secs(20));
        }
    }

    fn fleet_table(&mut self, ui: &mut Ui, table: &FleetTable, rows: &[Row]) {
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        let line = |t: Type| theme::line(&ctx, t);
        let row_h = T::ROW.max(line(Type::Strong) + line(Type::Small) + space::S3);
        let head_h = T::HEAD.max(line(Type::Small) + space::S2);
        let height = T::PADDING * 2.0 + head_h + row_h * table.rows.len() as f32;
        let (card, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        ui.painter().rect(
            card,
            egui::CornerRadius::same(radius::CARD as u8),
            p.surface,
            egui::Stroke::new(size::BORDER, p.border),
            egui::StrokeKind::Inside,
        );
        let inner = card.shrink(T::PADDING);
        let columns = Columns::of(inner.shrink2(vec2(T::INSET, 0.0)));
        let head = Rect::from_min_size(inner.min, vec2(inner.width(), head_h));
        for (name, at) in table.columns.iter().zip(columns.at) {
            let Some((x, w)) = at else { continue };
            let g = widgets::elided(ui, name, Type::Status, p.faint, w);
            ui.painter()
                .galley(pos2(x, head.center().y - g.size().y / 2.0), g, p.faint);
        }
        for (i, row) in table.rows.iter().enumerate() {
            let rect = Rect::from_min_size(
                pos2(inner.left(), head.bottom() + row_h * i as f32),
                vec2(inner.width(), row_h),
            );
            self.fleet_row(ui, rect, row, &columns, rows, i + 1 == table.rows.len());
        }
    }

    fn fleet_row(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        row: &FleetRow,
        columns: &Columns,
        rows: &[Row],
        last: bool,
    ) {
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        let id = Id::unique(("fleet-row", &row.name));
        let r = ui.interact(rect, id, Sense::click());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &row.spoken));
        if r.gained_focus() {
            ui.scroll_to_rect(rect, None);
        }
        // The rule above it; under the pointer the row covers it and the
        // next one's, so its fill is a whole block.
        ui.painter().hline(
            rect.x_range(),
            rect.top() + size::BORDER / 2.0,
            egui::Stroke::new(size::BORDER, p.border),
        );
        if !ui.is_rect_visible(rect) {
            return;
        }
        let hover = theme::animate(
            &ctx,
            id.with("hover"),
            r.hovered() || r.context_menu_opened(),
            Motion::State,
        );
        let pressed = theme::press(&ctx, id.with("press"), r.is_pointer_button_down_on());
        let mut fill = widgets::lerp_color(egui::Color32::TRANSPARENT, p.surface_hover, hover);
        fill = widgets::lerp_color(fill, p.row_hover, pressed);
        let block = Rect::from_min_max(
            rect.min + vec2(0.0, if hover > 0.0 { 0.0 } else { size::BORDER }),
            rect.max + vec2(0.0, if last { 0.0 } else { size::BORDER }),
        );
        ui.painter().rect_filled(
            block,
            egui::CornerRadius::same(radius::concentric(radius::CARD, T::PADDING) as u8),
            fill,
        );
        let cy = rect.center().y;
        let paint = |ui: &Ui, x: f32, y: f32, g: std::sync::Arc<egui::Galley>, color| {
            ui.painter().galley(pos2(x, y - g.size().y / 2.0), g, color);
        };
        // Its picture, or its drawing, and its name.
        let (x, w) = columns.at[0].unwrap_or((rect.left(), rect.width()));
        let thumb = Rect::from_min_size(pos2(x, cy - S::THUMB[1] / 2.0), Vec2::from(S::THUMB));
        let shown = self.pictures.shown(
            &ctx,
            &row.name,
            Place::Table,
            row.picture.as_ref(),
            thumb.size(),
        );
        widgets::last_picture(
            ui,
            thumb,
            radius::concentric(radius::ROW, S::COMPUTER_INSET),
            &shown,
            Stand {
                kind: row.kind,
                on_ground: false,
                icon: size::ICON_PLACE,
                set_in: 0.0,
            },
        );
        let name_x = thumb.right() + T::INSET;
        let name_w = (x + w - name_x).max(40.0);
        let name = widgets::elided(ui, &row.label, Type::Strong, p.text, name_w);
        if columns.narrow() {
            let gap = (theme::line(&ctx, Type::Strong) + theme::line(&ctx, Type::Small)) / 4.0;
            paint(ui, name_x, cy - gap, name, p.text);
            // What sets its role apart from most leads the line.
            let badge = widgets::role_badge(ui, pos2(name_x, cy + gap), row.role, true);
            let x = name_x + badge + if badge > 0.0 { space::S2 } else { 0.0 };
            let room = (name_x + name_w - x).max(24.0);
            let about = widgets::elided(ui, &row.device, Type::Small, p.muted, room);
            paint(ui, x, cy + gap, about, p.muted);
        } else {
            paint(ui, name_x, cy, name, p.text);
        }
        for (words, at) in [
            (&row.device, columns.at[1]),
            (&row.role_label, columns.at[2]),
        ] {
            if let Some((x, w)) = at {
                let g = widgets::elided(ui, words, Type::Label, p.muted, w);
                paint(ui, x, cy, g, p.muted);
            }
        }
        // How it stands: nothing where nothing honest can be said.
        if let Some((x, w)) = columns.at[3].filter(|_| !row.status.is_empty()) {
            widgets::paint_lamp_changing(
                ui,
                id,
                pos2(x + size::LAMP / 2.0, cy),
                widgets::lamp_of(row.lamp, row.working),
            );
            let word_x = x + size::LAMP + space::S1 + space::S0_5;
            let room = x + w + space::S4 - word_x;
            let g = widgets::elided(ui, &row.status, Type::Label, p.muted, room);
            let cut = g.elided;
            paint(ui, word_x, cy, g, p.muted);
            if cut {
                let over = Rect::from_x_y_ranges(x..=x + w, rect.y_range());
                let r = ui.interact(over, id.with("status"), Sense::hover());
                widgets::tooltip(ui, &r, &row.status, &[]);
            }
        }
        // More of what is known of it: how it is reached, its version.
        if let Some((x, w)) = columns.at[1]
            && row.line.len() > 1
        {
            let over = Rect::from_x_y_ranges(x..=x + w, rect.y_range());
            let r = ui.interact(over, id.with("device"), Sense::hover());
            widgets::tooltip(ui, &r, &row.line.join(" · "), &[]);
        }
        let Some(full) = rows.iter().find(|f| f.member.name == row.name) else {
            return;
        };
        let menu_rect = Rect::from_center_size(
            pos2(rect.right() - T::INSET - size::ICON_PLACE / 2.0, cy),
            Vec2::splat(size::ICON_BUTTON),
        );
        let more = ui.interact(menu_rect, id.with("menu"), Sense::click());
        IconButton::new(Icon::More, &format!("More for {}", row.label))
            .place()
            .paint(ui, menu_rect, &more);
        // A device that opens nothing has its menu for a press.
        if r.clicked() && row.press == CardAct::Nothing {
            egui::Popup::toggle_id(&ctx, egui::Popup::default_response_id(&more));
        }
        let mut chosen = None;
        widgets::menu(&more).show(|ui| {
            chosen = widgets::menu_fits(ui, menu_rect, |ui| self.menu(ui, full));
        });
        widgets::context_menu(&r).show(|ui| chosen = chosen.take().or(self.menu(ui, full)));
        widgets::focus_ring(
            ui,
            &r,
            rect.shrink2(vec2(space::S1, space::S1)),
            radius::CONTROL,
        );
        if chosen.is_some() {
            self.act(ui, full, chosen);
        } else if r.clicked() {
            self.card_act(&row.name, row.press.clone());
        }
    }

    /// Under the table: the recovery code and the groups, side by side
    /// where there is room.
    fn fleet_panels(&mut self, ui: &mut Ui) {
        let Some(panels) = self.fleet_panels.clone() else {
            return;
        };
        let ctx = ui.ctx().clone();
        let gap = theme::density(&ctx).gap;
        let width = ui.available_width();
        let columns = if width >= C::MIN_WIDTH * 2.0 + gap {
            2
        } else {
            1
        };
        let w = (width - gap * (columns as f32 - 1.0)) / columns as f32;
        let both = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            self.fleet_panel(ui, w, Icon::Key, &panels.recovery);
            self.fleet_panel(ui, w, Icon::Fleet, &panels.groups);
        };
        if columns == 2 {
            ui.horizontal(both);
        } else {
            ui.vertical(both);
        }
    }

    fn fleet_panel(&mut self, ui: &mut Ui, width: f32, icon: Icon, panel: &FleetPanel) {
        const PAD: Vec2 = vec2(space::S5, 18.0);
        const MARK: f32 = 22.0;
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        let line = |t: Type| theme::line(&ctx, t);
        let height = PAD.y * 2.0 + line(Type::Name) + line(Type::Small) - space::S1;
        let acts = !panel.entries.is_empty();
        let (rect, r) = ui.allocate_exact_size(
            vec2(width, height),
            if acts { Sense::click() } else { Sense::hover() },
        );
        r.widget_info(|| {
            egui::WidgetInfo::labeled(
                if acts {
                    egui::Role::Button
                } else {
                    egui::Role::Label
                },
                true,
                format!("{}, {}", panel.title, panel.line),
            )
        });
        widgets::paint_card_with(ui, rect, radius::CARD, &r, acts);
        let mark = Rect::from_min_size(
            pos2(rect.left() + PAD.x, rect.center().y - MARK / 2.0),
            Vec2::splat(MARK),
        );
        widgets::draw_icon(ui.painter(), icon, mark, p.text);
        let end = Rect::from_center_size(
            pos2(
                rect.right() - PAD.x - size::ICON_PLACE / 2.0,
                rect.center().y,
            ),
            Vec2::splat(size::ICON_PLACE),
        );
        if acts {
            widgets::draw_icon(ui.painter(), Icon::ChevronRight, end, p.faint);
        }
        let x = mark.right() + T::INSET;
        let room = end.left() - space::S2 - x;
        let title = widgets::elided(ui, &panel.title, Type::Name, p.text, room);
        let said = widgets::elided(ui, &panel.line, Type::Small, p.muted, room);
        let cut = said.elided;
        let words = title.size().y + said.size().y;
        let top = rect.center().y - words / 2.0;
        let below = top + title.size().y;
        ui.painter().galley(pos2(x, top), title, p.text);
        ui.painter().galley(pos2(x, below), said, p.muted);
        let mut chosen = None;
        match panel.entries.as_slice() {
            [] => {}
            [one] => {
                if !one.enabled && !one.why.is_empty() {
                    widgets::tooltip(ui, &r, &one.why, &[]);
                }
                if r.clicked() && one.enabled {
                    chosen = Some(one.flow.clone());
                }
            }
            several => {
                widgets::menu(&r).show(|ui| {
                    widgets::menu_fits(ui, rect, |ui| {
                        for e in several {
                            let icon = if e.checked.is_none() && e.label.starts_with("Delete") {
                                Icon::Close
                            } else {
                                Icon::Pencil
                            };
                            let row = MenuRow::new(&e.label)
                                .icon(icon)
                                .disabled_because(!e.enabled, &e.why);
                            if widgets::menu_row(ui, row).clicked() {
                                chosen = Some(e.flow.clone());
                                ui.close();
                            }
                        }
                    })
                });
            }
        }
        if cut && !egui::Popup::is_id_open(&ctx, egui::Popup::default_response_id(&r)) {
            widgets::tooltip(ui, &r, &panel.line, &[]);
        }
        if let Some(flow) = chosen {
            self.start_entry(flow);
        }
    }
}
