//! A computer as the pages show it: its last picture, Home's lead card and
//! the other cards, and the chips that filter them. What each says and does
//! is the shared core's (`pace_client::home`).

use super::*;
use crate::pictures::Shown;
use pace_client::{CardAct, CardButton, ComputerCard};

/// The core's lamp as the kit draws it: the spinner while something works.
pub fn lamp_of(kind: pace_client::flow::LampKind, working: bool) -> Lamp {
    use pace_client::flow::LampKind as K;
    match kind {
        _ if working => Lamp::Working,
        K::Live => Lamp::Live,
        K::Warning => Lamp::Attention,
        K::Failed => Lamp::Failed,
        K::Idle | K::Good => Lamp::Idle,
    }
}

// ---------------------------------------------------------- Last Picture

/// What stands in for a picture there is none of.
#[derive(Clone, Copy)]
pub struct Stand {
    pub kind: DeviceKind,
    /// On the window's ground (the sidebar, the rail), not in a card.
    pub on_ground: bool,
    /// The drawing's side.
    pub icon: f32,
    /// Where the drawing stands in a coast: this far from the place's left
    /// and its foot, to the drawing's own lines. Alone, it is centered.
    pub set_in: f32,
}

/// What a computer's screen last showed, or what stands in for it (its
/// coast on a card, its drawing alone in a small place), in `rect` with
/// corners of `r`. To a screen reader it is nothing: the words beside
/// it are the computer.
pub fn last_picture(ui: &Ui, rect: Rect, r: f32, shown: &Shown, stand: Stand) {
    let p = theme::palette(ui.ctx());
    let ground = if stand.on_ground {
        p.ground_quiet
    } else {
        p.quiet
    };
    let painter = ui.painter();
    painter.rect_filled(rect, corner(r), ground);
    match shown {
        Shown::Nothing => {
            draw_icon(
                painter,
                kind_icon(stand.kind),
                Rect::from_center_size(rect.center(), Vec2::splat(stand.icon)),
                p.muted,
            );
            return;
        }
        Shown::Loading => return,
        Shown::Picture { layers, drawing } => {
            for (texture, part, opacity) in layers {
                painter.add(
                    egui::epaint::RectShape::filled(
                        rect,
                        corner(r),
                        Color32::WHITE.gamma_multiply(*opacity), // not a kit color: the picture's own, untinted
                    )
                    .with_texture(*texture, *part),
                );
            }
            if *drawing > 0.0 {
                // The drawing's lines start an eighth into its square.
                let inset = stand.set_in - stand.icon / 8.0;
                let at = pos2(rect.left() + inset, rect.bottom() - inset - stand.icon);
                let mut painter = painter.clone();
                painter.multiply_opacity(*drawing);
                draw_icon(
                    &painter,
                    kind_icon(stand.kind),
                    Rect::from_min_size(at, Vec2::splat(stand.icon)),
                    p.muted,
                );
            }
        }
    }
    painter.rect_stroke(
        rect,
        corner(r),
        Stroke::new(size::BORDER, p.picture_edge),
        StrokeKind::Inside,
    );
}

// ----------------------------------------------------------------- Cards

/// What was pressed on a computer's card, and its menu's button: the page
/// opens the menu from it, and from a secondary click on the card.
pub struct Card {
    pub act: Option<CardAct>,
    pub whole: Response,
    pub more: Response,
}

