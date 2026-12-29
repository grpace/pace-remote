//! Buttons and what goes on them: the button, the icon button and its
//! tooltip, and key caps.

use super::*;

// ---------------------------------------------------------------- Button

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// The accent fill: one to a view.
    Primary,
    /// Surface with the strong border.
    Secondary,
    /// No fill, the text color.
    Quiet,
    /// Red fill, only as a confirmation's one action.
    Danger,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Height {
    /// Comfortable or Compact, as Appearance says.
    Control,
    /// 24, inside a field or a code block.
    Inline,
}

/// A button as the kit describes it. Acts on release (`clicked`).
pub struct Button<'a> {
    label: &'a str,
    kind: Kind,
    height: Height,
    icon: Option<Icon>,
    enabled: bool,
    busy: Option<&'a str>,
    why_disabled: Option<&'a str>,
    keys: &'a [&'a str],
    flush: bool,
    danger_text: bool,
    /// A Quiet button with the soft fill at rest (`Button::soft`).
    soft: bool,
    /// At least this wide: a group's shared width.
    min_width: f32,
    /// Its icon's side: 16, or a page head's 18 (`Button::place`).
    side: f32,
}

impl<'a> Button<'a> {
    pub fn new(label: &'a str, kind: Kind) -> Self {
        Self {
            label,
            kind,
            height: Height::Control,
            icon: None,
            enabled: true,
            busy: None,
            why_disabled: None,
            keys: &[],
            flush: false,
            danger_text: false,
            soft: false,
            min_width: 0.0,
            side: size::ICON,
        }
    }
    /// With the 18 icon of a page's head and the lead card.
    pub fn place(mut self) -> Self {
        self.side = size::ICON_PLACE;
        self
    }
    /// At least `width` wide, its words centered: the width a group of
    /// buttons shares (brand/README.md, "Button Groups and Choice Rows").
    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }
    /// The least width here: its own, or what the row it sits in asks of
    /// every button (a dialog's footer asks for `size::BUTTON_MIN`).
    fn least(&self, ui: &Ui) -> f32 {
        let row = match self.height {
            Height::Control if !self.flush => ui.spacing().interact_size.x,
            _ => 0.0,
        };
        self.min_width.max(row)
    }
    pub fn primary(label: &'a str) -> Self {
        Self::new(label, Kind::Primary)
    }
    pub fn secondary(label: &'a str) -> Self {
        Self::new(label, Kind::Secondary)
    }
    pub fn quiet(label: &'a str) -> Self {
        Self::new(label, Kind::Quiet)
    }
    pub fn danger(label: &'a str) -> Self {
        Self::new(label, Kind::Danger)
    }
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn inline(mut self) -> Self {
        self.height = Height::Inline;
        self
    }
    /// A destructive action in a list or before its confirmation (End,
    /// Replace studio…): a Secondary or Quiet button with its label in the
    /// danger's text color. The red fill is the confirmation's alone.
    /// A Quiet button with the soft fill at rest, where bare words would
    /// read as text (an action beside a heading or a finished step), as a
    /// touch screen shows every Quiet button (brand/README.md, "Button").
    pub fn soft(mut self) -> Self {
        self.soft = true;
        self
    }
    pub fn danger_text(mut self) -> Self {
        self.danger_text = true;
        self
    }
    /// A Quiet button under the text it belongs to: its label lines up
    /// with that text, and its padding reaches out into the margin.
    pub fn flush(mut self) -> Self {
        self.flush = true;
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    /// Disabled, with the reason shown on hover.
    pub fn disabled_because(mut self, disabled: bool, why: &'a str) -> Self {
        if disabled {
            self.enabled = false;
            self.why_disabled = Some(why);
        }
        self
    }
    /// Working: a spinner where the icon goes, and what is happening.
    pub fn busy(mut self, busy: bool, saying: &'a str) -> Self {
        if busy {
            self.busy = Some(saying);
        }
        self
    }
    /// The shortcut, shown in its tooltip as key caps.
    pub fn keys(mut self, keys: &'a [&'a str]) -> Self {
        self.keys = keys;
        self
    }

    /// How wide it will be: its label or busy words, whichever is wider,
    /// with its icon and padding.
    pub fn width(&self, ui: &Ui) -> f32 {
        let pad = match self.height {
            Height::Control => space::S4,
            Height::Inline => space::S2,
        };
        let text_w = galley(ui, self.label, Type::Strong, Color32::PLACEHOLDER)
            .size()
            .x
            .max(self.busy.map_or(0.0, |b| {
                galley(ui, b, Type::Strong, Color32::PLACEHOLDER).size().x
            }));
        let lead = if self.icon.is_some() || self.busy.is_some() {
            self.side + space::S2
        } else {
            0.0
        };
        (pad * 2.0 + lead + text_w).max(self.least(ui))
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        let (height, pad) = match self.height {
            Height::Control => (theme::density(&ctx).control, space::S4),
            Height::Inline => (size::CONTROL_INLINE, space::S2),
        };
        let label = galley(ui, self.label, Type::Strong, Color32::PLACEHOLDER);
        let busy_label = self
            .busy
            .map(|b| galley(ui, b, Type::Strong, Color32::PLACEHOLDER));
        let lead = if self.icon.is_some() || self.busy.is_some() {
            self.side + space::S2
        } else {
            0.0
        };
        // Busy keeps the width.
        let text_w = label
            .size()
            .x
            .max(busy_label.as_ref().map_or(0.0, |g| g.size().x));
        let natural = pad * 2.0 + lead + text_w;
        let width = natural.max(self.least(ui));
        let active = self.enabled && self.busy.is_none();
        let sense = if active {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, response) = if self.flush {
            // The space it takes starts at its label; it draws and takes
            // clicks from its padding's start, out in the margin.
            let (slot, _) = ui.allocate_exact_size(vec2(width - pad, height), Sense::hover());
            let rect = Rect::from_min_size(slot.min - vec2(pad, 0.0), vec2(width, height));
            let id = ui.make_persistent_id(("flush-button", self.label));
            (rect, ui.interact(rect, id, sense))
        } else {
            ui.allocate_exact_size(vec2(width, height), sense)
        };
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, active, self.busy.unwrap_or(self.label))
        });
        if ui.is_rect_visible(rect) {
            let hover = theme::animate(
                &ctx,
                response.id.with("hover"),
                active && response.hovered(),
                Motion::State,
            );
            // The press shows at once and eases back when let go.
            let pressed = theme::press(
                &ctx,
                response.id.with("press"),
                active && response.is_pointer_button_down_on(),
            );
            let (base, step, stroke, fg) = match self.kind {
                Kind::Primary => (p.accent, p.accent_hover, None, p.on_accent),
                Kind::Danger => (p.danger, p.danger_hover, None, p.on_danger),
                Kind::Secondary => (p.surface, p.surface_hover, Some(p.border_strong), p.text),
                Kind::Quiet if self.soft => (p.quiet, p.quiet_press, None, p.text),
                Kind::Quiet => (Color32::TRANSPARENT, p.row_hover, None, p.text),
            };
            let fg = if self.danger_text && matches!(self.kind, Kind::Secondary | Kind::Quiet) {
                p.danger_text
            } else {
                fg
            };
            let mut fill = lerp_color(base, step, hover);
            if pressed > 0.0 {
                // The same step again.
                let down = match self.kind {
                    Kind::Secondary => p.row_hover,
                    Kind::Quiet => p.row_press,
                    _ => lerp_color(base, step, 2.0),
                };
                fill = lerp_color(fill, down, pressed);
            }
            let mut painter = ui.painter().clone();
            if !self.enabled {
                painter.multiply_opacity(pace_brand::tokens::opacity::DISABLED);
            }
            painter.rect(
                rect,
                corner(radius::CONTROL),
                fill,
                stroke.map_or(Stroke::NONE, |c| Stroke::new(size::BORDER, c)),
                StrokeKind::Inside,
            );
            // Its words and icon as they are now; a change (Copy to
            // Copied, the busy words) crossfades from the last.
            let words = Words {
                text: self.busy.unwrap_or(self.label).to_owned(),
                icon: self.icon,
                busy: self.busy.is_some(),
                side: self.side,
            };
            // Centered in a button wider than its words.
            let x = rect.left() + pad + (rect.width() - natural).max(0.0) / 2.0;
            match theme::changed(&ctx, response.id.with("words"), &words) {
                Some((was, t)) => {
                    let mut old = painter.clone();
                    old.multiply_opacity(1.0 - t);
                    paint_words(ui, &old, rect, x, &was, fg);
                    let mut new = painter.clone();
                    new.multiply_opacity(t);
                    paint_words(ui, &new, rect, x, &words, fg);
                }
                None => paint_words(ui, &painter, rect, x, &words, fg),
            }
            focus_ring(ui, &response, rect, radius::CONTROL);
        }
        if let Some(why) = self.why_disabled {
            tooltip(ui, &response, why, &[]);
        } else if !self.keys.is_empty() {
            tooltip(ui, &response, self.label, self.keys);
        }
        response
    }
}

