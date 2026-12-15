//! Dialogs and popovers.

use super::*;

// ---------------------------------------------------------------- Dialog

/// A dialog: centered over the backdrop, 520 wide (640 for a code or a
/// list), 16 corner, 24 padding, fading in while it rises. Its title
/// (`dialog_title`) and its buttons (`dialog_buttons`) stay put while the
/// content between them scrolls, however tall it is.
fn shrinks_key(id: Id) -> Id {
    id.with("shrinks")
}

/// Lets the dialog `id` shrink to what it shows, as a list filtered as
/// the person types does; others keep their height while open.
pub fn dialog_shrinks(ctx: &egui::Context, id: Id) {
    ctx.data_mut(|d| d.insert_temp(shrinks_key(id), true));
}

/// Lets the dialog `id` take its content's height again, once: another
/// view of it was chosen (a tab of its own), so its buttons may move.
pub fn dialog_reset(ctx: &egui::Context, id: Id) {
    ctx.data_mut(|d| d.remove::<(f32, u64)>(id.with("view")));
}

fn covers_key(id: Id) -> Id {
    id.with("covers")
}

/// Lets the dialog `id` cover what is under it, another dialog included,
/// with the page's own ground: large print over a dialog shows alone.
pub fn dialog_covers(ctx: &egui::Context, id: Id) {
    ctx.data_mut(|d| d.insert_temp(covers_key(id), true));
}

pub fn dialog<R>(
    ctx: &egui::Context,
    id: Id,
    wide: bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::ModalResponse<R> {
    let p = theme::palette(ctx);
    // Fading in from its first pass, as it rises into place.
    let fade = theme::appear(ctx, id.with("fade"), Motion::Enter);
    let frame = egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(size::BORDER, p.float_border()))
        .corner_radius(corner(radius::SHEET))
        .shadow(p.float_shadow(true))
        .inner_margin(Margin::same(space::S6 as i8));
    let width = if wide {
        size::DIALOG_WIDE
    } else {
        size::DIALOG
    };
    let rise = (1.0 - fade) * kit_rise();
    let screen = ctx.content_rect();
    let pass = ctx.cumulative_pass_nr();
    let fresh = |key: Id| {
        ctx.data(|d| d.get_temp::<(f32, u64)>(key))
            .filter(|(_, seen)| *seen + 1 >= pass)
            .map(|(v, _)| v)
    };
    // What the last pass measured: the title's height, the buttons' and
    // the content's. The first pass of a dialog only measures.
    let measured_key = id.with("measured");
    let measured = ctx
        .data(|d| d.get_temp::<([f32; 3], u64)>(measured_key))
        .filter(|(_, seen)| *seen + 1 >= pass)
        .map(|(m, _)| m);
    let [title_h, buttons_h, content_h] = measured.unwrap_or_default();
    let gap = |h: f32| if h > 0.0 { space::S4 } else { 0.0 };
    let chrome = space::S6 * 2.0 + title_h + gap(title_h) + buttons_h + gap(buttons_h);
    let room = (screen.height() - space::S8 * 2.0 - chrome).max(120.0);
    // The content's place never shrinks while the dialog is open, so the
    // buttons never move up under the pointer (a next step, a shorter
    // answer); it grows downward, to the window's edge, then scrolls.
    let view_key = id.with("view");
    // A dialog with no buttons to keep still (the Command Palette) fits
    // what it shows, growing and shrinking with it.
    let shrinks = ctx.data(|d| d.get_temp::<bool>(shrinks_key(id)).unwrap_or(false));
    let view = if shrinks {
        content_h.min(room)
    } else {
        content_h.max(fresh(view_key).unwrap_or(0.0)).min(room)
    };
    if measured.is_some() {
        ctx.data_mut(|d| d.insert_temp(view_key, (view, pass)));
    }
    // Centered when it opens, then held by its top: content that grows
    // extends it downward, so nothing above moves.
    let height = chrome + view;
    let key = id.with("top");
    let area = if measured.is_some() {
        let top = fresh(key).unwrap_or(((screen.height() - height) / 2.0).max(space::S8));
        // Never past the window's bottom edge.
        let top = top.min(screen.height() - space::S8 - height).max(space::S8);
        ctx.data_mut(|d| d.insert_temp(key, (top, pass)));
        egui::Modal::default_area(id)
            .fade_in(false)
            .anchor(egui::Align2::CENTER_TOP, vec2(0.0, top + rise))
    } else {
        egui::Modal::default_area(id)
            .fade_in(false)
            .default_pos(screen.center() + vec2(0.0, rise))
    };
    let slots_key = Id::unique("dialog-slots");
    let covers = ctx.data(|d| d.get_temp::<bool>(covers_key(id)).unwrap_or(false));
    let backdrop = if covers {
        p.background.gamma_multiply(0.94)
    } else {
        p.backdrop
    };
    let response = egui::Modal::new(id)
        .area(area)
        .backdrop_color(backdrop.gamma_multiply(fade))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_opacity(fade);
            ui.spacing_mut().item_spacing.y = 0.0;
            let room_w = (ctx.content_rect().width() - space::S8 * 2.0).max(280.0);
            let w = (width - space::S6 * 2.0).min(room_w);
            ui.set_width(w);
            let top = ui.cursor().min;
            let title = Rect::from_min_size(top, vec2(w, title_h));
            let buttons = Rect::from_min_size(
                pos2(
                    top.x,
                    top.y + title_h + gap(title_h) + view + gap(buttons_h),
                ),
                vec2(w, buttons_h),
            );
            // For `dialog_title` and `dialog_buttons`: which dialog they
            // belong to, and where they go this pass.
            ctx.data_mut(|d| {
                d.insert_temp(slots_key, (id, title, buttons, pass));
                d.remove::<(f32, u64)>(id.with("title-h"));
                d.remove::<(f32, u64)>(id.with("buttons-h"));
            });
            ui.add_space(title_h + gap(title_h));
            // Content taller than its room keeps its scrollbar shown, in
            // a lane of its own beside the text: a row cut off at the
            // buttons then reads as more to come, not as the end.
            ui.spacing_mut().scroll.floating = false;
            ui.spacing_mut().scroll.bar_inner_margin = space::S3;
            ui.spacing_mut().scroll.bar_outer_margin = 0.0;
            let area = egui::ScrollArea::vertical()
                .id_salt(id.with("content"))
                .max_height(view)
                .min_scrolled_height(view)
                .auto_shrink([false, false]);
            let shown = area.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = space::S3;
                add(ui)
            });
            // Where the content goes on past an edge, the edge says so: a
            // hairline and a 24-point fade, as the kit's other scrolled
            // strips do, so a line cut there reads as more to come.
            {
                let inner = shown.inner_rect;
                let off = shown.state.clamped_offset().y;
                let above = off > 0.5;
                let below = off + inner.height() < shown.content_size.y - 0.5;
                let painter = ui.painter_at(inner);
                for (on, top) in [(above, true), (below, false)] {
                    if on {
                        scroll_edge(&painter, inner, p.surface, p.border, top);
                    }
                }
            }
            ui.add_space(gap(buttons_h) + buttons_h);
            let got = |k: &str| fresh(id.with(k)).unwrap_or(0.0);
            let now = [got("title-h"), got("buttons-h"), shown.content_size.y];
            let settled =
                measured.is_some_and(|m| m.iter().zip(now).all(|(a, b)| (a - b).abs() < 0.5));
            ctx.data_mut(|d| d.insert_temp(measured_key, (now, pass)));
            if !settled {
                ctx.request_discard("a dialog measured its title, content and buttons");
            }
            shown.inner
        });
    ctx.data_mut(|d| d.remove::<(Id, Rect, Rect, u64)>(slots_key));
    keep_focus_inside(ctx, &response);
    response
}