/// A soft button of a card's: the word with its icon, at `rect`.
fn card_button(ui: &Ui, rect: Rect, id: Id, b: &CardButton, icon: Icon) -> bool {
    let p = theme::palette(ui.ctx());
    let active = b.enabled && !b.busy;
    let r = ui.interact(
        rect,
        id,
        if active {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, active, &b.name));
    let hover = theme::animate(
        ui.ctx(),
        id.with("hover"),
        active && r.hovered(),
        Motion::State,
    );
    let pressed = theme::press(
        ui.ctx(),
        id.with("press"),
        active && r.is_pointer_button_down_on(),
    );
    let mut painter = ui.painter().clone();
    if !b.enabled {
        painter.multiply_opacity(pace_brand::tokens::opacity::DISABLED);
    }
    let fill = lerp_color(p.quiet, p.quiet_press, hover);
    painter.rect_filled(
        rect,
        corner(radius::CONTROL),
        lerp_color(fill, p.row_press, pressed),
    );
    let gap = space::S2;
    let room = rect.width() - size::ICON_PLACE - gap - space::S2 * 2.0;
    let g = elided(ui, &b.label, Type::Strong, p.text, room);
    let mut x = rect.center().x - (size::ICON_PLACE + gap + g.size().x) / 2.0;
    let mark = Rect::from_center_size(
        pos2(x + size::ICON_PLACE / 2.0, rect.center().y),
        Vec2::splat(size::ICON_PLACE),
    );
    if b.busy {
        paint_spinner(
            &painter,
            ui.ctx(),
            Rect::from_center_size(mark.center(), Vec2::splat(LAMP_SPINNER)),
            p.muted,
        );
    } else {
        draw_icon(&painter, icon, mark, p.text);
    }
    x += size::ICON_PLACE + gap;
    painter.galley(pos2(x, rect.center().y - g.size().y / 2.0), g, p.text);
    focus_ring(ui, &r, rect, radius::CONTROL);
    if !b.why.is_empty() {
        tooltip(ui, &r, &b.why, &[]);
    }
    r.clicked()
}

/// The icon of what a card's button does.
fn act_icon(act: &CardAct) -> Icon {
    match act {
        CardAct::OpenTerminal { .. } => Icon::Terminal,
        CardAct::BrowseFiles { .. } => Icon::Folder,
        CardAct::Wake | CardAct::Nothing => Icon::Power,
        CardAct::OpenScreen | CardAct::Show | CardAct::Explain { .. } => Icon::Desktop,
    }
}

/// How wide a card's worded button is.
fn card_button_width(ui: &Ui, label: &str) -> f32 {
    space::S3 * 2.0
        + size::ICON_PLACE
        + space::S2
        + galley(ui, label, Type::Strong, Color32::PLACEHOLDER)
            .size()
            .x
}

/// The status on a card: the lamp, its word in `ink`, then after a middle
/// dot each of `more` whole, as far as they fit.
fn card_status(
    ui: &Ui,
    id: Id,
    left_center: Pos2,
    width: f32,
    card: &ComputerCard,
    more: &[String],
    ink: Color32,
) {
    let p = theme::palette(ui.ctx());
    let lead = size::LAMP + space::S2 - space::S0_5;
    paint_lamp_changing(
        ui,
        id,
        pos2(left_center.x + size::LAMP / 2.0, left_center.y),
        lamp_of(card.lamp, card.working),
    );
    let mut x = left_center.x + lead;
    let right = left_center.x + width;
    let word = elided(ui, &card.status, Type::Status, ink, right - x);
    let y = |g: &egui::Galley| left_center.y - g.size().y / 2.0;
    ui.painter().galley(pos2(x, y(&word)), word.clone(), ink);
    x += word.size().x;
    for part in more.iter().filter(|part| !part.is_empty()) {
        let g = galley(ui, format!(" · {part}"), Type::Small, p.faint);
        if x + g.size().x > right {
            break;
        }
        ui.painter().galley(pos2(x, y(&g)), g.clone(), p.faint);
        x += g.size().x;
    }
}

/// The least the lead card's words have beside its picture.
const WORDS_LEAST: f32 = 300.0;

