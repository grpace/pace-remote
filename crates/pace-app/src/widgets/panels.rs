//! Larger pieces of a page: the QR panel, device glyphs, the sidebar,
//! settings rows and steps.

use super::*;

// -------------------------------------------------------------- QR Panel

/// The code, ink on a white panel in the screen shape with a quiet zone of
/// four squares, in both themes; each square a whole number of pixels.
pub fn qr_panel(ui: &mut Ui, qr: &(usize, Vec<bool>), side: f32) {
    qr_drawn(ui, qr, side, Sense::hover());
}

/// A QR code that opens in large print when clicked: the pointing hand
/// and View Larger over it. Whether it was clicked.
pub fn qr_button(ui: &mut Ui, qr: &(usize, Vec<bool>), side: f32) -> bool {
    let r = qr_drawn(ui, qr, side, Sense::click());
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    // Over it: Copy Link is under it.
    tooltip_above(ui, &r, VIEW_LARGER);
    r.clicked()
}

fn qr_drawn(
    ui: &mut Ui,
    (width, modules): &(usize, Vec<bool>),
    side: f32,
    sense: Sense,
) -> Response {
    const QUIET: usize = 4;
    let p = theme::palette(ui.ctx());
    let ink = theme::color(pace_brand::qr::INK);
    let ppp = ui.ctx().pixels_per_point();
    let total = width + 2 * QUIET;
    let module_px = ((side * ppp) / total as f32).floor().max(1.0);
    let side = module_px * total as f32 / ppp;
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), sense);
    let origin = pos2(
        (rect.min.x * ppp).round() / ppp,
        (rect.min.y * ppp).round() / ppp,
    );
    let rect = Rect::from_min_size(origin, vec2(side, side));
    let painter = ui.painter();
    // Framed by the border color, so the white panel stays a panel on a
    // white surface in the light theme.
    painter.rect(
        rect,
        corner(radius::PANEL),
        theme::color(pace_brand::qr::PANEL),
        Stroke::new(size::BORDER, p.border_strong),
        StrokeKind::Outside,
    );
    let m = module_px / ppp;
    for y in 0..*width {
        let mut x = 0;
        while x < *width {
            if !modules[y * width + x] {
                x += 1;
                continue;
            }
            let start = x;
            while x < *width && modules[y * width + x] {
                x += 1;
            }
            let min = origin + vec2((QUIET + start) as f32 * m, (QUIET + y) as f32 * m);
            painter.rect_filled(
                Rect::from_min_size(min, vec2((x - start) as f32 * m, m)),
                CornerRadius::ZERO,
                ink,
            );
        }
    }
    response
}

// ---------------------------------------------------------- Device Glyph

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeviceKind {
    Desktop,
    Laptop,
    Server,
    Phone,
    Tablet,
}

impl DeviceKind {
    pub fn icon(self) -> Icon {
        match self {
            DeviceKind::Desktop => Icon::Desktop,
            DeviceKind::Laptop => Icon::Laptop,
            DeviceKind::Server => Icon::Server,
            DeviceKind::Phone => Icon::Phone,
            DeviceKind::Tablet => Icon::Tablet,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            DeviceKind::Desktop => "Desktop",
            DeviceKind::Laptop => "Laptop",
            DeviceKind::Server => "Server",
            DeviceKind::Phone => "Phone",
            DeviceKind::Tablet => "Tablet",
        }
    }
}

/// The side of a device glyph's square.
pub const GLYPH: f32 = space::S10;

/// A machine drawn by kind, as an outline in a 40 sunken square with an 8
/// corner.
pub fn paint_device_glyph(ui: &Ui, rect: Rect, kind: DeviceKind) {
    let p = theme::palette(ui.ctx());
    ui.painter()
        .rect_filled(rect, corner(radius::CONTROL), p.sunken);
    draw_icon(
        ui.painter(),
        kind.icon(),
        Rect::from_center_size(rect.center(), Vec2::splat(space::S5)),
        p.text,
    );
}

// --------------------------------------------------------------- Sidebar

