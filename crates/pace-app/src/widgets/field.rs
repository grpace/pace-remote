//! What a person sets or types in: switches, fields, selects and
//! checkboxes.

use super::*;

// ---------------------------------------------------------------- Switch

/// A switch, 36 by 20. `pending` shows a spinner in the thumb and takes no
/// press; a disabled switch is at 45% opacity.
pub fn switch(ui: &mut Ui, on: &mut bool, enabled: bool, pending: bool, name: &str) -> Response {
    let p = theme::palette(ui.ctx());
    let active = enabled && !pending;
    let (rect, mut response) = ui.allocate_exact_size(
        vec2(size::ICON_BUTTON + space::S1, space::S5),
        if active {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, active, *on, name));
    let t = theme::animate(ui.ctx(), response.id, *on, Motion::Move);
    let x = theme::glide(
        ui.ctx(),
        response.id.with("thumb"),
        if *on { 1.0 } else { 0.0 },
    );
    let mut painter = ui.painter().clone();
    if !enabled {
        painter.multiply_opacity(0.45);
    }
    painter.rect_filled(
        rect,
        corner(radius::LAMP),
        lerp_color(p.border_strong, p.accent, t),
    );
    let thumb_r = rect.height() / 2.0 - space::S0_5;
    let cx = egui::lerp(
        (rect.left() + rect.height() / 2.0)..=(rect.right() - rect.height() / 2.0),
        x,
    );
    let c = pos2(cx, rect.center().y);
    // While off, the thumb's edge in the strong border: a disabled switch
    // in the light theme is faded, and the white thumb on its light track
    // would otherwise go with it.
    painter.circle(
        c,
        thumb_r,
        lerp_color(theme::color(pace_brand::switch::THUMB), p.on_accent, t),
        Stroke::new(
            size::BORDER,
            lerp_color(p.border_strong, Color32::TRANSPARENT, t),
        ),
    );
    if pending {
        paint_spinner(
            &painter,
            ui.ctx(),
            Rect::from_center_size(c, Vec2::splat(thumb_r * 1.5)),
            if *on { p.accent } else { p.muted },
        );
    }
    focus_ring(ui, &response, rect, rect.height() / 2.0);
    response
}

// ----------------------------------------------------------------- Field

/// The frame around a field's control: 1-point strong border, 8 corner,
/// red when there is an error, the ring on focus.
fn field_box(ui: &Ui, rect: Rect, focused: bool, error: bool) {
    let p = theme::palette(ui.ctx());
    ui.painter().rect(
        rect,
        corner(radius::CONTROL),
        p.surface,
        Stroke::new(size::BORDER, if error { p.danger } else { p.border_strong }),
        StrokeKind::Inside,
    );
    if focused {
        ui.painter().rect_stroke(
            rect.expand(size::FOCUS_OFFSET),
            corner(radius::CONTROL + size::FOCUS_OFFSET),
            Stroke::new(size::FOCUS_RING, p.accent),
            StrokeKind::Outside,
        );
    }
}

/// A field: its label above (Label type), the control, and a hint or an
/// error below. Mono for codes. Returns the text edit's response.
pub struct Field<'a> {
    label: Option<&'a str>,
    hint: Option<&'a str>,
    error: Option<&'a str>,
    placeholder: &'a str,
    mono: bool,
    enabled: bool,
    id: Option<Id>,
    password: bool,
    /// Keep the line under it even with nothing to say there.
    reserve: bool,
}

impl<'a> Field<'a> {
    pub fn new(label: &'a str) -> Self {
        Self {
            label: Some(label),
            hint: None,
            error: None,
            placeholder: "",
            mono: false,
            enabled: true,
            id: None,
            password: false,
            reserve: false,
        }
    }

    /// Holds the line under the field for an error that may appear, so
    /// that nothing below it moves while the dialog is open.
    pub fn reserve(mut self) -> Self {
        self.reserve = true;
        self
    }

    /// What is typed is drawn as dots, never as itself: a secret such as a
    /// recovery code, which no screen shows back whole.
    pub fn password(mut self) -> Self {
        self.password = true;
        self
    }

