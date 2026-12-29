//! A terminal tab's drawing and input: its grid of cells and box
//! drawing, Find over it, the banner while it is not live, and the bytes
//! its keys and pointer send.

use super::*;

pub(super) enum Pressed {
    Reconnect,
    TakeSize,
    /// Nothing here reaches the computer: the tab goes.
    Close,
}

/// The terminal's text size from Settings, in percent.
static TERMINAL_TEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);

/// Sets the terminal's text size, from Settings.
pub fn set_terminal_text(percent: u32) {
    TERMINAL_TEXT.store(percent.clamp(50, 300), std::sync::atomic::Ordering::Relaxed);
}

fn terminal_scale() -> f32 {
    TERMINAL_TEXT.load(std::sync::atomic::Ordering::Relaxed) as f32 / 100.0
}

/// A terminal type style's font, at the text size Settings chose.
fn terminal_font(ctx: &egui::Context, t: Type) -> egui::FontId {
    let mut font = theme::font(ctx, t);
    font.size = (font.size * terminal_scale()).round().max(6.0);
    font
}

/// The grid's cell: the Mono's advance and the terminal's line.
fn cell_size(ctx: &egui::Context) -> Vec2 {
    let font = terminal_font(ctx, Type::Terminal);
    let w = ctx.fonts_mut(|f| f.glyph_width(&font, 'M'));
    vec2(
        w,
        (theme::line(ctx, Type::Terminal) * terminal_scale()).round(),
    )
}

