//! The sidebar beside every page and tab: the way to anything (the search
//! field), the places, each computer with its last picture and how it
//! stands, and at the foot this computer and the settings. Folded, or in a
//! narrow window, it is the rail: the same things as pictures and icons.
//!
//! What it lists, in which order and what a press does is the shared core's
//! (`pace_client::home::sidebar`).

use crate::{
    app::{App, Page},
    fleet::Row,
    pictures::Place,
    theme::{self, Motion, Type, radius, size, space},
    titlebar,
    widgets::{self, Icon, Lamp, Stand},
};
use eframe::egui::{
    self, Color32, CornerRadius, Id, Margin, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
    pos2, vec2,
};
use pace_brand::{rail as R, sidebar as S};
use pace_client::{
    CardAct,
    home::{SidebarList, SidebarRow},
};
use std::time::{Duration, Instant};

/// Below this window width the sidebar is the rail, so the page keeps room
/// for its cards.
const RAIL_BELOW: f32 = 940.0;

/// Whether the window is too narrow for the sidebar, whatever the person
/// chose.
fn narrow(ctx: &egui::Context) -> bool {
    // Words grow with the Text Size, and the sidebar with them.
    ctx.content_rect().width() < RAIL_BELOW - size::SIDEBAR + width_unfolded(ctx)
}

/// How wide the sidebar is: at a larger Text Size a little wider, so a
/// status still fits beside its picture.
fn width_unfolded(ctx: &egui::Context) -> f32 {
    let scale = theme::appearance(ctx).text_size.kit().scale().max(1.0);
    (size::SIDEBAR * (1.0 + (scale - 1.0) * 0.5)).round()
}

/// What the foot says of this computer, and when that was last asked.
#[derive(Default)]
pub struct Foot {
    sharing: Option<(Instant, bool)>,
}

fn corner(r: f32) -> CornerRadius {
    CornerRadius::same(r.round() as u8)
}

/// What was asked of a computer in the list.
enum Asked {
    Press(CardAct),
    Menu(crate::fleet::MenuAction),
}

impl App {
    /// Whether the sidebar is folded into the rail.
    pub fn rail_shown(&self, ctx: &egui::Context) -> bool {
        self.settings.sidebar_folded || narrow(ctx)
    }

