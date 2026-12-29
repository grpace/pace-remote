//! The title row's strip: the computer in front, by its name, and a tab
//! for each thing open on it, then the plus that opens another there.

use super::*;
use pace_brand::strip as K;

impl App {
    /// The title row beside the sidebar, which moves the window. What is on
    /// it is drawn after the page ([`App::strip_controls`]), so Tab reaches
    /// the sidebar, then the page, then the row, as they read.
    pub fn strip_panel(&mut self, ui: &mut Ui) {
        self.work.name_shells();
        self.work.note_front();
        let p = theme::palette(ui.ctx());
        let row = egui::Panel::top("open-strip")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.ground))
            .show(ui, |ui| {
                let height = titlebar::height(ui.ctx());
                let (row, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
                row
            })
            .inner;
        self.work.strip_row = Some(row);
    }

    /// What is on the strip's row, after the page.
    pub fn strip_controls(&mut self, ctx: &egui::Context) {
        let Some(row) = self.work.strip_row.take() else {
            return;
        };
        // The row's empty parts move the window from this layer, which
        // lies over the whole row: from the panel's, beneath it, they never
        // saw a press. The area itself only hovers, so the drag zone has
        // them, and what is on the row, placed after it, takes its own.
        egui::Area::new(Id::unique("open-strip-controls"))
            .fixed_pos(row.min)
            .order(egui::Order::Middle)
            .sense(Sense::hover())
            .show(ctx, |ui| {
                ui.set_min_size(row.size());
                if titlebar::drag_zone(ui, row, "strip", &self.taps) {
                    self.work.focus_next = self.work.open;
                }
                self.strip(ui, row);
            });
    }

    /// The computer in front and its tabs, then at the right Transfers and
    /// the window's own buttons: placed first, then drawn as they read.
    pub(super) fn strip(&mut self, ui: &mut Ui, row: Rect) {
        let mut right = titlebar::controls_left(ui.ctx(), row) - space::S1;
        let transfers_r = (!self.work.transfers.jobs.is_empty()).then(|| {
            let r = Rect::from_min_size(
                pos2(
                    right - size::ICON_BUTTON,
                    row.center().y - size::ICON_BUTTON / 2.0,
                ),
                Vec2::splat(size::ICON_BUTTON),
            );
            right = r.left() - space::S1;
            r
        });
        self.strip_tabs(ui, row, right);
        // Transfers, once there are any: shows or hides its strip.
        if let Some(r) = transfers_r {
            let resp = ui.interact(r, Id::unique("strip-transfers"), Sense::click());
            let running = self.work.transfers.running();
            let name = if running > 0 {
                format!("Transfers, {running} under way")
            } else {
                "Transfers".to_owned()
            };
            IconButton::new(Icon::Download, &name)
                .place()
                .on(self.work.transfers.shown)
                .on_sunken()
                .paint(ui, r, &resp);
            if resp.clicked() {
                self.work.transfers.shown = !self.work.transfers.shown;
            }
        }
        // The window's own buttons, last.
        titlebar::controls(ui, row);
    }

    /// The name of the computer in front and its tabs, up to `right`, with
    /// the plus after them. Too many to fit: they scroll, the cut edge
    /// fades, and the plus and All Tabs stay at the track's end
    /// (brand/README.md, "Strip").
    fn strip_tabs(&mut self, ui: &mut Ui, row: Rect, right: f32) {
        let strip = self.work.strip();
        let Some(front) = self.work.in_front() else {
            return;
        };
        let p = theme::palette(ui.ctx());
        // With no sidebar beside it (a guest in no fleet), the row starts
        // at the window's edge: past a Mac's traffic lights.
        let no_sidebar = self.snap.as_ref().is_some_and(|s| s.fleet_id.is_none());
        let start = if no_sidebar {
            titlebar::row_start(ui.ctx())
        } else {
            space::S1
        };
        let guest = front.screen().is_some_and(|s| s.guest.is_some());
        let member = front.member().to_owned();
        let name = self.shown_of(member.trim_end_matches(" (Guest)"));
        // The name, which gives way first in a narrow window.
        let name_x = row.left() + start + K::NAME_LEFT;
        let room = ((right - name_x) * 0.3).clamp(48.0, 240.0);
        let g = widgets::elided(ui, &name, Type::Name, p.text, room);
        let name_r = Rect::from_min_size(pos2(name_x, row.center().y - g.size().y / 2.0), g.size());
        if g.elided {
            let r = ui.interact(name_r, Id::unique("strip-name"), Sense::hover());
            widgets::tooltip(ui, &r, &name, &[]);
        }
        ui.painter().galley(name_r.min, g, p.text);
        // A guest's computer is no computer of its own to open more on, and
        // a host-only one opens none.
        let opens = !guest
            && self
                .snap
                .as_ref()
                .is_some_and(|s| s.fleet_id.is_some() && !s.host_only);
        let button = size::ICON_BUTTON + space::S1;
        let new_w = if opens { button } else { 0.0 };
        // All Tabs, while some are out of sight (as the pass before found),
        // and where no sidebar leads to the other computers'.
        let over_key = Id::unique("open-tabs-overflow");
        let over = ui
            .ctx()
            .data(|d| d.get_temp::<bool>(over_key))
            .unwrap_or(false);
        let all = over || (no_sidebar && strip.len() < self.work.tabs.len());
        let all_w = if all { button } else { 0.0 };
        let left = name_r.right() + K::NAME_RIGHT;
        let track = Rect::from_min_max(
            pos2(left, row.top()),
            pos2((right - new_w - all_w).max(left), row.bottom()),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(track));
        let mut close = None;
        let mut pick = None;
        let mut picked = None;
        let shown = egui::ScrollArea::horizontal()
            .id_salt(("open-tabs", &member))
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            // Dragging a tab moves the tab, never the row.
            .scroll_source(egui::scroll_area::ScrollSource::MOUSE_WHEEL)
            .show(&mut child, |ui| {
                (close, pick) = self.tabs(ui, &strip);
            });
        let (content, view, offset) = (
            shown.content_size.x,
            shown.inner_rect,
            shown.state.clamped_offset().x,
        );
        let overflowing = content > track.width() + 0.5;
        if overflowing != over {
            ui.ctx().data_mut(|d| d.insert_temp(over_key, overflowing));
            ui.ctx()
                .request_discard("the open tabs outgrew their track, or fit again");
        }
        // The edge that cuts a tab fades into the row, so more reads as more.
        if offset > 0.5 {
            widgets::side_fade(ui.painter(), view, p.ground, true);
        }
        if offset + view.width() < content - 0.5 {
            widgets::side_fade(ui.painter(), view, p.ground, false);
        }
        // The plus, right after the last tab in sight: at the track's end
        // once they fill it, never scrolled away.
        let mut x = (track.left() + content - offset).min(track.right()) + space::S1;
        let at = |x: f32| {
            Rect::from_min_size(
                pos2(x, row.center().y - size::ICON_BUTTON / 2.0),
                Vec2::splat(size::ICON_BUTTON),
            )
        };
        if opens {
            let new = at(x);
            x += button;
            let new_r = ui.interact(new, Id::unique("open-new"), Sense::click());
            let words = pace_client::home::place_words().open_more;
            IconButton::new(Icon::Plus, &words)
                .on_sunken()
                .paint(ui, new, &new_r);
            widgets::menu(&new_r).show(|ui| picked = self.open_picker(ui, &member));
        }
        // All Tabs: every open tab of every computer by name, the one in
        // front checked.
        if all {
            let all = at(x);
            let all_r = ui.interact(all, Id::unique("open-all-tabs"), Sense::click());
            IconButton::new(Icon::ChevronDown, "All Tabs")
                .on_sunken()
                .paint(ui, all, &all_r);
            let titles = self.work.titles();
            let front = self.work.open.then_some(self.work.selected);
            widgets::menu(&all_r).show(|ui| {
                widgets::menu_fits(ui, all, |ui| {
                    for (i, title) in titles.iter().enumerate() {
                        let row = MenuRow::new(title).toggle(front == Some(i));
                        if widgets::menu_row(ui, row).clicked() {
                            pick = Some(i);
                            ui.close();
                        }
                    }
                });
            });
        }
        self.act_on_picked(&member, picked);
        if let Some(i) = pick {
            self.work.show(i);
        }
        if let Some((i, end)) = close {
            self.close_tab(i, end);
        }
    }

    /// Side by Side, or One at a Time. The grid is of screens: one comes to
    /// the front.
    pub fn toggle_layout(&mut self) {
        // Asked for from a page or a terminal, it is what should show now.
        self.work.layout = match self.work.layout {
            Layout::Grid if self.work.open && self.work.grid_shown() => Layout::Tabs,
            _ => Layout::Grid,
        };
        let on_screen = self
            .work
            .tabs
            .get(self.work.selected)
            .is_some_and(|t| t.kind() == Kind::Screen);
        let to = match self.work.screens().next() {
            Some((first, _)) if !on_screen => first,
            _ => self.work.selected,
        };
        self.work.show(to);
    }

    /// Opens what the plus picked on `member`.
    fn act_on_picked(&mut self, member: &str, picked: Option<Picked>) {
        let port = self
            .rows()
            .iter()
            .find(|r| r.member.name == member)
            .and_then(|r| r.ssh.flatten());
        match picked {
            Some(Picked::Screen) => {
                if let Some(member) = self.member(member) {
                    self.open(&member);
                }
            }
            Some(Picked::Terminal) => self.open_terminal_tab(member, port),
            Some(Picked::Files) => {
                self.open_files_tab(member, port.unwrap_or(pace_ssh::DEFAULT_PORT), Start::Home)
            }
            Some(Picked::Kept) => self.open_kept_shells(),
            None => {}
        }
    }

    /// The plus's menu: what else can open on `member`, then Running
    /// Terminals.
    fn open_picker(&mut self, ui: &mut Ui, member: &str) -> Option<Picked> {
        let mut picked = None;
        let rows = self.rows();
        if let Some(r) = rows.iter().find(|r| r.member.name == member) {
            let open = self.work.screen_of(member).is_some()
                || self.sessions.get(member).is_some_and(|s| !s.state.over());
            let why = r.core().why_not();
            if !open {
                let row = MenuRow::new("Screen")
                    .icon(Icon::Desktop)
                    .disabled_because(!r.status.answers(), &why);
                if widgets::menu_row(ui, row).clicked() {
                    picked = Some(Picked::Screen);
                }
            }
            let why = r.core().why_no_shell();
            let keys = app_key("T");
            let here = self
                .work
                .in_front()
                .is_some_and(|t| t.kind() == Kind::Shell);
            let row = MenuRow::new("Terminal")
                .icon(Icon::Terminal)
                .keys(if here { &keys } else { &[] })
                .disabled_because(!why.is_empty(), &why);
            if widgets::menu_row(ui, row).clicked() {
                picked = Some(Picked::Terminal);
            }
            let row = MenuRow::new("Files")
                .icon(Icon::Folder)
                .disabled_because(!why.is_empty(), &why);
            if widgets::menu_row(ui, row).clicked() {
                picked = Some(Picked::Files);
            }
            widgets::menu_divider(ui);
        }
        let running = pace_client::running_words(None).row;
        let row = MenuRow::new(&running).icon(Icon::List);
        if widgets::menu_row(ui, row).clicked() {
            picked = Some(Picked::Kept);
        }
        if widgets::menu_row(ui, MenuRow::new("Keyboard Shortcuts…").icon(Icon::Help)).clicked() {
            self.dialog = Some(Dialog::Shortcuts);
            ui.close();
        }
        if picked.is_some() {
            ui.close();
        }
        picked
    }

    /// The tabs of one computer, flat on the row: each its kind's icon and
    /// what it is, with its lamp while there is something to say. The
    /// chosen one is a block of the page's color. Under the pointer a tab
    /// has its close button at its end. Returns a tab to close (and whether
    /// to end its shell), and a tab picked.
    pub(super) fn tabs(
        &mut self,
        ui: &mut Ui,
        strip: &[usize],
    ) -> (Option<(usize, bool)>, Option<usize>) {
        let p = theme::palette(ui.ctx());
        let ctx = ui.ctx().clone();
        let row = titlebar::height(&ctx);
        let height = titlebar::tab_height(&ctx);
        // The chosen block: the page's color on the light ground, a step up
        // from the dark one, where the page and a screen's room hardly
        // differ from it.
        let block = if p.dark { p.ground_quiet } else { p.background };
        let titles = self.work.titles();
        // A delay keeps one width, so the tabs after it stay put as it
        // changes.
        let delay_w = widgets::delay_width(ui);
        struct Look {
            label: Arc<egui::Galley>,
            /// "Added Screen", while its picture is one.
            status: Option<Arc<egui::Galley>>,
            /// A slow link's delay; a good one needs no number.
            delay: Option<Arc<egui::Galley>>,
            /// The lamp, unless it is simply live.
            lamp: Option<Lamp>,
            word: &'static str,
        }
        let looks: Vec<Look> = strip
            .iter()
            .map(|i| {
                let t = &self.work.tabs[*i];
                let (lamp, word) = t.status();
                Look {
                    label: widgets::galley(ui, t.strip_label(), Type::Label, Color32::PLACEHOLDER),
                    status: t
                        .screen()
                        .and_then(Screen::added_status)
                        .map(|w| widgets::galley(ui, w, Type::Status, Color32::PLACEHOLDER)),
                    delay: t
                        .screen()
                        .filter(|_| self.work.seen(*i))
                        .and_then(Screen::slow_delay)
                        .map(|w| widgets::galley(ui, w, Type::Code, Color32::PLACEHOLDER)),
                    lamp: (lamp != Lamp::Live).then_some(lamp),
                    word,
                }
            })
            .collect();
        let widths: Vec<f32> = strip
            .iter()
            .zip(&looks)
            .map(|(i, l)| {
                let w = K::TAB_INSET * 2.0
                    + size::ICON
                    + K::ICON_GAP
                    + l.label.size().x
                    + l.status.as_ref().map_or(0.0, |s| space::S2 + s.size().x)
                    + l.delay
                        .as_ref()
                        .map_or(0.0, |d| space::S2 + d.size().x.max(delay_w))
                    + l.lamp.map_or(0.0, |_| space::S2 + size::LAMP);
                let id = self.work.tabs[*i].id;
                theme::glide(&ctx, Id::unique(("open-tab-width", id)), w)
            })
            .collect();
        let gap = K::TAB_GAP;
        let total = widths.iter().sum::<f32>() + gap * (widths.len().saturating_sub(1)) as f32;
        let (whole, _) = ui.allocate_exact_size(vec2(total, row), Sense::hover());
        let top = whole.center().y - height / 2.0;
        let mut x = whole.left();
        let (mut close, mut pick) = (None, None);
        let selected = self.work.selected;
        let grid = self.work.grid_shown();
        let several = self.work.screens().count() >= 2;
        let side_by_side = grid;
        let mut rects = Vec::new();
        let mut files_here = None;
        let mut rename = None;
        let mut pop_out = None;
        let mut capture = None;
        let mut again = None;
        let mut layout = false;
        for w in &widths {
            rects.push(Rect::from_min_size(pos2(x, top), vec2(*w, height)));
            x += w + gap;
        }
        let chosen_at = strip.iter().position(|i| *i == selected);
        // A tab newly chosen comes into view, wherever the strip was
        // scrolled; the strip is left where the person scrolled it after.
        if let Some(at) = chosen_at {
            let id = self.work.tabs[selected].id;
            let key = Id::unique("open-tabs-chosen");
            if ctx.data(|d| d.get_temp::<u64>(key)) != Some(id) {
                ui.scroll_to_rect(rects[at], None);
                ctx.data_mut(|d| d.insert_temp(key, id));
            }
        }
        // Where each tab is drawn: a new one fades in at its place, and the
        // others slide to make room or close over a closed one; another
        // computer's tabs are there at once (brand/README.md, "Motion").
        let member = strip
            .first()
            .map(|i| self.work.tabs[*i].member().to_owned())
            .unwrap_or_default();
        let (new, moving) = theme::list_changes(
            &ctx,
            Id::unique(("open-tabs", &member)),
            strip.iter().map(|i| self.work.tabs[*i].id).collect(),
        );
        // A tab dragged along the strip follows the pointer, and takes its
        // neighbor's place once it is past that one's middle.
        let pointer = ctx.pointer_latest_pos();
        let dragged = self.work.dragged.and_then(|(id, grip)| {
            let at = strip.iter().position(|i| self.work.tabs[*i].id == id)?;
            let left = (pointer?.x - grip).clamp(
                whole.left(),
                (whole.right() - rects[at].width()).max(whole.left()),
            );
            Some((at, left))
        });
        let drawn: Vec<(Rect, f32)> = strip
            .iter()
            .zip(&rects)
            .zip(new)
            .enumerate()
            .map(|(n, ((i, rect), new))| {
                let id = Id::unique(("open-tab-motion", self.work.tabs[*i].id));
                let mut at = theme::slide(&ctx, id, whole.min, *rect, moving);
                if let Some((_, left)) = dragged.filter(|(at, _)| *at == n) {
                    at = Rect::from_min_size(pos2(left, top), rect.size());
                }
                (at, theme::arrive(&ctx, id.with("in"), new))
            })
            .collect();
        if let Some(at) = chosen_at {
            let target = rects[at];
            let key = Id::unique(("open-tab-block", &member));
            let left = theme::glide(&ctx, key.with("x"), target.left() - whole.left());
            let width = theme::glide(&ctx, key.with("w"), target.width());
            let mut chosen = Rect::from_min_size(
                pos2(whole.left() + left, target.top()),
                vec2(width, target.height()),
            );
            if dragged.is_some_and(|(d, _)| d == at) {
                chosen = drawn[at].0;
            }
            ui.painter()
                .rect_filled(chosen, corner(radius::CONTROL), block);
        }

        for (n, ((i, look), (rect, fade))) in
            strip.iter().copied().zip(looks).zip(&drawn).enumerate()
        {
            let tab = &self.work.tabs[i];
            let r = ui.interact(
                *rect,
                Id::unique(("open-tab", tab.id)),
                Sense::click_and_drag(),
            );
            let mut painter = ui.painter().clone();
            painter.multiply_opacity(*fade);
            let (lamp, word) = (look.lamp.unwrap_or(Lamp::Live), look.word);
            let kind = tab.kind();
            let chosen = i == selected;
            let what = match kind {
                Kind::Screen => "Screen of",
                Kind::Files => "Files on",
                Kind::Shell => "Terminal on",
            };
            r.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::Role::Tab,
                    true,
                    chosen,
                    format!("{what} {}, {word}", tab.label),
                )
            });
            if r.drag_started_by(egui::PointerButton::Primary)
                && let Some(at) = pointer
            {
                self.work.dragged = Some((tab.id, at.x - rect.left()));
            }
            if r.clicked() {
                pick = Some(i);
            }
            if r.middle_clicked() {
                close = Some((i, false));
            }
            let kept = tab.kept_name().is_some();
            let dropped = tab.screen().is_some_and(Screen::dropped);
            let capturing = tab.screen().is_some_and(|s| s.capture);
            let w = pace_client::bar_words();
            widgets::context_menu(&r).show(|ui| {
                if kind == Kind::Shell
                    && widgets::menu_row(ui, MenuRow::new("Files Here").icon(Icon::Folder))
                        .clicked()
                {
                    files_here = Some(i);
                    ui.close();
                }
                if kind == Kind::Shell
                    && kept
                    && widgets::menu_row(
                        ui,
                        MenuRow::new(&pace_client::terminal_words(String::new()).rename)
                            .icon(Icon::Pencil),
                    )
                    .clicked()
                {
                    rename = Some(i);
                    ui.close();
                }
                if kind == Kind::Screen {
                    let keys = ["Ctrl", "Alt", "Shift", "B"];
                    let row = MenuRow::new(&w.pop_out).icon(Icon::External).keys(&keys);
                    if widgets::menu_row(ui, row).clicked() {
                        pop_out = Some((i, false));
                        ui.close();
                    }
                    let keys = ["Ctrl", "Alt", "Shift", "F"];
                    let full = pace_client::open_words().full_screen;
                    let row = MenuRow::new(&full).icon(Icon::FullScreen).keys(&keys);
                    if widgets::menu_row(ui, row).clicked() {
                        pop_out = Some((i, true));
                        ui.close();
                    }
                    if several {
                        let keys = ["Ctrl", "Alt", "Shift", "A"];
                        let (label, icon) = if side_by_side {
                            ("One at a Time", Icon::Tabs)
                        } else {
                            ("Side by Side", Icon::SideBySide)
                        };
                        let row = MenuRow::new(label).icon(icon).keys(&keys);
                        if widgets::menu_row(ui, row).clicked() {
                            layout = true;
                            ui.close();
                        }
                    }
                    widgets::menu_divider(ui);
                    let keys = ["Ctrl", "Alt", "Shift", "G"];
                    let row = MenuRow::new(&w.capture_keys).keys(&keys).check(capturing);
                    if widgets::menu_row(ui, row).clicked() {
                        capture = Some(i);
                        ui.close();
                    }
                    if dropped
                        && widgets::menu_row(ui, MenuRow::new(&w.reconnect).icon(Icon::Refresh))
                            .clicked()
                    {
                        again = Some(i);
                        ui.close();
                    }
                    widgets::menu_divider(ui);
                }
                let keys = app_key("W");
                let (label, keys): (&str, &[&str]) = match kind {
                    Kind::Screen => (&w.disconnect, &["Ctrl", "Alt", "Shift", "Q"]),
                    _ => ("Close", &keys),
                };
                let row = MenuRow::new(label).keys(keys);
                let row = if kind == Kind::Screen {
                    row.icon(Icon::Leave)
                } else {
                    row
                };
                if widgets::menu_row(ui, row).clicked() {
                    close = Some((i, false));
                    ui.close();
                }
                if kind != Kind::Shell {
                    return;
                }
                widgets::menu_divider(ui);
                let row = MenuRow::new("Close and End Terminal")
                    .danger()
                    .disabled_because(!kept, "This tab's terminal doesn't keep running");
                if widgets::menu_row(ui, row).clicked() {
                    close = Some((i, true));
                    ui.close();
                }
            });
            let close_id = Id::unique(("open-tab-close", tab.id));
            // The close button's place: the lamp's, or the tab's end.
            let slot = Rect::from_center_size(
                pos2(
                    if look.lamp.is_some() {
                        rect.right() - K::TAB_INSET - size::LAMP / 2.0
                    } else {
                        rect.right() - space::S1 - size::ICON / 2.0
                    },
                    rect.center().y,
                ),
                Vec2::splat(size::ICON + space::S0_5),
            );
            let close_r = ui.interact(slot, close_id, Sense::click());
            let hovered = (r.hovered() || close_r.hovered() || close_r.has_focus())
                && self.work.dragged.is_none();
            let hover = theme::animate(
                &ctx,
                Id::unique(("open-tab-hover", tab.id)),
                !chosen && hovered,
                Motion::State,
            );
            // Under the pointer a tab lightens, a step short of the chosen
            // one's block, so only one reads chosen.
            if hover > 0.0 {
                painter.rect_filled(
                    *rect,
                    corner(radius::CONTROL),
                    widgets::lerp_color(Color32::TRANSPARENT, p.ground_hover, hover),
                );
            }
            // In the grid every screen shows; the strip's is the one with
            // the keyboard.
            let color = if chosen || hovered { p.text } else { p.muted };
            let glyph = Rect::from_min_size(
                pos2(
                    rect.left() + K::TAB_INSET,
                    rect.center().y - size::ICON / 2.0,
                ),
                Vec2::splat(size::ICON),
            );
            widgets::draw_icon(
                &painter,
                match kind {
                    Kind::Screen => Icon::Desktop,
                    Kind::Files => Icon::Folder,
                    Kind::Shell => Icon::Terminal,
                },
                glyph,
                color,
            );
            let mut text_x = glyph.right() + K::ICON_GAP;
            let mut words = |g: Arc<egui::Galley>, ink: Color32, width: f32| {
                let at = pos2(
                    text_x + (width - g.size().x).max(0.0),
                    rect.center().y - g.size().y / 2.0,
                );
                text_x += g.size().x.max(width) + space::S2;
                painter.galley(at, g, ink);
            };
            words(look.label, color, 0.0);
            if let Some(status) = look.status {
                words(status, p.muted, 0.0);
            }
            if let Some(delay) = look.delay {
                words(delay, p.warning_text, delay_w);
            }
            let shown = theme::animate(
                &ctx,
                Id::unique(("open-tab-close-shown", tab.id)),
                hovered,
                Motion::State,
            );
            if shown < 1.0
                && let Some(lamp) = look.lamp
            {
                let mut painter_ui = ui.new_child(egui::UiBuilder::new());
                painter_ui.multiply_opacity((1.0 - shown) * fade);
                widgets::paint_lamp_changing(
                    &painter_ui,
                    Id::unique(("open-tab-motion", tab.id)),
                    slot.center(),
                    lamp,
                );
            }
            if shown > 0.0 {
                // Over the end of a label it fades out, so the two never
                // run into each other.
                let under = if chosen { block } else { p.ground_hover };
                if look.lamp.is_none() {
                    let edge = Rect::from_min_max(
                        pos2(slot.left() - space::S1, rect.top()),
                        pos2(rect.right(), rect.bottom()),
                    );
                    let mut mesh = egui::Mesh::default();
                    let (solid, clear) = (
                        under.gamma_multiply(shown),
                        Color32::from_rgba_unmultiplied(under.r(), under.g(), under.b(), 0),
                    );
                    let rest = pos2(slot.left() + space::S0_5, rect.top() + 1.0);
                    mesh.colored_vertex(pos2(edge.left(), rest.y), clear);
                    mesh.colored_vertex(rest, solid);
                    mesh.colored_vertex(pos2(rest.x, rect.bottom() - 1.0), solid);
                    mesh.colored_vertex(pos2(edge.left(), rect.bottom() - 1.0), clear);
                    mesh.add_triangle(0, 1, 2);
                    mesh.add_triangle(0, 2, 3);
                    painter.add(egui::Shape::mesh(mesh));
                    painter.rect_filled(
                        Rect::from_min_max(rest, rect.max),
                        CornerRadius {
                            ne: radius::CONTROL as u8,
                            se: radius::CONTROL as u8,
                            ..CornerRadius::ZERO
                        },
                        solid,
                    );
                }
                if close_r.hovered() {
                    painter.rect_filled(slot, corner(radius::KEY + 1.0), p.row_press);
                }
                widgets::draw_icon(
                    &painter,
                    Icon::Close,
                    slot.shrink(space::S0_5),
                    widgets::lerp_color(Color32::TRANSPARENT, color, shown),
                );
            }
            let (tip, keys): (String, Vec<&str>) = match kind {
                Kind::Screen => (
                    format!("Disconnect {}", titles[i]),
                    vec!["Ctrl", "Alt", "Shift", "Q"],
                ),
                _ if kept => (
                    format!("Close {}; its shell keeps running", titles[i]),
                    app_key("W"),
                ),
                _ => (format!("Close {}", titles[i]), app_key("W")),
            };
            close_r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &tip));
            widgets::tooltip(ui, &close_r, &tip, &keys);
            widgets::focus_ring(ui, &close_r, slot, radius::KEY);
            if close_r.clicked() {
                close = Some((i, false));
            }
            // The word for the lamp, for whoever wonders.
            let status = match tab
                .screen()
                .filter(|_| self.work.seen(i))
                .and_then(Screen::delay_words)
            {
                Some(delay) if lamp == Lamp::Live => format!("{what} {}, {delay}", tab.label),
                _ if lamp == Lamp::Live => format!("{what} {}", tab.label),
                _ => format!("{what} {}: {word}", tab.label),
            };
            // On the close button, its own says what a press does.
            if self.work.dragged.is_none() && !close_r.hovered() {
                widgets::tooltip(ui, &r, &status, &[]);
            }
            widgets::focus_ring(ui, &r, *rect, radius::CONTROL);
            let _ = n;
        }
        if let Some(i) = rename {
            let tab = &self.work.tabs[i];
            if let Some(name) = tab.kept_name() {
                let name = if pace_ssh::kept::is_given_name(&name) {
                    name
                } else {
                    String::new()
                };
                self.work.focus_rename = true;
                self.dialog = Some(Dialog::RenameShell { tab: tab.id, name });
            }
        }
        if let Some(i) = files_here {
            self.files_here(i);
        }
        if let Some((i, full)) = pop_out {
            self.pop_out(i, full);
        }
        if let Some(screen) = capture.and_then(|i| self.work.tabs.get_mut(i)?.screen_mut()) {
            screen.toggle_capture();
        }
        if let Some(i) = again {
            self.screen_again(i);
        }
        if layout {
            self.toggle_layout();
        }
        // The dragged tab past its neighbor's middle: they trade places.
        if let Some((at, left)) = dragged {
            let (own, middle) = (&rects[at], left + rects[at].width() / 2.0);
            let to = if middle > own.right() + gap && at + 1 < strip.len() {
                (middle > rects[at + 1].center().x).then_some(at + 1)
            } else if middle < own.left() - gap && at > 0 {
                (middle < rects[at - 1].center().x).then_some(at - 1)
            } else {
                None
            };
            if let Some(to) = to {
                let (a, b) = (strip[at], strip[to]);
                self.work.tabs.swap(a, b);
                if self.work.selected == a {
                    self.work.selected = b;
                } else if self.work.selected == b {
                    self.work.selected = a;
                }
                ctx.request_repaint();
            }
        }
        if !ctx.input(|i| i.pointer.any_down()) {
            self.work.dragged = None;
        }
        (close, pick)
    }
}