/// One terminal: its grid, its keys and pointer, Find over it while open,
/// and a banner over it while it is not live. `meta`: Alt (Option on a
/// Mac) sends Escape before the key, as Meta.
pub(super) fn terminal(
    ui: &mut Ui,
    work: &mut Workspace,
    index: usize,
    rect: Rect,
    busy: bool,
    checked: Option<(Status, Option<Option<u16>>)>,
    meta: bool,
) -> Option<Pressed> {
    let ctx = ui.ctx().clone();
    let p = theme::palette(&ctx);
    let tp = theme::terminal(p.dark);
    let cell = cell_size(&ctx);
    let inner = rect.shrink(space::S3);
    let cols = ((inner.width() / cell.x).floor() as u16).max(2);
    let rows = ((inner.height() / cell.y).floor() as u16).max(1);
    let grid = Grid {
        cols,
        rows,
        cell_w: (cell.x * ctx.pixels_per_point()).round() as u16,
        cell_h: (cell.y * ctx.pixels_per_point()).round() as u16,
    };
    work.grid = Some(grid);
    let origin = inner.min;

    let response = ui.interact(inner, grid_id(), Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Terminal"));
    if std::mem::take(&mut work.focus_next) && !busy && work.find.is_none() {
        response.request_focus();
    }
    if response.clicked() || response.drag_started() {
        response.request_focus();
    }
    let focused = response.has_focus();
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                grid_id(),
                EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
    }
    if response.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::Text);
    }

    let tab = work.tabs[index].shell_mut();
    tab.set_dark(p.dark);
    tab.resize(grid);
    let state = tab.state();
    let live = matches!(state, State::Live);

    // Keys and pastes, while it has the keyboard.
    let mut out: Vec<u8> = Vec::new();
    // Enter on an ended session reconnects it.
    let mut enter = false;
    {
        let mut term = tab.term.lock();
        let mode = *term.mode();
        if focused != work.had_focus && mode.contains(TermMode::FOCUS_IN_OUT) && live {
            out.extend_from_slice(if focused { b"\x1b[I" } else { b"\x1b[O" });
        }
        term.is_focused = focused;
        if focused && !busy {
            let events = ui.input_mut(|i| std::mem::take(&mut i.events));
            let mut kept = Vec::new();
            let held = ui.input(|i| i.modifiers);
            // On a Mac, Option types its own characters (Option+b is ∫)
            // unless it is Meta: then the key's own character is sent
            // after Escape, and the text that follows is dropped.
            let mac = cfg!(target_os = "macos");
            let mut skip_text = false;
            for e in events {
                match &e {
                    Event::Text(_) if skip_text => skip_text = false,
                    Event::Text(t) => {
                        if meta && held.alt {
                            out.push(0x1b);
                        }
                        out.extend_from_slice(t.as_bytes());
                    }
                    Event::Key {
                        key,
                        physical_key,
                        pressed: true,
                        modifiers,
                        ..
                    } if mac
                        && meta
                        && modifiers.alt
                        && !modifiers.ctrl
                        && !modifiers.mac_cmd
                        && physical_key.unwrap_or(*key).name().chars().count() == 1 =>
                    {
                        let c = physical_key
                            .unwrap_or(*key)
                            .name()
                            .chars()
                            .next()
                            .unwrap_or(' ');
                        let c = if modifiers.shift {
                            c.to_ascii_uppercase()
                        } else {
                            c.to_ascii_lowercase()
                        };
                        out.push(0x1b);
                        let mut b = [0u8; 4];
                        out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
                        skip_text = true;
                    }
                    Event::Ime(egui::ImeEvent::Commit(t)) => out.extend_from_slice(t.as_bytes()),
                    Event::Paste(t) => paste(&mut out, t, mode),
                    // Ctrl+C copies what is selected, and is the interrupt
                    // otherwise; Ctrl+X is the program's. On a Mac these
                    // events are Cmd's, which never reach the program.
                    Event::Copy => match term.selection_to_string().filter(|s| !s.is_empty()) {
                        Some(text) => {
                            ctx.copy_text(text);
                            term.selection = None;
                        }
                        None if !cfg!(target_os = "macos") => out.push(0x03),
                        None => {}
                    },
                    Event::Cut if !cfg!(target_os = "macos") => out.push(0x18),
                    Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => {
                        if !live && *key == Key::Enter && modifiers.is_none() {
                            enter = true;
                        } else if is_app(*modifiers) && *key == Key::C {
                            if let Some(text) = term.selection_to_string() {
                                ctx.copy_text(text);
                            }
                        } else if is_app(*modifiers) && *key == Key::V {
                            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                        } else if modifiers.shift
                            && !modifiers.ctrl
                            && matches!(key, Key::PageUp | Key::PageDown)
                        {
                            term.scroll_display(if *key == Key::PageUp {
                                Scroll::PageUp
                            } else {
                                Scroll::PageDown
                            });
                        } else if let Some(bytes) = key_bytes(*key, *modifiers, mode, meta) {
                            out.extend_from_slice(&bytes);
                        } else {
                            kept.push(e);
                        }
                    }
                    _ => kept.push(e),
                }
            }
            ui.input_mut(|i| i.events = kept);
            if !out.is_empty() {
                // Typing returns to the bottom of the scrollback.
                term.scroll_display(Scroll::Bottom);
            }
        }
    }
    work.had_focus = focused;

    // A right click, where no program reads the mouse: what a person
    // expects of a terminal's own menu.
    let reads_mouse = live
        && tab.term.lock().mode().intersects(TermMode::MOUSE_MODE)
        && !ui.input(|i| i.modifiers.shift);
    if !reads_mouse {
        let selected = tab
            .term
            .lock()
            .selection_to_string()
            .filter(|s| !s.is_empty());
        let app = widgets::command_key();
        let copy_keys: &[&str] = if cfg!(target_os = "macos") {
            &["Cmd", "C"]
        } else {
            &["Ctrl", "Shift", "C"]
        };
        let paste_keys: &[&str] = if cfg!(target_os = "macos") {
            &["Cmd", "V"]
        } else {
            &["Ctrl", "Shift", "V"]
        };
        let find_keys = [app, "F"];
        let w = pace_client::terminal_words(tab.member.clone());
        widgets::context_menu(&response).show(|ui| {
            if widgets::menu_row(
                ui,
                widgets::MenuRow::new(&w.copy)
                    .keys(copy_keys)
                    .disabled_because(selected.is_none(), "Select some text first."),
            )
            .clicked()
                && let Some(text) = &selected
            {
                ui.ctx().copy_text(text.clone());
                ui.close();
            }
            if widgets::menu_row(
                ui,
                widgets::MenuRow::new(&w.paste)
                    .keys(paste_keys)
                    .disabled_because(!live, "The terminal isn't connected."),
            )
            .clicked()
            {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                response.request_focus();
                ui.close();
            }
            if widgets::menu_row(ui, widgets::MenuRow::new(&w.select_all)).clicked() {
                let mut term = tab.term.lock();
                let top = term.topmost_line();
                let bottom = term.bottommost_line();
                let last = term.last_column();
                let mut all = Selection::new(
                    SelectionType::Simple,
                    Point::new(top, Column(0)),
                    Side::Left,
                );
                all.update(Point::new(bottom, last), Side::Right);
                term.selection = Some(all);
                ui.close();
            }
            widgets::menu_divider(ui);
            if widgets::menu_row(ui, widgets::MenuRow::new("Find…").keys(&find_keys)).clicked() {
                work.find.get_or_insert_with(Default::default).focus = true;
                ui.close();
            }
        });
    }

    // The pointer: selection, the wheel, and reports to a program that
    // asked for them (Shift keeps selection for the person).
    let to_cell = |pos: Pos2| -> (usize, usize, Side) {
        let x = ((pos.x - origin.x) / cell.x).max(0.0);
        let y = ((pos.y - origin.y) / cell.y).max(0.0);
        let col = (x.floor() as usize).min(cols as usize - 1);
        let line = (y.floor() as usize).min(rows as usize - 1);
        let side = if x.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        (col, line, side)
    };
    {
        let mut term = tab.term.lock();
        let mode = *term.mode();
        let offset = term.grid().display_offset();
        let reporting =
            live && mode.intersects(TermMode::MOUSE_MODE) && !ui.input(|i| i.modifiers.shift);
        let pointer = ui.input(|i| i.pointer.clone());
        let hovered = response.hovered() || response.dragged();
        if reporting && hovered {
            if let Some(pos) = pointer.interact_pos() {
                let (col, line, _) = to_cell(pos);
                let buttons = [
                    (egui::PointerButton::Primary, 0u8),
                    (egui::PointerButton::Middle, 1),
                    (egui::PointerButton::Secondary, 2),
                ];
                for (b, code) in buttons {
                    if pointer.button_pressed(b) {
                        work.reported = Some(code);
                        mouse_report(
                            &mut out,
                            mode,
                            code,
                            col,
                            line,
                            true,
                            ui.input(|i| i.modifiers),
                        );
                    }
                    if pointer.button_released(b) && work.reported == Some(code) {
                        work.reported = None;
                        mouse_report(
                            &mut out,
                            mode,
                            code,
                            col,
                            line,
                            false,
                            ui.input(|i| i.modifiers),
                        );
                    }
                }
                if let Some(code) = work.reported
                    && pointer.delta() != Vec2::ZERO
                    && mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
                {
                    mouse_report(
                        &mut out,
                        mode,
                        code + 32,
                        col,
                        line,
                        true,
                        ui.input(|i| i.modifiers),
                    );
                }
            }
        } else {
            if response.drag_started()
                && let Some(pos) = pointer.press_origin()
            {
                let (col, line, side) = to_cell(pos);
                let point = viewport_to_point(offset, Point::new(line, Column(col)));
                term.selection = Some(Selection::new(SelectionType::Simple, point, side));
            }
            if response.dragged()
                && let (Some(pos), Some(sel)) = (pointer.interact_pos(), term.selection.as_mut())
            {
                let (col, line, side) = to_cell(pos);
                let point = viewport_to_point(offset, Point::new(line, Column(col)));
                sel.update(point, side);
                // Dragging past an edge scrolls.
                if pos.y < inner.top() {
                    term.scroll_display(Scroll::Delta(1));
                } else if pos.y > inner.bottom() {
                    term.scroll_display(Scroll::Delta(-1));
                }
            }
            if response.double_clicked() || response.triple_clicked() {
                if let Some(pos) = pointer.interact_pos() {
                    let (col, line, side) = to_cell(pos);
                    let point = viewport_to_point(offset, Point::new(line, Column(col)));
                    let ty = if response.triple_clicked() {
                        SelectionType::Lines
                    } else {
                        SelectionType::Semantic
                    };
                    term.selection = Some(Selection::new(ty, point, side));
                }
            } else if response.clicked() {
                term.selection = None;
            }
        }
        // The wheel: the scrollback, or arrows for a full-screen program
        // that keeps none, or reports to a program that asked.
        if response.hovered() {
            let dy = ui.input(|i| i.smooth_scroll_delta.y);
            work.wheel += dy / cell.y;
            let lines = work.wheel.trunc() as i32;
            work.wheel -= lines as f32;
            if lines != 0 {
                if reporting {
                    if let Some(pos) = pointer.hover_pos() {
                        let (col, line, _) = to_cell(pos);
                        let code = if lines > 0 { 64 } else { 65 };
                        for _ in 0..lines.unsigned_abs().min(10) {
                            mouse_report(&mut out, mode, code, col, line, true, Modifiers::NONE);
                        }
                    }
                } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
                    let arrow: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
                        (true, true) => b"\x1bOA",
                        (true, false) => b"\x1b[A",
                        (false, true) => b"\x1bOB",
                        (false, false) => b"\x1b[B",
                    };
                    for _ in 0..lines.unsigned_abs().min(10) {
                        out.extend_from_slice(arrow);
                    }
                } else {
                    term.scroll_display(Scroll::Delta(lines * 3));
                }
            }
        }
    }
    // While it reconnects, a key starts an attempt at once; the engine
    // sends none of it (the banner says so).
    if !out.is_empty() && (live || matches!(state, State::Reconnecting(_))) {
        tab.send(out);
    }

    // Find: searched again when the query changes, or as output arrives
    // while it is open; the match shown is scrolled to.
    let mut find_rect = None;
    if work.find.is_some() {
        let (r, closed) = find_bar(ui, work, index, inner);
        find_rect = Some(r);
        if closed {
            work.find = None;
            work.focus_next = true;
        }
    }
    let tab = work.tabs[index].shell();
    let marks = work
        .find
        .as_ref()
        .map(|f| (f.matches.as_slice(), f.current));
    // No cursor in a shell that is not live: nothing would take a key.
    let live_now = matches!(state, State::Live);
    paint_grid(ui, tab, origin, cell, &tp, focused, live_now, inner, marks);

    // The banner keeps clear of the line being typed: at the top of the
    // terminal, unless the cursor is in its upper half.
    let low = {
        let term = tab.term.lock();
        let c = term.grid().cursor.point.line.0 + term.grid().display_offset() as i32;
        c >= 0 && (c as usize) < (rows as usize).div_ceil(2)
    };
    let place = Place {
        bottom: low,
        below: find_rect.filter(|_| !low),
    };
    // A program's bell: the whole terminal, for a moment.
    if let Some(flash) = tab.bell_flash() {
        let color = p.text.gamma_multiply(0.14 * flash);
        ui.painter().rect_filled(rect, 0.0, color);
        ctx.request_repaint();
    }
    // Not live: what happened, over what the screen showed.
    match state {
        State::Live => tab.size_taken().and_then(|taken| {
            let words = pace_client::terminal_words(String::new());
            status_banner(
                ui,
                inner,
                place,
                Some(widgets::Lamp::Idle),
                &taken.title(),
                &taken.words(),
                Some(&words.use_this_size),
            )
            .then_some(Pressed::TakeSize)
        }),
        State::Connecting => {
            status_banner(
                ui,
                inner,
                place,
                None,
                &format!("Connecting to {}…", tab.member),
                "",
                None,
            );
            None
        }
        State::Reconnecting(e) => {
            let pressed = status_banner(
                ui,
                inner,
                place,
                None,
                &e.title,
                &e.since(),
                Some(e.action(true)),
            );
            pressed.then_some(Pressed::Reconnect)
        }
        State::Ended(e) => {
            let e = explain(e, &tab.member, checked);
            let lamp = if e.failed {
                widgets::Lamp::Failed
            } else {
                widgets::Lamp::Idle
            };
            let pressed = status_banner(
                ui,
                inner,
                place,
                Some(lamp),
                &e.title,
                &e.since(),
                Some(e.action(false)),
            );
            (pressed || enter).then_some(if e.removed {
                Pressed::Close
            } else {
                Pressed::Reconnect
            })
        }
    }
}

