//! Large print: a code, an ID or a QR code shown big over everything, to
//! read across a room, compare between two devices or scan from a phone
//! held further away. Any code the app shows opens it with a click; Esc,
//! Close or a click outside lets go of it. It sits over a dialog as well
//! as a page, so it is kept apart from the app's one dialog.

use super::*;

/// What large print shows: `pace_client::flow::LargeCode`, decided in
/// the shared core for every app, with its QR code's modules made once.
#[derive(Clone, Default)]
pub struct Large {
    pub title: String,
    /// What it is for, in a sentence.
    pub text: String,
    /// The code in lines of whole groups, as the core sets them.
    pub lines: Vec<String>,
    /// A QR code's modules, drawn big.
    pub qr: Option<(usize, Vec<bool>)>,
    /// What Copy puts on the clipboard; nothing, no Copy.
    pub copy: String,
    /// The words on Copy.
    pub copy_label: String,
    /// What holds for the code, under it ("Works once, for 5 minutes").
    pub note: String,
}

impl Large {
    pub fn from(code: &pace_client::flow::LargeCode) -> Self {
        Self {
            title: code.title.clone(),
            text: code.intro.clone(),
            lines: code.lines.clone(),
            qr: code
                .qr
                .as_deref()
                .and_then(|q| pace_cli::qr_modules(q).ok())
                .filter(|q| q.0 > 0),
            copy: code.copy.clone(),
            copy_label: code.copy_label.clone(),
            note: code.note.clone(),
        }
    }
}

fn key() -> Id {
    Id::unique("large-print")
}

/// Shows `large` over everything, from the next frame.
pub fn show_large(ctx: &egui::Context, large: Large) {
    ctx.data_mut(|d| d.insert_temp(key(), Some(large)));
}

/// Large print, when it is showing: drawn last, over every dialog.
pub fn large_overlay(ctx: &egui::Context) {
    let Some(large) = ctx.data(|d| d.get_temp::<Option<Large>>(key())).flatten() else {
        return;
    };
    let mut open = true;
    let id = key().with(&large.title);
    // Over a dialog too, it shows alone: what is under it is covered.
    dialog_covers(ctx, id);
    let modal = dialog(ctx, id, false, |ui| {
        let p = theme::palette(ui.ctx());
        dialog_title(ui, &large.title);
        if !large.text.is_empty() {
            sentence(ui, &large.text);
            ui.add_space(space::S4);
        }
        egui::Frame::new()
            .fill(p.sunken)
            .stroke(Stroke::new(size::BORDER, p.border))
            .corner_radius(corner(radius::PANEL))
            .inner_margin(Margin::symmetric(space::S4 as i8, space::S6 as i8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = space::S2;
                    if let Some(qr) = &large.qr {
                        let side = ui.available_width().min(320.0);
                        qr_panel(ui, qr, side);
                        if !large.lines.is_empty() {
                            ui.add_space(space::S2);
                        }
                    }
                    for line in &large.lines {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(line)
                                    .font(theme::font(ui.ctx(), Type::PairingCode))
                                    .color(p.text),
                            )
                            .selectable(true)
                            .wrap_mode(egui::TextWrapMode::Extend),
                        );
                    }
                    if !large.note.is_empty() {
                        text(ui, &large.note, Type::Small, p.muted);
                    }
                });
            });
        // In reading order: Close, then Copy, the action, at the right.
        dialog_buttons_in_order(ui, |ui| {
            if Button::secondary("Close").show(ui).clicked() {
                open = false;
            }
            if !large.copy.is_empty() {
                let id = key().with("copy");
                let done = copied(ui, id);
                if Button::secondary(if done { "Copied" } else { &large.copy_label })
                    .icon(if done { Icon::Check } else { Icon::Copy })
                    .show(ui)
                    .clicked()
                {
                    copied_now(ui, id, &large.copy);
                }
            }
        });
    });
    if modal.should_close() || !open {
        ctx.data_mut(|d| d.remove::<Option<Large>>(key()));
    }
}

/// The hint every code that opens large print gives on hover.
pub const VIEW_LARGER: &str = "View Larger";
