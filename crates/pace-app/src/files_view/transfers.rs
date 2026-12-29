//! The transfers strip under a Files tab: each upload and download, how far
//! it got, and its buttons.

use super::*;

/// What was pressed on the Transfers strip.
pub enum TransferPress {
    Cancel(u64),
    Retry(u64),
    Show(PathBuf),
    Clear,
    Close,
    Change,
    /// Fold or unfold its rows.
    Fold(bool),
}

/// The Transfers strip's height in `room` (the drawer's body): one line
/// when folded; unfolded, its rows as tall as they were last frame, at
/// most about half the room, so the tab above keeps its place.
pub fn transfers_height(ctx: &egui::Context, unfolded: bool, room: f32) -> f32 {
    let head = size::ICON_BUTTON + space::S2 * 2.0;
    if !unfolded {
        return head;
    }
    let rows = ctx
        .data(|d| d.get_temp::<f32>(Id::unique("transfers-rows-height")))
        .unwrap_or(64.0);
    let most = (room * 0.45).max(head + 96.0);
    (head + space::S1 + size::CONTROL_INLINE + space::S1 + rows + space::S2).min(most)
}

/// The Transfers strip, docked at the bottom of the drawer's body under
/// whichever tab shows (which reflows above it, so nothing is covered),
/// and staying while tabs change. Its head is one line: fold, the word,
/// how things stand, Clear Finished and Close. Unfolded, where downloads
/// go, then a row for each transfer: which way, its name, how far along
/// with the bar, and Cancel, Retry or Show in Folder.
pub fn transfers_strip(
    ui: &mut Ui,
    jobs: &[std::sync::Arc<crate::transfers::Job>],
    rect: Rect,
    folder: &str,
    unfolded: bool,
) -> Option<TransferPress> {
    use crate::transfers::{Phase, Way};
    let ctx = ui.ctx().clone();
    let p = theme::palette(&ctx);
    let mut press = None;
    ui.painter().rect(
        rect,
        corner(radius::PANEL),
        p.surface,
        Stroke::new(size::BORDER, p.border),
        egui::StrokeKind::Inside,
    );
    let inner = rect.shrink2(vec2(space::S3, space::S2));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(inner.expand(space::S1));
    let ui = &mut child;
    ui.spacing_mut().item_spacing.y = space::S1;
    // How things stand, in one line: what moves, what failed, what is done.
    let (mut moving, mut failed, mut done) = (0, 0, 0);
    for j in jobs {
        match j.progress().phase {
            Phase::Done => done += 1,
            Phase::Failed { .. } => failed += 1,
            Phase::Canceled => {}
            _ => moving += 1,
        }
    }
    let mut said = Vec::new();
    if moving > 0 {
        said.push(format!("{moving} under way"));
    }
    if failed > 0 {
        said.push(format!("{failed} failed"));
    }
    if done > 0 {
        said.push(format!("{done} done"));
    }
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), size::ICON_BUTTON),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = space::S2;
            let w = pace_client::files_words(String::new());
            let (icon, name) = if unfolded {
                (Icon::ChevronDown, &w.fold_transfers)
            } else {
                (Icon::ChevronUp, &w.unfold_transfers)
            };
            if IconButton::new(icon, name).show(ui).clicked() {
                press = Some(TransferPress::Fold(!unfolded));
            }
            widgets::text(ui, &w.transfers, Type::Label, p.text);
            widgets::text(
                ui,
                said.join(" · "),
                Type::Small,
                if failed > 0 { p.danger_text } else { p.muted },
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::S1;
                if IconButton::new(Icon::Close, "Close Transfers")
                    .show(ui)
                    .clicked()
                {
                    press = Some(TransferPress::Close);
                }
                if jobs.iter().any(|j| j.finished())
                    && Button::quiet(&w.clear_finished).inline().show(ui).clicked()
                {
                    press = Some(TransferPress::Clear);
                }
            });
        },
    );
    if !unfolded {
        return press;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::S1;
        widgets::text(
            ui,
            format!("Downloads go to {folder}."),
            Type::Small,
            p.muted,
        );
        if Button::quiet("Change…").inline().show(ui).clicked() {
            press = Some(TransferPress::Change);
        }
    });
    let shown = egui::ScrollArea::vertical()
        .id_salt("transfers-rows")
        .max_height(ui.available_height().max(0.0))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for job in jobs.iter().rev() {
                let pr = job.progress();
                ui.add_space(space::S1);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = space::S2;
                    let lh = theme::line(&ctx, Type::Label);
                    let (ir, _) = ui.allocate_exact_size(vec2(size::ICON, lh), Sense::hover());
                    let icon_rect = Rect::from_center_size(ir.center(), Vec2::splat(size::ICON));
                    match &pr.phase {
                        Phase::Preparing | Phase::Reconnecting { .. } | Phase::Waiting => {
                            widgets::paint_spinner(
                                ui.painter(),
                                &ctx,
                                Rect::from_center_size(ir.center(), Vec2::splat(12.0)),
                                p.muted,
                            )
                        }
                        Phase::Done => {
                            widgets::draw_icon(ui.painter(), Icon::Check, icon_rect, p.muted)
                        }
                        Phase::Failed { .. } => {
                            widgets::paint_lamp(ui.painter(), ir.center(), p.danger)
                        }
                        Phase::Canceled => widgets::paint_lamp(ui.painter(), ir.center(), p.faint),
                        Phase::Moving | Phase::Asking => widgets::draw_icon(
                            ui.painter(),
                            match job.way {
                                Way::Down(_) => Icon::Download,
                                Way::Up(_) => Icon::Upload,
                            },
                            icon_rect,
                            p.muted,
                        ),
                    }
                    // Room at the right for this row's one button.
                    let label = match (&pr.phase, &job.way) {
                        (Phase::Done, Way::Down(_)) if pr.saved.is_some() => Some(SHOW_IN_FOLDER),
                        (Phase::Done, _) => None,
                        (Phase::Failed { .. } | Phase::Canceled, _) => Some("Try Again"),
                        _ => None,
                    };
                    let buttons_w = match (label, &pr.phase) {
                        (Some(l), _) => Button::quiet(l).inline().width(ui) + space::S2,
                        (None, Phase::Done) => 0.0,
                        (None, _) => size::ICON_BUTTON + space::S2,
                    };
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - buttons_w).max(140.0));
                        ui.spacing_mut().item_spacing.y = space::S0_5;
                        let way = match &job.way {
                            Way::Down(_) => format!("{} from {}", job.title, job.member),
                            Way::Up(to) => {
                                format!("{} to {}:{}", job.title, job.member, sftp::shown_name(to))
                            }
                        };
                        let g =
                            widgets::elided(ui, &way, Type::Label, p.text, ui.available_width());
                        let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                        ui.painter().galley(r.min, g, p.text);
                        let line = pr.line(&job.way, &job.member);
                        let color = if matches!(pr.phase, Phase::Failed { .. }) {
                            p.danger_text
                        } else {
                            p.muted
                        };
                        widgets::text(ui, line, Type::Small, color);
                        if matches!(pr.phase, Phase::Moving) && pr.total > 0 {
                            let (br, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), space::S2),
                                Sense::hover(),
                            );
                            let track =
                                Rect::from_center_size(br.center(), vec2(br.width(), space::S1));
                            ui.painter()
                                .rect_filled(track, corner(space::S0_5), p.sunken);
                            let f = (pr.bytes as f64 / pr.total as f64).clamp(0.0, 1.0) as f32;
                            let f = theme::glide(
                                &ctx,
                                Id::unique(("transfer-bar", &job.title, &job.member)),
                                f,
                            );
                            ui.painter().rect_filled(
                                Rect::from_min_size(
                                    track.min,
                                    vec2(track.width() * f, track.height()),
                                ),
                                corner(space::S0_5),
                                p.accent,
                            );
                        }
                        for note in &pr.notes {
                            widgets::text(ui, note, Type::Small, p.muted);
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.x = space::S1;
                        match &pr.phase {
                            Phase::Done => {
                                if let (Way::Down(_), Some(saved)) = (&job.way, &pr.saved)
                                    && Button::quiet(SHOW_IN_FOLDER).inline().show(ui).clicked()
                                {
                                    press = Some(TransferPress::Show(saved.clone()));
                                }
                            }
                            Phase::Failed { .. } | Phase::Canceled => {
                                if Button::secondary("Try Again").inline().show(ui).clicked() {
                                    press = Some(TransferPress::Retry(job.id));
                                }
                            }
                            _ => {
                                let name = format!("Cancel {}", job.title);
                                if IconButton::new(Icon::Close, &name).show(ui).clicked() {
                                    press = Some(TransferPress::Cancel(job.id));
                                }
                            }
                        }
                    });
                });
                ui.add_space(space::S1);
            }
        });
    ctx.data_mut(|d| d.insert_temp(Id::unique("transfers-rows-height"), shown.content_size.y));
    press
}