/// What a button says: its words, its icon, or the spinner while busy.
#[derive(Clone, PartialEq)]
struct Words {
    pub(super) text: String,
    pub(super) icon: Option<Icon>,
    busy: bool,
    side: f32,
}

/// A button's icon (or spinner) and words, starting at `x`.
fn paint_words(ui: &Ui, painter: &egui::Painter, rect: Rect, x: f32, words: &Words, fg: Color32) {
    // Its own, not the button's: the words fading out as a spinner goes
    // still stand after it.
    let lead = words.side + space::S2;
    let mut x = x;
    let icon_rect = Rect::from_center_size(
        pos2(x + words.side / 2.0, rect.center().y),
        Vec2::splat(words.side),
    );
    if words.busy {
        paint_spinner(painter, ui.ctx(), icon_rect, fg);
        x += lead;
    } else if let Some(icon) = words.icon {
        draw_icon(painter, icon, icon_rect, fg);
        x += lead;
    }
    let g = galley(ui, words.text.as_str(), Type::Strong, Color32::PLACEHOLDER);
    painter.galley(pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
}

// ------------------------------------------------------------ Choice Row

/// How a choice row stands out: the one main choice, the others, or a
/// destructive one (its words in the danger's text color).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChoiceLook {
    Primary,
    Secondary,
    Danger,
}

