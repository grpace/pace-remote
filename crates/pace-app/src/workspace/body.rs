//! What a tab shows below the strip: a screen, the grid of screens, a
//! terminal or a computer's files.

use super::*;
use pace_network::lock::Locked;

impl App {
    /// Reconnect, from a screen's tab: tries now, or opens it again.
    pub(super) fn screen_again(&mut self, index: usize) {
        let Some(screen) = self.work.tabs.get_mut(index).and_then(|t| t.screen_mut()) else {
            return;
        };
        match screen.reconnect() {
            Some(screen::Act::Again { take_over, wake }) => {
                let (name, second) = (screen.member.clone(), screen.second_screen);
                if let Some(member) = self.member(&name) {
                    self.open_screen_as(&member, take_over, second, wake);
                    self.work.show(index);
                }
            }
            Some(screen::Act::Close) => self.close_tab(index, false),
            _ => {}
        }
    }

    /// What the tab chosen shows, in the page's place.
    pub fn tab_body(&mut self, ui: &mut Ui) {
        let p = theme::palette(ui.ctx());
        // Right under the strip, out to the window's edges.
        let whole = ui.available_rect_before_wrap();
        self.work.selected = self.work.selected.min(self.work.tabs.len() - 1);
        let index = self.work.selected;
        let kind = self.work.tabs[index].kind();
        // Transfers docks at the bottom, and the tab reflows above it.
        let strip = (self.work.transfers.shown
            && !self.work.transfers.jobs.is_empty()
            && kind != Kind::Screen)
            .then(|| {
                let h = files_view::transfers_height(
                    ui.ctx(),
                    self.work.transfers.is_unfolded(),
                    whole.height(),
                );
                let dock = whole.shrink(space::S2);
                Rect::from_min_max(pos2(dock.left(), dock.bottom() - h), dock.max)
            });
        let rect = match strip {
            Some(s) => Rect::from_min_max(whole.min, pos2(whole.right(), s.top() - space::S2)),
            None => whole,
        };
        // A screen alone sits on the viewer's dark ground in both themes.
        // Tiles and everything else sit on the sunken surface.
        // The file list sits on the page's ground, as a page does; a
        // terminal on its own (the sunken surface), with the content
        // panel's edge drawn so its corner still shows beside the sidebar.
        let ground = match kind {
            Kind::Screen if !self.work.grid_shown() => theme::terminal(true).background,
            Kind::Files => p.background,
            _ => p.sunken,
        };
        // In Full Screen it reaches the screen's corners.
        let corner = if self.work.full.is_some() {
            egui::CornerRadius::ZERO
        } else {
            titlebar::BODY_CORNER
        };
        ui.painter().rect_filled(rect, corner, ground);
        if kind == Kind::Shell {
            ui.painter().rect_stroke(
                rect,
                titlebar::BODY_CORNER,
                Stroke::new(size::BORDER, p.border),
                egui::StrokeKind::Inside,
            );
        }
        let busy = self.dialog.is_some() || self.question.is_some();
        self.work.files_focused = false;
        match kind {
            Kind::Screen => self.screens_body(ui, rect, busy),
            Kind::Files | Kind::Shell => {
                // A closed SSH port means SSH is off, or nothing of ours runs
                // there: the fleet's last check of that computer tells which.
                let member = self.work.tabs[index].member().to_owned();
                let checked = self
                    .rows()
                    .into_iter()
                    .find(|r| r.member.name == member)
                    .map(|r| (r.status, r.ssh));
                match kind {
                    Kind::Files => self.files_body(ui, index, rect, busy, checked),
                    Kind::Shell => {
                        let meta = !cfg!(target_os = "macos") || self.settings.option_as_meta;
                        let action = terminal(ui, &mut self.work, index, rect, busy, checked, meta);
                        match action {
                            Some(Pressed::Reconnect) => self.reconnect_tab(index),
                            Some(Pressed::Close) => self.close_tab(index, false),
                            Some(Pressed::TakeSize) => {
                                if let Body::Shell(s) = &self.work.tabs[index].body {
                                    s.take_size();
                                }
                            }
                            None => {}
                        }
                    }
                    Kind::Screen => unreachable!(),
                }
            }
        }
        if let Some(strip) = strip {
            let folder = home_short(&self.download_dir());
            let jobs = self.work.transfers.jobs.clone();
            let unfolded = self.work.transfers.is_unfolded();
            match files_view::transfers_strip(ui, &jobs, strip, &folder, unfolded) {
                Some(TransferPress::Cancel(id)) => {
                    if let Some(j) = jobs.iter().find(|j| j.id == id) {
                        j.cancel();
                    }
                }
                Some(TransferPress::Retry(id)) => self.work.transfers.retry(self.rt.handle(), id),
                Some(TransferPress::Show(path)) => show_in_folder(&path),
                Some(TransferPress::Clear) => self.work.transfers.clear_finished(),
                Some(TransferPress::Close) => self.work.transfers.shown = false,
                Some(TransferPress::Fold(open)) => self.work.transfers.unfolded = Some(open),
                Some(TransferPress::Change) => self.pick(files_view::Pick::DownloadsFolder),
                None => {}
            }
        }
        ui.allocate_rect(whole, Sense::hover());
    }

