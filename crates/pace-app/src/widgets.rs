//! The kit's components (brand/README.md, "Components"), one each, named as
//! the kit names them. Pages build every screen from these and set no
//! color, size or radius of their own. Icons and glyphs are outlines drawn
//! on the painter, on the kit's 20-unit grid with a 1.5-unit stroke.

use crate::theme::{self, Motion, Palette, Type, radius, size, space};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Id, Margin, Pos2, Rect, Response, Sense, Shape,
    Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use std::sync::Arc;

mod button;
mod computer;
mod dialog;
mod feedback;
mod field;
mod icon;
mod large;
mod menu;
mod panels;
mod status;

pub use button::*;
pub use computer::*;
pub use dialog::*;
pub use feedback::*;
pub use field::*;
pub use icon::*;
pub use large::*;
pub use menu::*;
pub use panels::*;
pub use status::*;

fn corner(r: f32) -> CornerRadius {
    CornerRadius::same(r.round().clamp(0.0, 255.0) as u8)
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_unmultiplied(
        l(a.r(), b.r()),
        l(a.g(), b.g()),
        l(a.b(), b.b()),
        l(a.a(), b.a()),
    )
}

/// Whether a Copy under `id` was clicked less than the kit's `COPIED`
/// ago, so it still reads "Copied"; it asks to be drawn again until then.
/// [`copied_now`] marks the click.
fn copied(ui: &Ui, id: Id) -> bool {
    let now = ui.input(|i| i.time);
    let copied_at: Option<f64> = ui.data(|d| d.get_temp(id));
    let copied =
        copied_at.is_some_and(|t| now - t < f64::from(pace_brand::motion::COPIED) / 1000.0);
    if copied {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
    }
    copied
}

/// Copies `text`, and has the Copy under `id` read "Copied" for a while.
/// Whether a Copy under `id` still reads as done, for a caller's own
/// Copy button.
pub fn was_copied(ui: &Ui, id: Id) -> bool {
    copied(ui, id)
}

/// Copies `text` and marks the Copy under `id` as done.
pub fn copy_now(ui: &Ui, id: Id, text: &str) {
    copied_now(ui, id, text);
}

fn copied_now(ui: &Ui, id: Id, text: &str) {
    ui.ctx().copy_text(text.to_owned());
    let now = ui.input(|i| i.time);
    ui.data_mut(|d| d.insert_temp(id, now));
}

/// One line of text as a galley, in a type style.
pub fn galley(ui: &Ui, text: impl Into<String>, t: Type, color: Color32) -> Arc<egui::Galley> {
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.into(), theme::font(ui.ctx(), t), color);
    for section in &mut job.sections {
        section.format.extra_letter_spacing = theme::tracking(ui.ctx(), t);
    }
    ui.fonts_mut(|f| f.layout_job(job))
}

/// One line, cut short with an ellipsis if it does not fit `width`.
pub fn elided(ui: &Ui, text: &str, t: Type, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.to_owned(), theme::font(ui.ctx(), t), color);
    for section in &mut job.sections {
        section.format.extra_letter_spacing = theme::tracking(ui.ctx(), t);
    }
    job.wrap.max_width = width.max(10.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    ui.fonts_mut(|f| f.layout_job(job))
}

/// How tall `text` is in a type style, wrapped at `width`.
pub fn wrapped_height(ui: &Ui, text: &str, t: Type, width: f32) -> f32 {
    let format = egui::TextFormat {
        font_id: theme::font(ui.ctx(), t),
        line_height: Some(theme::line(ui.ctx(), t)),
        extra_letter_spacing: theme::tracking(ui.ctx(), t),
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), format);
    job.wrap.max_width = width;
    ui.fonts_mut(|f| f.layout_job(job)).size().y
}

/// Text in a type style and color, wrapping at the available width. A
/// part in backticks (`pace-host doctor`) is a command or a code: it is
/// set in Mono, a little smaller, so what a person copies or compares
/// looks like what they type.
pub fn text(ui: &mut Ui, text: impl Into<String>, t: Type, color: Color32) -> Response {
    let font = theme::font(ui.ctx(), t);
    let line = theme::line(ui.ctx(), t);
    let text = text.into();
    let format = egui::TextFormat {
        font_id: font.clone(),
        color,
        line_height: Some(line),
        extra_letter_spacing: theme::tracking(ui.ctx(), t),
        ..Default::default()
    };
    let mut job = if text.matches('`').count() >= 2 {
        let code = egui::TextFormat {
            font_id: FontId::new(
                (font.size * 0.87).round(),
                theme::font(ui.ctx(), Type::Code).family,
            ),
            extra_letter_spacing: 0.0,
            valign: egui::Align::Center,
            ..format.clone()
        };
        let mut job = egui::text::LayoutJob::default();
        for (i, part) in text.split('`').enumerate() {
            if !part.is_empty() {
                let f = if i % 2 == 1 { &code } else { &format };
                job.append(part, 0.0, f.clone());
            }
        }
        job
    } else {
        egui::text::LayoutJob::single_section(text, format)
    };
    job.wrap.max_width = ui.available_width();
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, color);
    response
}