    /// A field without a label above it.
    pub fn bare() -> Self {
        Self {
            label: None,
            ..Self::new("")
        }
    }
    pub fn hint(mut self, hint: &'a str) -> Self {
        self.hint = Some(hint);
        self
    }
    pub fn error(mut self, error: Option<&'a str>) -> Self {
        self.error = error;
        self
    }
    pub fn placeholder(mut self, placeholder: &'a str) -> Self {
        self.placeholder = placeholder;
        self
    }
    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    pub fn show(self, ui: &mut Ui, value: &mut String) -> Response {
        let p = theme::palette(ui.ctx());
        let ctx = ui.ctx().clone();
        // Its parts are 4 apart; what follows it keeps the layout's gap.
        let after = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = space::S1;
        if let Some(label) = self.label {
            text(ui, label, Type::Label, p.text);
        }
        let width = ui.available_width();
        let control = theme::density(&ctx).control;
        let t = if self.mono { Type::Code } else { Type::Body };
        let height = control.max(theme::line(&ctx, t) + space::S2 * 2.0);
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let id = self.id.unwrap_or_else(|| ui.next_auto_id());
        let focused = ui.memory(|m| m.has_focus(id));
        field_box(ui, rect, focused, self.error.is_some());
        let mut inner = rect.shrink2(vec2(space::S3, 0.0));
        // A secret has Show and Hide at its right, so a long one can be
        // checked, as on every platform; hidden again when it is drawn anew.
        let shown_id = id.with("shown");
        let mut shown =
            self.password && ctx.data(|d| d.get_temp::<bool>(shown_id).unwrap_or(false));
        if self.password {
            let side = size::ICON_BUTTON;
            let eye = Rect::from_center_size(
                pos2(rect.right() - space::S1 - side / 2.0, rect.center().y),
                Vec2::splat(side),
            );
            inner.max.x = eye.left() - space::S1;
            let name = if shown { "Hide" } else { "Show" };
            let r = ui
                .scope_builder(egui::UiBuilder::new().max_rect(eye), |ui| {
                    IconButton::new(if shown { Icon::EyeOff } else { Icon::Eye }, name).show(ui)
                })
                .inner;
            if r.clicked() {
                shown = !shown;
                ctx.data_mut(|d| d.insert_temp(shown_id, shown));
            }
        }
        // One line, which scrolls sideways for a long pasted code.
        let edit = egui::TextEdit::singleline(value)
            .id(id)
            .password(self.password && !shown)
            .frame(egui::Frame::NONE)
            .font(theme::font(&ctx, t))
            .text_color(p.text)
            .hint_text(
                egui::RichText::new(self.placeholder)
                    .color(p.faint)
                    .font(theme::font(&ctx, t)),
            )
            .margin(Margin::symmetric(0, 0))
            .align(Align2::LEFT_CENTER)
            .min_size(vec2(inner.width(), inner.height()))
            .desired_width(inner.width());
        let response = ui
            .scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                ui.add_enabled(self.enabled, edit)
            })
            .inner;
        // A screen reader names the field by the line drawn above it.
        if let Some(label) = self.label.filter(|label| !label.is_empty()) {
            ctx.accesskit_node_builder(response.id, |node| node.set_label(label));
        }
        if let Some(error) = self.error {
            text(ui, error, Type::Small, p.danger_text);
        } else if let Some(hint) = self.hint {
            text(ui, hint, Type::Small, p.muted);
        } else if self.reserve {
            ui.allocate_space(vec2(width, theme::line(&ctx, Type::Small)));
        }
        ui.spacing_mut().item_spacing.y = after;
        ui.add_space((after - space::S1).max(0.0));
        response
    }
}

/// The search field: a Field with a 16 search icon at its left and, once
/// there is text, a clear button at its right.
pub fn search_field(
    ui: &mut Ui,
    id: Id,
    value: &mut String,
    placeholder: &str,
    width: f32,
) -> Response {
    search_field_ringed(ui, id, value, placeholder, width, true)
}

