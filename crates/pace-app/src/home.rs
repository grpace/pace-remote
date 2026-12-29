//! Home: the computers this device opens, and nothing else. The one used
//! last leads, its picture large; the others stand by name as picture
//! cards. Which leads, the order, the chips, what a press does and every
//! word are the shared core's (`pace_client::home`).

use crate::{
    app::App,
    fleet::{ADD_A_DEVICE, MenuAction, Row},
    pictures::Place,
    theme::{self, Type, size, space},
    widgets::{self, Button, Card, Icon},
};
use eframe::egui::{self, Id, Key, Ui, vec2};
use pace_client::{
    CardAct, ComputerCard, DeviceNow, FleetDevice, HomeChoice, HomePage,
    home::{GroupChip, OpenAll},
};

/// A search field's width beside the chips.
const SEARCH: f32 = 240.0;

impl App {
    /// What the core works the pages out from: who the devices are, how
    /// each stands, and the groups in the fleet's order.
    pub fn core_lists(&self, rows: &[Row]) -> (Vec<FleetDevice>, Vec<DeviceNow>, Vec<String>) {
        let (devices, now) = rows
            .iter()
            .map(|r| (r.device.clone(), r.now.clone()))
            .unzip();
        let groups = self
            .snap
            .iter()
            .flat_map(|s| s.groups.iter().map(|g| g.name.clone()))
            .collect();
        (devices, now, groups)
    }

    pub fn home_page(&mut self, ui: &mut Ui) {
        let rows = self.rows();
        self.type_to_search(ui);
        let (devices, now, groups) = self.core_lists(&rows);
        let page = pace_client::home::home(
            &devices,
            &now,
            &groups,
            &HomeChoice {
                group: self.home_group.clone(),
                search: self.search.clone(),
                manages: self.snap.as_ref().is_some_and(|s| s.admin),
                tries: false,
            },
        );
        let mut open_all = None;
        widgets::page_head(ui, &page.title, None, |ui| {
            if let Some(all) = &page.open_all
                && Button::secondary(&all.label)
                    .icon(Icon::SideBySide)
                    .place()
                    .show(ui)
                    .clicked()
            {
                open_all = Some(all.clone());
            }
            // An empty Home has the button under its words.
            if page.empty.is_none() {
                self.add_a_device(ui);
            }
        });
        widgets::gap(ui, space::S6);
        self.fleet_banners(ui);
        self.offline_banner(ui, page.offline.as_ref());
        self.sessions_list(ui);
        if let Some(empty) = &page.empty {
            let add = self.fleet_menu.as_ref().map(|m| m.add.clone());
            let button = (empty.add && add.as_ref().is_some_and(|a| a.enabled))
                .then(|| Button::primary(ADD_A_DEVICE).icon(Icon::Plus).place());
            if widgets::empty_state(ui, &empty.title, &empty.text, button)
                && let Some(add) = add
            {
                self.start_entry(add.flow);
            }
            return;
        }
        self.home_tools(ui, &page);
        if let Some(lead) = &page.lead {
            let id = Id::unique(("lead-card", &lead.name));
            let card = widgets::lead_card(ui, id, lead, |ctx, size| {
                self.pictures
                    .shown(ctx, &lead.name, Place::Lead, lead.picture.as_ref(), size)
            });
            self.card_asked(ui, lead, card, &rows);
            if !page.cards.is_empty() {
                widgets::gap(ui, theme::density(ui.ctx()).gap);
            }
        }
        if !page.none_found.is_empty() {
            widgets::sentence(ui, &page.none_found);
        }
        self.cards(ui, &page.cards, &rows);
        // Enter in the search field opens the first card there is.
        if std::mem::take(&mut self.search_enter)
            && let Some(first) = page.cards.first().or(page.lead.as_ref())
        {
            self.card_act(&first.name.clone(), first.press.clone());
        }
        if let Some(OpenAll { flow, .. }) = open_all {
            self.start_quiet(flow);
        }
    }

    /// Add a Device, a page's one main button.
    pub fn add_a_device(&mut self, ui: &mut Ui) {
        if let Some(add) = self.fleet_menu.as_ref().map(|m| m.add.clone())
            && Button::primary(ADD_A_DEVICE)
                .icon(Icon::Plus)
                .place()
                .disabled_because(!add.enabled, &add.why)
                .show(ui)
                .clicked()
        {
            self.start_entry(add.flow);
        }
    }

