//! Kept shells from the workspace: the list of each computer's, and
//! renaming and ending one.

use super::*;
use pace_network::lock::Locked;

/// A folder on one line: as much of its end as fits, its start given way
/// to "…/", so the folder's own name is always seen.
fn path_line(ui: &Ui, path: &str, width: f32) -> String {
    let fits = |t: &str| {
        widgets::galley(ui, t, Type::Small, Color32::PLACEHOLDER)
            .size()
            .x
            <= width
    };
    if fits(path) {
        return path.to_owned();
    }
    let parts: Vec<&str> = path.split('/').collect();
    for skip in 1..parts.len() {
        let tail = format!("…/{}", parts[skip..].join("/"));
        if fits(&tail) {
            return tail;
        }
    }
    format!("…/{}", parts.last().copied().unwrap_or(path))
}

impl App {
    /// Opens the Running Terminals sheet, asking each computer with SSH for its
    /// list.
    pub fn open_kept_shells(&mut self) {
        if self.not_from_here() {
            return;
        }
        let rows: Vec<_> = self
            .rows()
            .into_iter()
            .filter(|r| r.computer && !r.me && r.ssh != Some(None))
            .collect();
        {
            let mut lists = self.work.kept.locked();
            lists.clear();
            self.work.confirm_end = None;
            for r in &rows {
                lists.insert(r.member.name.clone(), KeptList::Asking);
            }
        }
        for r in rows {
            self.ask_kept(r.member.name.clone(), r.ssh.flatten());
        }
        self.dialog = Some(Dialog::KeptShells);
    }

    pub(crate) fn ask_kept(&self, member: String, port: Option<u16>) {
        let (env, lists) = (self.env.clone(), self.work.kept.clone());
        let port = port.unwrap_or(pace_ssh::DEFAULT_PORT);
        self.spawn(async move {
            let got = match shell::kept_request(&env, &member, port, "list").await {
                Ok(a) if a.status == 0 => match serde_json::from_slice(&a.output) {
                    Ok(reply) => KeptList::Got(reply),
                    Err(e) => {
                        KeptList::Failed(format!("{member} sent a list this app can't read: {e}"))
                    }
                },
                Ok(a) => KeptList::Failed(a.message),
                Err(e) => KeptList::Failed(e),
            };
            lists.locked().insert(member, got);
            env.ctx.request_repaint();
        });
    }