/// Where a banner goes: at the bottom of the terminal, or at its top
/// (under Find when that is open).
#[derive(Clone, Copy)]
pub(crate) struct Place {
    pub bottom: bool,
    pub below: Option<Rect>,
}

/// Find's bar, at the top right of the terminal: the field, the count,
/// Previous and Next, and Close. Returns where it is, and whether it was
/// closed.
fn find_bar(ui: &mut Ui, work: &mut Workspace, index: usize, inner: Rect) -> (Rect, bool) {
    let ctx = ui.ctx().clone();
    let p = theme::palette(&ctx);
    let session = work.tabs[index].shell();
    let Some(find) = work.find.as_mut() else {
        return (Rect::NOTHING, true);
    };
    let field_w = 220.0f32.min(inner.width() - 160.0).max(120.0);
    let h = theme::density(&ctx).control;
    let width =
        field_w + space::S2 + 72.0 + (size::ICON_BUTTON + space::S1) * 3.0 + space::S1 * 2.0;
    let area = Rect::from_min_size(
        pos2(inner.right() - width - space::S2, inner.top() + space::S2),
        vec2(width, h + space::S1 * 2.0),
    );
    let mut closed = false;
    let mut step: i32 = 0;
    let w = pace_client::terminal_words(String::new());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(size::BORDER, p.border_strong))
        .corner_radius(corner(radius::PANEL))
        .shadow(p.float_shadow(false))
        .inner_margin(egui::Margin::same(space::S1 as i8))
        .show(&mut child, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S1;
                // In a scope: the field places its text inside its box,
                // which would move a row's cursor back.
                let field = ui
                    .scope(|ui| {
                        let h = theme::density(ui.ctx()).control;
                        widgets::search_field(ui, find_id(), &mut find.query, &w.find, field_w, h)
                    })
                    .inner;
                if std::mem::take(&mut find.focus) {
                    field.request_focus();
                }
                // Enter takes a single-line field's focus away: it counts,
                // and the focus comes back.
                if field.has_focus() || field.lost_focus() {
                    ui.memory_mut(|m| {
                        m.set_focus_lock_filter(
                            find_id(),
                            EventFilter {
                                escape: true,
                                ..Default::default()
                            },
                        )
                    });
                    let (enter, shift, esc, f3) = ui.input(|i| {
                        (
                            i.key_pressed(Key::Enter),
                            i.modifiers.shift,
                            i.key_pressed(Key::Escape),
                            i.key_pressed(Key::F3),
                        )
                    });
                    if enter || f3 {
                        step = if shift { -1 } else { 1 };
                        field.request_focus();
                    }
                    if esc {
                        closed = true;
                    }
                }
                let count = pace_ssh::words::find_count(
                    &find.query,
                    find.current + 1,
                    find.matches.len(),
                    find.more,
                );
                let g = widgets::galley(ui, &count, Type::Small, p.muted);
                let (r, _) = ui.allocate_exact_size(vec2(72.0, h), Sense::hover());
                ui.painter().galley(
                    pos2(r.left() + space::S1, r.center().y - g.size().y / 2.0),
                    g,
                    p.muted,
                );
                let any = !find.matches.is_empty();
                let icon = |ui: &mut Ui, icon: Icon, name: &str, keys: &[&str], on: bool| {
                    let (r, resp) =
                        ui.allocate_exact_size(Vec2::splat(size::ICON_BUTTON), Sense::click());
                    IconButton::new(icon, name)
                        .enabled(on)
                        .keys(keys)
                        .paint(ui, r, &resp);
                    resp.clicked() && on
                };
                if icon(
                    ui,
                    Icon::ChevronUp,
                    &w.previous_match,
                    &["Shift", "Enter"],
                    any,
                ) {
                    step = -1;
                }
                if icon(ui, Icon::ChevronDown, &w.next_match, &["Enter"], any) {
                    step = 1;
                }
                if icon(ui, Icon::Close, &w.close_find, &["Esc"], true) {
                    closed = true;
                }
            });
        });
    if closed {
        return (area, true);
    }
    // Searched again when the query changed.
    let mut term = session.term.lock();
    if find.searched.as_deref() != Some(find.query.as_str()) {
        find.searched = Some(find.query.clone());
        find.matches.clear();
        find.more = false;
        let (found, more) = pace_ssh::terminal::find_all(&term, &find.query, FIND_MAX);
        find.matches = found;
        find.more = more;
        // The match nearest the bottom first: the newest output.
        find.current = find.matches.len().saturating_sub(1);
        step = 0;
        if let Some(m) = find.matches.get(find.current) {
            term.scroll_to_point(*m.start());
        }
    }
    if step != 0 && !find.matches.is_empty() {
        let n = find.matches.len() as i32;
        find.current = (find.current as i32 + step).rem_euclid(n) as usize;
        term.scroll_to_point(*find.matches[find.current].start());
    }
    (area, false)
}

