//! Lamps, statuses and cards.

use super::*;

// ------------------------------------------------------- Lamp and Status

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lamp {
    /// Signal green: ready, open.
    Live,
    Idle,
    /// Amber: something will need attention.
    Attention,
    /// Red: it failed.
    Failed,
    /// Something working (Waking): the spinner in the lamp's place.
    Working,
}

pub fn lamp_color(p: &Palette, lamp: Lamp) -> Color32 {
    match lamp {
        Lamp::Live => p.live,
        Lamp::Idle | Lamp::Working => p.faint,
        Lamp::Attention => p.warning,
        Lamp::Failed => p.danger,
    }
}

/// The 8-point lamp, steady, centered at `c`.
pub fn paint_lamp(painter: &egui::Painter, c: Pos2, color: Color32) {
    painter.circle_filled(c, size::LAMP / 2.0, color);
}

/// A lamp at `c`, or the spinner in its place for something working.
pub fn paint_lamp_at(ui: &Ui, c: Pos2, lamp: Lamp) {
    draw_lamp(ui, c, lamp, None, 1.0);
}

/// A lamp that crossfades when it changes (brand/README.md, "Motion"):
/// from one color to the next, or between a lamp and the spinner.
/// `id` is the thing it belongs to.
pub fn paint_lamp_changing(ui: &Ui, id: Id, c: Pos2, lamp: Lamp) {
    match theme::changed(ui.ctx(), id.with("lamp"), &lamp) {
        Some((was, t)) if was != Lamp::Working && lamp != Lamp::Working => {
            draw_lamp(ui, c, lamp, Some((was, t)), 1.0);
        }
        Some((was, t)) => {
            draw_lamp(ui, c, was, None, 1.0 - t);
            draw_lamp(ui, c, lamp, None, t);
        }
        None => draw_lamp(ui, c, lamp, None, 1.0),
    }
}

/// A lamp (its color on its way from `from`'s, when given), or the
/// spinner, at `opacity`.
fn draw_lamp(ui: &Ui, c: Pos2, lamp: Lamp, from: Option<(Lamp, f32)>, opacity: f32) {
    let p = theme::palette(ui.ctx());
    let mut painter = ui.painter().clone();
    painter.multiply_opacity(opacity);
    if lamp == Lamp::Working {
        paint_spinner(
            &painter,
            ui.ctx(),
            Rect::from_center_size(c, Vec2::splat(size::LAMP + space::S1)),
            p.muted,
        );
    } else {
        let color = match from {
            Some((was, t)) => lerp_color(lamp_color(&p, was), lamp_color(&p, lamp), t),
            None => lamp_color(&p, lamp),
        };
        paint_lamp(&painter, c, color);
    }
}

/// A status: a lamp and a word in Status type, nothing behind it.
pub fn status(ui: &mut Ui, lamp: Lamp, word: &str) -> Response {
    let p = theme::palette(ui.ctx());
    let g = galley(ui, word, Type::Status, p.text);
    let w = size::LAMP + space::S2 + g.size().x;
    let (rect, response) =
        ui.allocate_exact_size(vec2(w, g.size().y.max(size::LAMP)), Sense::hover());
    paint_status(ui, Some(response.id), rect.left_center(), lamp, g);
    response
}

/// A quiet mark for something that passed and stays passed (a check In
/// Place, an action Done): the check icon and the word, both muted. A lamp
/// is kept for what is live or needs attention.
pub fn passed(ui: &mut Ui, word: &str) -> Response {
    let p = theme::palette(ui.ctx());
    let g = galley(ui, word, Type::Status, p.muted);
    let w = size::ICON + space::S1 + g.size().x;
    let (rect, response) =
        ui.allocate_exact_size(vec2(w, g.size().y.max(size::ICON)), Sense::hover());
    draw_icon(
        ui.painter(),
        Icon::Check,
        Rect::from_min_size(
            pos2(rect.left(), rect.center().y - size::ICON / 2.0),
            Vec2::splat(size::ICON),
        ),
        p.muted,
    );
    ui.painter().galley(
        pos2(
            rect.left() + size::ICON + space::S1,
            rect.center().y - g.size().y / 2.0,
        ),
        g,
        p.muted,
    );
    response
}