    /// The screens: the one chosen alone, or every one in a tile under
    /// its label. Says where each picture is, for the pointer, and which has
    /// the keyboard.
    fn screens_body(&mut self, ui: &mut Ui, rect: Rect, busy: bool) {
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        let ppp = ctx.pixels_per_point();
        let selected = self.work.selected;
        let focus = std::mem::take(&mut self.work.focus_next) && !busy;
        let grid = self.work.grid_shown();
        let shown: Vec<usize> = if grid {
            self.work.screens().map(|(i, _)| i).collect()
        } else {
            vec![selected]
        };
        // As near a square of tiles as the count allows, wider than tall.
        let columns = (1..).find(|c| c * c >= shown.len()).unwrap_or(1);
        let rows = shown.len().div_ceil(columns);
        let gap = space::S2;
        // Tiles, and a screen alone, keep 8 from the edges, as a page's
        // content does; in Full Screen the picture is all there is.
        let full =
            self.work.full.is_some() || ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let inner = if grid || !full {
            rect.shrink(space::S2)
        } else {
            rect
        };
        let tile = vec2(
            (inner.width() - gap * (columns as f32 - 1.0)) / columns as f32,
            (inner.height() - gap * (rows as f32 - 1.0)) / rows as f32,
        );
        let caption_h = space::S6 + space::S1;
        // Pictures of different shapes in one row share a top, the tallest
        // one's, so their labels stand on one line.
        let room_h = tile.y - caption_h;
        let mut row_h = vec![0.0f32; rows];
        if grid {
            for (n, &index) in shown.iter().enumerate() {
                if let Some(screen) = self.work.tabs[index].screen() {
                    let room = Rect::from_min_size(inner.min, vec2(tile.x, room_h));
                    let h = screen.fitted(room, ppp).height();
                    row_h[n / columns] = row_h[n / columns].max(h);
                }
            }
        }
        let pointer = ctx.pointer_hover_pos();
        let window_focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let menu_open = egui::Popup::is_any_open(&ctx);
        let mut acts = Vec::new();
        let mut target = input::Target::default();
        let mut dropped = None;
        for (n, &index) in shown.iter().enumerate() {
            let cell = Rect::from_min_size(
                pos2(
                    inner.left() + (tile.x + gap) * (n % columns) as f32,
                    inner.top() + (tile.y + gap) * (n / columns) as f32,
                ),
                tile,
            );
            let active = index == selected;
            let tab_id = self.work.tabs[index].id;
            let Some(screen) = self.work.tabs[index].screen_mut() else {
                continue;
            };
            // In a tile the label sits right above the picture, wherever
            // the picture's shape puts it.
            let area = if grid {
                let room = Rect::from_min_max(pos2(cell.left(), cell.top() + caption_h), cell.max);
                let fitted = screen.fitted(room, ppp);
                let top = room.top() + ((room_h - row_h[n / columns]) / 2.0).max(0.0);
                fitted.translate(vec2(0.0, top - fitted.top()))
            } else {
                cell
            };
            let drawn = screen.show(ui, area, focus && active, !grid);
            if let Some(act) = drawn.act {
                acts.push((index, act));
            }
            if grid {
                let label = Rect::from_min_max(
                    pos2(area.left(), area.top() - caption_h),
                    pos2(area.right(), area.top()),
                );
                let on_tile = pointer.is_some_and(|at| cell.contains(at));
                if let Some(act) = screen.caption(ui, label, on_tile) {
                    acts.push((index, act));
                }
            }
            // Each tile has its Session Bar, as a screen alone does: its
            // monitors, sound, Statistics and More without leaving the
            // grid.
            let (act, bar) = screen.hover_bar(ui, area);
            if let Some(act) = act {
                acts.push((index, act));
            }
            target.over.extend(bar.map(|r| {
                [
                    r.left() * ppp,
                    r.top() * ppp,
                    r.width() * ppp,
                    r.height() * ppp,
                ]
            }));
            // The one with the keyboard, outlined among the others.
            if grid && active {
                ui.painter().rect_stroke(
                    area.expand(1.0),
                    corner(radius::KEY),
                    Stroke::new(2.0, p.accent),
                    StrokeKind::Outside,
                );
            }
            if drawn.pressed && !active {
                self.work.selected = index;
                self.work.focus_next = true;
            }
            let Some(session) = screen.session.clone() else {
                continue;
            };
            let live = screen.live();
            if let Some(picture) = drawn.picture {
                // Files dropped on a picture go to that computer.
                if drawn.hovered || ctx.pointer_latest_pos().is_some_and(|at| area.contains(at)) {
                    let files: Vec<PathBuf> = ctx.input(|i| {
                        i.raw
                            .dropped_files
                            .iter()
                            .map(|f| f.path().to_path_buf())
                            .filter(|p| !p.as_os_str().is_empty())
                            .collect()
                    });
                    if !files.is_empty() {
                        dropped = Some((index, files));
                    }
                }
                // The remote pointer's shape, at the size the picture is
                // shown at.
                if drawn.hovered
                    && live
                    && let Some((image, serial)) = screen.pointer()
                {
                    let scale = screen.scale(picture, ppp);
                    let wear = (tab_id, serial, (scale * 100.0).round() as u32);
                    if self.work.worn != Some(wear) {
                        self.work.worn = Some(wear);
                        self.taps.set_pointer(screen::worn(image, scale));
                    }
                    target.wears = true;
                }
                // What a touchscreen's gestures draw over this picture.
                if let Some(marks) = self.taps.touch_marks(tab_id) {
                    screen::draw_touch_marks(ui.ctx(), &marks, ppp);
                }
                target.tiles.push(input::Tile {
                    id: tab_id,
                    session: session.clone(),
                    rect: [
                        picture.left() * ppp,
                        picture.top() * ppp,
                        picture.width() * ppp,
                        picture.height() * ppp,
                    ],
                    view: {
                        let view = drawn.view.unwrap_or(picture);
                        [
                            view.left() * ppp,
                            view.top() * ppp,
                            view.width() * ppp,
                            view.height() * ppp,
                        ]
                    },
                    live,
                    pad: screen.pad.as_ref().map(|pad| input::TilePad {
                        pad: pad.clone(),
                        area: [
                            area.left() * ppp,
                            area.top() * ppp,
                            area.width() * ppp,
                            area.height() * ppp,
                        ],
                        ppp,
                    }),
                });
                // The touch controller's edit bar is the app's, and so are
                // a notice over the picture, the bar's handle and the
                // picture state's chip: a click there never reaches the
                // computer.
                target.over.extend(screen.own_rects().map(|r| {
                    [
                        r.left() * ppp,
                        r.top() * ppp,
                        r.width() * ppp,
                        r.height() * ppp,
                    ]
                }));
            }
            let has_keyboard = ctx.memory(|m| m.has_focus(screen.widget()));
            // Not while it first connects: the keys are the app's then,
            // Escape its Cancel.
            if active
                && has_keyboard
                && window_focused
                && !busy
                && !menu_open
                && !screen.connecting()
            {
                target.keys = Some(input::Keys {
                    id: tab_id,
                    session,
                    live,
                    capture: screen.capture,
                    mouse_locked: screen.mouse_locked,
                });
            }
        }
        // The pointer left the pictures: the app's own again.
        if !target.wears && self.work.worn.take().is_some() {
            self.taps.set_pointer(input::Pointer::Own);
        }
        target.blocked = busy || menu_open;
        self.work.target = target;
        if let Some((index, files)) = dropped
            && let Some(screen) = self.work.tabs[index].screen_mut()
        {
            screen.send_files(files);
        }
        // One at a time: an act may move the tabs under the others.
        if let Some((index, act)) = acts.into_iter().next() {
            match act {
                screen::Act::Disconnect => {
                    let member = self.work.tabs[index].member().to_owned();
                    let guest = member.ends_with(" (Guest)");
                    self.close_tab(index, false);
                    // A way back from a Disconnect pressed by mistake.
                    if !guest {
                        let mut notice = crate::app::Notice::new(
                            format!("Disconnected from {}", self.shown_of(&member)),
                            "",
                            crate::ops::Tone::Good,
                        );
                        notice.action = Some((
                            "Open Again".to_owned(),
                            crate::app::NoticeAction::OpenAgain(member),
                        ));
                        self.push_notice(notice);
                    }
                }
                screen::Act::PopOut { full } => self.pop_out(index, full),
                screen::Act::ShowAlone => {
                    self.work.layout = Layout::Tabs;
                    self.work.show(index);
                }
                screen::Act::Guests => {
                    let computer = self.work.tabs[index].member().to_owned();
                    self.start_flow(pace_client::FlowKind::InviteGuest { computer });
                }
                // The tab asks the computer itself.
                screen::Act::TryAgain => {}
                // A guest's tab opens again as it opened: with its invite.
                screen::Act::Again { .. }
                    if self.work.tabs[index]
                        .screen()
                        .is_some_and(|s| s.guest.is_some()) =>
                {
                    let screen = self.work.tabs[index].screen();
                    if let Some((computer, Some((link, name)))) =
                        screen.map(|s| (s.member.clone(), s.guest.clone()))
                    {
                        let computer = computer.trim_end_matches(" (Guest)").to_owned();
                        self.open_guest(computer, link, name);
                    }
                }
                screen::Act::Again { take_over, wake } => {
                    let name = self.work.tabs[index].member().to_owned();
                    let second = self.work.tabs[index]
                        .screen()
                        .is_some_and(|s| s.second_screen);
                    if let Some(member) = self.member(&name) {
                        self.open_screen_as(&member, take_over, second, wake);
                        self.work.show(index);
                    }
                }
                // Over already: the tab goes, with nothing to say.
                screen::Act::Close => self.close_tab(index, false),
            }
        }
    }

