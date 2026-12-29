//! Menus: rows, commands, headings, hints and the monitor map.

use super::*;

// ------------------------------------------------------------------ Menu

/// The kit's popover: 12 corner, 4 padding.
pub fn popover_frame(ctx: &egui::Context) -> egui::Frame {
    let p = theme::palette(ctx);
    egui::Frame::new()
        .fill(p.popover)
        .stroke(Stroke::new(size::BORDER, p.float_border()))
        .corner_radius(corner(radius::PANEL))
        .shadow(p.float_shadow(false))
        .inner_margin(Margin::same(space::S1 as i8))
}

/// A menu's width, unless a row needs more.
const MENU_WIDTH: f32 = size::MENU;

/// A menu row's corner: inside the popover's, 4 in.
const MENU_ROW_CORNER: f32 = radius::concentric(radius::PANEL, space::S1);

/// A menu that opens from `response`. It fades in (egui's arrival, at the
/// kit's time) while traveling the last 4 points away from its button.
pub fn menu(response: &Response) -> egui::Popup<'_> {
    // Escape closes it with the keyboard back on what opened it, so the
    // next Tab goes on from there rather than from the window's start.
    let id = egui::Popup::default_response_id(response);
    if egui::Popup::is_id_open(&response.ctx, id)
        && response.ctx.input(|i| i.key_pressed(egui::Key::Escape))
    {
        response.request_focus();
    }
    egui::Popup::menu(response)
        .frame(popover_frame(&response.ctx))
        .style(rows_touch)
        .gap(space::S1 - arriving(response))
        .width(MENU_WIDTH)
}

/// A long menu's rows, kept inside the window with a margin to spare:
/// they scroll when there are more than fit on the roomier side of
/// `anchor` (where the menu opens).
pub fn menu_fits<R>(ui: &mut Ui, anchor: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    let window = ui.ctx().content_rect();
    let chrome = (space::S1 + size::BORDER) * 2.0 + space::S1;
    let below = window.bottom() - space::S6 - anchor.bottom() - chrome;
    let above = anchor.top() - window.top() - space::S6 - chrome;
    let room = below.max(above).max(size::ICON_BUTTON * 4.0);
    // A popup is given 400 points of height however tall the window is
    // (egui's `default_area_size`), and a scroll area takes no more than
    // it is given: rows hid under a menu with room to spare below it.
    ui.set_max_height(room);
    // Its scrollbar is seen at rest, so the rows past the edge are known
    // to be there, in a lane of its own: a row's keys and values never
    // sit under it.
    ui.spacing_mut().scroll.dormant_handle_opacity = 0.6;
    ui.spacing_mut().scroll.floating = false;
    ui.spacing_mut().scroll.bar_inner_margin = space::S1;
    // Each time it opens, from its first row: not where it was scrolled
    // to the last time, where another row is now under the pointer.
    let seen = ui.scope_id().with("menu-fits-seen");
    let pass = ui.ctx().cumulative_pass_nr();
    let fresh = ui
        .ctx()
        .data(|d| d.get_temp::<u64>(seen))
        .is_none_or(|last| last + 1 < pass);
    ui.ctx().data_mut(|d| d.insert_temp(seen, pass));
    let mut area = egui::ScrollArea::vertical()
        .id_salt("menu-fits")
        .max_height(room)
        .auto_shrink([false, true]);
    if fresh {
        area = area.vertical_scroll_offset(0.0);
    }
    area.show(ui, add).inner
}

/// How far a menu from `response` still has to travel as it arrives.
pub(super) fn arriving(response: &Response) -> f32 {
    let id = egui::Popup::default_response_id(response);
    let open = egui::Popup::is_id_open(&response.ctx, id);
    let t = theme::animate(&response.ctx, id.with("arrive"), open, Motion::Enter);
    (1.0 - t) * kit_rise()
}

/// A menu's rows are 32 tall with nothing between them.
fn rows_touch(style: &mut egui::Style) {
    style.spacing.item_spacing.y = 0.0;
}

/// A context menu (secondary click) on `response`.
pub fn context_menu(response: &Response) -> egui::Popup<'_> {
    egui::Popup::context_menu(response)
        .frame(popover_frame(&response.ctx))
        .style(rows_touch)
        .gap(-arriving(response))
        .width(MENU_WIDTH)
}

/// One row of a menu.
pub struct MenuRow<'a> {
    label: &'a str,
    icon: Option<Icon>,
    keys: &'a [&'a str],
    danger: bool,
    enabled: bool,
    check: Option<bool>,
    why_disabled: Option<&'a str>,
    value: &'a str,
    /// The value is a choice's name, read as a word: not Mono.
    word: bool,
    /// It opens a submenu: a chevron at its right.
    more: bool,
}