/// A sidebar row: 36 tall (by density), a 16 icon, a label and maybe a
/// count in Mono. The chosen row has the surface color, and its icon and
/// label the accent's text color; the others are muted. Folded, only the icon, with its name as a tooltip.
pub fn sidebar_row(ui: &mut Ui, icon: Icon, label: &str, selected: bool) -> Response {
    let p = theme::palette(ui.ctx());
    let h = theme::density(ui.ctx()).row.max(size::ICON_BUTTON);
    let w = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, label));
    let hover = theme::animate(
        ui.ctx(),
        response.id.with("hover"),
        response.hovered() && !selected,
        Motion::State,
    );
    let pressed = theme::press(
        ui.ctx(),
        response.id.with("press"),
        !selected && response.is_pointer_button_down_on(),
    );
    let fill = if selected {
        p.surface
    } else {
        lerp_color(
            lerp_color(Color32::TRANSPARENT, p.ground_hover, hover),
            p.ground_quiet,
            pressed,
        )
    };
    ui.painter().rect(
        rect,
        corner(radius::CONTROL),
        fill,
        if selected {
            Stroke::new(size::BORDER, p.border)
        } else {
            Stroke::NONE
        },
        StrokeKind::Inside,
    );
    let fg = if selected {
        p.accent_text
    } else {
        lerp_color(p.muted, p.text, hover)
    };
    // In the narrow rail, the icon alone, its name on hover beside it. A
    // Mac's rail is wider, to clear the traffic lights: the icon keeps to
    // its middle.
    let rail = w < size::ICON + space::S3 * 4.0 + space::S10;
    let icon_x = if rail {
        rect.center().x
    } else {
        rect.left() + space::S3 + size::ICON / 2.0
    };
    let icon_c = pos2(icon_x, rect.center().y);
    draw_icon(
        ui.painter(),
        icon,
        Rect::from_center_size(icon_c, Vec2::splat(size::ICON)),
        fg,
    );
    if rail {
        tooltip_right(ui, &response, label);
    } else {
        let g = galley(ui, label, Type::Label, fg);
        ui.painter().galley(
            pos2(
                icon_c.x + size::ICON / 2.0 + space::S3,
                rect.center().y - g.size().y / 2.0,
            ),
            g,
            fg,
        );
    }
    focus_ring(ui, &response, rect, radius::CONTROL);
    response
}

/// The kit's lockup (tile and wordmark on one line), `height` tall: from
/// `brand/logo/lockup*.svg`, written to `assets/` by `brand/build.py`.
/// The logo is never set in a font.
pub fn lockup(ui: &mut Ui, height: f32) -> Response {
    static LIGHT: &[u8] = include_bytes!("../../assets/lockup.png");
    static DARK: &[u8] = include_bytes!("../../assets/lockup-on-dark.png");
    let dark = theme::palette(ui.ctx()).dark;
    let id = Id::unique(("lockup", dark));
    let texture: Option<egui::TextureHandle> = ui.data(|d| d.get_temp(id));
    let texture = texture.unwrap_or_else(|| {
        let icon = eframe::icon_data::from_png_bytes(if dark { DARK } else { LIGHT })
            .expect("the lockup is a valid PNG");
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [icon.width as usize, icon.height as usize],
            &icon.rgba,
        );
        // Mipmapped: it is drawn at a sixth of its size or less.
        let t = ui.ctx().load_texture(
            "lockup",
            image,
            egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)),
        );
        ui.data_mut(|d| d.insert_temp(id, t.clone()));
        t
    });
    let size = texture.size_vec2();
    let width = height * size.x / size.y;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        Color32::WHITE, // not a kit color: the logo's own colors, untinted
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Pace Remote"));
    response
}

/// The wordmark, `height` tall (its t's top to its p's foot), in the
/// text color: for About, where the app's icon is already the tile.
pub fn wordmark(ui: &mut Ui, height: f32) -> Response {
    // The wordmark's box in its units: 321 by 37, the letters 23 tall with
    // their middle 6 + 11.5 down.
    let s = height / 37.0;
    let (rect, response) = ui.allocate_exact_size(vec2(321.0 * s, height), Sense::hover());
    let color = theme::palette(ui.ctx()).text;
    paint_wordmark(
        ui,
        pos2(rect.left(), rect.top() + 17.5 * s),
        23.0 * s,
        color,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Pace Remote"));
    response
}

/// The kit's wordmark, "pace remote", constructed (`brand/logo/wordmark*.svg`,
/// written by `brand/build.py`), in one color, with its letters
/// `x_height` tall and their middle at `left_center`. Its p is the mark,
/// so no mark goes beside it. Returns its width.
pub fn paint_wordmark(ui: &Ui, left_center: Pos2, x_height: f32, color: Color32) -> f32 {
    paint_wordmark_part(ui, left_center, x_height, color, 1.0)
}

/// The wordmark's p alone, which is the mark: for the narrow rail, where
/// the whole word has no room. Its middle at `center`.
pub fn paint_mark(ui: &Ui, center: Pos2, x_height: f32, color: Color32) {
    // The p's box in the wordmark's units, its stroke included.
    const P: f32 = 27.0;
    let w = P * x_height / 23.0;
    paint_wordmark_part(
        ui,
        pos2(center.x - w / 2.0, center.y),
        x_height,
        color,
        P / 321.0,
    );
}

/// The wordmark's first `share` of its width.
fn paint_wordmark_part(
    ui: &Ui,
    left_center: Pos2,
    x_height: f32,
    color: Color32,
    share: f32,
) -> f32 {
    static PNG: &[u8] = include_bytes!("../../assets/wordmark.png");
    // The wordmark's box in its units: 321 wide, the letters 23 tall, the
    // t rising 6 above them and the p dropping 8 below.
    const WIDE: f32 = 321.0;
    const LETTERS: f32 = 23.0;
    const ABOVE: f32 = 6.0;
    const TALL: f32 = 37.0;
    let id = Id::unique("wordmark");
    let texture: Option<egui::TextureHandle> = ui.data(|d| d.get_temp(id));
    let texture = texture.unwrap_or_else(|| {
        let icon = eframe::icon_data::from_png_bytes(PNG).expect("the wordmark is a valid PNG");
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [icon.width as usize, icon.height as usize],
            &icon.rgba,
        );
        let t = ui.ctx().load_texture(
            "wordmark",
            image,
            egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)),
        );
        ui.data_mut(|d| d.insert_temp(id, t.clone()));
        t
    });
    let s = x_height / LETTERS;
    let top = left_center.y - x_height / 2.0 - ABOVE * s;
    let rect = Rect::from_min_size(pos2(left_center.x, top), vec2(WIDE * s * share, TALL * s));
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(share, 1.0)),
        color,
    );
    WIDE * s * share
}