    /// A Files tab, and what it asks for.
    fn files_body(
        &mut self,
        ui: &mut Ui,
        index: usize,
        rect: Rect,
        busy: bool,
        checked: Option<(Status, Option<Option<u16>>)>,
    ) {
        let tab_id = self.work.tabs[index].id;
        let (member, port) = (
            self.work.tabs[index].member().to_owned(),
            self.work.tabs[index].port(),
        );
        // Files on their way from this computer, for the bar under a row.
        let on_way: Vec<(String, f32)> = self
            .work
            .transfers
            .jobs
            .iter()
            .filter(|j| j.member == member && matches!(j.way, Way::Down(_)))
            .filter_map(|j| {
                let p = j.progress();
                let f = if p.total > 0 {
                    p.bytes as f32 / p.total as f32
                } else {
                    0.0
                };
                p.current_path.map(|c| (c, f))
            })
            .collect();
        let focus = std::mem::take(&mut self.work.focus_next);
        let Body::Files(tab) = &mut self.work.tabs[index].body else {
            return;
        };
        tab.focus_next |= focus && !busy;
        let info = files_view::Info {
            tab: tab_id,
            busy,
            on_way: &on_way,
            checked,
        };
        let acts = files_view::show(ui, tab, rect, &info);
        self.work.files_focused = files_view::has_keyboard(ui.ctx(), tab_id);
        for act in acts {
            let Body::Files(tab) = &mut self.work.tabs[index].body else {
                return;
            };
            match act {
                Act::Download(paths) => {
                    let to = self.download_dir();
                    self.download(&member, port, paths, to);
                }
                Act::DownloadTo(paths) => self.pick(files_view::Pick::DownloadTo {
                    member: member.clone(),
                    port,
                    paths,
                }),
                Act::Upload(dir) => {
                    self.dialog = Some(Dialog::Upload(Box::new(
                        crate::local_pick::UploadFrom::new(&member, port, dir),
                    )));
                }
                Act::UploadPaths(dir, paths) => self.upload(&member, port, paths, dir),
                Act::Delete(items) => {
                    tab.browse
                        .ask(Ask::Count(items.iter().map(|(p, _)| p.clone()).collect()));
                    tab.browse.shared.locked().count = None;
                    self.dialog = Some(Dialog::DeleteFiles { tab: tab_id, items });
                }
                Act::Peek(path) => {
                    tab.browse.ask(Ask::Peek(path.clone()));
                    self.dialog = Some(Dialog::QuickLook {
                        tab: tab_id,
                        path,
                        texture: None,
                    });
                }
                Act::Terminal(dir) => self.open_terminal_in(&member, port, dir),
                Act::Reconnect => tab.browse.ask(Ask::Retry),
                Act::Close => return self.close_tab(index, false),
            }
        }
    }

    /// The Files tab with the id `tab`, if it is still open.
    pub fn files_tab(&mut self, tab: u64) -> Option<&mut FilesTab> {
        self.work.tabs.iter_mut().find_map(|t| match &mut t.body {
            Body::Files(f) if t.id == tab => Some(&mut **f),
            _ => None,
        })
    }
}
