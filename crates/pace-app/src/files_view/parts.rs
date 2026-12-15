//! The list's parts: each row's icon, the name field, a row's menu, the
//! list's keys and the path bar.

use super::*;
use pace_network::lock::Locked;

/// The row's kind icon.
pub(super) fn paint_icon(ui: &Ui, rect: Rect, kind: Kind, p: &theme::Palette) {
    let icon = match kind {
        Kind::Folder => Icon::Folder,
        Kind::Link => Icon::Link,
        Kind::File | Kind::Other => Icon::File,
    };
    widgets::draw_icon(
        ui.painter(),
        icon,
        Rect::from_center_size(
            pos2(rect.left() + space::S2 + size::ICON / 2.0, rect.center().y),
            Vec2::splat(size::ICON),
        ),
        if kind == Kind::Folder {
            p.text
        } else {
            p.muted
        },
    );
}

/// The field a rename or a new folder's name is typed in, in its row.
/// Returns (Enter or a click away, Esc).
pub(super) fn name_field(
    ui: &mut Ui,
    tab: u64,
    rect: Rect,
    x: f32,
    w: f32,
    edit: &mut Edit,
) -> (bool, bool) {
    let ctx = ui.ctx().clone();
    let p = theme::palette(&ctx);
    let id = edit_id(tab);
    let r = Rect::from_min_max(
        pos2(x - space::S1, rect.top() + space::S0_5),
        pos2(
            (x + w).min(rect.right() - space::S2),
            rect.bottom() - space::S0_5,
        ),
    );
    ui.painter().rect(
        r,
        corner(radius::KEY),
        p.surface,
        Stroke::new(size::BORDER, p.border_strong),
        StrokeKind::Inside,
    );
    let te = egui::TextEdit::singleline(&mut edit.text)
        .id(id)
        .frame(egui::Frame::NONE)
        .font(theme::font(&ctx, Type::Label))
        .text_color(p.text)
        .margin(egui::Margin::ZERO)
        .min_size(vec2(r.width() - space::S2, r.height()))
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(r.width() - space::S2);
    // In a child of its own, so the row keeps its height.
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(space::S1, 0.0))));
    let resp = child.add(te);
    widgets::focus_ring(ui, &resp, r, radius::KEY);
    if std::mem::take(&mut edit.fresh) {
        resp.request_focus();
        // The name chosen, less its ending, as a file manager does.
        let stem = match edit.text.rfind('.') {
            Some(at) if at > 0 => edit.text[..at].chars().count(),
            _ => edit.text.chars().count(),
        };
        if let Some(mut state) = egui::TextEdit::load_state(&ctx, id) {
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(stem),
                )));
            state.store(&ctx, id);
        } else {
            let mut state = egui::text_edit::TextEditState::default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(stem),
                )));
            state.store(&ctx, id);
        }
        return (false, false);
    }
    let esc = ui.input(|i| i.key_pressed(Key::Escape));
    if resp.lost_focus() {
        return (!esc, esc);
    }
    (false, false)
}

#[derive(Clone, Copy)]
pub(super) enum MenuPick {
    Open,
    Peek,
    Download,
    DownloadTo,
    Rename,
    CopyPath,
    Terminal,
    Delete,
}

/// A row's menu: what can be done with it, or with all that is chosen.
pub(super) fn row_menu(ui: &mut Ui, item: &Item, selected: &HashSet<String>) -> Option<MenuPick> {
    let many = selected.len() > 1 && selected.contains(&item.name);
    let mut pick = None;
    let folder = item.meta.kind == Kind::Folder;
    let (dk, ck, tk) = (app_key("D"), app_key("C"), app_key("T"));
    let w = pace_client::files_words(String::new());
    if !many {
        // The keys the shortcut sheet names for each: Enter opens a
        // folder, Space shows a file in Quick Look.
        let (open, icon, keys): (&str, Icon, &[&str]) = if folder {
            ("Open", Icon::ArrowRight, &["Enter"])
        } else {
            (&w.quick_look, Icon::Eye, &["Space"])
        };
        if widgets::menu_row(ui, MenuRow::new(open).icon(icon).keys(keys)).clicked() {
            pick = Some(if folder {
                MenuPick::Open
            } else {
                MenuPick::Peek
            });
        }
    }
    if widgets::menu_row(ui, MenuRow::new(&w.download).icon(Icon::Download).keys(&dk)).clicked() {
        pick = Some(MenuPick::Download);
    }
    if widgets::menu_row(ui, MenuRow::new("Download To…").icon(Icon::Folder)).clicked() {
        pick = Some(MenuPick::DownloadTo);
    }
    if !many
        && widgets::menu_row(
            ui,
            MenuRow::new(&w.rename_title)
                .icon(Icon::Pencil)
                .keys(&["F2"]),
        )
        .clicked()
    {
        pick = Some(MenuPick::Rename);
    }
    let copy = if many { "Copy Paths" } else { &w.copy_path };
    if widgets::menu_row(ui, MenuRow::new(copy).icon(Icon::Copy).keys(&ck)).clicked() {
        pick = Some(MenuPick::CopyPath);
    }
    if folder
        && !many
        && widgets::menu_row(
            ui,
            MenuRow::new(&w.open_terminal_here)
                .icon(Icon::Terminal)
                .keys(&tk),
        )
        .clicked()
    {
        pick = Some(MenuPick::Terminal);
    }
    widgets::menu_divider(ui);
    let label = if many {
        pace_client::delete_row(selected.iter().cloned().collect())
    } else {
        pace_client::delete_row(vec![item.shown.clone()])
    };
    if widgets::menu_row(
        ui,
        MenuRow::new(&label)
            .icon(Icon::Close)
            .danger()
            .keys(&["Delete"]),
    )
    .clicked()
    {
        pick = Some(MenuPick::Delete);
    }
    pick
}