/// Why nothing answered on the SSH port, from what the fleet's last check
/// of that computer said.
pub(crate) fn explain(
    e: Ending,
    name: &str,
    checked: Option<(Status, Option<Option<u16>>)>,
) -> Ending {
    if !e.port_closed {
        return e;
    }
    let (title, detail) = match checked {
        Some((Status::Offline, _)) => (
            format!("{name} is offline"),
            format!("Tailscale says {name} is offline. Turn it on, then reconnect."),
        ),
        Some((Status::Asleep, _)) => (
            format!("{name} is asleep"),
            "Wake it from its card, then reconnect.".to_owned(),
        ),
        Some((Status::NotSharing | Status::NotAnswering, _)) => (
            format!("{name} isn't answering"),
            format!(
                "Pace Remote isn't running on {name}. Open it there, turn on Share This Computer, \
                 then reconnect."
            ),
        ),
        // Answering: "SSH is off" only when it said so.
        checked => {
            let said = pace_ssh::words::port_refused(name, checked.and_then(|(_, ssh)| ssh));
            (said.title, said.detail)
        }
    };
    Ending { title, detail, ..e }
}

/// A banner over the top of the terminal (brand/README.md, "Notice and
/// Banner": what was on the screen stays readable under it): a spinner
/// or lamp, a line in Label type, one in Small, and one button. True when
/// the button was pressed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn status_banner(
    ui: &mut Ui,
    inner: Rect,
    place: Place,
    lamp: Option<widgets::Lamp>,
    title: &str,
    detail: &str,
    button: Option<&str>,
) -> bool {
    let p = theme::palette(ui.ctx());
    // Its ground is the surface, opaque, so the text under it never shows
    // through; its tone is the mark's: amber while it reconnects (the
    // spinner with Reconnect Now), red when it failed, the idle lamp for a
    // shell that ended as it should, the spinner while it first connects.
    let fill = p.surface;
    // Across the body, 8 from its edges: over a file list, nothing of the
    // rows under it sticks out beside it.
    let width = inner.width() - space::S2 * 2.0;
    // At the bottom it sits on the terminal's lower edge, at the height it
    // had last frame.
    let height_id = Id::unique("terminal-banner-height");
    let last = ui
        .ctx()
        .data(|d| d.get_temp::<f32>(height_id))
        .unwrap_or(72.0);
    let top = if place.bottom {
        (inner.bottom() - space::S2 - last).max(inner.top() + space::S2)
    } else {
        place
            .below
            .map_or(inner.top() + space::S2, |r| r.bottom() + space::S2)
    };
    let area = Rect::from_min_size(
        pos2(inner.left() + space::S2, top),
        vec2(width, inner.bottom() - space::S2 - top),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
    let mut pressed = false;
    let shown = egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(size::BORDER, p.border_strong))
        .corner_radius(corner(radius::PANEL))
        .shadow(p.float_shadow(false))
        .inner_margin(egui::Margin::symmetric(space::S4 as i8, space::S3 as i8))
        .show(&mut child, |ui| {
            ui.set_width(width - space::S4 * 2.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = space::S3;
                widgets::tone_mark(ui, lamp.unwrap_or(widgets::Lamp::Working));
                let button_w = button.map_or(0.0, |b| {
                    widgets::galley(ui, b, Type::Label, p.text).size().x
                        + space::S4 * 2.0
                        + space::S3
                });
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - button_w).max(120.0));
                    ui.spacing_mut().item_spacing.y = space::S0_5;
                    widgets::text(ui, title, Type::Label, p.text);
                    if !detail.is_empty() {
                        widgets::text(ui, detail, Type::Small, p.muted);
                    }
                });
                if let Some(b) = button {
                    pressed = Button::secondary(b).keys(&["Enter"]).show(ui).clicked();
                }
            });
        });
    let h = shown.response.rect.height();
    if (h - last).abs() > 0.5 {
        ui.ctx().data_mut(|d| d.insert_temp(height_id, h));
        ui.ctx().request_repaint();
    }
    pressed
}

fn paste(out: &mut Vec<u8>, text: &str, mode: TermMode) {
    terminal::paste(out, text, mode);
}