/// Home's lead card: the computer used last, its picture large, its one
/// main button and the others beside it. Where the page is narrow the
/// picture goes on top.
pub fn lead_card(
    ui: &mut Ui,
    id: Id,
    card: &ComputerCard,
    picture: impl FnOnce(&egui::Context, Vec2) -> Shown,
) -> Card {
    use pace_brand::lead as L;
    let ctx = ui.ctx().clone();
    let p = theme::palette(&ctx);
    let width = ui.available_width();
    let stacked = width < L::STACK_BELOW;
    let control = theme::density(&ctx).control;
    let main_h = L::CONTROL.max(control + space::S2);
    // The words' column from its first line to its last button.
    let line = |t: Type| theme::line(&ctx, t);
    let status_h = line(Type::Status) + space::S1;
    let words_h = status_h
        + space::S3
        + line(Type::Lead)
        + space::S0_5
        + line(Type::Body)
        + space::S5
        + main_h
        + if card.buttons.is_empty() && !stacked {
            0.0
        } else {
            L::GAP + control
        };
    let picture_h = if stacked {
        // Cut shorter in a short window, so the buttons show under it.
        ((width - L::INSET * 2.0) / L::ASPECT_STACKED)
            .min((ctx.content_rect().height() * 0.34).max(140.0))
    } else {
        0.0
    };
    let height = if stacked {
        L::INSET + picture_h + space::S5 + words_h + space::S5
    } else {
        L::HEIGHT.max(words_h + L::PADDING * 2.0)
    };
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let whole = ui.interact(rect, id, Sense::click());
    whole.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &card.spoken));
    let opens = !matches!(card.press, CardAct::Nothing);
    paint_card_with(ui, rect, radius::LEAD, &whole, opens);
    let inside = rect.shrink(L::INSET);
    let (pic, words) = if stacked {
        let pic = Rect::from_min_size(inside.min, vec2(inside.width(), picture_h));
        (
            pic,
            Rect::from_min_max(
                pos2(rect.left() + space::S5, pic.bottom() + space::S5),
                rect.max - Vec2::splat(space::S5),
            ),
        )
    } else {
        // The words keep room for their buttons, at any Text Size; the
        // picture has the rest, up to its share.
        let least = WORDS_LEAST * theme::appearance(&ctx).text_size.kit().scale().max(1.0);
        let w = (width * L::PICTURE_SHARE)
            .min(width - L::INSET - L::PADDING * 2.0 - least)
            .round();
        let pic = Rect::from_min_max(pos2(inside.right() - w, inside.top()), inside.max);
        (
            pic,
            Rect::from_min_max(
                rect.min + Vec2::splat(L::PADDING),
                pos2(pic.left() - L::PADDING, rect.bottom() - L::PADDING),
            ),
        )
    };
    let shown = picture(&ctx, pic.size());
    last_picture(
        ui,
        pic,
        radius::concentric(radius::LEAD, L::INSET),
        &shown,
        Stand {
            kind: card.kind,
            on_ground: false,
            icon: pace_brand::tokens::coast::GLYPH_LEAD,
            // In line with where the words stand in the card.
            set_in: L::PADDING - L::INSET,
        },
    );
    // From the top: how it stands, its name, what it is.
    let mut y = words.top();
    let delay = [card.delay.clone()];
    card_status(
        ui,
        id,
        pos2(words.left(), y + status_h / 2.0),
        words.width(),
        card,
        &delay,
        p.text,
    );
    y += status_h + space::S3;
    let name = elided(ui, &card.label, Type::Lead, p.text, words.width());
    ui.painter().galley(
        pos2(words.left(), y + (line(Type::Lead) - name.size().y) / 2.0),
        name,
        p.text,
    );
    y += line(Type::Lead) + space::S0_5;
    let what = fitted(ui, &card.line, Type::Body, words.width());
    let what = elided(ui, &what, Type::Body, p.muted, words.width());
    ui.painter().galley(pos2(words.left(), y), what, p.muted);
    // From the foot: the buttons beside the main one, and the main one.
    let mut act = None;
    let row = Rect::from_min_max(pos2(words.left(), words.bottom() - control), words.max);
    let more_rect = Rect::from_min_max(pos2(row.right() - control, row.top()), row.max);
    let side = (!card.buttons.is_empty()).then(|| {
        let room = more_rect.left() - L::GAP - row.left();
        let n = card.buttons.len() as f32;
        ((room - L::GAP * (n - 1.0)) / n, room)
    });
    let main_bottom = row.top() - L::GAP;
    let main = Rect::from_min_max(
        pos2(words.left(), main_bottom - main_h),
        pos2(words.right(), main_bottom),
    );
    if main_button(ui, main, id.with("main"), &card.main) {
        act = Some(card.main.act.clone());
    }
    if let Some((w, _)) = side {
        for (i, b) in card.buttons.iter().enumerate() {
            let at = Rect::from_min_size(
                pos2(row.left() + (w + L::GAP) * i as f32, row.top()),
                vec2(w, row.height()),
            );
            if card_button(ui, at, id.with(("beside", i)), b, act_icon(&b.act)) {
                act = Some(b.act.clone());
            }
        }
    }
    // More takes the end of the row; alone there, it is at its start.
    let more_rect = if side.is_none() {
        Rect::from_min_size(row.min, more_rect.size())
    } else {
        more_rect
    };
    let more = ui.interact(more_rect, id.with("more"), Sense::click());
    IconButton::new(Icon::More, &format!("More for {}", card.label))
        .place()
        .soft()
        .paint(ui, more_rect, &more);
    if act.is_none() && whole.clicked() {
        act = Some(card.press.clone());
    }
    Card { act, whole, more }
}