/// A sentence: Body type in the muted color, kept to a readable measure.
pub fn sentence(ui: &mut Ui, words: impl Into<String>) -> Response {
    let p = theme::palette(ui.ctx());
    text(ui, words, Type::Body, p.muted)
}

/// Exactly `points` under what was drawn last, whatever the layout puts
/// after each item: the kit's gaps (`brand/README.md`, "Spacing") are from
/// edge to edge.
pub fn gap(ui: &mut Ui, points: f32) {
    let after = ui.spacing().item_spacing.y;
    ui.add_space((points - after).max(0.0));
}

/// A page's title (Display), with one muted line under it.
pub fn page_title(ui: &mut Ui, title: &str, line: Option<&str>) {
    let p = theme::palette(ui.ctx());
    ui.spacing_mut().item_spacing.y = space::S1;
    text(ui, title, Type::Display, p.text);
    if let Some(line) = line {
        text(ui, line, Type::Body, p.muted);
    }
}

/// A page's head: the title in Display with the page's buttons on its
/// line at the right, then its one sentence under both, so the sentence
/// never wraps early to make room for the buttons. `buttons` lays them out
/// left to right, as they read and as Tab reaches them; they are moved to
/// the right by the width they took the pass before.
pub fn page_head(ui: &mut Ui, title: &str, line: Option<&str>, buttons: impl FnOnce(&mut Ui)) {
    let p = theme::palette(ui.ctx());
    ui.spacing_mut().item_spacing.y = space::S1;
    ui.horizontal(|ui| {
        text(ui, title, Type::Display, p.text);
        let key = ui.scope_id().with("page-head-buttons");
        let last = ui.ctx().data(|d| d.get_temp::<f32>(key));
        let room = ui.available_width();
        ui.add_space((room - last.unwrap_or(0.0)).max(0.0));
        let took = ui
            .scope(|ui| {
                ui.spacing_mut().item_spacing.x = space::S2;
                buttons(ui);
            })
            .response
            .rect
            .width();
        if last.is_none_or(|w| (w - took).abs() > 0.5) {
            ui.ctx().data_mut(|d| d.insert_temp(key, took));
            ui.ctx().request_discard("a page head measured its buttons");
        }
    });
    if let Some(line) = line {
        // Under about 70 characters to a line (the kit's Type).
        ui.scope(|ui| {
            ui.set_max_width(ui.available_width().min(600.0));
            text(ui, line, Type::Body, p.muted);
        });
    }
}

/// A section's name inside a page: Heading type.
pub fn section_title(ui: &mut Ui, title: &str) {
    let p = theme::palette(ui.ctx());
    text(ui, title, Type::Heading, p.text);
}

/// The focus ring: 2 points, 2 away from the control, in the accent.
pub fn focus_ring(ui: &Ui, response: &Response, rect: Rect, r: f32) {
    if response.has_focus() {
        let p = theme::palette(ui.ctx());
        ui.painter().rect_stroke(
            rect.expand(size::FOCUS_OFFSET),
            corner(r + size::FOCUS_OFFSET),
            Stroke::new(size::FOCUS_RING, p.accent),
            StrokeKind::Outside,
        );
    }
}

/// `Cmd` on a Mac, else `Ctrl`.
pub fn command_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    }
}

// ------------------------------------------------------ Divider, Scrollbar

/// A divider: the border color, 1 point, across the space.
pub fn divider(ui: &mut Ui) {
    let p = theme::palette(ui.ctx());
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), size::BORDER), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, p.border);
}

/// A vertical scroll area with the kit's scrollbar (the style sets it: 8
/// wide, round, the strong border color, shown while scrolling or under
/// the pointer).
pub fn scroll(id: impl std::hash::Hash + std::fmt::Debug) -> egui::ScrollArea {
    egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink(false)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
}
