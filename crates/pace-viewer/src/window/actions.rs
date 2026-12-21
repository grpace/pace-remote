//! What the Session Bar, the shortcuts, the controllers and the notices'
//! buttons ask for, done; and what the app and the microphone ask of the
//! window from outside it.

use super::*;
use std::ops::ControlFlow;

impl View<'_> {
    /// A picture preset, chosen for this computer.
    fn choose_preset(&mut self, preset: pace_client::PicturePreset) {
        self.session.set_picture_preset(preset);
        let mouse = !self.relative;
        self.notice = Notice::owned(says(Moment::PictureChosen { preset, mouse }));
        self.redraw = true;
    }

    /// What comes from outside the window: the microphone following what
    /// the computer answered, and the app's Disconnect and Focus. `Break`
    /// ends the session.
    pub(super) fn outside(&mut self) -> ControlFlow<()> {
        // The microphone follows what the computer answered.
        if let Some(lines) = self.audio.follow_microphone(&self.host_name) {
            self.notice = Notice::owned(lines);
            self.redraw = true;
        }

        // The app's Disconnect: end as closing the window does.
        if crate::focus::close_asked() {
            return ControlFlow::Break(());
        }

        // The app's Focus: raise this window.
        if crate::focus::asked() {
            self.canvas.window_mut().raise();
            to_front(self.canvas.window());
            self.redraw = true;
        }
        ControlFlow::Continue(())
    }

    /// Every action asked for since the last pass, in turn. `Break` ends
    /// the session.
    pub(super) fn act(&mut self, pass: &Pass) -> ControlFlow<()> {
        // Guests shows the app's window over this one: out of full
        // screen first, so it is seen.
        if self.fullscreen && self.actions.contains(&Action::Guests) {
            self.actions.insert(0, Action::FullScreen);
        }
        // Taken out while it is worked through, and put back to be used
        // again.
        let mut actions = std::mem::take(&mut self.actions);
        let mut flow = ControlFlow::Continue(());
        for action in actions.drain(..) {
            self.redraw = true;
            match self.one_action(action, pass.live) {
                ControlFlow::Break(()) => {
                    flow = ControlFlow::Break(());
                    break;
                }
                // Anything that took the keys of a shortcut lets go of them
                // on the host.
                ControlFlow::Continue(true) if pass.live => self.held.release_all(self.session),
                ControlFlow::Continue(_) => {}
            }
        }
        self.actions = actions;
        flow
    }

    /// Puts `text` on this device's clipboard, and has the button that
    /// asked read Copied for a moment.
    pub(super) fn copy_for_ai(&mut self, text: &str) {
        crate::clipboard::copy_here(text);
        self.copied_at = Some(Instant::now());
        self.redraw = true;
    }

    /// One action. `Continue(false)` when it changed nothing, so the keys
    /// held stay held.
    fn one_action(&mut self, action: Action, live: bool) -> ControlFlow<(), bool> {
        let host_name = &self.host_name;
        match action {
            Action::Disconnect => return ControlFlow::Break(()),
            // Only the app that started this window can take it back.
            Action::Dock if crate::report::watched() => {
                self.docked = true;
                return ControlFlow::Break(());
            }
            Action::Dock => {}
            // The app draws Invite a Guest, in its own window.
            Action::Guests => {
                crate::report::say("guests", "");
                self.notice = Notice::new(&["Guests opens in Pace Remote."]);
            }
            Action::Preset(i) => {
                if let Some(preset) = pace_client::PicturePreset::ALL.get(i as usize) {
                    self.choose_preset(*preset);
                }
            }
            Action::Size(size) => {
                self.size_choice = Some(size);
                self.session.set_picture_size(size);
                self.redraw = true;
            }
            Action::UseGames => self.choose_preset(pace_client::PicturePreset::Games),
            Action::KeepStatistics => {
                let kept = self.session.statistics_kept();
                self.session.set_statistics_kept(!kept);
                self.redraw = true;
            }
            Action::CopyForAi => {
                let text = self.session.for_ai();
                self.copy_for_ai(&text);
            }
            Action::DisconnectOthers => {
                self.notice = Notice::owned(self.session.disconnect_others());
            }
            Action::Sound => {
                self.notice = Notice::owned(self.audio.toggle_mute().describe());
            }
            Action::Bar if self.bar.is_open() => self.bar.close(),
            Action::Bar => self.bar.open(Opened::Keyboard),
            Action::NextMonitor | Action::ShowMonitor(_) => self.show_monitor(action),
            Action::Join(way) => {
                let menu = self.monitor_list.as_ref().map(|list| {
                    let os = self.session.host_os();
                    monitors::screen_menu(host_name, &os, list, self.args.second_screen)
                });
                let row = menu
                    .as_ref()
                    .and_then(|m| m.add_rows.iter().find(|r| r.way == way));
                match (row, &menu) {
                    (Some(row), _) if row.acts => self.session.add_screen(way),
                    (Some(row), _) if row.chosen => {}
                    (Some(row), Some(menu)) => {
                        let why = if row.why_not.is_empty() {
                            menu.add_hint.clone()
                        } else {
                            row.why_not.clone()
                        };
                        self.notice = Notice::owned(vec![
                            format!("{host_name} can't add a screen that way"),
                            why,
                        ]);
                    }
                    _ => {}
                }
            }
            Action::Restored(monitors::RestoredAction::ShowOwn) => {
                if let Some(m) = self.monitor_list.as_ref().and_then(|l| l.fallback()) {
                    let wanted = Shown::Monitor(m.id.clone());
                    self.notice = self.monitor_list.as_ref().and_then(|list| {
                        Notice::owned(vec![format!(
                            "Showing {}",
                            monitors::describe(list, &wanted)
                        )])
                    });
                    self.session.choose_monitor(wanted);
                }
            }
            Action::Restored(monitors::RestoredAction::MakeMain) => {
                self.session.add_screen(monitors::JoinWay::Main);
            }
            Action::Privacy => {
                let privacy = self.monitor_list.as_ref().and_then(|l| l.privacy.as_ref());
                match privacy {
                    Some(p) if p.on || p.can.is_yes() => {
                        self.session.set_privacy(!p.on);
                    }
                    p => {
                        self.notice = Notice::owned(vec![
                            format!("{host_name} can't blank its monitors"),
                            monitors::why_not(p.map(|p| &p.can)),
                        ]);
                    }
                }
            }
            Action::OneScreen | Action::OneScreenSized => {
                let one = self
                    .monitor_list
                    .as_ref()
                    .and_then(|l| l.one_screen.as_ref());
                match one {
                    Some(o) if o.on || o.can.is_yes() => {
                        let sized = o.sized || o.sized_note.is_some();
                        if action == Action::OneScreen {
                            self.session.set_one_screen(!o.on, sized);
                        } else if o.on {
                            self.session.set_one_screen(true, !sized);
                        }
                    }
                    o => {
                        self.notice = Notice::owned(vec![
                            format!("{host_name} can't keep just one screen"),
                            monitors::why_not(o.map(|o| &o.can)),
                        ]);
                    }
                }
            }
            Action::Microphone => {
                if let Some(why) = self.audio.toggle_microphone() {
                    self.notice = Notice::owned(vec![why]);
                }
            }
            Action::Trackpad => {
                self.held.release_all(self.session);
                self.notice = Notice::owned(self.touchscreen.toggle_trackpad());
            }
            Action::TouchController => {
                let on = !self.touchscreen.pad_shown();
                if let Some(lines) = self.touchscreen.set_pad(on, self.session, host_name) {
                    self.notice = Notice::owned(lines);
                }
            }
            Action::EditLayout => {
                self.bar.close();
                self.touchscreen.edit_layout();
            }
            Action::Clipboard => {
                // For this session only: the app's setting decides the
                // next, so turning it off for a moment (a password
                // about to be copied) never outlives the session
                // unseen. A reconnect keeps it.
                let on = !self.sharing.shares();
                self.sharing.set_shares(on);
                self.notice = Notice::owned(self.session.share_clipboard_here(on));
            }
            Action::CtrlAltDel => {
                // The local system keeps Ctrl+Alt+Del for itself, so it
                // is sent as a sequence, with whatever was held let go.
                if live {
                    self.held.release_all(self.session);
                    for (usage, down) in [
                        (0xE0, true),
                        (0xE2, true),
                        (0x4C, true),
                        (0x4C, false),
                        (0xE2, false),
                        (0xE0, false),
                    ] {
                        self.session.input(InputEvent::Key { usage, down });
                    }
                }
            }
            Action::FullScreen | Action::FollowFullScreen(_) => return self.full_screen(action),
            Action::AddScreenHere => {
                self.session.accept_full_screen_offer();
                self.notice = Notice::owned(says(Moment::AskingForScreen {
                    host: host_name.clone(),
                }));
            }
            Action::NextDisplay => {
                let all = self.video.displays().unwrap_or_default();
                let now = self.canvas.window().get_display().ok().map(|d| d.to_ll());
                let at = all.iter().position(|d| Some(d.to_ll()) == now).unwrap_or(0);
                if all.len() > 1 && (self.fullscreen || !self.wayland) {
                    let next = &all[(at + 1) % all.len()];
                    crate::full_screen::move_to(
                        self.canvas.window_mut(),
                        next,
                        self.fullscreen,
                        self.wayland,
                    );
                    self.full.switched(self.pictured);
                    self.display_moved = true;
                } else if all.len() > 1 {
                    self.notice = Notice::new(&[
                        "This desktop places windows itself.",
                        "Drag the window to the other monitor, or go full screen first.",
                    ]);
                }
            }
            Action::Grab => {
                if self.keyboard_grab || self.relative {
                    self.keyboard_grab = false;
                    self.relative = false;
                    self.canvas.window_mut().set_keyboard_grab(false);
                    self.mouse
                        .set_relative_mouse_mode(self.canvas.window(), false);
                    self.notice = Notice::owned(says(Moment::Released));
                } else {
                    self.keyboard_grab = true;
                    self.canvas.window_mut().set_keyboard_grab(true);
                    self.notice = Notice::owned(says(Moment::KeysCaptured {
                        host: self.host_name.clone(),
                        on: true,
                    }));
                }
            }
            Action::RelativeMouse => {
                self.relative = !self.relative;
                self.motion_rest = (0.0, 0.0);
                self.mouse
                    .set_relative_mouse_mode(self.canvas.window(), self.relative);
                if self.relative {
                    self.bar.close();
                }
                self.notice = Notice::owned(says(Moment::MouseLocked { on: self.relative }));
            }
        }
        ControlFlow::Continue(true)
    }

    /// Next Monitor, or a monitor chosen from the menu.
    fn show_monitor(&mut self, action: Action) {
        let host_name = &self.host_name;
        // A row of the menu is always a way back to the
        // computer's own screen, even when it has only one;
        // Next Monitor needs more than one to step through.
        let wanted = self.monitor_list.as_ref().and_then(|list| match action {
            Action::ShowMonitor(i) if !list.chosen_on_host || list.shown == Shown::Fitted => {
                list.choices().get(i as usize).cloned()
            }
            Action::ShowMonitor(_) => None,
            _ => self.session.next_monitor_choice(),
        });
        // Next Monitor steps on from the one last asked for, which the
        // host may not show yet: asked for even when it is the one shown.
        let next = action == Action::NextMonitor;
        match (self.monitor_list.as_ref(), wanted) {
            (Some(list), Some(wanted)) if next || wanted != list.shown => {
                self.notice = Notice::owned(says(Moment::Showing {
                    what: monitors::describe(list, &wanted),
                }));
                self.session.choose_monitor(wanted);
            }
            (Some(_), Some(_)) => {}
            (_, None) => {
                self.notice = Notice::owned(says(Moment::OneMonitor {
                    host: host_name.clone(),
                }));
            }
            (None, Some(_)) => {}
        }
    }

    /// Full screen, from the bar or a shortcut, or followed when the
    /// system's own control changed it. `Continue(false)` when it already
    /// was as asked.
    fn full_screen(&mut self, action: Action) -> ControlFlow<(), bool> {
        let want = match action {
            Action::FollowFullScreen(on) => on,
            _ => !self.fullscreen,
        };
        if want == self.fullscreen {
            return ControlFlow::Continue(false);
        }
        self.fullscreen = want;
        tracing::info!(
            "full screen {}{}",
            if want { "on" } else { "off" },
            if action == Action::FullScreen {
                ""
            } else {
                ", by the system's own control"
            }
        );
        // What waited to be said of full screen is not said
        // once it is left.
        self.offer_due = false;
        if action == Action::FullScreen
            && let Err(e) = self.canvas.window_mut().set_fullscreen(self.fullscreen)
        {
            tracing::warn!("cannot change full screen: {e}");
        }
        if !self.fullscreen && self.wayland {
            crate::full_screen::forget_mode(self.canvas.window());
        }
        // Full screen takes every key with it; leaving gives
        // them back.
        self.keyboard_grab = self.fullscreen;
        self.canvas
            .window_mut()
            .set_keyboard_grab(self.keyboard_grab);
        if !self.fullscreen && self.relative {
            self.relative = false;
            self.mouse
                .set_relative_mouse_mode(self.canvas.window(), false);
        }
        // The picture alone: the bar the button was pressed
        // in goes, and the picture settles in.
        self.bar.close();
        self.full.switched(self.pictured);
        self.full.pointer_moved();
        self.display_moved = true;
        if self.fullscreen {
            // The hint, once on this device; the offer of a
            // screen this size after it, one message at a time.
            self.notice = self.full.hint(&self.host_name).and_then(Notice::owned);
            if self.notice.is_some() {
                self.offer_due = true;
            } else {
                self.notice = fit_offer(
                    self.canvas.window(),
                    self.session,
                    &self.host_name,
                    self.args,
                );
            }
        } else if self.full.pointer_hidden {
            self.full.pointer_hidden = false;
            self.mouse.show_cursor(true);
        }
        ControlFlow::Continue(true)
    }
}