/// The lead card's main button: the accent's fill, its word at the left
/// and an arrow at the right.
fn main_button(ui: &Ui, rect: Rect, id: Id, b: &CardButton) -> bool {
    let p = theme::palette(ui.ctx());
    let active = b.enabled && !b.busy;
    let r = ui.interact(
        rect,
        id,
        if active {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, active, &b.name));
    let hover = theme::animate(
        ui.ctx(),
        id.with("hover"),
        active && r.hovered(),
        Motion::State,
    );
    let pressed = theme::press(
        ui.ctx(),
        id.with("press"),
        active && r.is_pointer_button_down_on(),
    );
    let mut painter = ui.painter().clone();
    if !b.enabled {
        painter.multiply_opacity(pace_brand::tokens::opacity::DISABLED);
    }
    let fill = lerp_color(p.accent, p.accent_hover, hover);
    painter.rect_filled(
        rect,
        corner(radius::CONTROL),
        lerp_color(fill, lerp_color(p.accent, p.accent_hover, 2.0), pressed),
    );
    let end = Rect::from_center_size(
        pos2(
            rect.right() - space::S4 - size::ICON_PLACE / 2.0,
            rect.center().y,
        ),
        Vec2::splat(size::ICON_PLACE),
    );
    let g = elided(
        ui,
        &b.label,
        Type::Name,
        p.on_accent,
        end.left() - space::S2 - rect.left() - space::S4,
    );
    painter.galley(
        pos2(rect.left() + space::S4, rect.center().y - g.size().y / 2.0),
        g,
        p.on_accent,
    );
    if b.busy {
        let spin = Rect::from_center_size(end.center(), Vec2::splat(size::ICON));
        paint_spinner(&painter, ui.ctx(), spin, p.on_accent);
    } else {
        let icon = if b.act == CardAct::Wake {
            Icon::Power
        } else {
            Icon::ArrowRight
        };
        draw_icon(&painter, icon, end, p.on_accent);
    }
    focus_ring(ui, &r, rect, radius::CONTROL);
    if !b.why.is_empty() {
        tooltip(ui, &r, &b.why, &[]);
    }
    r.clicked()
}

/// How tall a picture card `width` wide is.
pub fn picture_card_height(ctx: &egui::Context, width: f32) -> f32 {
    use pace_brand::card as C;
    let words = theme::line(ctx, Type::Heading) + space::S0_5 + theme::line(ctx, Type::Status);
    picture_h(width)
        + C::INSET * 2.0
        + C::WORDS_TOP
        + words.max(size::ICON_BUTTON)
        + C::WORDS_BOTTOM
}

