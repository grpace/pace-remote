//! The Files tab's dialogs: picking files to upload, deleting, Quick Look,
//! and a name that is already there.

use super::*;
use pace_network::lock::Locked;

/// What the delete dialog says about what is chosen: the names, and for a
/// folder that everything in it goes too, with how much that is.
pub fn delete_words(items: &[(String, Kind)], counted: Option<&Counted>) -> (String, Vec<String>) {
    let names: Vec<String> = items
        .iter()
        .map(|(p, _)| sftp::shown_name(sftp::file_name(p)))
        .collect();
    let title = pace_client::delete_question(names.clone());
    let mut lines = Vec::new();
    let listed = match names.len() {
        1 => String::new(),
        2..=4 => format!("{}.", names.join(", ")),
        n => format!("{}, and {} more.", names[..3].join(", "), n - 3),
    };
    if !listed.is_empty() {
        lines.push(listed);
    }
    let folders: Vec<&str> = items
        .iter()
        .filter(|(_, k)| *k == Kind::Folder)
        .map(|(p, _)| sftp::file_name(p))
        .collect();
    if !folders.is_empty() {
        let which = if folders.len() == 1 && items.len() == 1 {
            "It's a folder".to_owned()
        } else if folders.len() == 1 {
            format!("{} is a folder", sftp::shown_name(folders[0]))
        } else {
            format!("{} of them are folders", folders.len())
        };
        let (it, holds) = if folders.len() == 1 {
            ("it", "it holds")
        } else {
            ("them", "they hold")
        };
        let inside = match counted {
            None | Some(Counted::Counting) => format!("counting what {holds}…"),
            Some(Counted::Got {
                files,
                folders: dirs,
                more,
            }) => {
                let dirs = dirs.saturating_sub(folders.len());
                format!(
                    "everything inside goes with {it}, {}{} file{} and {} folder{}",
                    if *more { "more than " } else { "" },
                    group(*files),
                    if *files == 1 { "" } else { "s" },
                    group(dirs),
                    if dirs == 1 { "" } else { "s" }
                )
            }
            Some(Counted::Failed(why)) => format!("its contents couldn't be counted: {why}"),
        };
        lines.push(format!("{which}: {inside}."));
    }
    if items.iter().any(|(_, k)| *k == Kind::Link) {
        lines.push("A link is deleted as a link: what it points to stays.".into());
    }
    lines.push("This can't be undone: the files skip the trash.".into());
    (title, lines)
}

/// The colors a Quick Look of text is drawn in: the code block's.
pub fn peek_body(ui: &mut Ui, peek: &Peek, texture: &mut Option<egui::TextureHandle>, name: &str) {
    let p = theme::palette(ui.ctx());
    let max_h = (ui.ctx().content_rect().height() * 0.6).max(200.0);
    match peek {
        Peek::Loading => widgets::working(ui, "Reading…"),
        Peek::Text { text, cut } => {
            egui::Frame::new()
                .fill(p.sunken)
                .corner_radius(corner(radius::PANEL))
                .inner_margin(egui::Margin::same(space::S4 as i8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    // As tall as its lines, up to most of the window: a
                    // short file shows whole, never in a sliver.
                    let lines = text.lines().count().max(1) as f32;
                    let line = theme::line(ui.ctx(), Type::Code);
                    let tall = (lines * line + space::S4).min(max_h);
                    egui::ScrollArea::both()
                        .max_height(max_h)
                        .min_scrolled_height(tall)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            let mut job = egui::text::LayoutJob::single_section(
                                text.clone(),
                                egui::TextFormat {
                                    font_id: theme::font(ui.ctx(), Type::Code),
                                    color: p.text,
                                    line_height: Some(theme::line(ui.ctx(), Type::Code)),
                                    ..Default::default()
                                },
                            );
                            job.wrap.max_width = f32::INFINITY;
                            let g = ui.fonts_mut(|f| f.layout_job(job));
                            let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                            ui.painter().galley(r.min, g, p.text);
                        });
                });
            if *cut {
                widgets::text(
                    ui,
                    format!(
                        "The first {} of it. Download it to see the rest.",
                        size_words(files::PEEK_TEXT as u64)
                    ),
                    Type::Small,
                    p.muted,
                );
            }
        }
        Peek::Image {
            image,
            width,
            height,
        } => {
            let tex = texture.get_or_insert_with(|| {
                ui.ctx().load_texture(
                    format!("peek-{name}"),
                    (**image).clone(),
                    egui::TextureOptions::LINEAR,
                )
            });
            let room = vec2(ui.available_width(), max_h);
            let size = vec2(*width as f32, *height as f32);
            let scale = (room.x / size.x).min(room.y / size.y).min(1.0);
            let shown = size * scale;
            ui.vertical_centered(|ui| {
                ui.add(egui::Image::new(&*tex).fit_to_exact_size(shown));
            });
            widgets::text(ui, format!("{width} × {height}"), Type::Small, p.muted);
        }
        Peek::Nothing(why) => {
            widgets::text(ui, why, Type::Body, p.muted);
        }
        Peek::Failed(title, detail) => {
            widgets::banner(ui, widgets::Tone::Failed, title, detail, None, false);
        }
    }
    let _ = Color32::TRANSPARENT;
}