/// A status drawn with its left edge at `left_center`; returns its width.
/// With the `id` of what it belongs to, a change crossfades: the lamp and
/// the word.
pub fn paint_status(
    ui: &Ui,
    id: Option<Id>,
    left_center: Pos2,
    lamp: Lamp,
    g: Arc<egui::Galley>,
) -> f32 {
    let p = theme::palette(ui.ctx());
    let c = pos2(left_center.x + size::LAMP / 2.0, left_center.y);
    let x = left_center.x + size::LAMP + space::S2;
    let w = g.size().x;
    let Some(id) = id else {
        paint_lamp_at(ui, c, lamp);
        ui.painter()
            .galley(pos2(x, left_center.y - g.size().y / 2.0), g, p.text);
        return size::LAMP + space::S2 + w;
    };
    paint_lamp_changing(ui, id, c, lamp);
    let word = g.text().to_owned();
    match theme::changed(ui.ctx(), id.with("word"), &word) {
        Some((was, t)) => {
            let old = galley(ui, was, Type::Status, p.text);
            let mut painter = ui.painter().clone();
            painter.multiply_opacity(1.0 - t);
            painter.galley(pos2(x, left_center.y - old.size().y / 2.0), old, p.text);
            let mut painter = ui.painter().clone();
            painter.multiply_opacity(t);
            painter.galley(pos2(x, left_center.y - g.size().y / 2.0), g, p.text);
        }
        None => {
            ui.painter()
                .galley(pos2(x, left_center.y - g.size().y / 2.0), g, p.text);
        }
    }
    size::LAMP + space::S2 + w
}

// ------------------------------------------------------------------ Card

/// A card: surface, 1-point border, 12 corner, padding by density.
pub fn card(ctx: &egui::Context) -> egui::Frame {
    let p = theme::palette(ctx);
    let pad = theme::density(ctx).card_padding;
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(size::BORDER, p.border))
        .corner_radius(corner(radius::CARD))
        .inner_margin(Margin::same(pad as i8))
}

/// A card you can open, painted for `response`: under the pointer its
/// border is the strong border and its surface the hover surface.
pub fn paint_card(ui: &Ui, rect: Rect, response: &Response, openable: bool) {
    let p = theme::palette(ui.ctx());
    let hover = theme::animate(
        ui.ctx(),
        response.id.with("hover"),
        openable && response.hovered(),
        Motion::State,
    );
    let pressed = theme::press(
        ui.ctx(),
        response.id.with("press"),
        openable && response.is_pointer_button_down_on(),
    );
    ui.painter().rect(
        rect,
        corner(radius::CARD),
        lerp_color(
            lerp_color(p.surface, p.surface_hover, hover),
            p.row_hover,
            pressed,
        ),
        Stroke::new(size::BORDER, lerp_color(p.border, p.border_strong, hover)),
        StrokeKind::Inside,
    );
    focus_ring(ui, response, rect, radius::CARD);
}

/// The admin lock chip at the Fleet page's head (brand/README.md, "Lock
/// Chip"): a pill on the surface with the border, the padlock (open while
/// unlocked) in the muted color and the words in Status type. Pressing it
/// opens what it means (`chip.title`, `chip.help`) with `chip.press` there
/// to do it; true the frame that button is pressed.
pub fn lock_chip(ui: &mut Ui, chip: &pace_client::kit::LockChip) -> bool {
    let p = theme::palette(ui.ctx());
    let g = galley(ui, &chip.label, Type::Status, p.text);
    // The control's height, as the buttons beside it on the page head.
    let h = theme::density(ui.ctx()).control;
    let w = space::S3 + size::ICON + space::S2 + g.size().x + space::S3;
    let (rect, response) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let hot = response.hovered() || response.has_focus();
    let (fill, stroke) = if hot {
        (p.surface_hover, Stroke::new(size::BORDER, p.border_strong))
    } else {
        (p.surface, Stroke::new(size::BORDER, p.border))
    };
    ui.painter().rect(
        rect,
        egui::CornerRadius::same((h / 2.0) as u8),
        fill,
        stroke,
        egui::StrokeKind::Inside,
    );
    let icon = Rect::from_min_size(
        pos2(rect.left() + space::S3, rect.center().y - size::ICON / 2.0),
        Vec2::splat(size::ICON),
    );
    draw_icon(
        ui.painter(),
        if chip.locked {
            Icon::Lock
        } else {
            Icon::Unlock
        },
        icon,
        p.muted,
    );
    ui.painter().galley(
        pos2(icon.right() + space::S2, rect.center().y - g.size().y / 2.0),
        g,
        p.text,
    );
    focus_ring(ui, &response, rect, h / 2.0);
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let mut pressed = false;
    menu(&response).show(|ui| {
        egui::Frame::new()
            .inner_margin(Margin::same(space::S3 as i8))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = space::S2;
                text(ui, &chip.title, Type::Label, p.text);
                text(ui, &chip.help, Type::Small, p.muted);
                if !chip.press.is_empty() {
                    gap(ui, space::S2);
                    if Button::secondary(&chip.press).show(ui).clicked() {
                        pressed = true;
                        ui.close();
                    }
                }
            });
    });
    pressed
}