    /// The sidebar, or the rail, at the window's left.
    pub fn sidebar_panel(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        let rail = self.rail_shown(&ctx);
        let (width, pad) = if rail {
            (size::RAIL, 0.0)
        } else {
            (width_unfolded(&ctx), S::PADDING)
        };
        egui::Panel::left("nav")
            .exact_size(width)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.ground).inner_margin(Margin {
                left: pad as i8,
                right: pad as i8,
                // Its first row is the title bar's.
                top: 0,
                bottom: S::PADDING as i8,
            }))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                let rows = self.rows();
                let (devices, now, groups) = self.core_lists(&rows);
                let list = pace_client::home::sidebar(&devices, &now, &groups, false);
                if rail {
                    self.rail(ui, &rows, &list);
                } else {
                    self.sidebar(ui, &rows, &list);
                }
            });
    }

    /// Whether this computer shares itself now, asked once a second.
    fn sharing(&mut self) -> bool {
        match self.foot.sharing {
            Some((at, on)) if at.elapsed() < Duration::from_secs(1) => on,
            _ => {
                use pace_client::native::Host as _;
                let f = self.desk.host.facts();
                let on = f.demo.unwrap_or(false) || f.running.is_some();
                self.foot.sharing = Some((Instant::now(), on));
                on
            }
        }
    }

    /// Tailscale at the foot, only while it needs the person.
    fn tailscale_row(&self) -> Option<(Lamp, String)> {
        let off = matches!(&self.tailnet, Some(Err(why)) if !why.contains("not installed"));
        let now = pace_cli::now_secs() as i64;
        let key = self
            .devices()
            .iter()
            .find(|d| d.me)
            .and_then(|d| d.key_expires)
            .map(|at| (at as i64 - now).div_euclid(86_400))
            .and_then(|days| self.device.clone()?.tailnet_key_warning(Some(days as i32)));
        let row = pace_client::home::tailscale_row(off, key)?;
        Some((widgets::lamp_of(row.lamp, false), row.word))
    }

    /// The first row, which is the title bar's: it moves the window.
    fn title_corner(&mut self, ui: &mut Ui) -> (Rect, bool) {
        let ctx = ui.ctx().clone();
        let (rect, response) = ui.allocate_exact_size(
            vec2(ui.available_width(), titlebar::height(&ctx)),
            Sense::hover(),
        );
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Pace Remote"));
        let zone =
            Rect::from_x_y_ranges(ui.max_rect().expand(S::PADDING).x_range(), rect.y_range());
        if titlebar::drag_zone(ui, zone, "sidebar", &self.taps) {
            self.work.focus_next = self.work.open;
        }
        let lights = titlebar::frame(&ctx) == titlebar::Frame::Lights
            && !ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        (rect, lights)
    }

    fn fold(&mut self, folded: bool) {
        self.settings.sidebar_folded = folded;
        self.save_settings();
        // The keyboard stays with the tab it was in.
        self.work.focus_next = self.work.open;
    }

    fn sidebar(&mut self, ui: &mut Ui, rows: &[Row], list: &SidebarList) {
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        let words = pace_client::home::place_words();
        let (row, lights) = self.title_corner(ui);
        // The wordmark, whose p is the mark; the name is never set in a
        // font beside it. After a Mac's lights it is a little smaller.
        let (left, letters) = if lights {
            (row.left() - S::PADDING + titlebar::LIGHTS_END, 9.5)
        } else {
            (row.left() + space::S2, 11.0)
        };
        widgets::paint_wordmark(ui, pos2(left, row.center().y), letters, p.text);
        let fold = Rect::from_center_size(
            pos2(
                row.right() - space::S2 - size::ICON_PLACE / 2.0,
                row.center().y,
            ),
            Vec2::splat(size::ICON_BUTTON),
        );
        let r = ui.interact(fold, Id::unique("sidebar-fold"), Sense::click());
        widgets::IconButton::new(Icon::Sidebar, &words.fold_sidebar)
            .place()
            .on_sunken()
            .paint(ui, fold, &r);
        if r.clicked() {
            self.fold(true);
        }
        if self.find_field(ui, &words.find).clicked() {
            self.open_palette();
        }
        ui.add_space(S::SEARCH_BOTTOM);
        for (i, page) in [Page::Home, Page::Fleet].into_iter().enumerate() {
            if i > 0 {
                ui.add_space(S::ROW_GAP);
            }
            self.place(ui, page, None);
        }
        // What stands at the foot is measured first: the computers alone
        // scroll, between the places and it.
        let tailscale = self.tailscale_row();
        let row_h = theme::density(&ctx).row;
        let line = theme::line(&ctx, Type::Strong) + theme::line(&ctx, Type::Caption);
        let foot_row = S::FOOT_ROW.max(line + space::S2);
        let foot =
            foot_row + S::ROW_GAP + row_h + tailscale.as_ref().map_or(0.0, |_| row_h + S::ROW_GAP);
        let area = ui.available_rect_before_wrap();
        let foot = Rect::from_min_max(pos2(area.left(), area.bottom() - foot), area.max);
        let middle = Rect::from_min_max(
            area.min,
            pos2(area.right(), (foot.top() - space::S2).max(area.top())),
        );
        let asked = self.computers(ui, middle, rows, list);
        ui.scope_builder(egui::UiBuilder::new().max_rect(foot), |ui| {
            if let Some((lamp, word)) = &tailscale {
                if lamp_row(ui, *lamp, word).clicked() {
                    self.start_flow(pace_client::FlowKind::Tailscale);
                }
                ui.add_space(S::ROW_GAP);
            }
            let said = if self.sharing() {
                &words.sharing
            } else {
                &words.not_sharing
            };
            self.place(ui, Page::ThisComputer, Some((foot_row, said)));
            ui.add_space(S::ROW_GAP);
            self.place(ui, Page::Settings, None);
        });
        self.do_asked(ui, rows, asked);
    }

    /// The field that opens the palette: it looks like one, and is a
    /// button.
    fn find_field(&self, ui: &mut Ui, words: &str) -> Response {
        let p = theme::palette(ui.ctx());
        let h = theme::density(ui.ctx()).row;
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, words));
        let hover = theme::animate(ui.ctx(), r.id.with("hover"), r.hovered(), Motion::State);
        let ink = widgets::lerp_color(p.muted, p.text, hover);
        ui.painter()
            .rect_filled(rect, corner(radius::CONTROL), p.ground_quiet);
        let icon = Rect::from_center_size(
            pos2(
                rect.left() + S::ROW_INSET + size::ICON_PLACE / 2.0,
                rect.center().y,
            ),
            Vec2::splat(size::ICON),
        );
        widgets::draw_icon(ui.painter(), Icon::Search, icon, ink);
        let keys = format!("{} K", widgets::command_key());
        let keys = widgets::galley(ui, keys, Type::Code, p.muted);
        let keys_x = rect.right() - S::ROW_INSET - keys.size().x;
        let text_x = rect.left() + S::ROW_INSET + size::ICON_PLACE + S::ICON_GAP;
        let room = rect.right() - S::ROW_INSET - text_x;
        let whole = widgets::galley(ui, words, Type::Label, ink).size().x;
        // The keys give way to the words, at a larger Text Size.
        let with_keys = whole + space::S2 + keys.size().x <= room;
        let g = widgets::elided(ui, words, Type::Label, ink, room);
        ui.painter()
            .galley(pos2(text_x, rect.center().y - g.size().y / 2.0), g, ink);
        if with_keys {
            ui.painter().galley(
                pos2(keys_x, rect.center().y - keys.size().y / 2.0),
                keys,
                p.muted,
            );
        }
        widgets::focus_ring(ui, &r, rect, radius::CONTROL);
        r
    }

    /// A place in the sidebar; with `line`, a taller row with a second line
    /// under its name.
    fn place(&mut self, ui: &mut Ui, page: Page, line: Option<(f32, &str)>) {
        // While a tab is in front no page is the one shown.
        let shown = self.page == page && !self.work.open;
        if place_row(ui, page.icon(), page.name(), line, shown).clicked() {
            self.go(page);
        }
    }

    /// The computers, under their heading, scrolling alone in `area`.
    fn computers(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        rows: &[Row],
        list: &SidebarList,
    ) -> Option<(String, Asked)> {
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        let mut asked = None;
        // The heading, with the plus that adds a device.
        let line = theme::line(&ctx, Type::Caption).max(space::S5);
        let head = Rect::from_min_size(
            pos2(area.left(), area.top() + S::HEADING_TOP),
            vec2(area.width(), line),
        );
        if head.bottom() > area.bottom() {
            return None;
        }
        let title = widgets::galley(ui, &list.title, Type::Caption, p.faint);
        ui.painter().galley(
            pos2(
                head.left() + S::ROW_INSET,
                head.center().y - title.size().y / 2.0,
            ),
            title,
            p.faint,
        );
        let plus = Rect::from_center_size(
            pos2(
                head.right() - S::ROW_INSET - size::ICON / 2.0,
                head.center().y,
            ),
            Vec2::splat(space::S6),
        );
        self.add_button(ui, plus, false);
        let view = Rect::from_min_max(
            pos2(area.left(), head.bottom() + S::HEADING_BOTTOM),
            area.max,
        );
        if view.height() <= 0.0 {
            return None;
        }
        // The rows' borders and focus rings reach past them.
        let ring = size::FOCUS_OFFSET + size::FOCUS_RING;
        // Its scrollbar has the sidebar's own padding, beside the rows.
        let lane = Rect::from_min_max(view.min, view.max + vec2(S::PADDING, 0.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(lane));
        child.spacing_mut().item_spacing = Vec2::ZERO;
        child.set_clip_rect(lane.expand2(vec2(ring, 0.0)));
        let scrolled = widgets::scroll("sidebar-computers").show(&mut child, |ui| {
            ui.set_max_width(area.width());
            if !list.side_by_side.is_empty() {
                let on = self.work.open && self.work.grid_shown();
                if place_row(ui, Icon::SideBySide, &list.side_by_side, None, on).clicked() {
                    self.toggle_layout();
                }
                ui.add_space(space::S1);
            }
            for (i, section) in list.sections.iter().enumerate() {
                if !section.title.is_empty() {
                    ui.add_space(if i > 0 { space::S3 } else { space::S1 });
                    let (r, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), line), Sense::hover());
                    let g = widgets::elided(
                        ui,
                        &section.title,
                        Type::Caption,
                        p.faint,
                        r.width() - S::ROW_INSET * 2.0,
                    );
                    ui.painter().galley(
                        pos2(r.left() + S::ROW_INSET, r.center().y - g.size().y / 2.0),
                        g,
                        p.faint,
                    );
                    ui.add_space(space::S1);
                }
                for row in &section.rows {
                    if let Some(what) = self.computer_row(ui, row, rows) {
                        asked = Some((row.name.clone(), what));
                    }
                    ui.add_space(S::ROW_GAP);
                }
            }
            for guest in self.guest_rows() {
                if let Some(what) = self.computer_row(ui, &guest, rows) {
                    asked = Some((guest.name.clone(), what));
                }
                ui.add_space(S::ROW_GAP);
            }
        });
        edges(ui, view, &scrolled, p.ground);
        asked
    }

    /// The computers this device is a guest of now: in no fleet of its own,
    /// so they stand after the others, while they are open.
    fn guest_rows(&self) -> Vec<SidebarRow> {
        let front = self
            .work
            .tabs
            .get(self.work.selected)
            .filter(|_| self.work.open)
            .map(|t| t.id);
        self.work
            .tabs
            .iter()
            .filter_map(|t| t.screen().map(|s| (t.id, s)))
            .filter(|(_, s)| s.guest.is_some())
            .map(|(id, s)| {
                let (lamp, word) = s.status();
                SidebarRow {
                    name: s.member.clone(),
                    label: s.shown.trim_end_matches(" (Guest)").to_owned(),
                    kind: pace_client::DeviceKind::Desktop,
                    picture: None,
                    lamp: match lamp {
                        Lamp::Live => pace_client::flow::LampKind::Live,
                        Lamp::Failed => pace_client::flow::LampKind::Failed,
                        Lamp::Idle => pace_client::flow::LampKind::Idle,
                        Lamp::Attention | Lamp::Working => pace_client::flow::LampKind::Warning,
                    },
                    working: lamp == Lamp::Working,
                    status: if lamp == Lamp::Live {
                        "Open as a Guest".to_owned()
                    } else {
                        word.to_owned()
                    },
                    open: true,
                    front: front == Some(id),
                    press: CardAct::Show,
                    spoken: s.shown.clone(),
                }
            })
            .collect()
    }

    /// Add a Device, as a plus.
    fn add_button(&mut self, ui: &Ui, rect: Rect, rail: bool) {
        let Some(add) = self.fleet_menu.as_ref().map(|m| m.add.clone()) else {
            return;
        };
        let r = ui.interact(rect, Id::unique("sidebar-add"), Sense::click());
        let name = if add.enabled {
            crate::fleet::ADD_A_DEVICE
        } else {
            &add.why
        };
        let button = widgets::IconButton::new(Icon::Plus, name)
            .on_sunken()
            .enabled(add.enabled);
        let button = if rail {
            button.place().tip_right()
        } else {
            button
        };
        button.paint(ui, rect, &r);
        if r.clicked() && add.enabled {
            self.start_entry(add.flow);
        }
    }

    /// One computer: its last picture, its name, how it stands.
    fn computer_row(&mut self, ui: &mut Ui, row: &SidebarRow, rows: &[Row]) -> Option<Asked> {
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        let thumb = Vec2::from(S::THUMB);
        let words_h = theme::line(&ctx, Type::Strong) + theme::line(&ctx, Type::Caption);
        let h = S::COMPUTER_ROW.max(words_h + S::COMPUTER_INSET * 2.0);
        let id = Id::unique(("sidebar-computer", &row.name));
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        let r = ui.interact(rect, id, Sense::click());
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, row.front, &row.spoken)
        });
        ground_fill(ui, rect, &r, row.front, radius::ROW);
        let pic = Rect::from_min_size(
            pos2(
                rect.left() + S::COMPUTER_INSET,
                rect.center().y - thumb.y / 2.0,
            ),
            thumb,
        );
        self.thumb(ui, pic, row, Place::Sidebar, 20.0);
        let x = pic.right() + S::THUMB_GAP;
        let room = rect.right() - space::S2 - x;
        let top = rect.center().y - words_h / 2.0;
        let name = widgets::elided(ui, &row.label, Type::Strong, p.text, room);
        ui.painter().galley(
            pos2(
                x,
                top + (theme::line(&ctx, Type::Strong) - name.size().y) / 2.0,
            ),
            name,
            p.text,
        );
        let cy = rect.center().y + words_h / 2.0 - theme::line(&ctx, Type::Caption) / 2.0;
        widgets::paint_lamp_changing(
            ui,
            id,
            pos2(x + size::LAMP / 2.0, cy),
            widgets::lamp_of(row.lamp, row.working),
        );
        let word_x = x + size::LAMP + space::S1 + space::S0_5;
        let word = widgets::elided(
            ui,
            &row.status,
            Type::Caption,
            p.muted,
            rect.right() - space::S2 - word_x,
        );
        // What did not fit is said on hover.
        let cut = word.rows.first().is_some_and(|_| word.elided);
        ui.painter()
            .galley(pos2(word_x, cy - word.size().y / 2.0), word, p.muted);
        if cut {
            widgets::tooltip_right(ui, &r, &row.spoken);
        }
        widgets::focus_ring(ui, &r, rect, radius::ROW);
        self.row_asked(&r, row, rows)
    }

    /// A press on a computer in the list, or a choice in its menu.
    fn row_asked(&mut self, r: &Response, row: &SidebarRow, rows: &[Row]) -> Option<Asked> {
        let mut asked = None;
        if let Some(full) = rows.iter().find(|f| f.member.name == row.name) {
            widgets::context_menu(r).show(|ui| {
                if let Some(chosen) = self.menu(ui, full) {
                    asked = Some(Asked::Menu(chosen));
                }
            });
        }
        if asked.is_none() && r.clicked() {
            asked = Some(Asked::Press(row.press.clone()));
        }
        asked
    }

    fn do_asked(&mut self, ui: &Ui, rows: &[Row], asked: Option<(String, Asked)>) {
        match asked {
            Some((name, Asked::Press(act))) => self.card_act(&name, act),
            Some((name, Asked::Menu(chosen))) => {
                if let Some(row) = rows.iter().find(|r| r.member.name == name) {
                    self.act(ui, row, Some(chosen));
                }
            }
            None => {}
        }
    }

    fn thumb(&mut self, ui: &Ui, rect: Rect, row: &SidebarRow, place: Place, icon: f32) {
        let shown = self.pictures.shown(
            ui.ctx(),
            &row.name,
            place,
            row.picture.as_ref(),
            rect.size(),
        );
        let r = match place {
            Place::Rail => radius::CONTROL - 1.0,
            _ => radius::concentric(radius::ROW, S::COMPUTER_INSET),
        };
        widgets::last_picture(
            ui,
            rect,
            r,
            &shown,
            Stand {
                kind: row.kind,
                on_ground: true,
                icon,
                set_in: 0.0,
            },
        );
    }

    /// The sidebar folded: the mark, the places, each computer's picture
    /// and the foot, each with its name on hover.
    fn rail(&mut self, ui: &mut Ui, rows: &[Row], list: &SidebarList) {
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        let words = pace_client::home::place_words();
        let can_unfold = !narrow(&ctx);
        let (row, lights) = self.title_corner(ui);
        let cell = vec2(size::RAIL - R::PADDING * 2.0, theme::density(&ctx).row);
        // The mark, which unfolds the sidebar: under the pointer it shows
        // so. A Mac's lights have its place, and the button goes below.
        let unfold = |ui: &Ui, rect: Rect| {
            let r = ui.interact(rect, Id::unique("sidebar-unfold"), Sense::click());
            widgets::IconButton::new(Icon::Sidebar, &words.unfold_sidebar)
                .place()
                .on_sunken()
                .tip_right()
                .paint(ui, rect, &r);
            r.clicked()
        };
        let mut open = false;
        let mark = Rect::from_center_size(row.center(), Vec2::splat(size::ICON_BUTTON));
        if lights {
            if can_unfold {
                let (slot, _) = ui.allocate_exact_size(vec2(size::RAIL, cell.y), Sense::hover());
                open = unfold(
                    ui,
                    Rect::from_center_size(slot.center(), Vec2::splat(size::ICON_BUTTON)),
                );
            }
        } else {
            let hot = can_unfold
                && (ui.rect_contains_pointer(mark)
                    || ctx.memory(|m| m.has_focus(Id::unique("sidebar-unfold"))));
            if hot {
                open = unfold(ui, mark);
            } else {
                if can_unfold {
                    // Its place in the order Tab goes through.
                    ui.interact(mark, Id::unique("sidebar-unfold"), Sense::click());
                }
                widgets::paint_mark(ui, row.center() + vec2(0.0, space::S0_5), space::S3, p.text);
            }
        }
        if open {
            self.fold(false);
        }
        let find = rail_icon(ui, cell, Icon::Search, &words.find, false);
        if find.clicked() {
            self.open_palette();
        }
        for page in [Page::Home, Page::Fleet] {
            let shown = self.page == page && !self.work.open;
            if rail_icon(ui, cell, page.icon(), page.name(), shown).clicked() {
                self.go(page);
            }
        }
        let tailscale = self.tailscale_row();
        let foot = cell.y * if tailscale.is_some() { 3.0 } else { 2.0 };
        let area = ui.available_rect_before_wrap();
        let foot = Rect::from_min_max(pos2(area.left(), area.bottom() - foot), area.max);
        let middle = Rect::from_min_max(
            pos2(area.left(), area.top() + space::S1),
            pos2(area.right(), (foot.top() - space::S1).max(area.top())),
        );
        let mut asked = None;
        let thumb = Vec2::from(R::THUMB);
        if middle.height() > thumb.y {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(middle));
            child.set_clip_rect(middle.intersect(ui.clip_rect()));
            let scrolled = egui::ScrollArea::vertical()
                .id_salt("rail-computers")
                .auto_shrink(false)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(&mut child, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    // The first picture's ring clears the view's edge.
                    ui.add_space(R::GAP / 2.0);
                    if !list.side_by_side.is_empty() {
                        let on = self.work.open && self.work.grid_shown();
                        if rail_icon(ui, cell, Icon::SideBySide, &list.side_by_side, on).clicked() {
                            self.toggle_layout();
                        }
                        ui.add_space(R::GAP / 2.0);
                    }
                    let guests = self.guest_rows();
                    for (i, section) in list
                        .sections
                        .iter()
                        .map(|s| s.rows.as_slice())
                        .chain((!guests.is_empty()).then_some(guests.as_slice()))
                        .enumerate()
                    {
                        // A group from the next, as a short line.
                        if i > 0 {
                            let (slot, _) =
                                ui.allocate_exact_size(vec2(size::RAIL, R::GAP), Sense::hover());
                            ui.painter().hline(
                                egui::Rangef::point(slot.center().x).expand(space::S3),
                                slot.top() + R::GAP / 2.0 - R::GAP / 4.0,
                                Stroke::new(size::BORDER, p.border_strong),
                            );
                        }
                        for row in section {
                            let (slot, _) = ui.allocate_exact_size(
                                vec2(size::RAIL, thumb.y + R::GAP),
                                Sense::hover(),
                            );
                            let at = Rect::from_center_size(slot.center(), thumb);
                            if let Some(what) = self.rail_picture(ui, at, row, rows) {
                                asked = Some((row.name.clone(), what));
                            }
                        }
                    }
                    let (slot, _) =
                        ui.allocate_exact_size(vec2(size::RAIL, cell.y), Sense::hover());
                    self.add_button(
                        ui,
                        Rect::from_center_size(slot.center(), Vec2::splat(size::ICON_BUTTON)),
                        true,
                    );
                });
            edges(ui, middle, &scrolled, p.ground);
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(foot), |ui| {
            if let Some((lamp, word)) = &tailscale {
                let (slot, _) = ui.allocate_exact_size(vec2(size::RAIL, cell.y), Sense::hover());
                let rect = Rect::from_center_size(slot.center(), cell);
                let r = ui.interact(rect, Id::unique("rail-tailscale"), Sense::click());
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, word));
                ground_fill(ui, rect, &r, false, radius::CONTROL);
                widgets::paint_lamp_at(ui, rect.center(), *lamp);
                widgets::focus_ring(ui, &r, rect, radius::CONTROL);
                widgets::tooltip_right(ui, &r, word);
                if r.clicked() {
                    self.start_flow(pace_client::FlowKind::Tailscale);
                }
            }
            let said = if self.sharing() {
                &words.sharing
            } else {
                &words.not_sharing
            };
            for page in [Page::ThisComputer, Page::Settings] {
                let shown = self.page == page && !self.work.open;
                let name = if page == Page::ThisComputer {
                    format!("{}, {said}", page.name())
                } else {
                    page.name().to_owned()
                };
                if rail_icon(ui, cell, page.icon(), &name, shown).clicked() {
                    self.go(page);
                }
            }
        });
        self.do_asked(ui, rows, asked);
    }

    /// A computer in the rail: its picture, its lamp while something on it
    /// is open here, and a ring around the one in front.
    fn rail_picture(
        &mut self,
        ui: &Ui,
        rect: Rect,
        row: &SidebarRow,
        rows: &[Row],
    ) -> Option<Asked> {
        let p = theme::palette(ui.ctx());
        let id = Id::unique(("rail-computer", &row.name));
        let r = ui.interact(rect, id, Sense::click());
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, row.front, &row.spoken)
        });
        let round = radius::CONTROL - 1.0;
        let hover = theme::animate(ui.ctx(), id.with("hover"), r.hovered(), Motion::State);
        self.thumb(ui, rect, row, Place::Rail, R::ICON);
        // The one in front wears a ring; under the pointer a quieter one.
        let ring = if row.front {
            p.text
        } else {
            widgets::lerp_color(Color32::TRANSPARENT, p.border_strong, hover)
        };
        ui.painter().rect_stroke(
            rect.expand(size::FOCUS_OFFSET),
            corner(round + size::FOCUS_OFFSET),
            Stroke::new(size::FOCUS_RING, ring),
            StrokeKind::Outside,
        );
        if !row.front {
            widgets::focus_ring(ui, &r, rect, round);
        }
        if row.open {
            let c = rect.max + Vec2::splat(R::LAMP_OUT - R::LAMP / 2.0);
            ui.painter().circle_filled(c, R::LAMP / 2.0, p.ground);
            let lamp = match widgets::lamp_of(row.lamp, row.working) {
                // Too small for the spinner: amber, as its word is.
                Lamp::Working => Lamp::Attention,
                lamp => lamp,
            };
            ui.painter().circle_filled(
                c,
                R::LAMP / 2.0 - R::LAMP_RING,
                widgets::lamp_color(&p, lamp),
            );
        }
        widgets::tooltip_right(ui, &r, &row.spoken);
        self.row_asked(&r, row, rows)
    }
}