/// What the system's own file dialog was opened for.
#[derive(Debug, Clone)]
pub enum Pick {
    /// Download To: the folder on this device these go into.
    DownloadTo {
        member: String,
        port: u16,
        paths: Vec<String>,
    },
    /// Where downloads go from now on.
    DownloadsFolder,
}

impl crate::app::App {
    /// Opens the system's own dialog for `pick` (the desktop portal on
    /// Linux); what was chosen comes back as `Event::Picked`. A desktop
    /// with no such dialog gets the app's own (`Event::NoChooser`).
    pub fn pick(&self, pick: Pick) {
        let (env, start) = (self.env.clone(), self.download_dir());
        self.spawn(async move {
            if !crate::local_pick::has_chooser().await {
                env.send(crate::ops::Event::NoChooser(pick));
                return;
            }
            let chosen = rfd::AsyncFileDialog::new()
                .set_directory(start)
                .pick_folder()
                .await
                .map(|h| h.path().to_path_buf());
            if let Some(chosen) = chosen {
                env.send(crate::ops::Event::Picked(pick, vec![chosen]));
            }
        });
    }

    /// What the system's dialog chose, for what it was opened for.
    pub fn picked(&mut self, pick: Pick, mut chosen: Vec<PathBuf>) {
        match pick {
            Pick::DownloadTo {
                member,
                port,
                paths,
            } => self.download(&member, port, paths, chosen.swap_remove(0)),
            Pick::DownloadsFolder => {
                self.settings.download_dir = Some(chosen.swap_remove(0));
                self.save_settings();
            }
        }
    }

    /// Delete, asking first: what and how many, and that a folder goes
    /// with all it holds. False when it closes.
    pub fn delete_files_dialog(&mut self, ui: &mut Ui, tab: u64, items: &[(String, Kind)]) -> bool {
        let p = theme::palette(ui.ctx());
        let Some(files) = self.files_tab(tab) else {
            return false;
        };
        let member = files.browse.member.clone();
        let counted = files.browse.shared.locked().count.clone();
        let (title, lines) = delete_words(items, counted.as_ref());
        widgets::dialog_title(ui, &title);
        widgets::sentence(ui, format!("From {member}."));
        for l in &lines {
            widgets::text(ui, l, Type::Body, p.muted);
        }
        let folders = items.iter().any(|(_, k)| *k == Kind::Folder);
        let counting = folders
            && !matches!(
                counted,
                Some(Counted::Got { .. }) | Some(Counted::Failed(_))
            );
        let mut keep = true;
        let mut delete = false;
        widgets::dialog_buttons_in_order(ui, |ui| {
            if Button::secondary("Cancel").show(ui).clicked() {
                keep = false;
            }
            if Button::danger(&pace_client::files_words(String::new()).delete)
                .disabled_because(counting, "Counting what the folder holds")
                .show(ui)
                .clicked()
            {
                delete = true;
            }
        });
        if delete && let Some(files) = self.files_tab(tab) {
            files
                .browse
                .ask(Ask::Delete(items.iter().map(|(p, _)| p.clone()).collect()));
            files.focus_next = true;
            keep = false;
        }
        keep
    }