    /// The group chips and, with many computers, the search field.
    fn home_tools(&mut self, ui: &mut Ui, page: &HomePage) {
        let chips: Vec<(String, &str, bool)> = page
            .chips
            .iter()
            .map(|c: &GroupChip| (c.group.clone(), c.label.as_str(), c.chosen))
            .collect();
        let placeholder = pace_client::home::place_words().search_computers;
        let search = page.search || self.search_open;
        if let Some(group) = self.tools(ui, "home-chips", &chips, search, &placeholder) {
            self.home_group = group;
        }
    }

    /// The row between a page's head and its content: the chips at the
    /// left, the search field at the right; one under the other where they
    /// don't fit side by side. Returns the chip pressed, by its key (a
    /// group's name).
    pub fn tools(
        &mut self,
        ui: &mut Ui,
        id: &str,
        chips: &[(String, &str, bool)],
        search: bool,
        placeholder: &str,
    ) -> Option<String> {
        if chips.is_empty() && !search {
            return None;
        }
        let ctx = ui.ctx().clone();
        let full = ui.available_width();
        let field = SEARCH.min(full);
        let words = chips
            .iter()
            .map(|(_, label, _)| {
                widgets::galley(ui, *label, Type::Label, egui::Color32::PLACEHOLDER)
                    .size()
                    .x
                    + pace_brand::chips::INSET * 2.0
                    + pace_brand::chips::GAP
            })
            .sum::<f32>();
        // The chips scroll once they have half the row; under that the
        // field goes on a line of its own.
        let beside = !chips.is_empty() && (words + space::S4 + field <= full || full >= 640.0);
        let mut pressed = None;
        let height = widgets::chips_height(&ctx);
        let row = |app: &mut Self, ui: &mut Ui, width: f32, pressed: &mut Option<String>| {
            let shown: Vec<widgets::Chip> = chips
                .iter()
                .map(|(_, label, chosen)| widgets::Chip {
                    label,
                    chosen: *chosen,
                })
                .collect();
            for (r, (key, ..)) in widgets::chips(ui, id, width, &shown).iter().zip(chips) {
                if r.clicked() {
                    *pressed = Some(key.clone());
                }
                app.chip_menu(r, key);
            }
        };
        if beside && search {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S4;
                row(self, ui, full - field - space::S4, &mut pressed);
                self.page_search(ui, placeholder, field, height);
            });
        } else {
            if !chips.is_empty() {
                row(self, ui, full, &mut pressed);
                if search {
                    widgets::gap(ui, space::S2);
                }
            }
            if search {
                self.page_search(ui, placeholder, full.min(SEARCH * 1.5), height);
            }
        }
        widgets::gap(ui, space::S4);
        pressed
    }

    /// The page's search field: Escape empties it, Enter does the first
    /// thing it found.
    fn page_search(&mut self, ui: &mut Ui, placeholder: &str, width: f32, height: f32) {
        let id = Id::unique("page-search");
        let r = widgets::search_field(ui, id, &mut self.search, placeholder, width, height);
        if std::mem::take(&mut self.focus_search) {
            r.request_focus();
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
                let end = egui::text::CCursor::new(self.search.chars().count());
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(end)));
                state.store(ui.ctx(), id);
            }
        }
        if r.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.search.clear();
            self.search_open = false;
            r.surrender_focus();
        }
        self.search_enter = r.lost_focus()
            && !self.search.trim().is_empty()
            && ui.input(|i| i.key_pressed(Key::Enter));
    }

    /// Typing anywhere on Home or Fleet searches it.
    pub fn type_to_search(&mut self, ui: &Ui) {
        if self.dialog.is_some() || ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let typed: String = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Text(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect()
        });
        if !typed.trim().is_empty() {
            self.search.push_str(&typed);
            self.focus_search = true;
        }
    }

    /// The other computers, as many to a line as fit.
    fn cards(&mut self, ui: &mut Ui, cards: &[ComputerCard], rows: &[Row]) {
        use pace_brand::card as C;
        if cards.is_empty() {
            return;
        }
        let ctx = ui.ctx().clone();
        let gap = theme::density(&ctx).gap;
        let width = ui.available_width();
        // At a larger Text Size a card needs more room for its words.
        let least = C::MIN_WIDTH * theme::appearance(&ctx).text_size.kit().scale().max(1.0);
        let columns = ((width + gap) / (least + gap))
            .floor()
            .clamp(1.0, C::COLUMNS_MAX) as usize;
        let card_w = (width - gap * (columns as f32 - 1.0)) / columns as f32;
        let height = widgets::picture_card_height(&ctx, card_w);
        // A computer added fades in at its place, and the cards after it
        // slide to make room, or close over one removed (brand/README.md,
        // "Motion"), measured from the grid's top left, so a scroll moves
        // them at once.
        let origin = ui.cursor().min;
        let (new, moving) = theme::list_changes(
            &ctx,
            Id::unique("home-cards"),
            cards.iter().map(|c| c.name.clone()).collect(),
        );
        let lines = cards.len().div_ceil(columns);
        let (whole, _) = ui.allocate_exact_size(
            vec2(width, height * lines as f32 + gap * (lines as f32 - 1.0)),
            egui::Sense::hover(),
        );
        for (n, (card, new)) in cards.iter().zip(new).enumerate() {
            let at = vec2(
                (card_w + gap) * (n % columns) as f32,
                (height + gap) * (n / columns) as f32,
            );
            let slot = egui::Rect::from_min_size(whole.min + at, vec2(card_w, height));
            let id = Id::unique(("picture-card", &card.name));
            let rect = theme::slide(&ctx, id, origin, slot, moving);
            let shown = theme::arrive(&ctx, id.with("in"), new);
            // Out of sight: nothing to draw, and no picture to load.
            if !ui.is_rect_visible(rect.expand(gap)) {
                // Tab still finds it, and scrolls to it.
                let r = ui.interact(rect, id, egui::Sense::click());
                if r.gained_focus() {
                    ui.scroll_to_rect(rect, None);
                }
                continue;
            }
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            child.multiply_opacity(shown);
            let drawn = widgets::picture_card(&child, rect, id, card, |ctx, size| {
                self.pictures
                    .shown(ctx, &card.name, Place::Card, card.picture.as_ref(), size)
            });
            if drawn.whole.gained_focus() {
                child.scroll_to_rect(rect, None);
            }
            self.card_asked(&mut child, card, drawn, rows);
        }
    }

    /// Does what was pressed on a card, or chosen in its menu.
    fn card_asked(&mut self, ui: &mut Ui, card: &ComputerCard, drawn: Card, rows: &[Row]) {
        let Some(row) = rows.iter().find(|r| r.member.name == card.name) else {
            return;
        };
        let mut chosen = None;
        let anchor = drawn.more.rect;
        widgets::menu(&drawn.more).show(|ui| {
            chosen = widgets::menu_fits(ui, anchor, |ui| self.menu(ui, row));
        });
        widgets::context_menu(&drawn.whole)
            .show(|ui| chosen = chosen.take().or(self.menu(ui, row)));
        // Shift+Enter on a card is a terminal, whatever its press does.
        if drawn.whole.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) && i.modifiers.shift) {
            if row.core().why_no_shell().is_empty() {
                self.act(ui, row, Some(MenuAction::Terminal));
            }
            return;
        }
        match (chosen, drawn.act) {
            (Some(chosen), _) => self.act(ui, row, Some(chosen)),
            (None, Some(act)) => self.card_act(&card.name, act),
            (None, None) => {}
        }
    }

    /// Does what the core says a press on `name` does.
    pub fn card_act(&mut self, name: &str, act: CardAct) {
        let port = |port: u16| (port != 0).then_some(port);
        match act {
            CardAct::OpenScreen => {
                if let Some(member) = self.member(name) {
                    self.open(&member);
                }
            }
            CardAct::Show => self.show_computer(name),
            CardAct::OpenTerminal { port: at } => self.terminal(name, port(at)),
            CardAct::BrowseFiles { port: at } => self.open_files_tab(
                name,
                port(at).unwrap_or(pace_ssh::DEFAULT_PORT),
                crate::files::Start::Home,
            ),
            CardAct::Wake => self.start_quiet(pace_client::FlowKind::Wake {
                computer: name.to_owned(),
            }),
            // Said where it is seen from any page and over any tab.
            CardAct::Explain { title, text } => {
                self.notice_tone(title, text, crate::ops::Tone::Warn);
            }
            CardAct::Nothing => {}
        }
    }

    /// None of the computers answers: this device's network, most likely.
    pub fn offline_banner(&mut self, ui: &mut Ui, offline: Option<&pace_client::OfflineBanner>) {
        let Some(offline) = offline else {
            return;
        };
        let busy = self.reconnecting;
        let press = widgets::banner(
            ui,
            widgets::Tone::Attention,
            &offline.title,
            &offline.text,
            Some(if busy {
                &offline.busy_action
            } else {
                &offline.action
            }),
            false,
        );
        if press.button && !busy {
            self.reconnect_fleet();
        }
        widgets::gap(ui, space::S4);
    }
}

/// The widest Home's and Fleet's content runs.
pub const WIDE: f32 = size::PAGE_WIDE;