/// One of a list of alternatives: a full-width row of the column, its
/// name in Label type with what it does under it, and a chevron at the
/// right. Every row of a list is one width (brand/README.md, "Button
/// Groups and Choice Rows"). The main one has the accent fill.
pub struct ChoiceRow<'a> {
    pub label: &'a str,
    pub text: &'a str,
    pub look: ChoiceLook,
    pub icon: Option<Icon>,
    pub enabled: bool,
    pub why_disabled: &'a str,
    pub busy: Option<&'a str>,
}

impl ChoiceRow<'_> {
    pub fn show(self, ui: &mut Ui) -> Response {
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        let width = ui.available_width();
        let pad = vec2(space::S4, space::S3);
        let lead = if self.icon.is_some() {
            size::ICON + space::S3
        } else {
            0.0
        };
        let trail = space::S3 + size::ICON;
        let words_w = (width - pad.x * 2.0 - lead - trail).max(80.0);
        let (base, step, stroke, fg, muted) = match self.look {
            ChoiceLook::Primary => (
                p.accent,
                p.accent_hover,
                None,
                p.on_accent,
                p.on_accent
                    .gamma_multiply(pace_brand::tokens::opacity::ON_ACCENT_DETAIL),
            ),
            ChoiceLook::Secondary => (
                p.surface,
                p.surface_hover,
                Some(p.border_strong),
                p.text,
                p.muted,
            ),
            ChoiceLook::Danger => (
                p.surface,
                p.surface_hover,
                Some(p.border_strong),
                p.danger_text,
                p.muted,
            ),
        };
        let label = self.busy.unwrap_or(self.label);
        let title = wrapped(ui, label, Type::Label, fg, words_w);
        let line =
            (!self.text.is_empty()).then(|| wrapped(ui, self.text, Type::Small, muted, words_w));
        let words_h = title.size().y + line.as_ref().map_or(0.0, |l| space::S0_5 + l.size().y);
        let height = (words_h + pad.y * 2.0).max(size::CHOICE_ROW_MIN);
        let active = self.enabled && self.busy.is_none();
        let (rect, response) = ui.allocate_exact_size(
            vec2(width, height),
            if active {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, active, label));
        if ui.is_rect_visible(rect) {
            let hover = theme::animate(
                &ctx,
                response.id.with("hover"),
                active && response.hovered(),
                Motion::State,
            );
            let pressed = theme::press(
                &ctx,
                response.id.with("press"),
                active && response.is_pointer_button_down_on(),
            );
            let mut fill = lerp_color(base, step, hover);
            if pressed > 0.0 {
                fill = lerp_color(fill, lerp_color(base, step, 2.0), pressed);
            }
            let mut painter = ui.painter().clone();
            if !self.enabled {
                painter.multiply_opacity(pace_brand::tokens::opacity::DISABLED);
            }
            painter.rect(
                rect,
                corner(radius::CONTROL),
                fill,
                stroke.map_or(Stroke::NONE, |c| Stroke::new(size::BORDER, c)),
                StrokeKind::Inside,
            );
            let mut x = rect.left() + pad.x;
            if let Some(icon) = self.icon {
                let r = Rect::from_center_size(
                    pos2(x + size::ICON / 2.0, rect.center().y),
                    Vec2::splat(size::ICON),
                );
                draw_icon(&painter, icon, r, fg);
                x += lead;
            }
            let top = rect.center().y - words_h / 2.0;
            let title_h = title.size().y;
            painter.galley(pos2(x, top), title, fg);
            if let Some(l) = line {
                painter.galley(pos2(x, top + title_h + space::S0_5), l, muted);
            }
            let end = Rect::from_center_size(
                pos2(rect.right() - pad.x - size::ICON / 2.0, rect.center().y),
                Vec2::splat(size::ICON),
            );
            // The chevron in the muted color, the accent's words on the
            // main one; the busy row's spinner in a lamp's 12 and its words'
            // color, as on every platform.
            if self.busy.is_some() {
                let spin = Rect::from_center_size(end.center(), Vec2::splat(LAMP_SPINNER));
                paint_spinner(&painter, &ctx, spin, fg);
            } else {
                let chevron = if matches!(self.look, ChoiceLook::Primary) {
                    fg
                } else {
                    p.muted
                };
                draw_icon(&painter, Icon::ChevronRight, end, chevron);
            }
            focus_ring(ui, &response, rect, radius::CONTROL);
        }
        if !self.enabled && !self.why_disabled.is_empty() {
            tooltip(ui, &response, self.why_disabled, &[]);
        }
        response
    }
}