fn search_field_ringed(
    ui: &mut Ui,
    id: Id,
    value: &mut String,
    placeholder: &str,
    width: f32,
    ring: bool,
) -> Response {
    let p = theme::palette(ui.ctx());
    let ctx = ui.ctx().clone();
    let control = theme::density(&ctx).control;
    let (rect, _) = ui.allocate_exact_size(
        vec2(width.min(ui.available_width()), control),
        Sense::hover(),
    );
    let focused = ring && ui.memory(|m| m.has_focus(id));
    field_box(ui, rect, focused, false);
    let icon = Rect::from_center_size(
        pos2(rect.left() + space::S3 + size::ICON / 2.0, rect.center().y),
        Vec2::splat(size::ICON),
    );
    draw_icon(ui.painter(), Icon::Search, icon, p.muted);
    let clear_w = if value.is_empty() {
        0.0
    } else {
        size::CONTROL_INLINE + space::S1
    };
    let inner = Rect::from_min_max(
        pos2(icon.right() + space::S2, rect.top()),
        pos2(rect.right() - space::S2 - clear_w, rect.bottom()),
    );
    let edit = egui::TextEdit::singleline(value)
        .id(id)
        .frame(egui::Frame::NONE)
        .font(theme::font(&ctx, Type::Body))
        .text_color(p.text)
        .hint_text(
            egui::RichText::new(placeholder)
                .color(p.faint)
                .font(theme::font(&ctx, Type::Body)),
        )
        .margin(Margin::ZERO)
        .align(Align2::LEFT_CENTER)
        .min_size(inner.size())
        .desired_width(inner.width());
    let response = ui
        .scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| ui.add(edit))
        .inner;
    if !value.is_empty() {
        let r = Rect::from_center_size(
            pos2(
                rect.right() - space::S1 - size::CONTROL_INLINE / 2.0,
                rect.center().y,
            ),
            Vec2::splat(size::CONTROL_INLINE),
        );
        let clear = ui.interact(r, id.with("clear"), Sense::click());
        let hover = clear.hovered();
        if hover {
            ui.painter()
                .rect_filled(r, corner(radius::KEY), p.row_hover);
        }
        draw_icon(
            ui.painter(),
            Icon::Close,
            Rect::from_center_size(r.center(), Vec2::splat(size::ICON * 0.75)),
            if hover { p.text } else { p.muted },
        );
        clear.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Clear"));
        if clear.clicked() {
            value.clear();
            response.request_focus();
        }
    }
    response
}

/// The small Copy button, the same everywhere: it reads "Copied" for a
/// while after.
pub fn copy_button(ui: &mut Ui, id: Id, value: &str) -> Response {
    copy_with(ui, id, "Copy", false, || value.to_owned())
}

/// The small Copy button for an assistant or a bug report, under the words
/// it belongs to and lined up with them. Its text is made when it is
/// pressed.
pub fn copy_for_ai(ui: &mut Ui, id: Id, value: impl FnOnce() -> String) -> Response {
    copy_with(ui, id, &pace_client::for_ai_words().label, true, value)
}

fn copy_with(
    ui: &mut Ui,
    id: Id,
    name: &str,
    flush: bool,
    value: impl FnOnce() -> String,
) -> Response {
    let copied = copied(ui, id);
    let mut button = Button::quiet(if copied { "Copied" } else { name })
        .icon(if copied { Icon::Check } else { Icon::Copy })
        .inline();
    if flush {
        button = button.flush();
    }
    let r = button.show(ui);
    if r.clicked() {
        copied_now(ui, id, &value());
    }
    r
}

// ---------------------------------------------------------------- Select

/// The width a select needs to show the longest of `labels`: the selects
/// of one group take the widest of them all, so they line up.
pub fn select_width(ui: &Ui, labels: &[&str]) -> f32 {
    let widest = labels
        .iter()
        .map(|l| galley(ui, *l, Type::Label, Color32::PLACEHOLDER).size().x)
        .fold(0.0, f32::max);
    space::S3 + widest + space::S2 + size::ICON + space::S2
}

/// A select with options, with a width shared with the others in its
/// group.
pub struct Select<'a> {
    name: &'a str,
    width: Option<f32>,
}

