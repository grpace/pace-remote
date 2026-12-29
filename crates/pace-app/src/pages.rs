//! This Computer (the flow every desktop draws: one Share switch, and
//! only what needs fixing), and Settings.

use crate::{
    app::{App, RefreshKind},
    fleet::plain,
    ops::{self, Action},
    theme::{self, TextSizeChoice, ThemeChoice, Type, space},
    widgets::{self, Button},
};
use eframe::egui::Ui;

impl App {
    /// This Computer: the Share flow, as a page of cards.
    pub fn this_computer(&mut self, ui: &mut Ui) {
        if self.this_computer.is_none()
            && let Some(device) = self.device.clone()
        {
            self.this_computer = Some(crate::flow::Walk::start(
                &device,
                pace_client::FlowKind::ThisComputer,
                &self.env.ctx,
            ));
        }
        if let Some(walk) = &mut self.this_computer {
            walk.page(ui, true);
            if walk.take_acted() {
                self.problem = None;
            }
        }
    }

    /// The component gallery: what only this app draws (the lock chip in
    /// its states, the Fleet ID's large print), then the gallery flow,
    /// which every app draws from the same blocks.
    pub fn gallery_page(&mut self, ui: &mut Ui) {
        if let Some(None) = self.gallery
            && let Some(device) = self.device.clone()
        {
            self.gallery = Some(Some(crate::flow::Walk::start(
                &device,
                pace_client::FlowKind::Gallery,
                &self.env.ctx,
            )));
        }
        let p = theme::palette(ui.ctx());
        // The notices first, still, in their states: a page's beside one
        // over a picture, the same samples every app draws.
        widgets::section_title(ui, "Notices");
        let samples = pace_client::gallery_notices();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = space::S6;
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = space::S2;
                for n in samples.iter().filter(|n| !n.over_picture) {
                    let tone = match n.tone {
                        pace_client::flow::Tone::Live => widgets::Tone::Live,
                        pace_client::flow::Tone::Good => widgets::Tone::Done,
                        pace_client::flow::Tone::Warning => widgets::Tone::Attention,
                        pace_client::flow::Tone::Danger => widgets::Tone::Failed,
                        pace_client::flow::Tone::Working => widgets::Tone::Working,
                    };
                    ui.scope(|ui| {
                        ui.set_max_width(pace_brand::notice::WIDTH);
                        let action = (!n.action.is_empty()).then_some(n.action.as_str());
                        let _ = widgets::notice(ui, tone, &n.title, &n.detail, action);
                    });
                }
            });
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for n in samples.iter().filter(|n| n.over_picture) {
                    let (area, _) = ui.allocate_exact_size(
                        eframe::egui::vec2(480.0, 116.0),
                        eframe::egui::Sense::hover(),
                    );
                    ui.painter()
                        .rect_filled(area, 0.0, theme::color(pace_brand::PICTURE_GROUND));
                    let lines: Vec<String> = [n.title.clone(), n.detail.clone()]
                        .into_iter()
                        .filter(|l| !l.is_empty())
                        .collect();
                    let action = (!n.action.is_empty()).then_some(n.action.as_str());
                    let _ = crate::screen::notice(ui, area, &lines, action, false);
                }
            });
        });
        widgets::gap(ui, space::S6);
        // The page's own title first: the components the flow does not
        // draw follow the ones it does.
        if let Some(Some(walk)) = &mut self.gallery {
            walk.page(ui, false);
        }
        widgets::gap(ui, space::S6);
        widgets::section_title(ui, "Lock Chip");
        // Each state with what it is under it: the two Locked chips differ
        // only in what pressing them offers.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S6;
            for (unlocked, minutes, now, what) in [
                (true, Some(14), false, "Unlocked"),
                (false, None, true, "Locked, Unlocks Here"),
                (false, None, false, "Locked, Asks at the Next Change"),
            ] {
                if let Some(chip) =
                    pace_client::kit::admin_lock_chip(true, true, unlocked, minutes, now)
                {
                    ui.vertical(|ui| {
                        widgets::lock_chip(ui, &chip);
                        widgets::text(ui, what, Type::Small, p.muted);
                    });
                }
            }
        });
        widgets::gap(ui, space::S4);
        widgets::section_title(ui, "Fleet ID");
        let id = "85854a2cc0de1f2e9b7d3a61e04f5c28";
        if ui
            .add(
                eframe::egui::Label::new(
                    eframe::egui::RichText::new(pace_client::kit::grouped_fleet_id(id.into()))
                        .font(theme::font(ui.ctx(), Type::Code))
                        .color(p.text),
                )
                .sense(eframe::egui::Sense::click()),
            )
            .on_hover_cursor(eframe::egui::CursorIcon::PointingHand)
            .clicked()
        {
            widgets::show_large(
                ui.ctx(),
                widgets::Large::from(&pace_client::kit::fleet_id_large(id.into())),
            );
        }
        // The kit's Menu, every kind of row in it.
        widgets::gap(ui, space::S4);
        widgets::section_title(ui, "Menu");
        let opener = widgets::Button::secondary("Open the Menu").show(ui);
        widgets::menu(&opener).show(|ui| {
            let _ = widgets::menu_row(
                ui,
                widgets::MenuRow::new("Open studio").icon(widgets::Icon::Desktop),
            );
            let _ = widgets::menu_row(
                ui,
                widgets::MenuRow::new("Terminal on studio")
                    .icon(widgets::Icon::Terminal)
                    .keys(&["Ctrl", "Shift", "T"]),
            );
            let _ = widgets::menu_row(
                ui,
                widgets::MenuRow::new("Browse Files")
                    .icon(widgets::Icon::Folder)
                    .disabled_because(true, "SSH is off on studio"),
            );
            widgets::menu_divider(ui);
            widgets::menu_group_heading(ui, "Picture");
            let _ = widgets::menu_row(ui, widgets::MenuRow::new("Balanced").check(true));
            let _ = widgets::menu_row(ui, widgets::MenuRow::new("Save Data").check(false));
            let _ = widgets::menu_row(ui, widgets::MenuRow::new("Picture").choice("Balanced"));
            widgets::menu_divider(ui);
            let _ = widgets::menu_row(ui, widgets::MenuRow::new("Remove studio…").danger());
        });
        // The one header every dialog and sheet has: the act, and whose.
        widgets::gap(ui, space::S4);
        widgets::section_title(ui, "Dialog Header");
        eframe::egui::Frame::new()
            .fill(p.surface)
            .stroke(eframe::egui::Stroke::new(theme::size::BORDER, p.border))
            .corner_radius(eframe::egui::CornerRadius::same(theme::radius::CARD as u8))
            .inner_margin(eframe::egui::Margin::same(space::S6 as i8))
            .show(ui, |ui| {
                widgets::dialog_head(ui, "Invite a Guest", Some("studio"))
            });
        // The Command Palette is one, over every page: opened from here.
        widgets::gap(ui, space::S4);
        widgets::section_title(ui, "Command Palette");
        if widgets::Button::secondary("Open the Command Palette")
            .show(ui)
            .clicked()
        {
            self.open_palette();
        }
    }

    /// The terminal's text size, scrollback length and bell.
    fn terminal_settings(&mut self, ui: &mut Ui, width: f32) {
        // The words the app's own Text Size uses, one step more.
        const SIZES: [(u32, &str); 5] = [
            (85, "Small"),
            (100, "Default"),
            (115, "Large"),
            (130, "Larger"),
            (150, "Largest"),
        ];
        const LINES: [(usize, &str); 4] = [
            (1_000, "1,000 Lines"),
            (10_000, "10,000 Lines"),
            (50_000, "50,000 Lines"),
            (100_000, "100,000 Lines"),
        ];
        widgets::settings_group(ui, "Terminal", |ui| {
            widgets::settings_row(ui, "Text Size", "The size of a terminal's text.", |ui| {
                let mut size = self.settings.terminal_text;
                widgets::Select::new("Terminal Text Size")
                    .width(width)
                    .show(ui, &SIZES, &mut size);
                if size != self.settings.terminal_text {
                    self.settings.terminal_text = size;
                    crate::workspace::set_terminal_text(size);
                    self.save_settings();
                }
            });
            widgets::settings_row(
                ui,
                "Scrollback",
                "Lines a terminal keeps to scroll back through.",
                |ui| {
                    let mut lines = self.settings.scrollback;
                    widgets::Select::new("Scrollback")
                        .width(width)
                        .show(ui, &LINES, &mut lines);
                    if lines != self.settings.scrollback {
                        self.settings.scrollback = lines;
                        pace_ssh::terminal::set_scrollback(lines);
                        self.work.apply_terminal_settings();
                        self.save_settings();
                    }
                },
            );
            let label = "Flash on the Bell";
            widgets::settings_row(ui, label, "A program's bell flashes its terminal.", |ui| {
                let mut on = self.settings.terminal_bell;
                if widgets::switch(ui, &mut on, true, false, label).changed() {
                    self.settings.terminal_bell = on;
                    crate::shell::set_bell(on);
                    self.save_settings();
                }
            });
        });
    }

    /// A touchscreen's settings, as the phones and tablets have them: only
    /// on a device with one. Shared with the viewer's window.
    fn touch_settings(&mut self, ui: &mut Ui, width: f32) {
        use crate::input::{change_touch_prefs, touch_prefs};
        use pace_viewer::touch_prefs::PointerSpeed;
        let now = touch_prefs();
        if !now.has_touchscreen() {
            return;
        }
        widgets::settings_group(ui, "Touch and Trackpad", |ui| {
            let label = "Use as a Trackpad";
            widgets::settings_row(
                ui,
                label,
                "One finger moves the pointer; a tap clicks.",
                |ui| {
                    let mut on = now.trackpad;
                    if widgets::switch(ui, &mut on, true, false, label).changed() {
                        change_touch_prefs(|p| p.trackpad = on);
                    }
                },
            );
            widgets::settings_row(
                ui,
                "Pointer Speed",
                "How far the pointer moves for a finger's movement.",
                |ui| {
                    let choices: Vec<(PointerSpeed, &str)> =
                        PointerSpeed::ALL.iter().map(|s| (*s, s.name())).collect();
                    let mut speed = now.pointer_speed;
                    widgets::Select::new("Pointer Speed")
                        .width(width)
                        .show(ui, &choices, &mut speed);
                    if speed != now.pointer_speed {
                        change_touch_prefs(|p| p.pointer_speed = speed);
                    }
                },
            );
            type Field = fn(&mut pace_viewer::touch_prefs::TouchPrefs) -> &mut bool;
            let switches: [(&str, &str, Field); 3] = [
                (
                    "Natural Scrolling",
                    "The content follows your fingers, as it does on a phone. Off, it moves the \
                     other way, as a mouse wheel does.",
                    |p| &mut p.natural_scrolling,
                ),
                (
                    "Tap-and-Drag",
                    "In trackpad mode, tap, then touch again and move to drag.",
                    |p| &mut p.tap_and_drag,
                ),
                (
                    "Three-Finger Drag",
                    "In trackpad mode, three fingers moving drag what is under the pointer.",
                    |p| &mut p.three_finger_drag,
                ),
            ];
            for (label, says, field) in switches {
                widgets::settings_row(ui, label, says, |ui| {
                    let mut was = now;
                    let mut on = *field(&mut was);
                    if widgets::switch(ui, &mut on, true, false, label).changed() {
                        change_touch_prefs(|p| *field(p) = on);
                    }
                });
            }
        });
    }

    pub fn settings_page(&mut self, ui: &mut Ui) {
        let p = theme::palette(ui.ctx());
        let ctx = ui.ctx().clone();
        widgets::page_title(ui, "Settings", None);
        widgets::gap(ui, space::S6);

        let look = self.settings.appearance;
        // One width for every select on the page, so they line up: the
        // longest choice of them all.
        let mut labels = vec![
            "System",
            "Light",
            "Dark",
            "Keep Running in System Tray",
            "Keep Running in Menu Bar",
            "Keep Running in the Background",
            "Quit Pace Remote",
            "Off",
            "Tell Me",
            "Install",
        ];
        {
            use crate::app::UnlockDuration;
            labels.extend([
                UnlockDuration::AskEveryTime.label(),
                UnlockDuration::Minutes15.label(),
                UnlockDuration::Hour1.label(),
                UnlockDuration::UntilQuit.label(),
            ]);
        }
        labels.extend(
            pace_viewer::touch_prefs::PointerSpeed::ALL
                .iter()
                .map(|s| s.name()),
        );
        labels.extend(TextSizeChoice::ALL.iter().map(|c| c.name()));
        labels.extend(
            pace_viewer::decode::CodecWanted::ALL
                .iter()
                .map(|c| c.name()),
        );
        labels.push("100,000 Lines");
        let width = widgets::select_width(ui, &labels);
        widgets::settings_group(ui, "Appearance", |ui| {
            let mut a = look;
            // The line says what the choice does, whichever it is.
            let theme_line = match a.theme {
                ThemeChoice::System => "Follows your computer's light or dark setting.",
                ThemeChoice::Light => "Always light, whatever your computer's setting.",
                ThemeChoice::Dark => "Always dark, whatever your computer's setting.",
            };
            widgets::settings_row(ui, "Theme", theme_line, |ui| {
                widgets::Select::new("Theme").width(width).show(
                    ui,
                    &[
                        (ThemeChoice::System, "System"),
                        (ThemeChoice::Light, "Light"),
                        (ThemeChoice::Dark, "Dark"),
                    ],
                    &mut a.theme,
                );
            });
            widgets::settings_row(
                ui,
                "Text Size",
                "The size of every word in the app.",
                |ui| {
                    let choices: Vec<(TextSizeChoice, &str)> =
                        TextSizeChoice::ALL.iter().map(|c| (*c, c.name())).collect();
                    widgets::Select::new("Text Size").width(width).show(
                        ui,
                        &choices,
                        &mut a.text_size,
                    );
                },
            );
            if a != look {
                self.set_appearance(&ctx, |current| *current = a);
            }
            self.pictures_switch(ui);
        });

        let tray = if cfg!(target_os = "macos") {
            "Show in the Menu Bar"
        } else {
            "Show in the Tray"
        };
        // Where the icon was wanted but this desktop has no tray, closing
        // quits (an app with no icon and no window would be lost), and
        // both rows say so.
        let no_tray = self.settings.tray_icon && !self.tray_shown();
        let close_labels = if !self.settings.tray_icon || no_tray {
            ["Keep Running in the Background", "Quit Pace Remote"]
        } else if cfg!(target_os = "macos") {
            ["Keep Running in Menu Bar", "Quit Pace Remote"]
        } else {
            ["Keep Running in System Tray", "Quit Pace Remote"]
        };
        widgets::settings_group(ui, "While It Runs", |ui| {
            use crate::app::{CloseAction, UnlockDuration};
            let line = if !self.settings.tray_icon {
                if self.settings.close_action == CloseAction::Quit {
                    "Off: closing the window quits Pace Remote."
                } else {
                    "Off: no icon, so a closed window leaves it running unseen."
                }
            } else if self.tray_shown() {
                if cfg!(target_os = "macos") {
                    "An icon in the menu bar, with your computers."
                } else {
                    "An icon in the system tray, with your computers."
                }
            } else {
                "This desktop has no tray to show an icon in."
            };
            widgets::settings_row(ui, tray, line, |ui| {
                // With no tray to show it in, the switch says what is so:
                // off, and not to be turned on here.
                let mut on = self.settings.tray_icon && !no_tray;
                if widgets::switch(ui, &mut on, !no_tray, false, tray).changed() {
                    self.settings.tray_icon = on;
                    self.save_settings();
                    self.show_tray();
                }
            });
            let unlock_labels = [
                UnlockDuration::AskEveryTime.label(),
                UnlockDuration::Minutes15.label(),
                UnlockDuration::Hour1.label(),
                UnlockDuration::UntilQuit.label(),
            ];
            let runs_w = width;
            {
                let mut action = self.settings.close_action;
                let line = if no_tray {
                    "With no tray here, closing the window quits Pace Remote."
                } else if !self.settings.tray_icon {
                    "Keep running with no icon (open it again to see it), or quit."
                } else {
                    "Keep running in the background, or quit."
                };
                widgets::settings_row(ui, "When Closing the Window", line, |ui| {
                    let choices = [
                        (CloseAction::Tray, close_labels[0]),
                        (CloseAction::Quit, close_labels[1]),
                    ];
                    if no_tray {
                        // What happens, shown and not to be changed here.
                        let mut quits = CloseAction::Quit;
                        ui.add_enabled_ui(false, |ui| {
                            widgets::Select::new("When Closing the Window")
                                .width(runs_w)
                                .show(ui, &choices, &mut quits);
                        });
                    } else {
                        widgets::Select::new("When Closing the Window")
                            .width(runs_w)
                            .show(ui, &choices, &mut action);
                    }
                });
                if action != self.settings.close_action {
                    self.settings.close_action = action;
                    self.save_settings();
                }
            }
            {
                let mut duration = self.settings.unlock_duration;
                // The words every platform's Settings has.
                let words = pace_client::kit::admin_unlock_words(None, false);
                widgets::settings_row(ui, &words.setting, &words.setting_help, |ui| {
                    widgets::Select::new(&words.setting).width(runs_w).show(
                        ui,
                        &[
                            (UnlockDuration::AskEveryTime, unlock_labels[0]),
                            (UnlockDuration::Minutes15, unlock_labels[1]),
                            (UnlockDuration::Hour1, unlock_labels[2]),
                            (UnlockDuration::UntilQuit, unlock_labels[3]),
                        ],
                        &mut duration,
                    );
                });
                if duration != self.settings.unlock_duration {
                    self.settings.unlock_duration = duration;
                    pace_network::keystore::set_unlock_window(duration.to_window());
                    self.save_settings();
                }
            }
            let clipboard = pace_client::switch_words(pace_client::SessionSwitch::ClipboardDefault);
            widgets::settings_row(ui, &clipboard.label, &clipboard.hint, |ui| {
                let mut on = self.settings.share_clipboard;
                if widgets::switch(ui, &mut on, true, false, &clipboard.label).changed() {
                    self.settings.share_clipboard = on;
                    self.save_settings();
                }
            });
            // A Mac's Option types its own characters; elsewhere Alt is
            // always Meta in the terminal.
            if cfg!(target_os = "macos") {
                let label = "Option as Meta in the Terminal";
                widgets::settings_row(
                    ui,
                    label,
                    "Option sends Meta, as a shell's word keys want.",
                    |ui| {
                        let mut on = self.settings.option_as_meta;
                        if widgets::switch(ui, &mut on, true, false, label).changed() {
                            self.settings.option_as_meta = on;
                            self.save_settings();
                        }
                    },
                );
            }
        });

        self.touch_settings(ui, width);
        self.terminal_settings(ui, width);

        if let Some(fleet_id) = self
            .snap
            .as_ref()
            .and_then(|s| s.fleet_id.as_deref())
            .map(str::to_owned)
        {
            let grouped = pace_client::kit::grouped_fleet_id(fleet_id.clone());
            widgets::settings_group(ui, "Fleet", |ui| {
                widgets::settings_row(
                    ui,
                    "Fleet ID",
                    "Identifies this fleet on every device in it.",
                    |ui| {
                        // `settings_row` uses right-to-left layout: Copy at the
                        // far right, Fleet ID to its left.
                        ui.spacing_mut().item_spacing.x = space::S2;
                        widgets::copy_button(
                            ui,
                            eframe::egui::Id::unique("settings-fleet-id"),
                            &fleet_id,
                        );
                        // The ID, and View Larger: large print, to
                        // compare with another device's.
                        let larger = widgets::IconButton::new(
                            widgets::Icon::FullScreen,
                            widgets::VIEW_LARGER,
                        )
                        .show(ui)
                        .clicked();
                        let id = ui
                            .add(
                                eframe::egui::Label::new(
                                    eframe::egui::RichText::new(&grouped)
                                        .font(theme::font(ui.ctx(), Type::Code))
                                        .color(p.text),
                                )
                                .sense(eframe::egui::Sense::click()),
                            )
                            .on_hover_cursor(eframe::egui::CursorIcon::PointingHand);
                        widgets::tooltip(ui, &id, widgets::VIEW_LARGER, &[]);
                        if larger || id.clicked() {
                            widgets::show_large(
                                ui.ctx(),
                                widgets::Large::from(&pace_client::kit::fleet_id_large(
                                    fleet_id.clone(),
                                )),
                            );
                        }
                    },
                );
            });
        }

        let mut tailscale = false;
        let (ts_lamp, ts_word, ts_connected) = match &self.tailnet {
            None => (widgets::Lamp::Idle, "Checking", false),
            Some(Ok(_)) => (widgets::Lamp::Live, "Connected", true),
            Some(Err(why)) if why.contains("not installed") => {
                (widgets::Lamp::Idle, "Local Network", false)
            }
            Some(Err(_)) => (widgets::Lamp::Attention, "Not Connected", false),
        };
        widgets::settings_group(ui, "Reaching Your Computers", |ui| {
            widgets::settings_row(
                ui,
                "Tailscale",
                "Reaches your computers from anywhere.",
                |ui| {
                    // `settings_row` uses right-to-left layout: action button
                    // at the far right, live status to its left.
                    ui.spacing_mut().item_spacing.x = space::S3;
                    tailscale = Button::secondary(if ts_connected {
                        "Manage…"
                    } else {
                        "Set Up…"
                    })
                    .min_width(settings_button_width(ui))
                    .show(ui)
                    .clicked();
                    widgets::status(ui, ts_lamp, ts_word);
                },
            );
        });
        if tailscale {
            self.start_flow(pace_client::FlowKind::Tailscale);
        }

        if let Some(summary) = self.device.as_ref().map(|d| d.permissions_summary()) {
            let mut check = false;
            widgets::settings_group(ui, &summary.group, |ui| {
                widgets::settings_row(ui, &summary.title, &summary.text, |ui| {
                    ui.spacing_mut().item_spacing.x = space::S3;
                    check = Button::secondary(&summary.button)
                        .min_width(settings_button_width(ui))
                        .show(ui)
                        .clicked();
                    crate::flow::flow_status(ui, summary.lamp, &summary.word);
                });
            });
            if check {
                self.start_flow(pace_client::FlowKind::SystemPermissions { first_run: false });
            }
        }

        widgets::settings_group(ui, "Video", |ui| {
            use pace_viewer::decode::CodecWanted;
            widgets::settings_row(
                ui,
                "Video Codec",
                "Automatic picks the best both devices can do in hardware.",
                |ui| {
                    let choices: Vec<(CodecWanted, &str)> =
                        CodecWanted::ALL.iter().map(|c| (*c, c.name())).collect();
                    let mut codec = self.settings.video_codec;
                    widgets::Select::new("Video Codec")
                        .width(width)
                        .show(ui, &choices, &mut codec);
                    if codec != self.settings.video_codec {
                        self.settings.video_codec = codec;
                        self.save_settings();
                    }
                },
            );
        });

        let mut quit = false;
        let mut acknowledgements = false;
        widgets::settings_group(ui, "About", |ui| {
            widgets::wordmark(ui, space::S6);
            widgets::settings_row(
                ui,
                "Pace Remote",
                "Every computer you own, from any device.",
                |ui| {
                    widgets::text(ui, pace_update::version_line(), Type::Code, p.text);
                },
            );
            self.update_row(ui, width);
            widgets::settings_row(
                ui,
                "Licenses",
                "Apache License 2.0; its fonts under open font licenses.",
                |_| {},
            );
            widgets::settings_row(
                ui,
                "Acknowledgements",
                "The open source software it's built on.",
                |ui| {
                    if Button::secondary("View")
                        .min_width(settings_button_width(ui))
                        .show(ui)
                        .clicked()
                    {
                        acknowledgements = true;
                    }
                },
            );
            widgets::settings_row(
                ui,
                "Quit Pace Remote",
                "Closes it all; open computers disconnect.",
                |ui| {
                    quit = Button::secondary("Quit")
                        .min_width(settings_button_width(ui))
                        .show(ui)
                        .clicked();
                },
            );
        });
        if acknowledgements {
            self.dialog = Some(crate::app::Dialog::Acknowledgements);
        }
        if quit {
            self.quit();
        }
    }

    /// Keep Last Pictures: the cards' pictures, on until turned off, which
    /// deletes them all. Kept beside the pictures, for every program of
    /// this device's, not in the app's settings.
    fn pictures_switch(&mut self, ui: &mut Ui) {
        let Some(device) = self.device.clone() else {
            return;
        };
        let words = pace_client::switch_words(pace_client::SessionSwitch::LastPictures);
        let kept = *self
            .pictures
            .on
            .get_or_insert_with(|| device.keeps_last_pictures());
        widgets::settings_row(ui, &words.label, &words.hint, |ui| {
            let mut on = kept;
            if widgets::switch(ui, &mut on, true, false, &words.label).changed() {
                if let Err(e) = device.set_keeps_last_pictures(on) {
                    self.fail(ops::Problem::new(
                        words.label.clone(),
                        ops::sentence(&e.to_string()),
                    ));
                }
                self.pictures.on = Some(device.keeps_last_pictures());
            }
        });
    }

    /// Updates, in About: this computer updates itself; here is whether a
    /// newer build waits, and Update Now.
    fn update_row(&mut self, ui: &mut Ui, width: f32) {
        let busy = self.busy.contains(&Action::UpdateThis);
        let (line, can_update) = match &self.update_check {
            None => ("Checking for updates…".to_owned(), false),
            Some(Err(why)) => (
                format!("Couldn't check for updates. {}", ops::sentence(&plain(why))),
                false,
            ),
            Some(Ok(c)) if c.managed.is_some() => (
                format!("{}.", plain(c.managed.as_deref().unwrap_or_default())),
                false,
            ),
            Some(Ok(c)) if c.channel == "stable" && !c.stable_exists => (
                "No stable releases yet. This copy follows the nightly builds.".to_owned(),
                false,
            ),
            Some(Ok(c)) if c.error.is_some() => {
                let raw = c.error.as_deref().unwrap_or_default();
                let clean = if raw.contains("404") || raw.contains("no release") {
                    "No release has been published on this channel yet.".to_owned()
                } else {
                    format!("Couldn't check for updates. {}", ops::sentence(&plain(raw)))
                };
                (clean, false)
            }
            Some(Ok(c)) => match &c.available {
                Some(v) => {
                    let mut line = format!("{v} is ready to install.");
                    if c.loses_permissions {
                        line.push_str(
                            " macOS asks again for Screen Recording and Accessibility after it, \
                             because this copy isn't signed with a Developer ID.",
                        );
                    }
                    match &c.system_service {
                        Some(s) if s.separate && s.packaged => line.push_str(
                            " The system service stays on its package until the package is \
                             updated.",
                        ),
                        Some(s) if s.separate => line.push_str(
                            " You're asked for an administrator, to update the system service too.",
                        ),
                        _ => {}
                    }
                    (line, true)
                }
                None => match &c.system_service {
                    Some(s) if s.behind && s.packaged => (
                        format!(
                            "The newest {} build. The system service still runs {}: install \
                             the newer package to update it.",
                            c.channel,
                            s.version.as_deref().unwrap_or("an older version")
                        ),
                        false,
                    ),
                    Some(s) if s.behind => (
                        format!(
                            "The newest {} build. The system service still runs {}: Update \
                             Now asks for an administrator to bring it along.",
                            c.channel,
                            s.version.as_deref().unwrap_or("an older version")
                        ),
                        true,
                    ),
                    _ => (format!("The newest {} build.", c.channel), false),
                },
            },
        };
        widgets::settings_row(ui, "Updates", &line, |ui| {
            if can_update {
                if Button::primary("Update Now")
                    .icon(widgets::Icon::Update)
                    .busy(busy, "Updating…")
                    .min_width(settings_button_width(ui))
                    .show(ui)
                    .clicked()
                {
                    self.start(Action::UpdateThis, ops::update_this);
                }
            } else if Button::secondary("Check Now")
                .enabled(self.update_check.is_some())
                .min_width(settings_button_width(ui))
                .show(ui)
                .clicked()
            {
                self.update_check = None;
                self.refresh_soon(&[RefreshKind::UpdateCheck]);
            }
        });
        // Only where updating is this copy's to do.
        if let Some(Ok(check)) = &self.update_check
            && check.managed.is_none()
        {
            let (current, says) = (check.auto.mode.clone(), check.auto_says.clone());
            let says = ops::sentence(&says);
            let was = match current.as_str() {
                "install" => "on",
                "notify" => "notify",
                _ => "off",
            };
            let mut choice = was;
            widgets::settings_row(ui, "Update on Its Own", &says, |ui| {
                widgets::Select::new("Update on Its Own").width(width).show(
                    ui,
                    &[("off", "Off"), ("notify", "Tell Me"), ("on", "Install")],
                    &mut choice,
                );
            });
            if choice != was && !self.busy.contains(&Action::UpdateAuto) {
                self.start(Action::UpdateAuto, move |env| {
                    ops::set_update_auto(env, choice)
                });
            }
        }
    }
}

/// One width for every button in Settings' control column (brand/README.md,
/// "Button Groups and Choice Rows"): the widest of their labels, at least
/// `size.button-min`, so Manage, Check Now, View and Quit line up.
pub(crate) fn settings_button_width(ui: &Ui) -> f32 {
    ["Manage…", "Set Up…", "Check Now", "View", "Quit"]
        .iter()
        .map(|l| Button::secondary(l).width(ui))
        .chain([Button::primary("Update Now")
            .icon(widgets::Icon::Update)
            .width(ui)])
        .fold(theme::size::BUTTON_MIN, f32::max)
}