/// Words laid out to wrap at `width`.
fn wrapped(ui: &Ui, text: &str, t: Type, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: theme::font(ui.ctx(), t),
            color,
            line_height: Some(theme::line(ui.ctx(), t)),
            ..Default::default()
        },
    );
    job.wrap.max_width = width;
    ui.fonts_mut(|f| f.layout_job(job))
}

// --------------------------------------------------- Icon Button, Tooltip

/// A 32-square button with a 16 icon, a tooltip naming it, and its
/// shortcut as key caps.
pub struct IconButton<'a> {
    icon: Icon,
    name: &'a str,
    keys: &'a [&'a str],
    on: bool,
    /// On a sunken ground, where the accent's soft fill would not show.
    on_sunken: bool,
    enabled: bool,
    /// Its icon's side: 16, or a place's 18 (`IconButton::place`).
    side: f32,
    /// The soft fill at rest (`IconButton::soft`).
    soft: bool,
    tip: Tip,
    /// The button's own side and corner: 32 and 10, or the Session Bar's.
    square: f32,
    round: f32,
}

impl<'a> IconButton<'a> {
    pub fn new(icon: Icon, name: &'a str) -> Self {
        Self {
            icon,
            name,
            keys: &[],
            on: false,
            on_sunken: false,
            enabled: true,
            side: size::ICON,
            soft: false,
            tip: Tip::Below,
            square: size::ICON_BUTTON,
            round: radius::CONTROL,
        }
    }
    /// A button of the Session Bar: larger, its corner inside the bar's.
    pub fn bar(mut self) -> Self {
        self.side = size::ICON_PLACE;
        self.square = pace_brand::bar::BUTTON;
        self.round = radius::concentric(radius::BAR, pace_brand::bar::PADDING);
        self
    }
    /// Its name at its right on hover, as the rail's icons have theirs.
    pub fn tip_right(mut self) -> Self {
        self.tip = Tip::Right;
        self
    }
    /// With the 18 icon of the sidebar, a card and a page's head.
    pub fn place(mut self) -> Self {
        self.side = size::ICON_PLACE;
        self
    }
    /// With the soft fill at rest: beside soft buttons, as one of them.
    pub fn soft(mut self) -> Self {
        self.soft = true;
        self
    }
    pub fn keys(mut self, keys: &'a [&'a str]) -> Self {
        self.keys = keys;
        self
    }
    /// A button that stays on (Mute, Capture Keys): the accent-soft fill.
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }
    /// It sits on the sunken surface: on, it takes the surface color, as
    /// a chosen tab there does.
    pub fn on_sunken(mut self) -> Self {
        self.on_sunken = true;
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let (rect, response) = ui.allocate_exact_size(
            Vec2::splat(self.square),
            if self.enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        self.paint(ui, rect, &response);
        response
    }

    /// Draws it at `rect` for a response made elsewhere (inside a card).
    pub fn paint(&self, ui: &Ui, rect: Rect, response: &Response) {
        let p = theme::palette(ui.ctx());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, self.enabled, self.on, self.name)
        });
        let hover = theme::animate(
            ui.ctx(),
            response.id.with("hover"),
            self.enabled && (response.hovered() || popup_open(ui, response)),
            Motion::State,
        );
        let pressed = theme::press(
            ui.ctx(),
            response.id.with("press"),
            self.enabled && response.is_pointer_button_down_on(),
        );
        let mut painter = ui.painter().clone();
        if !self.enabled {
            painter.multiply_opacity(pace_brand::tokens::opacity::DISABLED);
        }
        let (fill, fg) = if self.on {
            (
                if self.on_sunken {
                    p.surface
                } else {
                    p.accent_soft
                },
                p.accent_text,
            )
        } else if self.soft {
            (lerp_color(p.quiet, p.quiet_press, hover), p.text)
        } else if self.on_sunken {
            (
                lerp_color(Color32::TRANSPARENT, p.ground_quiet, hover),
                lerp_color(p.muted, p.text, hover),
            )
        } else {
            (
                lerp_color(Color32::TRANSPARENT, p.row_hover, hover),
                lerp_color(p.muted, p.text, hover),
            )
        };
        let fill = lerp_color(fill, p.row_press, pressed);
        painter.rect_filled(rect, corner(self.round), fill);
        draw_icon(
            &painter,
            self.icon,
            Rect::from_center_size(rect.center(), Vec2::splat(self.side)),
            fg,
        );
        focus_ring(ui, response, rect, self.round);
        match self.tip {
            Tip::Right => tooltip_right(ui, response, self.name),
            _ => tooltip(ui, response, self.name, self.keys),
        }
    }
}