fn mods(m: Modifiers) -> terminal::Mods {
    terminal::Mods {
        shift: m.shift,
        alt: m.alt,
        ctrl: m.ctrl,
    }
}

fn mouse_report(
    out: &mut Vec<u8>,
    mode: TermMode,
    button: u8,
    col: usize,
    line: usize,
    pressed: bool,
    m: Modifiers,
) {
    terminal::mouse_report(out, mode, button, col, line, pressed, mods(m));
}

/// What a key sends (`pace_ssh::terminal::key_bytes`, shared with the
/// phone), or `None` for a key that sends nothing or whose text arrives
/// as text.
fn key_bytes(key: Key, m: Modifiers, mode: TermMode, alt_meta: bool) -> Option<Vec<u8>> {
    use terminal::Key as T;
    let k = match key {
        Key::ArrowUp => T::Up,
        Key::ArrowDown => T::Down,
        Key::ArrowRight => T::Right,
        Key::ArrowLeft => T::Left,
        Key::Home => T::Home,
        Key::End => T::End,
        Key::Insert => T::Insert,
        Key::Delete => T::Delete,
        Key::PageUp => T::PageUp,
        Key::PageDown => T::PageDown,
        Key::F1 => T::F(1),
        Key::F2 => T::F(2),
        Key::F3 => T::F(3),
        Key::F4 => T::F(4),
        Key::F5 => T::F(5),
        Key::F6 => T::F(6),
        Key::F7 => T::F(7),
        Key::F8 => T::F(8),
        Key::F9 => T::F(9),
        Key::F10 => T::F(10),
        Key::F11 => T::F(11),
        Key::F12 => T::F(12),
        Key::Enter => T::Enter,
        Key::Tab => T::Tab,
        Key::Backspace => T::Backspace,
        Key::Escape => T::Escape,
        // Control characters: Ctrl with a letter or one of the symbols
        // that have one. Their text never arrives as text. On a Mac, Cmd
        // with a key is the app's, never the terminal's.
        _ if m.ctrl && !(cfg!(target_os = "macos") && m.mac_cmd) => {
            let name = key.name();
            T::Char(if name.chars().count() == 1 {
                name.chars().next()?
            } else {
                match key {
                    Key::Space => ' ',
                    Key::OpenBracket => '[',
                    Key::Backslash => '\\',
                    Key::CloseBracket => ']',
                    Key::Minus => '-',
                    Key::Slash => '/',
                    _ => return None,
                }
            })
        }
        _ => return None,
    };
    terminal::key_bytes(k, mods(m), mode, alt_meta)
}

/// A cell's color as the theme draws it.
fn resolve(c: AnsiColor, colors: &Colors, tp: &TerminalPalette, dark: bool) -> Color32 {
    let rgb = |r: alacritty_terminal::vte::ansi::Rgb| Color32::from_rgb(r.r, r.g, r.b);
    match c {
        AnsiColor::Spec(r) => rgb(r),
        AnsiColor::Indexed(i) => colors[i as usize]
            .map(rgb)
            .unwrap_or_else(|| theme::terminal_rgb(dark, i as usize)),
        AnsiColor::Named(n) => {
            if let Some(r) = colors[n] {
                return rgb(r);
            }
            match n {
                NamedColor::Foreground | NamedColor::BrightForeground => tp.foreground,
                NamedColor::Background => tp.background,
                NamedColor::Cursor => tp.cursor,
                NamedColor::DimForeground => tp.dim,
                n if (n as usize) < 16 => tp.ansi[n as usize],
                // A dimmed color stays its color: the kit has no dim
                // steps, and faint is for the default text.
                n => tp.ansi[(n as usize - NamedColor::DimBlack as usize).min(7)],
            }
        }
    }
}

/// The least contrast text keeps against its background, as WCAG
/// measures it; below it the text takes the terminal's foreground or
/// background, whichever reads better.
const MIN_CONTRAST: f32 = 3.0;

fn luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