/// The fill of something pressable on the window's ground: none at rest,
/// lighter under the pointer, the surface with its border when chosen.
fn ground_fill(ui: &Ui, rect: Rect, r: &Response, chosen: bool, round: f32) {
    let p = theme::palette(ui.ctx());
    let hover = theme::animate(
        ui.ctx(),
        r.id.with("hover"),
        !chosen && (r.hovered() || r.context_menu_opened()),
        Motion::State,
    );
    let pressed = theme::press(
        ui.ctx(),
        r.id.with("press"),
        !chosen && r.is_pointer_button_down_on(),
    );
    let (fill, stroke) = if chosen {
        (p.surface, Stroke::new(size::BORDER, p.border))
    } else {
        (
            widgets::lerp_color(
                widgets::lerp_color(Color32::TRANSPARENT, p.ground_hover, hover),
                p.ground_quiet,
                pressed,
            ),
            Stroke::NONE,
        )
    };
    ui.painter()
        .rect(rect, corner(round), fill, stroke, StrokeKind::Inside);
}

/// A place's row: an 18 icon and its name; with `line`, a row that tall
/// with a second line under the name.
fn place_row(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    line: Option<(f32, &str)>,
    chosen: bool,
) -> Response {
    let ctx = ui.ctx().clone();
    let p = theme::palette(&ctx);
    let h = line.map_or(theme::density(&ctx).row, |(h, _)| h);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    r.widget_info(|| {
        let words = line.map_or(label.to_owned(), |(_, said)| format!("{label}, {said}"));
        egui::WidgetInfo::selected(egui::Role::Tab, true, chosen, words)
    });
    ground_fill(ui, rect, &r, chosen, radius::CONTROL);
    let hover = theme::animate(&ctx, r.id.with("hover"), r.hovered(), Motion::State);
    // This Computer's name is one of the computers', in their color.
    let ink = if chosen || line.is_some() {
        p.text
    } else {
        widgets::lerp_color(p.muted, p.text, hover)
    };
    let mark = if chosen {
        p.text
    } else {
        widgets::lerp_color(p.muted, p.text, hover)
    };
    let icon_rect = Rect::from_center_size(
        pos2(
            rect.left() + S::ROW_INSET + size::ICON_PLACE / 2.0,
            rect.center().y,
        ),
        Vec2::splat(size::ICON_PLACE),
    );
    widgets::draw_icon(ui.painter(), icon, icon_rect, mark);
    let x = rect.left() + S::ROW_INSET + size::ICON_PLACE + S::ICON_GAP;
    let room = rect.right() - S::ROW_INSET - x;
    let name = widgets::elided(ui, label, Type::Label, ink, room);
    match line {
        None => {
            ui.painter()
                .galley(pos2(x, rect.center().y - name.size().y / 2.0), name, ink);
        }
        Some((_, said)) => {
            let (a, b) = (
                theme::line(&ctx, Type::Label) - space::S0_5,
                theme::line(&ctx, Type::Caption),
            );
            let top = rect.center().y - (a + b) / 2.0;
            ui.painter()
                .galley(pos2(x, top + (a - name.size().y) / 2.0), name, ink);
            let said = widgets::elided(ui, said, Type::Caption, p.muted, room);
            ui.painter()
                .galley(pos2(x, top + a + (b - said.size().y) / 2.0), said, p.muted);
        }
    }
    widgets::focus_ring(ui, &r, rect, radius::CONTROL);
    r
}

