//! What tells a person how things stand: notices and banners, progress,
//! empty states, code blocks and meters.

use super::*;

// ------------------------------------------------------ Notice and Banner

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Live,
    Attention,
    Failed,
    /// A notice that something finished and stays done: the quiet check
    /// in the muted color, never the green lamp.
    Done,
    /// Still going: the spinner, in a banner's mark.
    Working,
}

impl Tone {
    pub fn lamp(self) -> Lamp {
        match self {
            Tone::Live => Lamp::Live,
            Tone::Attention => Lamp::Attention,
            Tone::Failed => Lamp::Failed,
            Tone::Done => Lamp::Idle,
            Tone::Working => Lamp::Working,
        }
    }
}

/// What a notice shows: its mark (`None` over a picture, where the bar's
/// lamp already says whether the session is live), its words and its one
/// action.
pub struct NoticeLook<'a> {
    pub mark: Option<Tone>,
    pub title: &'a str,
    pub detail: &'a str,
    pub action: Option<&'a str>,
    /// Over a session's picture: less padding, and it hugs its words.
    pub over_picture: bool,
}

/// What was pressed on a notice.
#[derive(Default, Clone, Copy)]
pub struct NoticePressed {
    pub action: bool,
    pub close: bool,
}

/// A notice laid out, ready to paint: its words and button, and where
/// everything goes (`pace_client::kit::notice_frame`, the same frame
/// every app draws).
pub struct NoticeShape {
    title: Arc<egui::Galley>,
    detail: Option<Arc<egui::Galley>>,
    action: Option<String>,
    mark: Option<Tone>,
    pub frame: pace_client::kit::NoticeFrame,
}

impl NoticeShape {
    pub fn size(&self) -> Vec2 {
        vec2(self.frame.width, self.frame.height)
    }
}