fn contrast(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn readable(fg: Color32, bg: Color32, tp: &TerminalPalette) -> Color32 {
    if contrast(fg, bg) >= MIN_CONTRAST {
        return fg;
    }
    if contrast(tp.foreground, bg) >= contrast(tp.background, bg) {
        tp.foreground
    } else {
        tp.background
    }
}

/// Draws the visible part of the grid: backgrounds, text in runs of one
/// style, box drawing as lines, the selection and the cursor.
#[allow(clippy::too_many_arguments)]
fn paint_grid(
    ui: &Ui,
    session: &Session,
    origin: Pos2,
    cell: Vec2,
    tp: &TerminalPalette,
    focused: bool,
    live: bool,
    clip: Rect,
    marks: Option<(&[Match], usize)>,
) {
    let painter = ui.painter().with_clip_rect(clip.expand(1.0));
    let ctx = ui.ctx();
    let dark = theme::palette(ctx).dark;
    let font = terminal_font(ctx, Type::Terminal);
    let bold = terminal_font(ctx, Type::TerminalBold);
    let term = session.term.lock();
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let selection = content.selection;
    let cursor = content.cursor;
    let colors = content.colors;
    let mode = content.mode;

    let at = |line: usize, col: usize| {
        pos2(
            origin.x + col as f32 * cell.x,
            origin.y + line as f32 * cell.y,
        )
    };
    // Text runs: one galley for a stretch of ASCII in one style.
    struct Run {
        line: usize,
        col: usize,
        text: String,
        color: Color32,
        bold: bool,
    }
    let mut runs: Vec<Run> = Vec::new();
    let mut singles: Vec<(usize, usize, char, Color32, bool, bool)> = Vec::new();
    let mut lines_drawn: Vec<(usize, usize, Color32, Flags)> = Vec::new();
    let mut bg_run: Option<(usize, usize, usize, Color32)> = None;
    let flush_bg = |painter: &egui::Painter, run: &mut Option<(usize, usize, usize, Color32)>| {
        if let Some((line, start, end, color)) = run.take() {
            let min = at(line, start);
            painter.rect_filled(
                Rect::from_min_max(
                    min,
                    pos2(min.x + (end - start) as f32 * cell.x, min.y + cell.y),
                ),
                0.0,
                color,
            );
        }
    };
    let cursor_vp = (cursor.point.line.0 + offset, cursor.point.column.0);
    let mut cursor_cell: Option<(char, bool)> = None;
    // Find's matches on the screen, and which of them is the one shown.
    let rows = term.screen_lines() as i32;
    let shown: Vec<(&Match, bool)> = marks
        .map(|(all, current)| {
            all.iter()
                .enumerate()
                .filter(|(_, m)| m.end().line.0 + offset >= 0 && m.start().line.0 + offset < rows)
                .map(|(i, m)| (m, i == current))
                .collect()
        })
        .unwrap_or_default();
    for item in content.display_iter {
        let line = item.point.line.0 + offset;
        if line < 0 {
            continue;
        }
        let (line, col) = (line as usize, item.point.column.0);
        let c = item.cell;
        let flags = c.flags;
        if flags.contains(Flags::WIDE_CHAR_SPACER)
            || flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)
        {
            continue;
        }
        let mut fg = resolve(c.fg, colors, tp, dark);
        let mut bg = resolve(c.bg, colors, tp, dark);
        if flags.contains(Flags::DIM) && matches!(c.fg, AnsiColor::Named(NamedColor::Foreground)) {
            fg = tp.dim;
        }
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if selection.is_some_and(|s| s.contains(item.point)) {
            bg = tp.selection;
        }
        if let Some((_, current)) = shown.iter().find(|(m, _)| m.contains(&item.point)) {
            bg = if *current { tp.find_current } else { tp.find };
        }
        // Text a program set too close to its background (black on dark
        // green in the light theme, as tmux's status line is by default)
        // takes whichever of the terminal's own two colors reads.
        // Shapes (box drawing, blocks, Powerline's arrows) keep their
        // color: they join the cells around them, not text to be read.
        if (fg != tp.foreground || bg != tp.background) && fg != bg && !terminal::is_shape(c.c) {
            fg = readable(fg, bg, tp);
        }
        if flags.contains(Flags::HIDDEN) {
            fg = bg;
        }
        let width = if flags.contains(Flags::WIDE_CHAR) {
            2
        } else {
            1
        };
        if (line as i32, col) == cursor_vp {
            cursor_cell = Some((c.c, flags.contains(Flags::BOLD)));
        }
        // Backgrounds, merged along the line.
        match &mut bg_run {
            Some((l, _, end, color)) if *l == line && *end == col && *color == bg => *end += width,
            _ => {
                flush_bg(&painter, &mut bg_run);
                if bg != tp.background {
                    bg_run = Some((line, col, col + width, bg));
                }
            }
        }
        if flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT) {
            lines_drawn.push((line, col, fg, flags));
        }
        let ch = c.c;
        if ch == ' ' || ch == '\0' {
            continue;
        }
        let is_bold = flags.contains(Flags::BOLD);
        if ch.is_ascii() && width == 1 {
            match runs.last_mut() {
                Some(r)
                    if r.line == line
                        && r.col + r.text.len() == col
                        && r.color == fg
                        && r.bold == is_bold =>
                {
                    r.text.push(ch);
                }
                _ => runs.push(Run {
                    line,
                    col,
                    text: ch.to_string(),
                    color: fg,
                    bold: is_bold,
                }),
            }
        } else {
            singles.push((line, col, ch, fg, is_bold, width == 2));
        }
    }
    flush_bg(&painter, &mut bg_run);

    let text_y = |line: usize, g: &egui::Galley| at(line, 0).y + (cell.y - g.size().y) / 2.0;
    for r in runs {
        let g = painter.layout_no_wrap(
            r.text,
            if r.bold { bold.clone() } else { font.clone() },
            r.color,
        );
        let y = text_y(r.line, &g);
        painter.galley(pos2(at(r.line, r.col).x, y), g, r.color);
    }
    for (line, col, ch, color, is_bold, wide) in singles {
        // Edges from the grid, so neighbors share them exactly.
        let rect = Rect::from_min_max(at(line, col), at(line + 1, col + if wide { 2 } else { 1 }));
        if box_drawing(&painter, ch, rect, color) {
            continue;
        }
        let g = painter.layout_no_wrap(
            ch.to_string(),
            if is_bold { bold.clone() } else { font.clone() },
            color,
        );
        painter.galley(
            pos2(rect.center().x - g.size().x / 2.0, text_y(line, &g)),
            g,
            color,
        );
    }
    for (line, col, color, flags) in lines_drawn {
        let min = at(line, col);
        let x = min.x..=min.x + cell.x;
        if flags.intersects(Flags::ALL_UNDERLINES) {
            painter.hline(x.clone(), min.y + cell.y - 1.5, Stroke::new(1.0, color));
        }
        if flags.contains(Flags::STRIKEOUT) {
            painter.hline(x, min.y + cell.y / 2.0, Stroke::new(1.0, color));
        }
    }

    // The cursor: steady, never blinking (the kit lets nothing loop but a
    // spinner). Hollow while the terminal does not have the keyboard.
    if live
        && cursor.shape != CursorShape::Hidden
        && cursor_vp.0 >= 0
        && (cursor_vp.0 as usize) < term.screen_lines()
        && !mode.contains(TermMode::VI)
    {
        let (ch, is_bold) = cursor_cell.unwrap_or((' ', false));
        let rect = Rect::from_min_size(at(cursor_vp.0 as usize, cursor_vp.1), cell);
        let shape = if focused {
            cursor.shape
        } else {
            CursorShape::HollowBlock
        };
        match shape {
            CursorShape::Block => {
                painter.rect_filled(rect, 0.0, tp.cursor);
                if ch != ' ' && ch != '\0' && !box_drawing(&painter, ch, rect, tp.background) {
                    let g = painter.layout_no_wrap(
                        ch.to_string(),
                        if is_bold { bold.clone() } else { font.clone() },
                        tp.background,
                    );
                    painter.galley(
                        pos2(
                            rect.center().x - g.size().x / 2.0,
                            text_y(cursor_vp.0 as usize, &g),
                        ),
                        g,
                        tp.background,
                    );
                }
            }
            CursorShape::Underline => {
                painter.rect_filled(
                    Rect::from_min_max(pos2(rect.left(), rect.bottom() - 2.0), rect.max),
                    0.0,
                    tp.cursor,
                );
            }
            CursorShape::Beam => {
                painter.rect_filled(
                    Rect::from_min_max(rect.min, pos2(rect.left() + 2.0, rect.bottom())),
                    0.0,
                    tp.cursor,
                );
            }
            CursorShape::HollowBlock | CursorShape::Hidden => {
                painter.rect_stroke(
                    rect.shrink(0.5),
                    0.0,
                    Stroke::new(1.0, tp.cursor),
                    StrokeKind::Inside,
                );
            }
        }
    }
}