impl<'a> MenuRow<'a> {
    pub fn new(label: &'a str) -> Self {
        Self {
            label,
            icon: None,
            keys: &[],
            danger: false,
            enabled: true,
            check: None,
            why_disabled: None,
            value: "",
            word: false,
            more: false,
        }
    }
    /// A row that opens a submenu (`submenu`): a chevron at its right.
    pub fn more(mut self) -> Self {
        self.more = true;
        self
    }
    /// A fact about the row in muted Mono at its right: a size, a state.
    pub fn value(mut self, value: &'a str) -> Self {
        self.value = value;
        self
    }
    /// The choice the row opens, by name at its right ("Balanced"): a
    /// word, in Small, not Mono.
    pub fn choice(mut self, value: &'a str) -> Self {
        self.value = value;
        self.word = true;
        self
    }
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn keys(mut self, keys: &'a [&'a str]) -> Self {
        self.keys = keys;
        self
    }
    /// Destructive: red, last, after a divider.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn disabled_because(mut self, disabled: bool, why: &'a str) -> Self {
        if disabled {
            self.enabled = false;
            self.why_disabled = Some(why);
        }
        self
    }
    /// A row that can be the chosen one (a Select's).
    pub fn check(mut self, chosen: bool) -> Self {
        self.check = Some(chosen);
        self
    }
    /// A setting that is on or off: checkable, as the kit's Menu has it,
    /// the check in the icon's place while on and the label unchanged.
    pub fn toggle(mut self, on: bool) -> Self {
        self.check = Some(on);
        self
    }
}

/// A menu row: 32 tall, 8 corner, the row-hover color under the pointer,
/// an icon, a label and the shortcut as key caps at the right.
pub fn menu_row(ui: &mut Ui, row: MenuRow) -> Response {
    let p = theme::palette(ui.ctx());
    let fg = if row.danger { p.danger_text } else { p.text };
    let g = galley(ui, row.label, Type::Label, fg);
    // The icon column is kept with or without an icon, so every label in a
    // menu starts on one line.
    let lead = size::ICON + space::S2;
    let caps = if row.keys.is_empty() {
        0.0
    } else {
        keys_width(ui, row.keys) + space::S6
    };
    // A setting's On or Off reads as a word; a fact (a size) in Mono.
    let value_type = if row.check.is_some() || row.word {
        Type::Small
    } else {
        Type::Code
    };
    let value = (!row.value.is_empty()).then(|| galley(ui, row.value, value_type, p.muted));
    let value_w = value.as_ref().map_or(0.0, |v| v.size().x + space::S6);
    let more_w = if row.more {
        size::ICON + space::S6
    } else {
        0.0
    };
    let want = space::S2 * 2.0 + lead + g.size().x + caps + value_w + more_w;
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width().max(want), size::ICON_BUTTON),
        if row.enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::MenuItem, row.enabled, row.label));
    let mut painter = ui.painter().clone();
    if !row.enabled {
        painter.multiply_opacity(0.45);
    }
    let hover = theme::animate(
        ui.ctx(),
        response.id.with("hover"),
        row.enabled && (response.hovered() || response.has_focus()),
        Motion::State,
    );
    let pressed = theme::press(
        ui.ctx(),
        response.id.with("press"),
        row.enabled && response.is_pointer_button_down_on(),
    );
    // The row the keyboard is on, plainly: the accent's soft fill.
    let keyed = row.enabled && response.has_focus();
    if keyed {
        painter.rect_filled(rect, corner(MENU_ROW_CORNER), p.accent_soft);
    } else if hover > 0.0 || pressed > 0.0 {
        let fill = lerp_color(Color32::TRANSPARENT, p.row_hover, hover);
        let fill = lerp_color(fill, p.row_press, pressed);
        painter.rect_filled(rect, corner(MENU_ROW_CORNER), fill);
    }
    let mut x = rect.left() + space::S2;
    let icon_rect = Rect::from_center_size(
        pos2(x + size::ICON / 2.0, rect.center().y),
        Vec2::splat(size::ICON),
    );
    match (row.check, row.icon) {
        (Some(true), _) => draw_icon(&painter, Icon::Check, icon_rect, fg),
        (Some(false), _) => {}
        (None, Some(icon)) => draw_icon(
            &painter,
            icon,
            icon_rect,
            if row.danger { fg } else { p.muted },
        ),
        (None, None) => {}
    }
    x += lead;
    painter.galley(pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
    if let Some(v) = value {
        let at = pos2(
            rect.right() - space::S2 - v.size().x,
            rect.center().y - v.size().y / 2.0,
        );
        painter.galley(at, v, p.muted);
    }
    if !row.keys.is_empty() {
        let w = keys_width(ui, row.keys);
        paint_keys(
            ui,
            &painter,
            pos2(rect.right() - space::S2 - w, rect.center().y),
            row.keys,
            false,
        );
    }
    if row.more {
        let r = Rect::from_center_size(
            pos2(rect.right() - space::S2 - size::ICON / 2.0, rect.center().y),
            Vec2::splat(size::ICON),
        );
        draw_icon(&painter, Icon::ChevronRight, r, p.muted);
    }
    if let Some(why) = row.why_disabled {
        // Beside the menu, not over the rows under it.
        tooltip_right(ui, &response, why);
    }
    response
}