// ---------------------------------------------------------- Settings Row

/// A group of settings rows on a card, under its name.
pub fn settings_group(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    let p = theme::palette(ui.ctx());
    text(ui, title, Type::Heading, p.text);
    gap(ui, space::S1);
    card(ui.ctx()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = space::S4;
        add(ui);
    });
    gap(ui, space::S6);
}

/// A label with one sentence under it at the left, one control at the
/// right.
pub fn settings_row(ui: &mut Ui, label: &str, sentence: &str, control: impl FnOnce(&mut Ui)) {
    let p = theme::palette(ui.ctx());
    // The sentence takes what its control leaves, up to about 70
    // characters: the control's width as last drawn, so a narrow dialog
    // does not give half of itself to a switch.
    const MEASURE: f32 = 480.0;
    let room_id = ui.scope_id().with(("settings-row-control", label));
    ui.horizontal(|ui| {
        let control_room = ui
            .ctx()
            .data(|d| d.get_temp::<f32>(room_id))
            .unwrap_or_else(|| 280.0f32.min(ui.available_width() * 0.45));
        ui.vertical(|ui| {
            let width = (ui.available_width() - control_room - space::S4).clamp(160.0, MEASURE);
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = space::S0_5;
            text(ui, label, Type::Label, p.text);
            if !sentence.is_empty() {
                text(ui, sentence, Type::Small, p.muted);
            }
        });
        let drawn = ui
            .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::S2;
                control(ui);
                ui.min_rect().width()
            })
            .inner;
        if (drawn - control_room).abs() > 0.5 {
            ui.ctx().data_mut(|d| d.insert_temp(room_id, drawn));
            ui.ctx().request_repaint();
        }
    });
}

// ----------------------------------------------------------------- Steps

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StepState {
    Done,
    Current,
    Later,
}

/// One numbered step: the current one open with its content, finished
/// ones a line with a lamp and what changes them, later ones muted.
/// A numbered step (brand/README.md, "Steps"), the same anatomy on every
/// platform: a 24 mark (the current step's number on the surface with the
/// strong border, a later one's faint inside the border, a finished one's
/// green lamp), its title in Heading type centered on the mark's line with
/// what `beside` draws at that line's right (Edit Name, Change), and the
/// current step's content in the title's column under it.
pub fn step(
    ui: &mut Ui,
    n: usize,
    state: StepState,
    title: &str,
    beside: impl FnOnce(&mut Ui),
    add: impl FnOnce(&mut Ui),
) {
    let p = theme::palette(ui.ctx());
    let side = space::S6;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = space::S3;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
        match state {
            StepState::Done => paint_lamp(ui.painter(), rect.center(), p.live),
            _ => {
                let current = state == StepState::Current;
                ui.painter().circle(
                    rect.center(),
                    side / 2.0 - size::BORDER / 2.0,
                    if current {
                        p.surface
                    } else {
                        Color32::TRANSPARENT
                    },
                    Stroke::new(
                        size::BORDER,
                        if current { p.border_strong } else { p.border },
                    ),
                );
                let g = galley(
                    ui,
                    n.to_string(),
                    Type::CodeMedium,
                    if current { p.text } else { p.faint },
                );
                ui.painter()
                    .galley(rect.center() - g.size() / 2.0, g, p.text);
            }
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = space::S3;
            let color = match state {
                StepState::Later => p.faint,
                StepState::Done => p.muted,
                StepState::Current => p.text,
            };
            // The title's line is the mark's height, the title centered on
            // it, so the two line up whatever the type's size.
            let (line, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), side), Sense::hover());
            let mut words = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(line)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            let title = text(&mut words, title, Type::Heading, color);
            if state != StepState::Later {
                // The way back rides on the line, centered on it, its
                // height reaching past the line as a Quiet button's fill
                // does.
                let h = theme::density(ui.ctx()).control;
                let room = Rect::from_min_max(
                    pos2(title.rect.right() + space::S2, line.center().y - h / 2.0),
                    pos2(line.right(), line.center().y + h / 2.0),
                );
                let mut row = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(room)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                beside(&mut row);
            }
            // A step to come, or one done, shows its line alone.
            if state == StepState::Current {
                add(ui);
            }
        });
    });
    ui.add_space(space::S2);
}