fn popup_open(ui: &Ui, response: &Response) -> bool {
    egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(response))
}

/// The tooltip: the control's name and its shortcut as key caps, inverted
/// (the text color behind the background color). After 500 ms of hover,
/// or at once on keyboard focus; 8 from the control, where there is room.
pub fn tooltip(ui: &Ui, response: &Response, name: &str, keys: &[&str]) {
    tooltip_at(ui, response, name, keys, Tip::Below);
}

/// A tooltip over the control: for a QR code, whose Copy Link is below it.
pub fn tooltip_above(ui: &Ui, response: &Response, name: &str) {
    tooltip_at(ui, response, name, &[], Tip::Above);
}

/// Where a tooltip goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tip {
    Below,
    Above,
    Right,
}

/// A tooltip at the control's right, on its line: for the sidebar's
/// rail, where one below would cover the next icon.
pub fn tooltip_right(ui: &Ui, response: &Response, name: &str) {
    tooltip_at(ui, response, name, &[], Tip::Right);
}

fn tooltip_at(ui: &Ui, response: &Response, name: &str, keys: &[&str], place: Tip) {
    let right = place == Tip::Right;
    let ctx = ui.ctx();
    let id = response.id.with("tooltip");
    let now = ctx.input(|i| i.time);
    let pressed = ctx.input(|i| i.pointer.any_down());
    // After a press, it stays away until the pointer leaves.
    let since = ctx.data_mut(|d| {
        if response.hovered() {
            let s = d.get_temp_mut_or_insert_with(id, || now);
            if pressed {
                *s = f64::INFINITY;
            }
            Some(*s)
        } else {
            d.remove::<f64>(id);
            None
        }
    });
    let delay = ctx.global_style().interaction.tooltip_delay as f64;
    let show = response.has_focus() || since.is_some_and(|s| s.is_finite() && now - s >= delay);
    if let Some(s) = since.filter(|s| !show && s.is_finite()) {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(delay - (now - s) + 0.01));
    }
    if popup_open(ui, response) {
        return;
    }
    let fade = theme::animate(ctx, id.with("fade"), show, Motion::Enter);
    if fade <= 0.0 {
        return;
    }
    let p = theme::palette(ctx);
    let max = 240.0;
    let pad = vec2(space::S2, space::S1);
    let mut job = egui::text::LayoutJob::simple(
        name.to_owned(),
        theme::font(ctx, Type::Status),
        p.background,
        max - pad.x * 2.0,
    );
    job.wrap.max_width = max - pad.x * 2.0 - keys_width(ui, keys) - space::S2;
    let words = ui.fonts_mut(|f| f.layout_job(job));
    let caps = keys_width(ui, keys);
    let inner = vec2(
        words.size().x
            + if keys.is_empty() {
                0.0
            } else {
                space::S2 + caps
            },
        words
            .size()
            .y
            .max(if keys.is_empty() { 0.0 } else { size::KEY_CAP }),
    );
    let tip = inner + pad * 2.0;
    let screen = ctx.content_rect();
    let below = response.rect.bottom() + space::S2;
    let y = if right {
        response.rect.center().y - tip.y / 2.0
    } else if place == Tip::Below && below + tip.y <= screen.bottom() {
        below
    } else {
        response.rect.top() - space::S2 - tip.y
    };
    let rise = if show { (1.0 - fade) * kit_rise() } else { 0.0 };
    let x = if right {
        // Beside it, on the side with room: a menu at the window's right
        // edge has its tooltips at its left.
        let beside = response.rect.right() + space::S2;
        if beside + tip.x > screen.right() - space::S2 {
            (response.rect.left() - space::S2 - tip.x).max(screen.left() + space::S2)
        } else {
            beside
        }
    } else {
        (response.rect.center().x - tip.x / 2.0).clamp(
            screen.left() + space::S2,
            (screen.right() - space::S2 - tip.x).max(0.0),
        )
    };
    egui::Area::new(id.with("area"))
        .order(egui::Order::Tooltip)
        .fixed_pos(pos2(x, y + rise))
        .interactable(false)
        .constrain(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.set_opacity(fade);
            let (rect, _) = ui.allocate_exact_size(tip, Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, corner(radius::CONTROL), p.text);
            let at = rect.min + pad;
            painter.galley(
                pos2(at.x, rect.center().y - words.size().y / 2.0),
                words.clone(),
                p.background,
            );
            if !keys.is_empty() {
                paint_keys(
                    ui,
                    painter,
                    pos2(at.x + words.size().x + space::S2, rect.center().y),
                    keys,
                    true,
                );
            }
        });
}

