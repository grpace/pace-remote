//! Whether the person asked their system for less movement on screen, as
//! the viewer reads it (`pace_viewer::motion`). With it on, everything that
//! moves becomes the kit's short fade (`theme`).

pub use pace_viewer::motion::changed;

/// Reads the setting now, then keeps it current, drawing again when it
/// changes.
pub fn watch(ctx: &eframe::egui::Context) {
    let ctx = ctx.clone();
    pace_viewer::motion::watch(move || ctx.request_repaint());
}