/// Lays a notice out at most `room` wide. A page's notice takes that
/// width; one over a picture hugs its words.
pub fn notice_shape(ui: &Ui, look: &NoticeLook, room: f32) -> NoticeShape {
    let p = theme::palette(ui.ctx());
    let button = look.action.map(|a| {
        let b = Button::secondary(a);
        (b.width(ui), theme::density(ui.ctx()).control)
    });
    let parts = pace_client::kit::NoticeParts {
        over_picture: look.over_picture,
        marked: look.mark.is_some(),
        closable: true,
        action: button,
    };
    let wrap = pace_client::kit::notice_words_room(parts, room, 1.0);
    // Each line's box is the kit's line height with the glyphs in its
    // middle (epaint centers them), so the words' caps sit where the
    // frame puts the line's middle.
    let lay = |text: &str, t: Type, color: Color32| {
        let format = egui::TextFormat {
            font_id: theme::font(ui.ctx(), t),
            color,
            line_height: Some(theme::line(ui.ctx(), t)),
            extra_letter_spacing: theme::tracking(ui.ctx(), t),
            ..Default::default()
        };
        let mut job = egui::text::LayoutJob::single_section(text.to_owned(), format);
        job.wrap.max_width = wrap;
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let title = lay(look.title, Type::Label, p.text);
    let detail = (!look.detail.is_empty()).then(|| lay(look.detail, Type::Small, p.muted));
    let words_w = if look.over_picture {
        title
            .size()
            .x
            .max(detail.as_ref().map_or(0.0, |d| d.size().x))
            .ceil()
    } else {
        wrap
    };
    let words_h = title.size().y
        + detail
            .as_ref()
            .map_or(0.0, |d| pace_brand::notice::LINE_GAP + d.size().y);
    let frame = pace_client::kit::notice_frame(
        parts,
        (words_w, words_h),
        theme::line(ui.ctx(), Type::Label),
        1.0,
    );
    NoticeShape {
        title,
        detail,
        action: look.action.map(str::to_owned),
        mark: look.mark,
        frame,
    }
}

/// Paints a notice laid out by [`notice_shape`] at `rect` (its size): the
/// popover's ground, border and shadow, its mark, its words, its action
/// and its close mark. Only one that takes presses (`live`) is pressed.
pub fn paint_notice(
    ui: &mut Ui,
    rect: Rect,
    shape: NoticeShape,
    id: Id,
    live: bool,
) -> NoticePressed {
    let p = theme::palette(ui.ctx());
    let f = shape.frame;
    let painter = ui.painter().clone();
    painter.add(p.float_shadow(false).as_shape(rect, corner(radius::PANEL)));
    painter.rect(
        rect,
        corner(radius::PANEL),
        p.popover,
        Stroke::new(size::BORDER, p.float_border()),
        StrokeKind::Inside,
    );
    let at = |x: f32, y: f32| rect.min + vec2(x, y);
    let line = theme::line(ui.ctx(), Type::Label);
    // The mark, in a slot the icon's width, on the first line's middle.
    if let Some(tone) = shape.mark {
        let slot = Rect::from_min_size(at(f.mark_x, f.words_top), vec2(size::ICON, line));
        match tone {
            Tone::Done => draw_icon(
                &painter,
                Icon::Check,
                Rect::from_center_size(slot.center(), Vec2::splat(size::ICON)),
                p.muted,
            ),
            Tone::Working => paint_spinner(
                &painter,
                ui.ctx(),
                Rect::from_center_size(slot.center(), Vec2::splat(LAMP_SPINNER)),
                p.muted,
            ),
            _ => paint_lamp(&painter, slot.center(), lamp_color(&p, tone.lamp())),
        }
    }
    let title_h = shape.title.size().y;
    painter.galley(at(f.words_x, f.words_top), shape.title, p.text);
    if let Some(detail) = shape.detail {
        painter.galley(
            at(
                f.words_x,
                f.words_top + title_h + pace_brand::notice::LINE_GAP,
            ),
            detail,
            p.muted,
        );
    }
    let mut pressed = NoticePressed::default();
    // The close mark, its box on the first line's middle.
    let close_at = Rect::from_min_size(at(f.close_x, f.close_y), Vec2::splat(f.close));
    let close = ui.interact(
        close_at,
        id.with("close"),
        if live { Sense::click() } else { Sense::hover() },
    );
    if live && close.hovered() {
        painter.rect_filled(close_at, corner(radius::CONTROL), p.row_hover);
    }
    draw_icon(
        &painter,
        Icon::Close,
        Rect::from_center_size(
            close_at.center(),
            Vec2::splat(pace_brand::notice::CLOSE_ICON),
        ),
        if live && close.hovered() {
            p.text
        } else {
            p.muted
        },
    );
    pressed.close = live && close.on_hover_text("Dismiss").clicked();
    if let Some(action) = &shape.action {
        let b = Button::secondary(action);
        let size = vec2(b.width(ui), theme::density(ui.ctx()).control);
        let place = Rect::from_min_size(at(f.action_x, f.action_y), size);
        // A child that takes no room in the layout the notice is in.
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place));
        let response = b.show(&mut child);
        pressed.action = live && response.clicked();
    }
    pressed
}

/// A notice over a page (brand/README.md, "Notice and Banner"): its mark,
/// one line in Label type, at most one more in Small, one optional action
/// and its close mark, `notice.width` wide or the room there is. What was
/// pressed on it, and its response (a click anywhere else on it puts it
/// away too).
pub fn notice(
    ui: &mut Ui,
    tone: Tone,
    title: &str,
    detail: &str,
    action: Option<&str>,
) -> (Response, NoticePressed) {
    let look = NoticeLook {
        mark: Some(tone),
        title,
        detail,
        action,
        over_picture: false,
    };
    let shape = notice_shape(ui, &look, ui.available_width());
    let (rect, response) = ui.allocate_exact_size(shape.size(), Sense::click());
    let id = response.id;
    let pressed = paint_notice(ui, rect, shape, id, true);
    (response, pressed)
}