/// Tab and Shift+Tab stay among the dialog's own controls: the modal's
/// backdrop and its frame take clicks, so egui counts them as stops, and
/// nothing behind the dialog is one either. Focus that lands on one goes
/// on, in the direction it was going, to the next real control.
fn keep_focus_inside<R>(ctx: &egui::Context, modal: &egui::ModalResponse<R>) {
    if !modal.is_top_modal {
        return;
    }
    let Some(focused) = ctx.memory(|m| m.focused()) else {
        return;
    };
    let dialog = modal.response.rect;
    let stray = ctx.read_response(focused).is_some_and(|r| {
        r.layer_id != modal.response.layer_id
            // The backdrop (the whole window) and the frame (the whole
            // dialog): no control is that big.
            || r.rect.width() * r.rect.height() >= dialog.width() * dialog.height() * 0.8
    }) || focused == modal.backdrop_response.id;
    if stray {
        let back = ctx.input(|i| i.modifiers.shift);
        ctx.memory_mut(|m| {
            m.move_focus(if back {
                egui::FocusDirection::Previous
            } else {
                egui::FocusDirection::Next
            })
        });
        ctx.request_repaint();
    }
}

/// The edge of a scrolled view that has more past it: a 24-point fade
/// from `fill` and a hairline in `line`, at the top or the bottom.
fn scroll_edge(painter: &egui::Painter, view: Rect, fill: Color32, line: Color32, top: bool) {
    const FADE: f32 = 24.0;
    let (edge, inside) = if top {
        (view.top(), view.top() + FADE)
    } else {
        (view.bottom(), view.bottom() - FADE)
    };
    let clear = Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), 0);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(pos2(view.left(), edge), fill);
    mesh.colored_vertex(pos2(view.right(), edge), fill);
    mesh.colored_vertex(pos2(view.right(), inside), clear);
    mesh.colored_vertex(pos2(view.left(), inside), clear);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
    let y = if top { edge + 0.5 } else { edge - 0.5 };
    painter.hline(view.x_range(), y, Stroke::new(size::BORDER, line));
}