/// The list's keys while it has the keyboard.
pub(super) fn keys_in_list(
    ui: &mut Ui,
    tab: &mut FilesTab,
    folder: &Folder,
    acts: &mut Vec<Act>,
    page: f32,
) {
    let ctx = ui.ctx().clone();
    let n = tab.view.len();
    let cur = tab.cursor_index(folder);
    let events = ui.input(|i| i.events.clone());
    let now = ui.input(|i| i.time);
    let mut consumed = Vec::new();
    for (at, e) in events.iter().enumerate() {
        match e {
            Event::Key {
                key,
                pressed: true,
                modifiers: m,
                ..
            } => {
                let plain = m.is_none();
                let mut used = true;
                match key {
                    Key::ArrowDown if !m.alt => {
                        let i = cur.map_or(0, |c| (c + 1).min(n.saturating_sub(1)));
                        tab.move_to(folder, i, m.shift);
                    }
                    Key::ArrowUp if m.alt => tab.nav.push(Nav::Up),
                    Key::ArrowUp => {
                        let i = cur.map_or(0, |c| c.saturating_sub(1));
                        tab.move_to(folder, i, m.shift);
                    }
                    Key::ArrowLeft if m.alt => tab.nav.push(Nav::Back),
                    Key::ArrowRight if m.alt => tab.nav.push(Nav::Forward),
                    Key::Home => tab.move_to(folder, 0, m.shift),
                    Key::End => tab.move_to(folder, n.saturating_sub(1), m.shift),
                    Key::PageDown => {
                        let i = cur.map_or(0, |c| (c + page as usize).min(n.saturating_sub(1)));
                        tab.move_to(folder, i, m.shift);
                    }
                    Key::PageUp => {
                        let i = cur.map_or(0, |c| c.saturating_sub(page as usize));
                        tab.move_to(folder, i, m.shift);
                    }
                    Key::Enter if plain => {
                        if let Some(c) = cur {
                            tab.open(folder, c, acts);
                        }
                    }
                    Key::Space if plain && tab.typed.is_empty() => {
                        if let Some(c) = cur {
                            let it = &folder.items[tab.view[c] as usize];
                            acts.push(Act::Peek(sftp::join(&folder.path, &it.name)));
                        }
                    }
                    Key::Backspace if plain => tab.nav.push(Nav::Up),
                    Key::F2 if plain => tab.rename(folder),
                    Key::F5 if plain => tab.nav.push(Nav::Refresh),
                    Key::Delete if plain => {
                        let chosen = tab.chosen(folder);
                        if !chosen.is_empty() {
                            acts.push(Act::Delete(chosen));
                        }
                    }
                    Key::Escape if plain => {
                        if tab.filter_open {
                            tab.filter.clear();
                            tab.filter_open = false;
                        } else {
                            tab.selected.clear();
                        }
                    }
                    Key::A if m.command && !m.shift => {
                        tab.selected = tab
                            .view
                            .iter()
                            .map(|&i| folder.items[i as usize].name.clone())
                            .collect();
                    }
                    k if is_app(*m) => match k {
                        Key::D => {
                            let c: Vec<String> =
                                tab.chosen(folder).into_iter().map(|(p, _)| p).collect();
                            if !c.is_empty() {
                                acts.push(Act::Download(c));
                            }
                        }
                        Key::U => acts.push(Act::Upload(folder.path.clone())),
                        Key::N => tab.new_folder(),
                        Key::H => tab.hidden = !tab.hidden,
                        Key::L => {
                            tab.path_edit = Some(folder.path.clone());
                            tab.focus_path = true;
                        }
                        Key::F => tab.open_filter(),
                        Key::C => {
                            let text = tab
                                .chosen(folder)
                                .iter()
                                .map(|(p, _)| pace_client::path_to_copy(p))
                                .collect::<Vec<_>>()
                                .join("\n");
                            ctx.copy_text(if text.is_empty() {
                                pace_client::path_to_copy(&folder.path)
                            } else {
                                text
                            });
                        }
                        Key::T => acts.push(Act::Terminal(tab.terminal_dir(folder))),
                        _ => used = false,
                    },
                    _ => used = false,
                }
                if used {
                    consumed.push(at);
                }
            }
            // Type-ahead: the first name that starts with what was typed.
            Event::Text(t) if !t.trim().is_empty() || !tab.typed.is_empty() => {
                if now - tab.typed_at > 1.0 {
                    tab.typed.clear();
                }
                tab.typed_at = now;
                tab.typed.push_str(&t.to_lowercase());
                let found = tab
                    .view
                    .iter()
                    .position(|&i| folder.items[i as usize].key.starts_with(&tab.typed));
                if let Some(i) = found {
                    tab.move_to(folder, i, false);
                }
                consumed.push(at);
            }
            _ => {}
        }
    }
    if !consumed.is_empty() {
        ui.input_mut(|i| {
            for at in consumed.into_iter().rev() {
                if at < i.events.len() {
                    i.events.remove(at);
                }
            }
        });
    }
    if now - tab.typed_at > 1.0 {
        tab.typed.clear();
    }
}

