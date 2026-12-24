//! The tab strip: each tab, the New menu that opens one, and the switch
//! between tabs and the grid of screens.

use super::*;

impl App {
    /// The window's top row: the tabs, New right after them, then at the
    /// right how screens are shown, Transfers and the window's own
    /// buttons. Its empty parts move the window.
    /// The open strip's row, which moves the window. What is on it is
    /// drawn after the page ([`App::strip_controls`]), so Tab reaches the
    /// sidebar, then the page, then the row, as they read.
    pub fn strip_panel(&mut self, ui: &mut Ui) {
        self.work.name_shells();
        let p = theme::palette(ui.ctx());
        let row = egui::Panel::top("open-strip")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.sunken))
            .show(ui, |ui| {
                let height = titlebar::height(ui.ctx());
                let (row, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
                row
            })
            .inner;
        self.work.strip_row = Some(row);
    }

    /// What is on the open strip's row, after the page.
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

    /// The tabs, and the strip's buttons at the right: placed first, then
    /// drawn as they read, the window's own buttons last.
    pub(super) fn strip(&mut self, ui: &mut Ui, row: Rect) {
        let mut right = titlebar::controls_left(ui.ctx(), row) - space::S1;
        let slot = |right: &mut f32| {
            let r = Rect::from_min_size(
                pos2(
                    *right - size::ICON_BUTTON,
                    row.center().y - size::ICON_BUTTON / 2.0,
                ),
                Vec2::splat(size::ICON_BUTTON),
            );
            *right = r.left() - space::S1;
            r
        };
        let palette_r = slot(&mut right);
        let transfers_r = (!self.work.transfers.jobs.is_empty()).then(|| slot(&mut right));
        let layout_r = (self.work.screens().count() >= 2).then(|| slot(&mut right));
        self.strip_tabs(ui, row, right);
        // How screens are shown, once there are two: one button, on while
        // they are side by side.
        if let Some(r) = layout_r {
            let side_by_side = self.work.layout == Layout::Grid;
            let name = if side_by_side {
                "One at a Time"
            } else {
                "Show All Side by Side"
            };
            let resp = ui.interact(r, Id::unique("strip-layout"), Sense::click());
            IconButton::new(Icon::Grid, name)
                .keys(&["Ctrl", "Alt", "Shift", "A"])
                .on(side_by_side)
                .on_sunken()
                .paint(ui, r, &resp);
            if resp.clicked() {
                self.toggle_layout();
            }
        }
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
                .on(self.work.transfers.shown)
                .on_sunken()
                .paint(ui, r, &resp);
            if resp.clicked() {
                self.work.transfers.shown = !self.work.transfers.shown;
            }
        }
        // The Command Palette, always: the way in from a terminal or a
        // screen, where Ctrl+K belongs to the computer. Its tooltip gives
        // the key that works where the person is.
        {
            let r = palette_r;
            let resp = ui.interact(r, Id::unique("strip-palette"), Sense::click());
            let in_front = self
                .work
                .tabs
                .get(self.work.selected)
                .filter(|_| self.work.open)
                .map(|t| t.kind());
            let keys: Vec<&str> = match in_front {
                Some(Kind::Screen) => vec!["Ctrl", "Alt", "Shift", "K"],
                Some(Kind::Shell) => app_key("K"),
                _ => vec![widgets::command_key(), "K"],
            };
            IconButton::new(Icon::Search, "Command Palette")
                .keys(&keys)
                .on_sunken()
                .paint(ui, r, &resp);
            if resp.clicked() {
                self.open_palette();
            }
        }
        // The window's own buttons, last.
        titlebar::controls(ui, row);
    }

    /// The open tabs between the row's start and `right`, with New after
    /// them. Too many to fit: they scroll, the cut edge fades, and New and
    /// All Tabs stay at the track's end (brand/README.md, "Tab Strip").
    fn strip_tabs(&mut self, ui: &mut Ui, row: Rect, right: f32) {
        // With no sidebar beside it (a guest in no fleet), the row starts
        // at the window's edge: past a Mac's traffic lights.
        let no_sidebar = self.snap.as_ref().is_some_and(|s| s.fleet_id.is_none());
        let start = if no_sidebar {
            titlebar::row_start(ui.ctx())
        } else {
            space::S1
        };
        // A guest in no fleet has no computers of its own to open: no New.
        // Nor has a host-only one.
        let fleet = self
            .snap
            .as_ref()
            .is_some_and(|s| s.fleet_id.is_some() && !s.host_only);
        let button = size::ICON_BUTTON + space::S1;
        let new_w = if fleet { button } else { 0.0 };
        // All Tabs, while some are out of sight (as the pass before found).
        let over_key = Id::unique("open-tabs-overflow");
        let over = ui
            .ctx()
            .data(|d| d.get_temp::<bool>(over_key))
            .unwrap_or(false);
        let all_w = if over { button } else { 0.0 };
        let track = Rect::from_min_max(
            pos2(row.left() + start, row.top()),
            pos2(
                (right - new_w - all_w).max(row.left() + start),
                row.bottom(),
            ),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(track));
        let mut close = None;
        let mut pick = None;
        let mut picked = None;
        let shown = egui::ScrollArea::horizontal()
            .id_salt("open-tabs")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            // Dragging the row moves the window, never the tabs.
            .scroll_source(egui::scroll_area::ScrollSource::MOUSE_WHEEL)
            .show(&mut child, |ui| {
                (close, pick) = self.tabs(ui);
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
        let p = theme::palette(ui.ctx());
        if offset > 0.5 {
            side_fade(ui.painter(), view, p.sunken, true);
        }
        if offset + view.width() < content - 0.5 {
            side_fade(ui.painter(), view, p.sunken, false);
        }
        // New, right after the last tab in sight: at the track's end once
        // they fill it, never scrolled away.
        let mut x = (track.left() + content - offset).min(track.right()) + space::S1;
        let at = |x: f32| {
            Rect::from_min_size(
                pos2(x, row.center().y - size::ICON_BUTTON / 2.0),
                Vec2::splat(size::ICON_BUTTON),
            )
        };
        if fleet {
            let new = at(x);
            x += button;
            let new_r = ui.interact(new, Id::unique("open-new"), Sense::click());
            IconButton::new(Icon::Plus, "New Screen, Terminal or Files")
                .on_sunken()
                .paint(ui, new, &new_r);
            widgets::menu(&new_r).show(|ui| picked = self.host_picker(ui));
        }
        // All Tabs: every open tab by name, the one in front checked.
        if over {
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
        self.act_on_picked(picked);
        if let Some(i) = pick {
            self.work.show(i);
        }
        if let Some((i, end)) = close {
            self.close_tab(i, end);
        }
    }

    /// One at a Time, or Show All Side by Side. The grid is of screens:
    /// one comes to the front.
    fn toggle_layout(&mut self) {
        self.work.layout = match self.work.layout {
            Layout::Tabs => Layout::Grid,
            Layout::Grid => Layout::Tabs,
        };
        let on_screen = self
            .work
            .tabs
            .get(self.work.selected)
            .is_some_and(|t| t.kind() == Kind::Screen);
        let to = match self.work.screens().next() {
            Some((first, _)) if !on_screen || !self.work.open => first,
            _ => self.work.selected,
        };
        self.work.show(to);
    }

    /// Opens what New picked.
    fn act_on_picked(&mut self, picked: Option<Picked>) {
        match picked {
            Some(Picked::Screen(member)) => {
                if let Some(member) = self.member(&member) {
                    self.open(&member);
                }
            }
            Some(Picked::Computer(member, port)) => self.open_terminal_tab(&member, port),
            Some(Picked::Files(member, port)) => {
                self.open_files_tab(&member, port.unwrap_or(pace_ssh::DEFAULT_PORT), Start::Home)
            }
            Some(Picked::Kept) => self.open_kept_shells(),
            None => {}
        }
    }

    /// The New menu: the fleet's computers, the ones that answer first,
    /// each as a screen, a terminal and its files; then Running Terminals.
    fn host_picker(&mut self, ui: &mut Ui) -> Option<Picked> {
        let mut rows: Vec<_> = self
            .rows()
            .into_iter()
            .filter(|r| r.computer && !r.me)
            .collect();
        let rank = |s: Status| match s {
            s if s.in_session() => 0,
            Status::Ready | Status::InUse => 0,
            Status::Online | Status::Checking | Status::Unknown => 1,
            _ => 2,
        };
        // Stable: the fleet's own order within each group.
        rows.sort_by_key(|r| (rank(r.status), r.ssh == Some(None)));
        let current = self
            .work
            .tabs
            .get(self.work.selected)
            .filter(|t| t.kind() == Kind::Shell)
            .map(|t| t.member().to_owned());
        let mut picked = None;
        if rows.is_empty() {
            let p = theme::palette(ui.ctx());
            ui.add_space(space::S1);
            widgets::text(ui, "No computers in your fleet yet.", Type::Small, p.muted);
            ui.add_space(space::S1);
        }
        for r in &rows {
            let name = &r.member.name;
            // One verb for a screen, as every menu and the palette say it;
            // one already open here is shown, not opened again.
            let open_here = self.work.screen_of(name).is_some()
                || self.sessions.get(name).is_some_and(|s| !s.state.over());
            let label = if open_here {
                format!("Show {}", r.member.shown())
            } else {
                format!("Open {}", r.member.shown())
            };
            let ready = r.status.answers() || r.status.in_session();
            let row = MenuRow::new(&label)
                .icon(Icon::Desktop)
                .disabled_because(!ready, "It isn't ready to open.");
            if widgets::menu_row(ui, row).clicked() {
                picked = Some(Picked::Screen(name.clone()));
                ui.close();
            }
        }
        if !rows.is_empty() {
            widgets::menu_divider(ui);
        }
        let here = app_key("T");
        for r in &rows {
            let name = &r.member.name;
            let off = r.ssh == Some(None);
            let keys: &[&str] = if current.as_deref() == Some(name.as_str()) {
                &here
            } else {
                &[]
            };
            let why = format!("SSH is off on {}", r.member.shown());
            let label = format!("Terminal on {}", r.member.shown());
            let row = MenuRow::new(&label)
                .icon(Icon::Terminal)
                .keys(keys)
                .disabled_because(off, &why);
            if widgets::menu_row(ui, row).clicked() {
                picked = Some(Picked::Computer(name.clone(), r.ssh.flatten()));
                ui.close();
            }
        }
        // The same computers' files.
        if !rows.is_empty() {
            widgets::menu_divider(ui);
        }
        for r in &rows {
            let name = &r.member.name;
            let off = r.ssh == Some(None);
            let why = format!("SSH and Files are off on {}", r.member.shown());
            let label = pace_client::files_words(r.member.shown().to_owned()).title;
            let row = MenuRow::new(&label)
                .icon(Icon::Folder)
                .disabled_because(off, &why);
            if widgets::menu_row(ui, row).clicked() {
                picked = Some(Picked::Files(name.clone(), r.ssh.flatten()));
                ui.close();
            }
        }
        widgets::menu_divider(ui);
        if widgets::menu_row(
            ui,
            MenuRow::new(&pace_client::running_words(None).row).icon(Icon::List),
        )
        .clicked()
        {
            picked = Some(Picked::Kept);
            ui.close();
        }
        if widgets::menu_row(ui, MenuRow::new("Command Palette…").icon(Icon::Search)).clicked() {
            self.open_palette();
            ui.close();
        }
        if widgets::menu_row(ui, MenuRow::new("Keyboard Shortcuts…").icon(Icon::Help)).clicked() {
            self.dialog = Some(Dialog::Shortcuts);
            ui.close();
        }
        picked
    }

    /// The tabs, flat on the row: each its kind's icon, the computer's
    /// name, the delay when the link is slow, and its lamp, which the
    /// close button replaces under the pointer. The chosen tab is a block
    /// of the surface color; the others are their label alone. New sits
    /// right after the last one. Returns a tab to close (and whether to
    /// end its shell), a tab picked, and what New picked.
    pub(super) fn tabs(&mut self, ui: &mut Ui) -> (Option<(usize, bool)>, Option<usize>) {
        let p = theme::palette(ui.ctx());
        let ctx = ui.ctx().clone();
        let row = titlebar::height(&ctx);
        let height = titlebar::tab_height(&ctx);
        let titles = self.work.titles();
        let labels: Vec<_> = titles
            .iter()
            .map(|t| widgets::galley(ui, t, Type::Label, Color32::PLACEHOLDER))
            .collect();
        let delays: Vec<_> = self
            .work
            .tabs
            .iter()
            .map(|t| {
                t.screen()
                    .and_then(Screen::slow_delay)
                    .map(|words| widgets::galley(ui, words, Type::Code, Color32::PLACEHOLDER))
            })
            .collect();
        // "Added Screen" beside the name while its picture is one.
        let statuses: Vec<_> = self
            .work
            .tabs
            .iter()
            .map(|t| {
                t.screen()
                    .and_then(Screen::added_status)
                    .map(|words| widgets::galley(ui, words, Type::Status, Color32::PLACEHOLDER))
            })
            .collect();
        // A delay keeps one width, so the tabs after it stay put as it
        // changes.
        let delay_w = widgets::delay_width(ui);
        // Each tab: 8, the icon (16), 8, the name, 8 and its status and
        // the delay when it has them, 8, the lamp or close button (16), 4.
        let widths: Vec<f32> = labels
            .iter()
            .zip(&delays)
            .zip(&statuses)
            .map(|((g, d), status)| {
                space::S2
                    + size::ICON
                    + space::S2
                    + g.size().x
                    + status.as_ref().map_or(0.0, |s| space::S2 + s.size().x)
                    + d.as_ref()
                        .map_or(0.0, |d| space::S2 + d.size().x.max(delay_w))
                    + space::S2
                    + size::ICON
                    + space::S1
            })
            .collect();
        let gap = space::S1;
        let total = widths.iter().sum::<f32>() + gap * (widths.len().saturating_sub(1)) as f32;
        let (whole, _) = ui.allocate_exact_size(vec2(total, row), Sense::hover());
        let top = whole.center().y - height / 2.0;
        let track = Rect::from_min_size(pos2(whole.left(), top), vec2(total, height));
        let mut x = track.left();
        let (mut close, mut pick) = (None, None);
        let selected = self
            .work
            .selected
            .min(self.work.tabs.len().saturating_sub(1));
        // While a page is in front no tab is the chosen one.
        let front = self.work.open && !self.work.tabs.is_empty();
        let grid = self.work.grid_shown();
        let several = self.work.screens().count() >= 2;
        let side_by_side = self.work.layout == Layout::Grid;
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
        // A tab newly chosen comes into view, wherever the strip was
        // scrolled; the strip is left where the person scrolled it after.
        if front && let Some(tab) = self.work.tabs.get(selected) {
            let key = Id::unique("open-tabs-chosen");
            if ctx.data(|d| d.get_temp::<u64>(key)) != Some(tab.id) {
                ui.scroll_to_rect(rects[selected], None);
                ctx.data_mut(|d| d.insert_temp(key, tab.id));
            }
        }
        // Where each tab is drawn: a new one fades in at its place, and the
        // others slide to make room or close over a closed one
        // (brand/README.md, "Motion").
        let (new, moving) = theme::list_changes(
            &ctx,
            Id::unique("open-tabs"),
            self.work.tabs.iter().map(|t| t.id).collect(),
        );
        let drawn: Vec<(Rect, f32)> = self
            .work
            .tabs
            .iter()
            .zip(&rects)
            .zip(new)
            .map(|((tab, rect), new)| {
                let id = Id::unique(("open-tab-motion", tab.id));
                (
                    theme::slide(&ctx, id, whole.min, *rect, moving),
                    theme::arrive(&ctx, id.with("in"), new),
                )
            })
            .collect();
        if front {
            let target = rects[selected];
            let left = theme::glide(&ctx, Id::unique("open-tab-x"), target.left());
            let width = theme::glide(&ctx, Id::unique("open-tab-w"), target.width());
            let chosen =
                Rect::from_min_size(pos2(left, target.top()), vec2(width, target.height()));
            ui.painter()
                .rect_filled(chosen, corner(radius::CONTROL), p.surface);
        }

        for (i, ((((tab, (rect, fade)), g), delay), status)) in self
            .work
            .tabs
            .iter()
            .zip(&drawn)
            .zip(labels)
            .zip(delays)
            .zip(statuses)
            .enumerate()
        {
            let r = ui.interact(*rect, Id::unique(("open-tab", tab.id)), Sense::click());
            let mut painter = ui.painter().clone();
            painter.multiply_opacity(*fade);
            let (lamp, word) = tab.status();
            let kind = tab.kind();
            let chosen = front && i == selected;
            // In the grid every screen shows: the one with the keyboard is
            // the chosen tab, the others keep their label in the text color.
            let showing = front && grid && kind == Kind::Screen && !chosen;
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
                            ("Show All Side by Side", Icon::Grid)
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
            // The lamp's place at the tab's right, which close takes.
            let slot = Rect::from_center_size(
                pos2(rect.right() - space::S1 - size::ICON / 2.0, rect.center().y),
                Vec2::splat(size::ICON),
            );
            let close_r = ui.interact(slot, Id::unique(("open-tab-close", tab.id)), Sense::click());
            let hovered = r.hovered() || close_r.hovered();
            let hover = theme::animate(
                &ctx,
                Id::unique(("open-tab-hover", tab.id)),
                !chosen && hovered,
                Motion::State,
            );
            // Under the pointer a tab takes the row-hover fill, a step
            // short of the chosen tab's surface, so only one reads chosen.
            if hover > 0.0 {
                painter.rect_filled(
                    *rect,
                    corner(radius::CONTROL),
                    widgets::lerp_color(Color32::TRANSPARENT, p.row_hover, hover),
                );
            }
            let color = if chosen {
                p.accent_text
            } else if hovered || showing {
                p.text
            } else {
                p.muted
            };
            let glyph = Rect::from_min_size(
                pos2(rect.left() + space::S2, rect.center().y - size::ICON / 2.0),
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
            let text_x = glyph.right() + space::S2;
            let mut name_w = g.size().x;
            painter.galley(
                pos2(text_x, rect.center().y - g.size().y / 2.0),
                g.clone(),
                color,
            );
            if let Some(status) = status {
                let at = text_x + name_w + space::S2;
                name_w += space::S2 + status.size().x;
                painter.galley(
                    pos2(at, rect.center().y - status.size().y / 2.0),
                    status,
                    p.muted,
                );
            }
            // A slow link says so here; a good one needs no number.
            if let Some(d) = delay {
                painter.galley(
                    pos2(
                        text_x + name_w + space::S2 + (delay_w - d.size().x).max(0.0),
                        rect.center().y - d.size().y / 2.0,
                    ),
                    d,
                    p.warning_text,
                );
            }
            let shown = theme::animate(
                &ctx,
                Id::unique(("open-tab-close-shown", tab.id)),
                hovered,
                Motion::State,
            );
            if shown < 1.0 {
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
                if close_r.hovered() {
                    painter.rect_filled(slot, corner(radius::KEY), p.row_hover);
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
            if close_r.clicked() {
                close = Some((i, false));
            }
            // The word for the lamp, for whoever wonders.
            let status = match tab.screen().and_then(Screen::delay_words) {
                Some(delay) if lamp == Lamp::Live => format!("{what} {}, {delay}", tab.label),
                _ if lamp == Lamp::Live => format!("{what} {}", tab.label),
                _ => format!("{what} {}: {word}", tab.label),
            };
            widgets::tooltip(ui, &r, &status, &[]);
            widgets::focus_ring(ui, &r, *rect, radius::CONTROL);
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
        (close, pick)
    }
}

/// A 24-point fade from `fill` over the left or right edge of `view`: a
/// strip that scrolls sideways has more past that edge.
fn side_fade(painter: &egui::Painter, view: Rect, fill: Color32, left: bool) {
    const FADE: f32 = 24.0;
    let (edge, inside) = if left {
        (view.left(), view.left() + FADE)
    } else {
        (view.right(), view.right() - FADE)
    };
    let clear = Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), 0);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(pos2(edge, view.top()), fill);
    mesh.colored_vertex(pos2(inside, view.top()), clear);
    mesh.colored_vertex(pos2(inside, view.bottom()), clear);
    mesh.colored_vertex(pos2(edge, view.bottom()), fill);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}