/// A submenu from a menu's `row` (one made with `MenuRow::more`): the
/// kit's popover at the row's right, opened by hovering, clicking or the
/// right arrow, as a system menu's is. What `add` returns, while it shows.
pub fn submenu<R>(ui: &Ui, row: &Response, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let p = theme::palette(ui.ctx());
    let (fill, stroke, shadow) = (
        p.popover,
        Stroke::new(size::BORDER, p.float_border()),
        p.float_shadow(false),
    );
    let config = egui::containers::menu::MenuConfig::default()
        .submenu_gap(space::S1)
        .style(egui::style::StyleModifier::new(
            move |s: &mut egui::Style| {
                s.visuals.window_fill = fill;
                s.visuals.window_stroke = stroke;
                s.visuals.menu_corner_radius = corner(radius::PANEL);
                s.visuals.popup_shadow = shadow;
                s.spacing.menu_margin = Margin::same(space::S1 as i8);
                s.spacing.item_spacing.y = 0.0;
            },
        ));
    egui::containers::menu::SubMenu::new()
        .config(config)
        .show(ui, row, |ui| {
            // The menu's own width: a row takes all it is given.
            ui.set_width(MENU_WIDTH - space::S1 * 2.0);
            add(ui)
        })
        .map(|r| r.inner)
}

/// A command to type elsewhere, in a menu: a row that copies it, named
/// for what it is ("Copy SSH Command"), with the command and what it does
/// in its tooltip; command-line text is not a menu's words. It reads
/// "Copied" for a while after. Whether it was clicked.
pub fn menu_command(ui: &mut Ui, id: Id, name: &str, command: &str, label: &str) -> bool {
    let copied = copied(ui, id);
    let response = menu_row(
        ui,
        MenuRow::new(if copied { "Copied" } else { name }).icon(if copied {
            Icon::Check
        } else {
            Icon::Copy
        }),
    );
    tooltip_right(ui, &response, &format!("{label} {command}"));
    if response.clicked() {
        copied_now(ui, id, command);
    }
    response.clicked()
}

pub fn menu_divider(ui: &mut Ui) {
    let p = theme::palette(ui.ctx());
    ui.add_space(space::S1);
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), size::BORDER), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, p.border);
    ui.add_space(space::S1);
}

/// The heading of a group that says what its choices do: in Label type
/// and the text color, with its hint under it.
pub fn menu_group_heading(ui: &mut Ui, heading: &str) {
    let p = theme::palette(ui.ctx());
    ui.add_space(space::S1);
    ui.horizontal(|ui| {
        ui.add_space(space::S2);
        text(ui, heading, Type::Label, p.text);
    });
    ui.add_space(space::S1);
}

/// What a group's rows do, under its heading, in line with it.
pub fn menu_heading_hint(ui: &mut Ui, hint: &str) {
    let p = theme::palette(ui.ctx());
    // Close under its heading, past the menu's spacing between items.
    ui.add_space(-(ui.spacing().item_spacing.y + space::S2 + space::S1));
    egui::Frame::NONE
        .inner_margin(egui::Margin {
            left: space::S2 as i8,
            right: space::S2 as i8,
            top: 0,
            bottom: space::S1 as i8,
        })
        .show(ui, |ui| {
            ui.set_max_width(screen_menu_width(ui.ctx()) - space::S2 * 2.0);
            text(ui, hint, Type::Small, p.muted);
        });
}