/// What was pressed on a banner.
#[derive(Default)]
pub struct BannerPress {
    pub button: bool,
    pub dismissed: bool,
}

/// A banner's mark: its lamp (or the spinner, for `Working`) in a 28 well
/// of its tone's soft color. The tone shows here, so a banner stays on the
/// surface (brand/README.md, "Notice and Banner").
pub fn tone_mark(ui: &mut Ui, lamp: Lamp) {
    tone_mark_with(ui, lamp, false);
}

/// The spinner in a lamp's place: 12 across, as the kit has it
/// (brand/README.md, "Lamp and Status").
pub const LAMP_SPINNER: f32 = 12.0;

/// A spinner in a lamp's place (a status still being found out, a step
/// that waits, a notice still going): 12 across, in the muted color.
pub fn lamp_spinner(ui: &mut Ui) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(LAMP_SPINNER), Sense::hover());
    let p = theme::palette(ui.ctx());
    paint_spinner(ui.painter(), ui.ctx(), rect, p.muted);
    response
}

/// A banner's mark; `passed` draws the quiet check instead of the idle
/// lamp, for a banner that says something is done (Up to Date).
pub fn tone_mark_with(ui: &mut Ui, lamp: Lamp, passed: bool) {
    let p = theme::palette(ui.ctx());
    let well = match lamp {
        Lamp::Failed => p.danger_soft,
        Lamp::Attention | Lamp::Working => p.warning_soft,
        Lamp::Live => p.live_soft,
        Lamp::Idle => p.sunken,
    };
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, corner(radius::CONTROL), well);
    if lamp == Lamp::Working {
        paint_spinner(
            ui.painter(),
            ui.ctx(),
            Rect::from_center_size(rect.center(), Vec2::splat(LAMP_SPINNER)),
            p.text,
        );
    } else if passed {
        let icon = Rect::from_center_size(rect.center(), Vec2::splat(size::ICON));
        draw_icon(ui.painter(), Icon::Check, icon, p.muted);
    } else {
        paint_lamp(ui.painter(), rect.center(), lamp_color(&p, lamp));
    }
}

/// A banner: stays until its cause is gone, on the surface with its
/// border, its tone in the mark, with what is wrong and one button that
/// fixes it; `dismiss` adds a close button for one the person may set
/// aside.
pub fn banner(
    ui: &mut Ui,
    tone: Tone,
    title: &str,
    detail: &str,
    button: Option<&str>,
    dismiss: bool,
) -> BannerPress {
    let button_w = button.map(|b| Button::secondary(b).width(ui));
    banner_with_button(ui, tone, title, detail, dismiss, button_w, |ui| {
        button.is_some_and(|b| Button::secondary(b).show(ui).clicked())
    })
}