    /// Quick Look: the start of a text file in Mono, or an image, read
    /// only and bounded in size. False when it closes.
    pub fn quick_look_dialog(
        &mut self,
        ui: &mut Ui,
        tab: u64,
        path: &str,
        texture: &mut Option<egui::TextureHandle>,
    ) -> bool {
        let name = sftp::shown_name(sftp::file_name(path));
        widgets::dialog_title(ui, &name);
        let Some(files) = self.files_tab(tab) else {
            return false;
        };
        let (member, port) = (files.browse.member.clone(), files.browse.port);
        let peek = files
            .browse
            .shared
            .locked()
            .peek
            .clone()
            .filter(|(p, _)| p == path)
            .map(|(_, p)| p)
            .unwrap_or(Peek::Loading);
        peek_body(ui, &peek, texture, path);
        let mut keep = true;
        let mut download = false;
        // Close, then Download as the primary, at the right.
        widgets::dialog_buttons_in_order(ui, |ui| {
            if Button::secondary("Close").show(ui).clicked() {
                keep = false;
            }
            if Button::primary("Download")
                .icon(Icon::Download)
                .show(ui)
                .clicked()
            {
                download = true;
            }
        });
        if ui.input(|i| i.key_pressed(Key::Space)) {
            keep = false;
        }
        if download {
            let to = self.download_dir();
            self.download(&member, port, vec![path.to_owned()], to);
            keep = false;
        }
        if !keep && let Some(files) = self.files_tab(tab) {
            files.focus_next = true;
        }
        keep
    }

    /// A name that is already there: Replace, Keep Both or Skip, once for
    /// all when the person says so. Cancel stops the transfer. False when
    /// it closes.
    pub fn clash_dialog(
        &mut self,
        ui: &mut Ui,
        job: &std::sync::Arc<crate::transfers::Job>,
        all: &mut bool,
    ) -> bool {
        use crate::transfers::Choice;
        let Some(clash) = job.clash.locked().clone() else {
            return false;
        };
        widgets::dialog_title(ui, &format!("{} is already in {}", clash.name, clash.place));
        let line = if clash.mismatch {
            "One is a folder and the other a file, so it can't be replaced: keep both (the new one gets a number), or skip it.".to_owned()
        } else {
            match &job.way {
                crate::transfers::Way::Down(_) => format!(
                    "Replace it with the one from {}, keep both (the new one gets a number), or skip it.",
                    job.member
                ),
                crate::transfers::Way::Up(_) => format!(
                    "Replace the one on {} with this device's, keep both (the new one gets a number), or skip it.",
                    job.member
                ),
            }
        };
        widgets::sentence(ui, line);
        if clash.count > 1 {
            widgets::checkbox(
                ui,
                all,
                &format!(
                    "Do the same for all {} names that are already there",
                    clash.count
                ),
                true,
            );
        }
        let mut chosen = None;
        let mut keep = true;
        let w = pace_client::files_words(String::new());
        widgets::dialog_buttons_in_order(ui, |ui| {
            if Button::quiet("Cancel").show(ui).clicked() {
                keep = false;
            }
            if Button::secondary(&w.skip).show(ui).clicked() {
                chosen = Some(Choice::Skip);
            }
            if Button::secondary(&w.keep_both).show(ui).clicked() {
                chosen = Some(Choice::KeepBoth);
            }
            if Button::primary(&w.replace)
                .disabled_because(
                    clash.mismatch,
                    "A folder and a file can't replace each other",
                )
                .show(ui)
                .clicked()
            {
                chosen = Some(Choice::Replace);
            }
        });
        if let Some(c) = chosen {
            job.answer(c, *all);
            return false;
        }
        if !keep {
            job.cancel();
        }
        keep
    }
}