impl<'a> Select<'a> {
    pub fn new(name: &'a str) -> Self {
        Self { name, width: None }
    }
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn show<T: Copy + PartialEq>(
        self,
        ui: &mut Ui,
        choices: &[(T, &str)],
        value: &mut T,
    ) -> bool {
        let name = self.name;
        let p = theme::palette(ui.ctx());
        let current = choices
            .iter()
            .find(|(v, _)| v == value)
            .map_or("", |(_, l)| *l);
        let control = theme::density(ui.ctx()).control;
        let labels: Vec<&str> = choices.iter().map(|(_, l)| *l).collect();
        let width = self.width.unwrap_or_else(|| select_width(ui, &labels));
        let (rect, response) = ui.allocate_exact_size(vec2(width, control), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::ComboBox, true, format!("{name}: {current}"))
        });
        let hover = theme::animate(
            ui.ctx(),
            response.id.with("hover"),
            response.hovered(),
            Motion::State,
        );
        ui.painter().rect(
            rect,
            corner(radius::CONTROL),
            lerp_color(p.surface, p.surface_hover, hover),
            Stroke::new(size::BORDER, p.border_strong),
            StrokeKind::Inside,
        );
        let x = rect.left() + space::S3;
        let g = galley(ui, current, Type::Label, p.text);
        ui.painter()
            .galley(pos2(x, rect.center().y - g.size().y / 2.0), g, p.text);
        draw_icon(
            ui.painter(),
            Icon::ChevronDown,
            Rect::from_center_size(
                pos2(rect.right() - space::S2 - size::ICON / 2.0, rect.center().y),
                Vec2::splat(size::ICON),
            ),
            p.muted,
        );
        focus_ring(ui, &response, rect, radius::CONTROL);
        let mut changed = false;
        // Its menu is as wide as the select (more only if a row needs it),
        // its left edge on the select's: the popover's padding and border
        // are inside that width.
        let chrome = (space::S1 + size::BORDER) * 2.0;
        let lead = size::ICON + space::S2;
        let rows = labels
            .iter()
            .map(|l| galley(ui, *l, Type::Label, p.text).size().x)
            .fold(0.0, f32::max)
            + space::S2 * 2.0
            + lead;
        egui::Popup::menu(&response)
            .frame(popover_frame(&response.ctx))
            .gap(space::S1)
            .width((width - chrome).max(rows))
            .align(egui::RectAlign::BOTTOM_START)
            .align_alternatives(&[egui::RectAlign::TOP_START])
            .show(|ui| {
                // Never narrower than the select it drops from.
                ui.set_min_width((width - chrome).max(rows));
                for (v, label) in choices {
                    let chosen = v == value;
                    let row = MenuRow::new(label).check(chosen);
                    if menu_row(ui, row).clicked() {
                        if !chosen {
                            *value = *v;
                            changed = true;
                        }
                        ui.close();
                    }
                }
            });
        changed
    }
}

// -------------------------------------------------------------- Checkbox

/// A checkbox: 16 square, 4 corner, a check in the on-accent color on the
/// accent when on. Its label is in Label type beside it.
pub fn checkbox(ui: &mut Ui, on: &mut bool, label: &str, enabled: bool) -> Response {
    let p = theme::palette(ui.ctx());
    let g = galley(ui, label, Type::Label, p.text);
    let row = size::ICON_BUTTON;
    let (rect, mut response) = ui.allocate_exact_size(
        vec2(size::ICON + space::S2 + g.size().x, row),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, *on, label));
    let t = theme::animate(ui.ctx(), response.id, *on, Motion::State);
    let mut painter = ui.painter().clone();
    if !enabled {
        painter.multiply_opacity(0.45);
    }
    let bx = Rect::from_min_size(
        pos2(rect.left(), rect.center().y - size::ICON / 2.0),
        Vec2::splat(size::ICON),
    );
    painter.rect(
        bx,
        corner(radius::KEY),
        lerp_color(p.surface, p.accent, t),
        Stroke::new(size::BORDER, lerp_color(p.border_strong, p.accent, t)),
        StrokeKind::Inside,
    );
    if t > 0.0 {
        draw_icon(
            &painter,
            Icon::Check,
            bx.shrink(space::S0_5),
            p.on_accent.gamma_multiply(t),
        );
    }
    painter.galley(
        pos2(bx.right() + space::S2, rect.center().y - g.size().y / 2.0),
        g,
        p.text,
    );
    focus_ring(ui, &response, bx, radius::KEY);
    response
}

// ----------------------------------------------------------------- Radio

/// A radio button: 16 circle, accent ring and inner dot when selected. Its
/// label is in Label type beside it.
pub fn radio(ui: &mut Ui, selected: bool, label: &str, enabled: bool) -> Response {
    let p = theme::palette(ui.ctx());
    let g = galley(ui, label, Type::Label, p.text);
    let row = size::ICON_BUTTON;
    let (rect, response) = ui.allocate_exact_size(
        vec2(size::ICON + space::S2 + g.size().x, row),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, selected, label)
    });
    let t = theme::animate(ui.ctx(), response.id, selected, Motion::State);
    let mut painter = ui.painter().clone();
    if !enabled {
        painter.multiply_opacity(0.45);
    }
    let bx = Rect::from_min_size(
        pos2(rect.left(), rect.center().y - size::ICON / 2.0),
        Vec2::splat(size::ICON),
    );
    let center = bx.center();
    let r = size::ICON / 2.0;
    painter.circle(
        center,
        r - size::BORDER / 2.0,
        lerp_color(p.surface, p.accent, t),
        Stroke::new(size::BORDER, lerp_color(p.border_strong, p.accent, t)),
    );
    if t > 0.0 {
        painter.circle_filled(center, 3.0 * t, p.on_accent.gamma_multiply(t));
    }
    painter.galley(
        pos2(bx.right() + space::S2, rect.center().y - g.size().y / 2.0),
        g,
        p.text,
    );
    focus_ring(ui, &response, bx, r);
    response
}