/// The path bar: each folder above as a quiet button, the last in the
/// text color; a click on the bar's empty end makes it a field to type a
/// path in, with Tab completing a folder's name.
pub(super) fn path_bar(
    ui: &mut Ui,
    tab: &mut FilesTab,
    rect: Rect,
    info: &Info,
    acts: &mut Vec<Act>,
) {
    let ctx = ui.ctx().clone();
    let p = theme::palette(&ctx);
    let _ = acts;
    if let Some(mut typed) = tab.path_edit.take() {
        let id = path_id(info.tab);
        let control = theme::density(&ctx).control;
        let r = Rect::from_min_size(
            pos2(rect.left(), rect.center().y - control / 2.0),
            vec2(rect.width(), control),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
        // The computer browsed, not the one this app runs on.
        let hint = format!("A path on {}", tab.browse.shown);
        let resp = widgets::Field::bare()
            .mono()
            .id(id)
            .placeholder(&hint)
            .show(&mut child, &mut typed);
        if std::mem::take(&mut tab.focus_path) {
            resp.request_focus();
        }
        // Completion: the folders in the folder the path ends in.
        let dir = match typed.rfind('/') {
            Some(0) => "/".to_owned(),
            Some(at) => typed[..at].to_owned(),
            None => String::new(),
        };
        let stem = typed.rsplit('/').next().unwrap_or("").to_owned();
        let complete = tab.browse.shared.locked().complete.clone();
        let matches: Vec<String> = match &complete {
            Some((d, names)) if *d == dir => names
                .iter()
                .filter(|n| n.to_lowercase().starts_with(&stem.to_lowercase()))
                .take(8)
                .cloned()
                .collect(),
            _ => {
                if !dir.is_empty() && resp.has_focus() {
                    tab.browse.shared.locked().complete = Some((dir.clone(), Vec::new()));
                    tab.browse.ask(Ask::Complete(dir.clone()));
                }
                Vec::new()
            }
        };
        let (enter, esc, tab_key) = ui.input_mut(|i| {
            (
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::Escape),
                i.consume_key(Modifiers::NONE, Key::Tab),
            )
        });
        if tab_key && !matches.is_empty() {
            // The longest start all matches share.
            let mut common = matches[0].clone();
            for m in &matches[1..] {
                while !m.to_lowercase().starts_with(&common.to_lowercase()) {
                    common.pop();
                }
            }
            if matches.len() == 1 {
                common.push('/');
            }
            typed = sftp::join(&dir, &common);
            if let Some(mut state) = egui::TextEdit::load_state(&ctx, id) {
                let end = egui::text::CCursor::new(typed.chars().count());
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(end)));
                state.store(&ctx, id);
            }
            resp.request_focus();
        }
        if resp.has_focus() || tab_key {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    EventFilter {
                        tab: true,
                        escape: true,
                        ..Default::default()
                    },
                )
            });
        }
        if !matches.is_empty() && resp.has_focus() {
            // The matches, under the field.
            egui::Area::new(id.with("complete"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos2(r.left(), r.bottom() + space::S1))
                .show(&ctx, |ui| {
                    widgets::popover_frame(&ctx).show(ui, |ui| {
                        ui.set_width(r.width().min(360.0));
                        for m in &matches {
                            let g = widgets::galley(ui, sftp::shown_name(m), Type::Code, p.text);
                            let (rr, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), size::CONTROL_INLINE),
                                Sense::hover(),
                            );
                            ui.painter().galley(
                                pos2(rr.left() + space::S2, rr.center().y - g.size().y / 2.0),
                                g,
                                p.text,
                            );
                        }
                    });
                });
        }
        if esc {
            tab.focus_next = true;
            return;
        }
        if enter || (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) {
            let path = typed.trim().to_owned();
            let path = if path.starts_with('/') {
                path
            } else {
                let home = tab.browse.shared.locked().home.clone().unwrap_or_default();
                sftp::join(&home, path.trim_start_matches("~/").trim_start_matches('~'))
            };
            let path = if path.len() > 1 {
                path.trim_end_matches('/').to_owned()
            } else {
                path
            };
            tab.go(path);
            tab.focus_next = true;
            return;
        }
        if resp.lost_focus() && !tab_key {
            return;
        }
        tab.path_edit = Some(typed);
        return;
    }
    // The folders, as quiet buttons: the leading ones go first when it is
    // narrow, behind a "…" that types the path.
    let here = tab.browse.path();
    let home = tab.browse.shared.locked().home.clone();
    let mut parts: Vec<(String, String)> = Vec::new();
    let mut at = String::from("/");
    parts.push(("/".into(), "/".into()));
    for seg in here.split('/').filter(|s| !s.is_empty()) {
        at = sftp::join(&at, seg);
        parts.push((sftp::shown_name(seg), at.clone()));
    }
    // Home is named as a person thinks of it.
    if let Some(home) = &home
        && let Some(i) = parts.iter().position(|(_, p)| p == home)
    {
        parts.drain(..i);
        parts[0].0 = "Home".into();
    }
    let pad = space::S2;
    let sep = space::S3;
    let widths: Vec<f32> = parts
        .iter()
        .map(|(n, _)| widgets::galley(ui, n, Type::Label, p.text).size().x + pad * 2.0)
        .collect();
    let mut first = 0;
    let more_w = widgets::galley(ui, "…", Type::Label, p.text).size().x + pad * 2.0 + sep;
    // A separator between each two folders shown, and the "…" with its
    // own: the leading folders go only when the rest truly has no room.
    while first < parts.len() - 1
        && widths[first..].iter().sum::<f32>()
            + sep * (parts.len() - first - 1) as f32
            + if first > 0 { more_w } else { 0.0 }
            > rect.width() - space::S1
    {
        first += 1;
    }
    let h = size::CONTROL_INLINE.max(theme::line(&ctx, Type::Label) + space::S1);
    let mut x = rect.left();
    let y = rect.center().y;
    let blank = ui.interact(
        rect,
        Id::unique(("files-path-bar", info.tab)),
        Sense::click(),
    );
    blank.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Type a Path"));
    let mut go = None;
    let crumb = |ui: &mut Ui, x: &mut f32, label: &str, id: Id, last: bool| -> bool {
        let g = widgets::galley(ui, label, Type::Label, p.text);
        let w = g.size().x + pad * 2.0;
        let r = Rect::from_min_size(pos2(*x, y - h / 2.0), vec2(w, h));
        let resp = ui.interact(r, id, Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        if resp.hovered() {
            ui.painter()
                .rect_filled(r, corner(radius::CONTROL), p.row_hover);
        }
        let color = if last || resp.hovered() {
            p.text
        } else {
            p.muted
        };
        ui.painter()
            .galley(pos2(r.left() + pad, y - g.size().y / 2.0), g, color);
        widgets::focus_ring(ui, &resp, r, radius::CONTROL);
        *x += w;
        resp.clicked()
    };
    let chevron = |ui: &Ui, x: &mut f32| {
        widgets::draw_icon(
            ui.painter(),
            Icon::ChevronRight,
            Rect::from_center_size(pos2(*x + sep / 2.0, y), Vec2::splat(space::S3)),
            p.faint,
        );
        *x += sep;
    };
    let mut type_path = false;
    if first > 0 {
        if crumb(
            ui,
            &mut x,
            "…",
            Id::unique(("files-crumb-more", info.tab)),
            false,
        ) {
            type_path = true;
        }
        chevron(ui, &mut x);
    }
    let last = parts.len() - 1;
    for (i, (name, path)) in parts.iter().enumerate().skip(first) {
        if crumb(
            ui,
            &mut x,
            name,
            Id::unique(("files-crumb", info.tab, i)),
            i == last,
        ) && i != last
        {
            go = Some(path.clone());
        }
        if i != last {
            chevron(ui, &mut x);
        }
    }
    if blank.clicked() || type_path {
        tab.path_edit = Some(here.clone());
        tab.focus_path = true;
    }
    widgets::tooltip(ui, &blank, "Type a Path", &app_key("L"));
    if let Some(path) = go {
        tab.go(path);
    }
}