/// Draws the characters a terminal draws better than a font does: box
/// drawing (every light, heavy, double, dashed, rounded and diagonal
/// line), blocks and quadrants, Braille, and Powerline's separators, as
/// shapes that fill their cell exactly and meet their neighbors, on whole
/// pixels. False for any other character.
fn box_drawing(painter: &egui::Painter, ch: char, r: Rect, color: Color32) -> bool {
    let code = ch as u32;
    let px = painter.ctx().pixels_per_point();
    let snap = |v: f32| (v * px).round() / px;
    let one = 1.0f32.max(px.round()) / px;
    // At least one whole pixel each way: a line's two edges can round
    // to the same pixel, which would draw nothing.
    let fill = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let (x0, y0) = (snap(x0), snap(y0));
        let (x1, y1) = (snap(x1).max(x0 + 1.0 / px), snap(y1).max(y0 + 1.0 / px));
        painter.rect_filled(Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)), 0.0, color);
    };
    let at = |fx: f32, fy: f32| pos2(r.left() + fx * r.width(), r.top() + fy * r.height());
    let polygon = |points: Vec<Pos2>| {
        painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
    };
    let line = |points: Vec<Pos2>| {
        painter.add(egui::Shape::line(points, Stroke::new(one, color)));
    };
    match code {
        // Blocks: halves, eighths and shades.
        0x2580..=0x2595 => {
            let (x0, y0, x1, y1, alpha) = match code {
                0x2580 => (0.0, 0.0, 1.0, 0.5, 1.0),
                0x2581..=0x2588 => (0.0, 1.0 - (code - 0x2580) as f32 / 8.0, 1.0, 1.0, 1.0),
                0x2589..=0x258F => (0.0, 0.0, (0x2590 - code) as f32 / 8.0, 1.0, 1.0),
                0x2590 => (0.5, 0.0, 1.0, 1.0, 1.0),
                0x2591 => (0.0, 0.0, 1.0, 1.0, 0.25),
                0x2592 => (0.0, 0.0, 1.0, 1.0, 0.5),
                0x2593 => (0.0, 0.0, 1.0, 1.0, 0.75),
                0x2594 => (0.0, 0.0, 1.0, 0.125, 1.0),
                _ => (0.875, 0.0, 1.0, 1.0, 1.0),
            };
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(snap(at(x0, 0.0).x), snap(at(0.0, y0).y)),
                    pos2(snap(at(x1, 0.0).x), snap(at(0.0, y1).y)),
                ),
                0.0,
                color.gamma_multiply(alpha),
            );
            return true;
        }
        // Quadrants: which of upper left, upper right, lower left, lower
        // right are filled.
        0x2596..=0x259F => {
            let q: [bool; 4] = match code {
                0x2596 => [false, false, true, false],
                0x2597 => [false, false, false, true],
                0x2598 => [true, false, false, false],
                0x2599 => [true, false, true, true],
                0x259A => [true, false, false, true],
                0x259B => [true, true, true, false],
                0x259C => [true, true, false, true],
                0x259D => [false, true, false, false],
                0x259E => [false, true, true, false],
                _ => [false, true, true, true],
            };
            let (cx, cy) = (snap(r.center().x), snap(r.center().y));
            for (i, on) in q.into_iter().enumerate() {
                if on {
                    let (x0, x1) = if i % 2 == 0 {
                        (r.left(), cx)
                    } else {
                        (cx, r.right())
                    };
                    let (y0, y1) = if i < 2 {
                        (r.top(), cy)
                    } else {
                        (cy, r.bottom())
                    };
                    fill(x0, y0, x1, y1);
                }
            }
            return true;
        }
        // Braille: eight dots in two columns of four.
        0x2801..=0x28FF => {
            let bits = code - 0x2800;
            let dots = [
                (0, 0),
                (0, 1),
                (0, 2),
                (1, 0),
                (1, 1),
                (1, 2),
                (0, 3),
                (1, 3),
            ];
            let d = (r.width() / 4.0).min(r.height() / 8.0).max(one);
            for (bit, (col, row)) in dots.into_iter().enumerate() {
                if bits & (1 << bit) != 0 {
                    let c = at(0.25 + col as f32 * 0.5, 0.125 + row as f32 * 0.25);
                    painter.circle_filled(c, d / 2.0 + one * 0.25, color);
                }
            }
            return true;
        }
        0x2800 => return true,
        // Powerline: solid and line arrows, half circles and the slanted
        // triangles, the cell's full height so a prompt's segments join.
        0xE0B0 => polygon(vec![at(0.0, 0.0), at(1.0, 0.5), at(0.0, 1.0)]),
        0xE0B2 => polygon(vec![at(1.0, 0.0), at(1.0, 1.0), at(0.0, 0.5)]),
        0xE0B1 => line(vec![at(0.0, 0.0), at(1.0, 0.5), at(0.0, 1.0)]),
        0xE0B3 => line(vec![at(1.0, 0.0), at(0.0, 0.5), at(1.0, 1.0)]),
        0xE0B4..=0xE0B7 => {
            let right = code <= 0xE0B5;
            let solid = code.is_multiple_of(2);
            let points: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let a = std::f32::consts::PI * (i as f32 / 16.0 - 0.5);
                    let (s, c) = a.sin_cos();
                    if right {
                        at(c, 0.5 + s * 0.5)
                    } else {
                        at(1.0 - c, 0.5 + s * 0.5)
                    }
                })
                .collect();
            if solid {
                polygon(points);
            } else {
                line(points);
            }
        }
        0xE0B8 => polygon(vec![at(0.0, 0.0), at(1.0, 1.0), at(0.0, 1.0)]),
        0xE0BA => polygon(vec![at(1.0, 0.0), at(1.0, 1.0), at(0.0, 1.0)]),
        0xE0BC => polygon(vec![at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0)]),
        0xE0BE => polygon(vec![at(0.0, 0.0), at(1.0, 0.0), at(1.0, 1.0)]),
        0xE0B9 | 0xE0BF => line(vec![at(0.0, 0.0), at(1.0, 1.0)]),
        0xE0BB | 0xE0BD => line(vec![at(0.0, 1.0), at(1.0, 0.0)]),
        // Diagonals.
        0x2571 => line(vec![at(1.0, 0.0), at(0.0, 1.0)]),
        0x2572 => line(vec![at(0.0, 0.0), at(1.0, 1.0)]),
        0x2573 => {
            line(vec![at(1.0, 0.0), at(0.0, 1.0)]);
            line(vec![at(0.0, 0.0), at(1.0, 1.0)]);
        }
        // Rounded corners: a quarter circle between the two arms, which
        // run straight to the cell's edges on the light line's pixels.
        0x256D..=0x2570 => {
            let (sx, sy) = match code {
                0x256D => (1.0, 1.0),
                0x256E => (-1.0, 1.0),
                0x256F => (-1.0, -1.0),
                _ => (1.0, -1.0),
            };
            // The centers of the light lines this corner joins.
            let xc = snap(r.center().x - one / 2.0) + one / 2.0;
            let yc = snap(r.center().y - one / 2.0) + one / 2.0;
            let rad = (r.width() / 2.0).min(r.height() / 2.0);
            let center = pos2(xc + sx * rad, yc + sy * rad);
            let points: Vec<Pos2> = (0..=12)
                .map(|i| {
                    let a = std::f32::consts::FRAC_PI_2 * i as f32 / 12.0;
                    pos2(center.x - sx * rad * a.cos(), center.y - sy * rad * a.sin())
                })
                .collect();
            line(points);
            let edge_y = if sy > 0.0 { r.bottom() } else { r.top() };
            let (y0, y1) = if sy > 0.0 {
                (center.y, edge_y)
            } else {
                (edge_y, center.y)
            };
            fill(xc - one / 2.0, y0, xc + one / 2.0, y1);
            let edge_x = if sx > 0.0 { r.right() } else { r.left() };
            let (x0, x1) = if sx > 0.0 {
                (center.x, edge_x)
            } else {
                (edge_x, center.x)
            };
            if x1 > x0 {
                fill(x0, yc - one / 2.0, x1, yc + one / 2.0);
            }
        }
        _ => {
            let Some((arms, dashes)) = terminal::box_arms(code) else {
                return false;
            };
            box_lines(painter, arms, dashes, r, color);
        }
    }
    true
}