    /// The Running Terminals sheet: each computer's kept shells, to attach to or
    /// end. False when it closes.
    pub fn kept_shells_dialog(&mut self, ui: &mut Ui) -> bool {
        let p = theme::palette(ui.ctx());
        let w = pace_client::running_words(None);
        // End asks first: it stops what runs there, at one click.
        if let Some((slug, name, title, detail)) = self.work.confirm_end.clone() {
            widgets::dialog_title(ui, &title);
            widgets::sentence(ui, detail);
            let mut end = false;
            // Cancel goes back to the list, with nothing ended.
            widgets::dialog_buttons_in_order(ui, |ui| {
                if Button::secondary("Cancel").show(ui).clicked() {
                    self.work.confirm_end = None;
                }
                end = Button::danger(&w.end_terminal).show(ui).clicked();
            });
            if end {
                self.work.confirm_end = None;
                self.end_kept(slug, name);
            }
            return true;
        }
        widgets::dialog_title(ui, &w.title);
        widgets::sentence(ui, &w.intro);
        let lists = self.work.kept.locked().clone();
        let mut attach = None;
        let mut end = None;
        for (member, list) in &lists {
            ui.add_space(space::S2);
            widgets::text(ui, self.shown_of(member), Type::Heading, p.text);
            match list {
                KeptList::Asking => {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                        widgets::paint_spinner(ui.painter(), ui.ctx(), r, p.muted);
                        widgets::text(ui, &w.asking, Type::Small, p.muted);
                    });
                }
                KeptList::Failed(why) => {
                    widgets::text(ui, why, Type::Small, p.danger_text);
                }
                KeptList::Got(reply) if reply.shells.is_empty() => {
                    widgets::text(ui, &w.none, Type::Small, p.muted);
                }
                KeptList::Got(reply) => {
                    let list = pace_client::kept_list(reply.clone(), &self.shown_of(member), |n| {
                        self.shown_of(n)
                    });
                    for k in &list.shells {
                        let here = self.work.tabs.iter().any(|t| {
                            t.member() == member && t.kept_name().as_deref() == Some(&k.name)
                        });
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = space::S3;
                            let lh = theme::line(ui.ctx(), Type::Label);
                            let (r, _) =
                                ui.allocate_exact_size(vec2(size::LAMP, lh), Sense::hover());
                            let lamp = if k.attached > 0 {
                                widgets::Lamp::Live
                            } else {
                                widgets::Lamp::Idle
                            };
                            widgets::paint_lamp(
                                ui.painter(),
                                r.center(),
                                widgets::lamp_color(&p, lamp),
                            );
                            let buttons = 200.0;
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - buttons).max(160.0));
                                ui.spacing_mut().item_spacing.y = space::S0_5;
                                // Its name first: what it was given, or
                                // when it was opened.
                                widgets::text(ui, &k.title, Type::Label, p.text);
                                widgets::text(ui, &k.doing, Type::Small, p.text);
                                if let Some(folder) = &k.folder {
                                    let line = path_line(ui, folder, ui.available_width());
                                    let r = widgets::text(ui, &line, Type::Small, p.muted);
                                    if line != *folder {
                                        widgets::tooltip(ui, &r, folder, &[]);
                                    }
                                }
                                widgets::text(ui, &k.detail, Type::Small, p.muted);
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = space::S2;
                                    // Red words, no fill: the fill is the
                                    // confirmation's.
                                    if Button::secondary(&w.end).danger_text().show(ui).clicked() {
                                        end = Some((
                                            member.clone(),
                                            k.name.clone(),
                                            k.end_title.clone(),
                                            k.end_detail.clone(),
                                        ));
                                    }
                                    let label = if here { &w.show } else { &w.open };
                                    if Button::secondary(label).show(ui).clicked() {
                                        attach = Some((member.clone(), k.name.clone()));
                                    }
                                },
                            );
                        });
                    }
                }
            }
        }
        if lists.is_empty() {
            widgets::text(ui, &w.no_computers, Type::Small, p.muted);
        }
        let mut keep = true;
        widgets::dialog_buttons(ui, |ui| {
            if Button::secondary(&w.done).show(ui).clicked() {
                keep = false;
            }
        });
        let port_of = |app: &App, member: &str| {
            app.rows()
                .into_iter()
                .find(|r| r.member.name == member)
                .and_then(|r| r.ssh.flatten())
                .unwrap_or(pace_ssh::DEFAULT_PORT)
        };
        if let Some((member, name)) = attach {
            let port = port_of(self, &member);
            self.open_tab(&member, port, Some(name));
            keep = false;
        }
        if let Some(asked) = end {
            self.work.confirm_end = Some(asked);
        }
        keep
    }

    /// The Rename dialog of a terminal tab. False when it closes.
    pub fn rename_shell_dialog(&mut self, ui: &mut Ui, tab: u64, name: &mut String) -> bool {
        let Some(index) = self.work.tabs.iter().position(|t| t.id == tab) else {
            return false;
        };
        let Body::Shell(session) = &self.work.tabs[index].body else {
            return false;
        };
        let Some(old) = session.kept_name() else {
            return false;
        };
        let words = pace_client::terminal_words(String::new());
        widgets::dialog_title(ui, &words.rename_shell);
        widgets::sentence(ui, &words.rename_hint);
        let id = Id::unique(("rename-shell", tab));
        let field = widgets::Field::new(&words.name).id(id).show(ui, name);
        if self.work.focus_rename {
            self.work.focus_rename = false;
            field.request_focus();
        }
        let tidy = pace_ssh::kept::tidy_name(name);
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let mut keep = true;
        let mut save = false;
        widgets::dialog_buttons_in_order(ui, |ui| {
            if Button::secondary("Cancel").show(ui).clicked() {
                keep = false;
            }
            let ready = tidy.is_some();
            save = Button::primary(&words.rename_button)
                .enabled(ready)
                .show(ui)
                .clicked();
        });
        if (save || enter)
            && let Some(new) = tidy
        {
            keep = false;
            if new != old {
                let keeper = session.keep();
                let (env, member, port) = (self.env.clone(), session.member.clone(), session.port);
                self.spawn(async move {
                    let done = shell::rename_kept(&env, &member, port, &old, &new).await;
                    if done.is_ok() {
                        keeper.locked().name = new.clone();
                    }
                    env.send(crate::ops::Event::KeptRenamed(member, new, done));
                });
            }
        }
        keep
    }

    /// Ends a kept shell on its computer, then lists that computer's again.
    fn end_kept(&mut self, member: String, name: String) {
        let port = self
            .rows()
            .into_iter()
            .find(|r| r.member.name == member)
            .and_then(|r| r.ssh.flatten())
            .unwrap_or(pace_ssh::DEFAULT_PORT);
        // A tab holding it shows the shell ending; the list asks again.
        self.work
            .kept
            .locked()
            .insert(member.clone(), KeptList::Asking);
        let (env, lists) = (self.env.clone(), self.work.kept.clone());
        self.spawn(async move {
            let ended = shell::kept_request(&env, &member, port, &format!("end {name}")).await;
            let failed = match ended {
                Ok(a) if a.status != 0 => Some(a.message),
                Err(e) => Some(e),
                _ => None,
            };
            if let Some(why) = failed {
                lists.locked().insert(member.clone(), KeptList::Failed(why));
                env.ctx.request_repaint();
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            let got = match shell::kept_request(&env, &member, port, "list").await {
                Ok(a) => serde_json::from_slice(&a.output)
                    .map(KeptList::Got)
                    .unwrap_or(KeptList::Failed(a.message)),
                Err(e) => KeptList::Failed(e),
            };
            lists.locked().insert(member, got);
            env.ctx.request_repaint();
        });
    }
}
