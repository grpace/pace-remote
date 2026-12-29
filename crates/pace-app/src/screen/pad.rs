//! The touch controller over a screen tab, on a touchscreen laptop
//! (`pace_viewer::touch_pad_view`, which the viewer's window holds too),
//! its edit bar, and the touchscreen's trackpad mode.

use super::*;
use pace_network::lock::Locked;
use pace_viewer::{
    touch_pad_view::{BarButton, DeskPad, PadShape},
    touch_prefs::words,
};

impl Screen {
    /// Puts the touch controller over this picture, or takes it away. A
    /// real controller that arrives in its slot takes its place.
    pub fn set_touch_pad(&mut self, on: bool) {
        if !on {
            self.pad = None;
            self.pad_bar = None;
            return;
        }
        let (Some(session), Some(dir)) = (&self.session, input::touch_dir()) else {
            return;
        };
        if self.pad.is_some() {
            return;
        }
        match DeskPad::show(session, dir, &self.shown) {
            Ok(pad) => self.pad = Some(Arc::new(Mutex::new(pad))),
            Err(lines) => self.say(lines),
        }
    }

    /// Starts editing the touch controller's layout.
    pub fn edit_pad_layout(&mut self) {
        if let Some(pad) = &self.pad {
            pad.locked().begin_edit();
        }
    }

    /// Where the touch controller's edit bar was drawn, while it is.
    pub fn pad_bar(&self) -> Option<Rect> {
        self.pad_bar
    }

    /// The touchscreen as a trackpad, or touching where it lands, for
    /// every screen: said, and kept for the viewer's window too.
    pub fn toggle_trackpad(&mut self) {
        let prefs = input::change_touch_prefs(|p| p.trackpad = !p.trackpad);
        self.say(pace_client::says(pace_client::Moment::TouchMode {
            trackpad: prefs.trackpad,
        }));
    }

    /// The touch rows of the More menu, on a device with a touchscreen:
    /// Trackpad, Touch Controller and, while it shows, Edit Layout.
    pub(super) fn touch_rows(&mut self, ui: &mut Ui) {
        if !input::touch_prefs().has_touchscreen() {
            return;
        }
        widgets::menu_divider(ui);
        let trackpad = input::touch_prefs().trackpad;
        if widgets::menu_row(ui, MenuRow::new(words::TRACKPAD).check(trackpad)).clicked() {
            self.toggle_trackpad();
            ui.close();
        }
        let row = MenuRow::new(words::TOUCH_CONTROLLER)
            .check(self.pad.is_some())
            .disabled_because(!self.live(), "It isn't connected.");
        if widgets::menu_row(ui, row).clicked() {
            self.set_touch_pad(self.pad.is_none());
            ui.close();
        }
        if self.pad.is_some() && widgets::menu_row(ui, MenuRow::new(words::EDIT_LAYOUT)).clicked() {
            self.edit_pad_layout();
            ui.close();
        }
    }

    /// Draws the touch controller over `area`, and its edit bar while its
    /// layout is edited.
    pub(super) fn draw_pad(&mut self, ui: &mut Ui, area: Rect) {
        // A session that ended holds no controller.
        if matches!(self.link, Link::Ended { .. }) {
            self.pad = None;
        }
        let Some(pad) = self.pad.clone() else {
            self.pad_bar = None;
            return;
        };
        let ctx = ui.ctx().clone();
        let mut pad = pad.locked();
        pad.set_surface(area.width(), area.height());
        let painter = ui.painter().with_clip_rect(area);
        let at = |x: f32, y: f32| area.min + vec2(x, y);
        let rgba = |c: [u8; 4]| Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]);
        let label_font = egui::FontId::new(15.0, egui::FontFamily::Name("sans-semibold".into()));
        for shape in pad.shapes() {
            match shape {
                PadShape::Backdrop { alpha } => {
                    painter.rect_filled(area, 0.0, Color32::from_black_alpha(alpha));
                }
                PadShape::Round {
                    rect,
                    radius,
                    fill,
                    line,
                } => {
                    let r = Rect::from_min_size(at(rect[0], rect[1]), vec2(rect[2], rect[3]));
                    let corner = CornerRadius::same(radius.round().clamp(0.0, 255.0) as u8);
                    painter.rect_filled(r, corner, rgba(fill));
                    if line[3] > 0 {
                        painter.rect_stroke(
                            r,
                            corner,
                            Stroke::new(pace_viewer::touch_pad_view::LINE, rgba(line)),
                            StrokeKind::Inside,
                        );
                    }
                }
                PadShape::Line {
                    points,
                    width,
                    color,
                } => {
                    painter.add(egui::Shape::closed_line(
                        points.iter().map(|(x, y)| at(*x, *y)).collect(),
                        Stroke::new(width, rgba(color)),
                    ));
                }
                PadShape::Label {
                    center,
                    text,
                    size,
                    color,
                } => {
                    painter.text(
                        at(center.0, center.1),
                        egui::Align2::CENTER_CENTER,
                        text,
                        egui::FontId::new(size, label_font.family.clone()),
                        rgba(color),
                    );
                }
            }
        }
        if pad.moving() {
            ctx.request_repaint();
        }
        if !pad.bar_shown() {
            pad.bar_drawn(None, Vec::new());
            self.pad_bar = None;
            return;
        }
        // The edit bar: what the layout is edited with besides dragging.
        // Measured on the frame before, placed by the core where the
        // controls leave it room.
        let id = Id::unique(("pad-edit-bar", self.id));
        let size = ctx
            .memory(|m| m.data.get_temp::<Vec2>(id))
            .unwrap_or(vec2(340.0, 76.0));
        let (x, y) = pad.bar_place(size.x, size.y, space::S2);
        let hint = pad.hint();
        let enabled: Vec<(BarButton, bool)> = BarButton::ALL
            .iter()
            .map(|b| (*b, pad.enabled(*b)))
            .collect();
        drop(pad);
        let p = theme::palette(&ctx);
        let mut pressed = None;
        let shown = egui::Area::new(id)
            .order(egui::Order::Foreground)
            .fixed_pos(at(x, y))
            .show(&ctx, |ui| {
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke(Stroke::new(size::BORDER, p.border_strong))
                    .corner_radius(CornerRadius::same(radius::PANEL as u8))
                    .shadow(p.float_shadow(false))
                    .inner_margin(space::S2)
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.spacing_mut().item_spacing = vec2(space::S1, space::S2);
                            widgets::text(ui, hint, Type::Small, p.muted);
                            ui.horizontal(|ui| {
                                for (button, on) in &enabled {
                                    let response = match button {
                                        BarButton::Reset => {
                                            Button::quiet(button.label()).enabled(*on).show(ui)
                                        }
                                        BarButton::Done => {
                                            Button::primary(button.label()).enabled(*on).show(ui)
                                        }
                                        _ => Button::secondary(button.label())
                                            .enabled(*on)
                                            .show(ui)
                                            .on_hover_text(button.name()),
                                    };
                                    if response.clicked() {
                                        pressed = Some(*button);
                                    }
                                }
                            });
                        });
                    });
            });
        let rect = shown.response.rect;
        ctx.memory_mut(|m| m.data.insert_temp(id, rect.size()));
        self.pad_bar = Some(rect);
        if let Some(pad) = &self.pad {
            let mut pad = pad.locked();
            let local = [
                rect.left() - area.left(),
                rect.top() - area.top(),
                rect.width(),
                rect.height(),
            ];
            pad.bar_drawn(Some(local), Vec::new());
            if let Some(button) = pressed {
                pad.press(button);
                ctx.request_repaint();
            }
        }
    }
}