/// The computer's screens at their places, to scale, in the menu's width
/// and at most 88 tall: the one shown in the accent, an added screen among
/// them. Returns the monitor whose tile was clicked.
pub fn monitor_map(
    ui: &mut Ui,
    tiles: &[pace_client::monitors::MapTile],
    (width, height): (u32, u32),
) -> Option<String> {
    let p = theme::palette(ui.ctx());
    let room = screen_menu_width(ui.ctx()) - space::S2 * 2.0;
    let fit = (room / width.max(1) as f32).min(88.0 / height.max(1) as f32);
    let size = vec2(width as f32 * fit, height as f32 * fit);
    ui.add_space(space::S2);
    let (whole, _) = ui.allocate_exact_size(vec2(ui.available_width(), size.y), Sense::hover());
    let origin = pos2(whole.center().x - size.x / 2.0, whole.top());
    let mut clicked = None;
    for tile in tiles {
        let rect = Rect::from_min_size(
            origin + vec2(tile.x * size.x, tile.y * size.y),
            vec2(tile.width * size.x, tile.height * size.y),
        )
        .shrink(1.0);
        let id = ui
            .scope_id()
            .with(("monitor-tile", tile.monitor.as_deref()));
        let response = match &tile.monitor {
            Some(_) => ui.interact(rect, id, Sense::click()),
            None => ui.interact(rect, id, Sense::hover()),
        };
        let hot = tile.monitor.is_some() && response.hovered();
        let edge = if hot {
            p.accent_text
        } else if tile.chosen {
            p.accent
        } else {
            p.border_strong
        };
        let fill = if tile.chosen {
            p.accent_soft
        } else {
            p.row_hover
        };
        if tile.monitor.is_some() {
            ui.painter().rect(
                rect,
                corner(radius::KEY),
                fill,
                Stroke::new(if hot { 2.0 } else { size::BORDER }, edge),
                StrokeKind::Inside,
            );
        } else {
            // What Pace Remote made, not a monitor the computer has.
            ui.painter().rect_filled(rect, corner(radius::KEY), fill);
            let around = [
                rect.left_top(),
                rect.right_top(),
                rect.right_bottom(),
                rect.left_bottom(),
                rect.left_top(),
            ];
            ui.painter().extend(egui::Shape::dashed_line(
                &around,
                Stroke::new(size::BORDER, edge),
                4.0,
                3.0,
            ));
        }
        // Its number, as its row names it ("Monitor 2"), so no tile is an
        // empty box.
        if !tile.label.is_empty() {
            let ink = if tile.chosen { p.accent_text } else { p.muted };
            let g = galley(ui, &tile.label, Type::Label, ink);
            ui.painter().galley(rect.center() - g.size() / 2.0, g, ink);
        }
        if response.clicked() {
            clicked = tile.monitor.clone();
        }
    }
    ui.add_space(space::S2);
    clicked
}

/// A row and what it does under it, pressed anywhere on either: the words
/// that make the choice are where the pointer is.
pub fn menu_described(ui: &mut Ui, row: MenuRow, hint: &str) -> bool {
    let row = menu_row(ui, row);
    let hint = menu_hint(ui, hint);
    row.clicked()
        || ui
            .interact(hint, row.id.with("hint"), Sense::click())
            .clicked()
}

/// What the row above does, in a line or two under its label. Returns
/// where it is.
pub fn menu_hint(ui: &mut Ui, hint: &str) -> Rect {
    let p = theme::palette(ui.ctx());
    // Lined up under the label, past the row's inset and its icon.
    let left = space::S2 + size::ICON + space::S2;
    egui::Frame::NONE
        .inner_margin(egui::Margin {
            left: left as i8,
            right: space::S2 as i8,
            top: 0,
            bottom: space::S1 as i8,
        })
        .show(ui, |ui| {
            let most = screen_menu_width(ui.ctx()) - space::S2 * 2.0 - size::ICON - space::S2;
            ui.set_max_width(ui.available_width().clamp(MENU_HINT_WIDTH, most));
            text(ui, hint, Type::Small, p.muted);
        })
        .response
        .rect
}

/// How wide a menu's hint runs before it wraps.
const MENU_HINT_WIDTH: f32 = 236.0;
/// How wide the screen menu is at the Default Text Size.
const SCREEN_MENU_WIDTH: f32 = 300.0;

/// How wide the screen menu is, whatever it holds, so its rows keep their
/// places from one state to the next; wider at a larger Text Size, so no
/// name or size is cut. A menu's hint runs at most this wide, less its
/// inset.
pub fn screen_menu_width(ctx: &egui::Context) -> f32 {
    SCREEN_MENU_WIDTH * theme::appearance(ctx).text_size.kit().scale().max(1.0)
}