/// A banner with a caller-drawn button (so a flow can keep a Primary,
/// Danger, disabled, or busy button intact).
pub fn banner_with_button(
    ui: &mut Ui,
    tone: Tone,
    title: &str,
    detail: &str,
    dismiss: bool,
    button_width: Option<f32>,
    draw_button: impl FnOnce(&mut Ui) -> bool,
) -> BannerPress {
    let p = theme::palette(ui.ctx());
    let mut press = BannerPress::default();
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(size::BORDER, p.border))
        .corner_radius(corner(radius::PANEL))
        .inner_margin(Margin::symmetric(space::S3 as i8, space::S3 as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S3;
                tone_mark_with(ui, tone.lamp(), tone == Tone::Done);
                let close_w = if dismiss {
                    size::ICON_BUTTON + space::S3
                } else {
                    0.0
                };
                let button_w = button_width.map_or(0.0, |bw| bw + space::S3);
                // Narrow, the words keep a readable column and the button
                // goes under them, at their right, instead of squeezing
                // them into a tall strip beside it.
                let beside = ui.available_width() - close_w - button_w;
                let stacked = button_width.is_some() && beside < 320.0;
                let room = if stacked {
                    ui.available_width() - close_w
                } else {
                    beside
                };
                let mut draw_button = Some(draw_button);
                ui.vertical(|ui| {
                    ui.set_width(room.max(120.0));
                    ui.spacing_mut().item_spacing.y = space::S0_5;
                    text(ui, title, Type::Label, p.text);
                    if !detail.is_empty() {
                        text(ui, detail, Type::Small, p.muted);
                    }
                    if stacked && let Some(draw) = draw_button.take() {
                        ui.add_space(space::S2);
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width(), theme::density(ui.ctx()).control),
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| press.button = draw(ui),
                        );
                    }
                });
                if close_w > 0.0 || (!stacked && button_width.is_some()) {
                    let align = if stacked {
                        egui::Align::Min
                    } else {
                        egui::Align::Center
                    };
                    // At the right, drawn as they read (the button, then
                    // Dismiss) so Tab reaches them in that order.
                    let took = button_w.max(0.0) * f32::from(u8::from(!stacked)) + close_w;
                    ui.add_space((ui.available_width() - took).max(0.0));
                    ui.with_layout(egui::Layout::left_to_right(align), |ui| {
                        if button_width.is_some()
                            && let Some(draw) = draw_button.take()
                        {
                            ui.allocate_ui_with_layout(
                                vec2(button_w - space::S3, theme::density(ui.ctx()).control),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| press.button = draw(ui),
                            );
                        }
                        if dismiss {
                            press.dismissed =
                                IconButton::new(Icon::Close, "Dismiss").show(ui).clicked();
                        }
                    });
                }
            });
        });
    press
}

// -------------------------------------------------------------- Progress

/// The spinner: 18, a 1.5-point stroke. The one thing that loops.
pub fn spinner(ui: &mut Ui) -> Response {
    let side = 18.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
    let p = theme::palette(ui.ctx());
    paint_spinner(ui.painter(), ui.ctx(), rect, p.text);
    response
}

pub fn paint_spinner(painter: &egui::Painter, ctx: &egui::Context, rect: Rect, color: Color32) {
    let p = theme::palette(ctx);
    let turns = pace_viewer::motion::spinner_turns(ctx.input(|i| i.time));
    let c = rect.center();
    let r = rect.width() / 2.0 - size::ICON_STROKE / 2.0;
    painter.circle_stroke(c, r, Stroke::new(size::ICON_STROKE, p.border));
    let start = turns * std::f32::consts::TAU;
    let points: Vec<Pos2> = (0..=20)
        .map(|i| {
            let a = start + i as f32 / 20.0 * 1.7;
            c + r * vec2(a.cos(), a.sin())
        })
        .collect();
    painter.add(Shape::line(points, Stroke::new(size::ICON_STROKE, color)));
    ctx.request_repaint();
}

/// A spinner and what is happening, in a row.
pub fn working(ui: &mut Ui, saying: &str) {
    let p = theme::palette(ui.ctx());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::S2;
        spinner(ui);
        text(ui, saying, Type::Body, p.muted);
    });
}

// ----------------------------------------------------------- Empty State

/// A Heading that says what will be here, one sentence, and the one button
/// that puts something here. True when pressed.
pub fn empty_state(ui: &mut Ui, heading: &str, sentence: &str, button: Option<Button>) -> bool {
    let p = theme::palette(ui.ctx());
    let mut pressed = false;
    card(ui.ctx()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = space::S2;
        text(ui, heading, Type::Heading, p.text);
        text(ui, sentence, Type::Body, p.muted);
        if let Some(button) = button {
            gap(ui, space::S4);
            pressed = button.show(ui).clicked();
        }
    });
    pressed
}

// ------------------------------------------------------------ Code Block