fn picture_h(width: f32) -> f32 {
    use pace_brand::card as C;
    ((width - C::INSET * 2.0) / C::ASPECT).round()
}

/// One of the other computers on Home, at `rect`: its picture, its name and
/// status, and what it offers beside them. A press anywhere else on it does
/// the one thing it is for.
pub fn picture_card(
    ui: &Ui,
    rect: Rect,
    id: Id,
    card: &ComputerCard,
    picture: impl FnOnce(&egui::Context, Vec2) -> Shown,
) -> Card {
    use pace_brand::card as C;
    let ctx = ui.ctx().clone();
    let p = theme::palette(&ctx);
    let whole = ui.interact(rect, id, Sense::click());
    whole.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &card.spoken));
    let opens = !matches!(card.press, CardAct::Nothing);
    paint_card_with(ui, rect, radius::CARD, &whole, opens);
    let inside = rect.shrink(C::INSET);
    let pic = Rect::from_min_size(inside.min, vec2(inside.width(), picture_h(rect.width())));
    let shown = picture(&ctx, pic.size());
    last_picture(
        ui,
        pic,
        radius::concentric(radius::CARD, C::INSET),
        &shown,
        Stand {
            kind: card.kind,
            on_ground: false,
            icon: pace_brand::tokens::coast::GLYPH,
            set_in: C::WORDS_INSET,
        },
    );
    let name_h = theme::line(&ctx, Type::Heading);
    let status_h = theme::line(&ctx, Type::Status);
    let words = Rect::from_min_max(
        pos2(inside.left() + C::WORDS_INSET, pic.bottom() + C::WORDS_TOP),
        pos2(
            inside.right() - C::WORDS_INSET,
            inside.bottom() - C::WORDS_BOTTOM,
        ),
    );
    // From the right, so the words take what is left: More, then the
    // others, their drawings (not their squares) in line with the words'
    // edge.
    let mut act = None;
    let square = size::ICON_BUTTON;
    let mut right = words.right() + (square - size::ICON_PLACE) / 2.0;
    let mut slot = |w: f32, h: f32, gap: f32| {
        let r = Rect::from_min_size(pos2(right - w, words.center().y - h / 2.0), vec2(w, h));
        right = r.left() - gap;
        r
    };
    let more_rect = slot(square, square, space::S1);
    for (i, b) in card.buttons.iter().enumerate().rev() {
        let at = id.with(("beside", i));
        if matches!(b.act, CardAct::Wake | CardAct::Nothing) {
            let r = slot(card_button_width(ui, &b.label), square, space::S2);
            if card_button(ui, r, at, b, act_icon(&b.act)) {
                act = Some(b.act.clone());
            }
            continue;
        }
        let r = slot(square, square, space::S1);
        let response = ui.interact(
            r,
            at,
            if b.enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let name = if b.why.is_empty() { &b.name } else { &b.why };
        IconButton::new(act_icon(&b.act), name)
            .place()
            .enabled(b.enabled)
            .paint(ui, r, &response);
        if response.clicked() {
            act = Some(b.act.clone());
        }
    }
    let more = ui.interact(more_rect, id.with("more"), Sense::click());
    IconButton::new(Icon::More, &format!("More for {}", card.label))
        .place()
        .paint(ui, more_rect, &more);
    let room = right - words.left();
    let top = words.center().y - (name_h + space::S0_5 + status_h) / 2.0;
    let name = elided(ui, &card.label, Type::Heading, p.text, room);
    ui.painter().galley(
        pos2(words.left(), top + (name_h - name.size().y) / 2.0),
        name,
        p.text,
    );
    card_status(
        ui,
        id,
        pos2(words.left(), top + name_h + space::S0_5 + status_h / 2.0),
        room,
        card,
        &card.line,
        p.muted,
    );
    if act.is_none() && whole.clicked() {
        act = Some(card.press.clone());
    }
    Card { act, whole, more }
}