/// Draws a line-drawing character from its arms, as filled rectangles on
/// whole pixels so neighbors meet with no seam and no blur.
fn box_lines(painter: &egui::Painter, arms: [u8; 4], dashes: u8, r: Rect, color: Color32) {
    let px = painter.ctx().pixels_per_point();
    let snap = |v: f32| (v * px).round() / px;
    let one = 1.0f32.max(px.round()) / px;
    // At least one whole pixel each way: a line's two edges can round
    // to the same pixel, which would draw nothing.
    let fill = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let (x0, y0) = (snap(x0), snap(y0));
        let (x1, y1) = (snap(x1).max(x0 + 1.0 / px), snap(y1).max(y0 + 1.0 / px));
        painter.rect_filled(Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)), 0.0, color);
    };
    let (cx, cy) = (snap(r.center().x), snap(r.center().y));
    let [left, right, up, down] = arms;
    let width = |w: u8| if w == 2 { one * 2.0 } else { one };
    // A dashed line: its length cut into `dashes` with gaps between.
    if dashes > 1 {
        let n = dashes as f32;
        if left > 0 {
            let (w, step) = (width(left), r.width() / n);
            for i in 0..dashes {
                let x0 = r.left() + step * i as f32;
                fill(x0, cy - w / 2.0, x0 + step * 0.6, cy + w / 2.0);
            }
        } else {
            let (w, step) = (width(up), r.height() / n);
            for i in 0..dashes {
                let y0 = r.top() + step * i as f32;
                fill(cx - w / 2.0, y0, cx + w / 2.0, y0 + step * 0.6);
            }
        }
        return;
    }
    // The gap between a double line's two strokes, from the center.
    let g = snap(one * 1.5).max(one * 2.0);
    let t = one / 2.0;
    // Single and heavy lines: each arm from the edge to just past the
    // center, by half the widest line, so a corner closes. Meeting a
    // double line from one side only, an arm stops at its near stroke.
    let half = arms
        .iter()
        .map(|w| if *w == 3 { 0.0 } else { width(*w) })
        .fold(0.0, f32::max)
        / 2.0;
    let hline = |x0: f32, x1: f32, w: u8| fill(x0, cy - width(w) / 2.0, x1, cy + width(w) / 2.0);
    let vline = |y0: f32, y1: f32, w: u8| fill(cx - width(w) / 2.0, y0, cx + width(w) / 2.0, y1);
    let across_v = up == 3 || down == 3;
    let across_h = left == 3 || right == 3;
    if matches!(left, 1 | 2) {
        let end = if across_v && right == 0 {
            cx - g + t
        } else {
            cx + half
        };
        hline(r.left(), end, left);
    }
    if matches!(right, 1 | 2) {
        let start = if across_v && left == 0 {
            cx + g - t
        } else {
            cx - half
        };
        hline(start, r.right(), right);
    }
    if matches!(up, 1 | 2) {
        let end = if across_h && down == 0 {
            cy - g + t
        } else {
            cy + half
        };
        vline(r.top(), end, up);
    }
    if matches!(down, 1 | 2) {
        let start = if across_h && up == 0 {
            cy + g - t
        } else {
            cy - half
        };
        vline(start, r.bottom(), down);
    }
    // Double lines: two thin lines a gap apart, each turning or stopping
    // where its neighbor's lines cross it, as ╔ ╦ ╬ draw; meeting a single
    // line, they run to it.
    let side = |there: u8| match there {
        3 => -g,
        0 => g,
        _ => 0.0,
    };
    let dh = |x0: f32, x1: f32, y: f32| fill(x0, y - t, x1, y + t);
    let dv = |y0: f32, y1: f32, x: f32| fill(x - t, y0, x + t, y1);
    if left == 3 {
        dh(r.left(), cx + side(up) + t, cy - g);
        dh(r.left(), cx + side(down) + t, cy + g);
    }
    if right == 3 {
        dh(cx - side(up) - t, r.right(), cy - g);
        dh(cx - side(down) - t, r.right(), cy + g);
    }
    if up == 3 {
        dv(r.top(), cy + side(left) + t, cx - g);
        dv(r.top(), cy + side(right) + t, cx + g);
    }
    if down == 3 {
        dv(cy - side(left) - t, r.bottom(), cx - g);
        dv(cy - side(right) - t, r.bottom(), cx + g);
    }
}