/// A row that says something needs the person: its lamp in the icons'
/// column, and its word.
fn lamp_row(ui: &mut Ui, lamp: Lamp, word: &str) -> Response {
    let p = theme::palette(ui.ctx());
    let h = theme::density(ui.ctx()).row;
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, word));
    ground_fill(ui, rect, &r, false, radius::CONTROL);
    let x = rect.left() + S::ROW_INSET + size::ICON_PLACE / 2.0;
    widgets::paint_lamp_at(ui, pos2(x, rect.center().y), lamp);
    let x = rect.left() + S::ROW_INSET + size::ICON_PLACE + S::ICON_GAP;
    let g = widgets::elided(ui, word, Type::Label, p.text, rect.right() - space::S2 - x);
    ui.painter()
        .galley(pos2(x, rect.center().y - g.size().y / 2.0), g, p.text);
    widgets::focus_ring(ui, &r, rect, radius::CONTROL);
    r
}

/// An icon in the rail, centered in it, its name on hover at its right.
fn rail_icon(ui: &mut Ui, cell: Vec2, icon: Icon, name: &str, chosen: bool) -> Response {
    let p = theme::palette(ui.ctx());
    let (slot, _) = ui.allocate_exact_size(vec2(size::RAIL, cell.y), Sense::hover());
    let rect = Rect::from_center_size(slot.center(), cell);
    let r = ui.interact(rect, Id::unique(("rail", icon as u8)), Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, chosen, name));
    ground_fill(ui, rect, &r, chosen, radius::CONTROL);
    let hover = theme::animate(ui.ctx(), r.id.with("hover"), r.hovered(), Motion::State);
    let ink = if chosen {
        p.text
    } else {
        widgets::lerp_color(p.muted, p.text, hover)
    };
    widgets::draw_icon(
        ui.painter(),
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(R::ICON)),
        ink,
    );
    widgets::focus_ring(ui, &r, rect, radius::CONTROL);
    widgets::tooltip_right(ui, &r, name);
    r
}

/// The list fades into the ground where it goes on past an edge.
fn edges<R>(ui: &Ui, view: Rect, scrolled: &egui::scroll_area::ScrollAreaOutput<R>, fill: Color32) {
    let off = scrolled.state.clamped_offset().y;
    let past = scrolled.content_size.y - scrolled.inner_rect.height();
    for (on, top) in [(off > 0.5, true), (off < past - 0.5, false)] {
        if on {
            widgets::end_fade(ui.painter(), view, fill, top);
        }
    }
}