/// As many of `parts` as fit `width`, whole, joined by middle dots: the
/// last ones go first. They come in the order they matter.
pub fn fitted(ui: &Ui, parts: &[String], t: Type, width: f32) -> String {
    let mut parts = parts;
    while parts.len() > 1 {
        let joined = parts.join(" · ");
        if galley(ui, &joined, t, Color32::PLACEHOLDER).size().x <= width {
            return joined;
        }
        parts = &parts[..parts.len() - 1];
    }
    parts.concat()
}

// ----------------------------------------------------------------- Chips

/// One chip of a filter: its words, and whether it is the chosen one.
pub struct Chip<'a> {
    pub label: &'a str,
    pub chosen: bool,
}

/// A filter's choices in one row, which scrolls sideways when it is full.
/// Each chip's response, in order.
pub fn chips(ui: &mut Ui, id: &str, width: f32, chips: &[Chip]) -> Vec<Response> {
    use pace_brand::chips as K;
    let ctx = ui.ctx().clone();
    let p = theme::palette(&ctx);
    let height = chips_height(&ctx);
    let mut out = Vec::new();
    // Room for the focus ring, which the scrolled view would cut.
    let ring = size::FOCUS_OFFSET + size::FOCUS_RING;
    let (slot, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let view = slot.expand(ring);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(view));
    let scrolled = egui::ScrollArea::horizontal()
        .id_salt(id)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(&mut child, |ui| {
            let words: Vec<_> = chips
                .iter()
                .map(|c| galley(ui, c.label, Type::Label, Color32::PLACEHOLDER))
                .collect();
            let total = words
                .iter()
                .map(|g| g.size().x + K::INSET * 2.0 + K::GAP)
                .sum::<f32>()
                - K::GAP
                + ring * 2.0;
            let (row, _) = ui.allocate_exact_size(vec2(total, view.height()), Sense::hover());
            let mut x = row.left() + ring;
            for (chip, g) in chips.iter().zip(words) {
                let rect = Rect::from_min_size(
                    pos2(x, row.top() + ring),
                    vec2(g.size().x + K::INSET * 2.0, height),
                );
                x = rect.right() + K::GAP;
                let r = ui.interact(rect, Id::unique((id, chip.label)), Sense::click());
                r.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::RadioButton,
                        true,
                        chip.chosen,
                        chip.label,
                    )
                });
                let hover = theme::animate(&ctx, r.id.with("hover"), r.hovered(), Motion::State);
                let on = theme::animate(&ctx, r.id.with("on"), chip.chosen, Motion::State);
                let rest = lerp_color(p.quiet, p.quiet_press, hover);
                let ink = lerp_color(lerp_color(p.muted, p.text, hover), p.on_accent, on);
                ui.painter().rect_filled(
                    rect,
                    corner(radius::CONTROL),
                    lerp_color(rest, p.accent, on),
                );
                ui.painter().galley(rect.center() - g.size() / 2.0, g, ink);
                focus_ring(ui, &r, rect, radius::CONTROL);
                if r.gained_focus() {
                    r.scroll_to_me(None);
                }
                out.push(r);
            }
        });
    let off = scrolled.state.clamped_offset().x;
    let past = scrolled.content_size.x - scrolled.inner_rect.width();
    if off > 0.5 {
        side_fade(ui.painter(), view, p.background, true);
    }
    if off < past - 0.5 {
        side_fade(ui.painter(), view, p.background, false);
    }
    out
}

/// How tall the chips are: 34, and never shorter than their words' line
/// with 4 above and below.
pub fn chips_height(ctx: &egui::Context) -> f32 {
    pace_brand::chips::HEIGHT.max(theme::line(ctx, Type::Label) + space::S2)
}

/// A 24-point fade from `fill` over the left or right edge of `view`: a
/// strip that scrolls sideways has more past that edge.
pub fn side_fade(painter: &egui::Painter, view: Rect, fill: Color32, left: bool) {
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

/// As [`side_fade`], over the top or bottom of a view that scrolls.
pub fn end_fade(painter: &egui::Painter, view: Rect, fill: Color32, top: bool) {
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
}