/// How far something arriving rises: with reduced motion it only fades.
pub fn kit_rise() -> f32 {
    pace_viewer::motion::rise()
}

// --------------------------------------------------------------- Key Cap

fn key_galleys(ui: &Ui, keys: &[&str], color: Color32) -> Vec<Arc<egui::Galley>> {
    keys.iter()
        .map(|k| galley(ui, *k, Type::Key, color))
        .collect()
}

fn cap_width(g: &egui::Galley) -> f32 {
    (g.size().x + space::S1 * 2.0).max(size::KEY_CAP)
}

/// How wide `keys` are as caps, side by side.
pub fn keys_width(ui: &Ui, keys: &[&str]) -> f32 {
    let caps = key_galleys(ui, keys, Color32::PLACEHOLDER);
    caps.iter().map(|g| cap_width(g)).sum::<f32>()
        + space::S0_5 * 2.0 * keys.len().saturating_sub(1) as f32
}

/// Key caps with their left edge at `left_center`, one per key. Inverted
/// inside a tooltip.
pub fn paint_keys(
    ui: &Ui,
    painter: &egui::Painter,
    left_center: Pos2,
    keys: &[&str],
    inverted: bool,
) -> f32 {
    let p = theme::palette(ui.ctx());
    // Inside a tooltip the face is the tooltip's own color.
    let (face, edge, fg) = if inverted {
        (p.text, p.background.gamma_multiply(0.35), p.background)
    } else {
        (p.surface, p.border_strong, p.text)
    };
    let mut x = left_center.x;
    for g in key_galleys(ui, keys, fg) {
        let w = cap_width(&g);
        let rect = Rect::from_min_size(
            pos2(x, left_center.y - size::KEY_CAP / 2.0),
            vec2(w, size::KEY_CAP),
        );
        // One outline that is 1 point at the top and sides and 2 at the
        // bottom: the edge color under the face, the face set 2 up from
        // the bottom. No separate line for the bottom edge.
        painter.rect_filled(rect, corner(radius::KEY), edge);
        painter.rect_filled(
            Rect::from_min_max(
                rect.min + vec2(size::BORDER, size::BORDER),
                rect.max - vec2(size::BORDER, 2.0),
            ),
            corner(radius::KEY - size::BORDER),
            face,
        );
        painter.galley(
            pos2(
                rect.center().x - g.size().x / 2.0,
                rect.center().y - g.size().y / 2.0 - 0.5,
            ),
            g,
            fg,
        );
        x += w + space::S0_5 * 2.0;
    }
    // The width of the caps alone, as `keys_width` counts it: no gap
    // after the last.
    (x - left_center.x - space::S0_5 * 2.0).max(0.0)
}