/// Where the dialog being drawn puts its title or its buttons this pass.
fn dialog_slot(ui: &Ui, title: bool) -> Option<(Id, Rect)> {
    let pass = ui.ctx().cumulative_pass_nr();
    ui.ctx()
        .data(|d| d.get_temp::<(Id, Rect, Rect, u64)>(Id::unique("dialog-slots")))
        .filter(|(_, _, _, seen)| *seen == pass)
        .map(|(id, t, b, _)| (id, if title { t } else { b }))
}

/// Draws `add` in a dialog's fixed slot, out of the scrolling content, and
/// records how tall it was for the next pass.
fn in_slot(ui: &mut Ui, id: Id, slot: Rect, key: &str, add: impl FnOnce(&mut Ui)) {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(
                slot.min,
                vec2(slot.width(), f32::INFINITY),
            ))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    // Its own clip: the content's scroll area does not cut it.
    child.set_clip_rect(slot.expand(space::S1));
    add(&mut child);
    let h = child.min_rect().height();
    let pass = ui.ctx().cumulative_pass_nr();
    ui.ctx()
        .data_mut(|d| d.insert_temp(id.with(key), (h, pass)));
}

/// A dialog's title: Title type, fixed at the dialog's top.
pub fn dialog_title(ui: &mut Ui, title: &str) {
    dialog_head(ui, title, None);
}

/// A dialog's title and optional subtitle, fixed at the dialog's top.
pub fn dialog_head(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    let p = theme::palette(ui.ctx());
    let draw = |ui: &mut Ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = space::S1;
            text(ui, title, Type::Title, p.text);
            if let Some(sub) = subtitle.filter(|s| !s.is_empty()) {
                text(ui, sub, Type::Small, p.muted);
            }
        });
    };
    match dialog_slot(ui, true) {
        Some((id, slot)) => in_slot(ui, id, slot, "title-h", draw),
        None => draw(ui),
    }
}

/// Buttons side by side (brand/README.md, "Button Groups and Choice
/// Rows"): one height, right-aligned, each at least `BUTTON_MIN`, drawn
/// right to left so the action the caller draws first is at the right.
/// A dialog's footer and a banner's answer and its other way use it.
pub fn button_row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), theme::density(ui.ctx()).control),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = space::S2;
            // Short labels (Done, Copy) are never stubby.
            ui.spacing_mut().interact_size.x = size::BUTTON_MIN;
            add(ui);
        },
    );
}

/// [`button_row`], with its buttons drawn in reading order (the action
/// last), so Tab goes through them left to right as they read; the row is
/// still right-aligned, by the width it took the pass before.
pub fn button_row_in_order(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let key = ui.scope_id().with("row-in-order");
    let pass = ui.ctx().cumulative_pass_nr();
    let last = ui
        .ctx()
        .data(|d| d.get_temp::<(f32, u64)>(key))
        .filter(|(_, seen)| *seen + 1 >= pass)
        .map(|(w, _)| w);
    let room = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(room, theme::density(ui.ctx()).control),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = space::S2;
            ui.spacing_mut().interact_size.x = size::BUTTON_MIN;
            ui.add_space((room - last.unwrap_or(room)).max(0.0));
            let start = ui.cursor().min.x;
            add(ui);
            let used = ui.min_rect().right() - start;
            let moved = last.is_none_or(|w| (w - used).abs() > 0.5);
            ui.ctx().data_mut(|d| d.insert_temp(key, (used, pass)));
            if moved {
                ui.ctx().request_discard("a row of buttons measured itself");
            }
        },
    );
}

/// [`dialog_buttons`], drawn in reading order ([`button_row_in_order`]).
pub fn dialog_buttons_in_order(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let row = |ui: &mut Ui| button_row_in_order(ui, add);
    match dialog_slot(ui, false) {
        Some((id, slot)) => in_slot(ui, id, slot, "buttons-h", row),
        None => {
            ui.add_space(space::S2);
            row(ui);
        }
    }
}

/// The buttons at a dialog's bottom right, fixed under the content: the
/// action on the right, Cancel to its left, always in that order. `action`
/// is drawn by the caller (first, in a right-to-left row). The row never
/// moves up while its dialog is open (see `dialog`).
pub fn dialog_buttons(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let row = |ui: &mut Ui| button_row(ui, add);
    match dialog_slot(ui, false) {
        Some((id, slot)) => in_slot(ui, id, slot, "buttons-h", row),
        None => {
            ui.add_space(space::S2);
            row(ui);
        }
    }
}