/// Mono on the sunken surface, 12 corner, wrapped, with the small Copy
/// button at the right (vertically centered for a single line, top right
/// when wrapped or multi-line).
pub fn code_block(ui: &mut Ui, id: Id, code: &str) {
    code_block_with(ui, id, code, false);
}

/// A key's fingerprint in a code block: the narrow Mono cut, so it is
/// compared whole (brand/README.md, "Field").
pub fn fingerprint_block(ui: &mut Ui, id: Id, code: &str) {
    code_block_in(ui, id, code, false, Type::Fingerprint);
}

/// A code block whose one line can be shown in large print: View Larger
/// beside Copy. Whether it was pressed.
pub fn code_block_with(ui: &mut Ui, id: Id, code: &str, larger: bool) -> bool {
    code_block_in(ui, id, code, larger, Type::Code)
}

fn code_block_in(ui: &mut Ui, id: Id, code: &str, larger: bool, face: Type) -> bool {
    let mut pressed = false;
    let mut corner_buttons = |ui: &mut Ui| {
        copy_button(ui, id, code);
        if larger {
            let r = IconButton::new(Icon::FullScreen, VIEW_LARGER).show(ui);
            pressed |= r.clicked();
        }
    };
    let p = theme::palette(ui.ctx());
    let single_line = !code.contains('\n');
    let pad_y = if single_line { space::S3 } else { space::S4 };
    egui::Frame::new()
        .fill(p.sunken)
        .stroke(Stroke::new(size::BORDER, p.border))
        .corner_radius(corner(radius::PANEL))
        .inner_margin(Margin::symmetric(space::S4 as i8, pad_y as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if single_line {
                let copy_w = if larger {
                    96.0 + size::ICON_BUTTON
                } else {
                    96.0
                };
                let text_w = (ui.available_width() - copy_w).max(80.0);
                let fits_one_line = galley(ui, code, face, p.text).size().x <= text_w;
                if fits_one_line {
                    // Fits on one line: vertically centered with Copy.
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(code)
                                    .font(theme::font(ui.ctx(), face))
                                    .color(p.text),
                            )
                            .selectable(true),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            corner_buttons(ui);
                        });
                    });
                } else {
                    // Long single-line string that wraps: Copy stays at top right.
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(text_w);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(code)
                                        .font(theme::font(ui.ctx(), face))
                                        .color(p.text),
                                )
                                .selectable(true)
                                .wrap(),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                            corner_buttons(ui);
                        });
                    });
                }
                return;
            }
            let top = ui.max_rect();
            // Several lines (a file, JSON) are not wrapped, so each keeps
            // its indent: a long one scrolls sideways. Copy sits over the
            // top right, where a block's first line (a brace) ends.
            egui::ScrollArea::horizontal()
                .id_salt(id.with("scroll"))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(code)
                                .font(theme::font(ui.ctx(), face))
                                .color(p.text),
                        )
                        .selectable(true)
                        .extend(),
                    );
                });
            let corner_rect = Rect::from_min_max(
                pos2(top.right() - 96.0, top.top() - space::S1),
                pos2(top.right(), top.top() + size::CONTROL_INLINE),
            );
            let mut corner_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(corner_rect)
                    .layout(egui::Layout::right_to_left(egui::Align::Min)),
            );
            corner_buttons(&mut corner_ui);
        });
    pressed
}

// ----------------------------------------------------------------- Meter

/// Four bars, 4 to 16 tall, for the connection's quality (0 to 4): four
/// and three in the text color (the lamp beside it is the one green), two
/// in amber, one in red; unlit, the strong border (brand/README.md,
/// "Meter").
pub fn meter(ui: &mut Ui, lit: u8) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(vec2(2.0 * 4.0 + 2.0 * 3.0, space::S4), Sense::hover());
    paint_meter(ui, rect.left_bottom(), lit);
    response
}

pub fn paint_meter(ui: &Ui, left_bottom: Pos2, lit: u8) {
    let p = theme::palette(ui.ctx());
    let on = match lit {
        4 | 3 => p.text,
        2 => p.warning,
        _ => p.danger,
    };
    for i in 0..4u8 {
        let h = space::S1 * (i + 1) as f32;
        let x = left_bottom.x + i as f32 * (2.0 + space::S0_5);
        ui.painter().rect_filled(
            Rect::from_min_max(pos2(x, left_bottom.y - h), pos2(x + 2.0, left_bottom.y)),
            corner(1.0),
            if i < lit { on } else { p.border_strong },
        );
    }
}

/// How wide a delay is held, whatever it says now, so that what stands
/// beside it stays put as the number changes.
pub fn delay_width(ui: &Ui) -> f32 {
    galley(ui, "000 ms", Type::Code, Color32::PLACEHOLDER)
        .size()
        .x
}

/// A delay in Mono, at the right of the width it holds.
pub fn delay(ui: &mut Ui, words: &str, color: Color32) -> Response {
    let g = galley(ui, words, Type::Code, color);
    let w = delay_width(ui).max(g.size().x);
    let (rect, response) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
    ui.painter()
        .galley(pos2(rect.right() - g.size().x, rect.top()), g, color);
    response
}

/// A status chip beside a name (brand/README.md, "Session Bar"): its
/// words in Status type on the surface with the border, fully round, as
/// "Added Screen" and "Guest Watching" are.
pub fn status_chip(ui: &mut Ui, words: &str) -> Response {
    let p = theme::palette(ui.ctx());
    let g = galley(ui, words, Type::Status, p.text);
    let pad = vec2(space::S2, space::S0_5);
    let (rect, response) = ui.allocate_exact_size(g.size() + pad * 2.0, Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(255),
        p.surface,
        Stroke::new(size::BORDER, p.border),
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(rect.min + pad, g, p.text);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, words));
    response
}

/// A role's badge (brand/README.md, "Role Badge"): its icon and its name,
/// for the roles that differ from most. Its width, or 0 for a role that has
/// none; drawn with its left edge at `at`, centered on it, when `paint` is
/// on.
pub fn role_badge(ui: &Ui, at: egui::Pos2, role: pace_client::FleetRole, paint: bool) -> f32 {
    let words = pace_client::role_words(role);
    if !words.badge {
        return 0.0;
    }
    let p = theme::palette(ui.ctx());
    let g = galley(ui, &words.label, Type::Small, p.text);
    let icon = size::ICON * 0.8;
    let pad = vec2(space::S1 + space::S0_5, space::S0_5 / 2.0);
    let width = pad.x * 2.0 + icon + space::S1 + g.size().x;
    if paint {
        let rect = Rect::from_min_size(
            pos2(at.x, at.y - g.size().y / 2.0 - pad.y),
            vec2(width, g.size().y + pad.y * 2.0),
        );
        ui.painter().rect(
            rect,
            CornerRadius::same(theme::radius::KEY as u8),
            p.sunken,
            Stroke::new(size::BORDER, p.border),
            egui::StrokeKind::Inside,
        );
        let mark = Rect::from_center_size(
            pos2(rect.left() + pad.x + icon / 2.0, at.y),
            Vec2::splat(icon),
        );
        draw_icon(ui.painter(), role_icon(role), mark, p.text);
        ui.painter().galley(
            pos2(mark.right() + space::S1, at.y - g.size().y / 2.0),
            g,
            p.text,
        );
    }
    width
}

/// The icon that stands for a role wherever one is drawn.
pub fn role_icon(role: pace_client::FleetRole) -> Icon {
    match role {
        pace_client::FleetRole::Admin => Icon::Key,
        pace_client::FleetRole::Standard => Icon::Fleet,
        pace_client::FleetRole::HostOnly => Icon::Inbound,
    }
}
