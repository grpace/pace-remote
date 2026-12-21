//! The session's word and the host's state: connecting again, the end of a
//! session, what the host says of its picture, monitors and the devices
//! that have it open, and what the window tells the app of it all.

use super::*;
use std::ops::ControlFlow;

impl View<'_> {
    /// What the session said since the last pass. `Break` ends the
    /// session.
    pub(super) fn hear(&mut self) -> ControlFlow<()> {
        // The decoder stopped for good: the session cannot go on.
        let mut over = self.handoff.control.take_failure().map(|why| {
            (
                EndKind::Other,
                pace_client::session_stopped(
                    Some(self.session),
                    self.host_name.clone(),
                    why.clone(),
                    true,
                ),
                why,
            )
        });
        loop {
            let event = match over.take() {
                Some((kind, panel, message)) => Said::State(SessionState::Ended {
                    kind,
                    message,
                    panel,
                }),
                None => match self.events.try_recv() {
                    Ok(event) => event,
                    Err(_) => break,
                },
            };
            self.said(event)?;
        }

        // How a drag out of the picture ended.
        if let Some(ended) = self.drag_out.poll() {
            use pace_viewer::drag::Ended;
            let host = self.host_name.clone();
            let said = match ended {
                Ended::Delivered(what) => Some(Moment::DragArrived { host, what }),
                Ended::Failed(why) => Some(Moment::DragMissed { host, why }),
                Ended::Canceled => None,
            };
            if let Some(moment) = said {
                self.notice = Notice::owned(says(moment));
                self.redraw = true;
            }
        }
        ControlFlow::Continue(())
    }

    /// One thing the session said.
    fn said(&mut self, event: Said) -> ControlFlow<()> {
        match event {
            Said::State(SessionState::Connecting { .. }) => {}
            Said::State(SessionState::Connected { info }) => self.connected(&info),
            Said::State(SessionState::Reconnecting {
                reason,
                wait_ms,
                banner,
                ..
            }) => {
                self.held.forget();
                self.sharing.disconnected();
                self.link = Link::Reconnecting {
                    banner,
                    reason,
                    retry_at: Instant::now() + Duration::from_millis(wait_ms),
                };
                self.redraw = true;
            }
            // This window is closing, and said its goodbye.
            Said::State(SessionState::Ended {
                kind: EndKind::Closed,
                ..
            }) if self.session.closed() => {}
            Said::State(SessionState::Ended { kind, panel, .. }) => self.ended(kind, panel)?,
            Said::Cursor(cursor) => {
                // Wear the remote pointer's shape. The pointer itself
                // stays this machine's, so it moves with no delay. The
                // cursor is built just below, at the right size.
                self.cursor_image = Some(cursor);
                self.cursor_scale = 0.0;
                // And its picture, for when another device moves it.
                self.pointer_sprite = None;
            }
            Said::Rumble {
                slot,
                low,
                high,
                ms,
            } => {
                if let Some(g) = &mut self.gamepads {
                    g.rumble(slot, low, high, ms);
                }
            }
            Said::PadFeatures {
                slot,
                motion,
                touchpad,
            } => {
                if let Some(g) = &mut self.gamepads {
                    g.features(slot, motion, touchpad);
                }
            }
            Said::PadLight {
                slot,
                red,
                green,
                blue,
            } => {
                if let Some(g) = &mut self.gamepads {
                    g.light(slot, red, green, blue);
                }
            }
            // The host's sign-in screen, lock screen or permission
            // prompt: say so, and what waits meanwhile.
            Said::Showing(lines) => {
                self.notice = Notice::owned(lines.into());
                self.redraw = true;
            }
            Said::Dragged {
                serial,
                items,
                why_not,
            } => {
                use pace_viewer::drag::{Answer, ESCAPE};
                let still = self.held.buttons.contains(&1);
                match self
                    .drag_out
                    .answered(&self.host_name, serial, items, why_not, still)
                {
                    Answer::TakeOver { serial, items } => {
                        // The computer's drag ends without a drop:
                        // Escape cancels one on every desktop, and
                        // only then does the button come up.
                        self.held.key(ESCAPE, true, self.session);
                        self.held.key(ESCAPE, false, self.session);
                        self.held.button(1, false, self.session);
                        let started = self.drag_surface.clone().map(|surface| {
                            self.drag_out
                                .take_over(surface, self.session.clone(), serial, items)
                        });
                        if let Some(Err(why)) = started {
                            self.notice = Notice::owned(says(Moment::DragWontStart {
                                why: why.to_string(),
                            }));
                            self.redraw = true;
                        }
                    }
                    Answer::Say(line) => {
                        self.notice = Notice::owned(vec![line]);
                        self.redraw = true;
                    }
                    Answer::Nothing => {}
                }
            }
            other => {
                if let Some(lines) = self.sharing.on_net(other, self.session, &self.host_name) {
                    self.notice = Notice::owned(lines);
                    self.redraw = true;
                }
            }
        }
        ControlFlow::Continue(())
    }

    /// Connected, at the start or again.
    fn connected(&mut self, info: &StreamInfo) {
        // A new session: the host released everything when the
        // old one dropped.
        self.held.forget();
        self.stats.connected();
        self.host_name = self.shown(info);
        self.monitor_list = self.session.monitor_list();
        (self.pictured, self.connected_at, self.host_no_picture) = (false, Instant::now(), None);
        if !matches!(self.link, Link::Up) || self.quiet {
            self.recent.note("input live: connected");
        }
        let encoder_changed = !info.encoder.is_empty() && info.encoder != self.encoder;
        self.encoder = info.encoder.clone();
        self.audio.connected(info.sound_off.clone());
        if !matches!(self.link, Link::Up) {
            let (host_name, encoder) = (&self.host_name, &self.encoder);
            tracing::info!("reconnected to {host_name}");
            // A host that came back on another encoder says
            // so: it may be slower, or look different.
            if encoder_changed {
                tracing::info!("{host_name} now encodes with {encoder}");
            }
            self.notice = Notice::owned(says(Moment::Reconnected {
                host: host_name.clone(),
                codec: encoder_changed.then(|| encoder.clone()),
            }));
        }
        self.link = Link::Up;
        self.quiet = false;
        self.redraw = true;
    }

    /// The session ended. `Break` when nobody is there to read why.
    fn ended(&mut self, kind: EndKind, panel: pace_client::EndedPanel) -> ControlFlow<()> {
        tracing::info!("session ended: {} {}", panel.title, panel.body);
        self.held.forget();
        // Give the keyboard and mouse back, to read and to
        // close.
        if self.keyboard_grab || self.relative {
            self.keyboard_grab = false;
            self.relative = false;
            self.canvas.window_mut().set_keyboard_grab(false);
            self.mouse
                .set_relative_mouse_mode(self.canvas.window(), false);
        }
        self.link = Link::Ended { kind, panel };
        self.bar.close();
        self.notice = None;
        self.redraw = true;
        // A measurement run has nobody to read it.
        if self.args.duration.is_some() {
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    }

    /// What is polled rather than said: the clipboard, the stream's codec,
    /// the host's own work, its monitors and who else has it open, and the
    /// questions and answers about its screens.
    pub(super) fn poll(&mut self, pass: &Pass) {
        let live = pass.live;
        // Copy for AI reads Copied for as long as the kit says.
        let copied = Duration::from_millis(pace_brand::motion::COPIED.into());
        if self.copied_at.is_some_and(|at| at.elapsed() >= copied) {
            self.copied_at = None;
            self.redraw = true;
        }
        // A read of the clipboard that ended, and a change only polling
        // finds.
        if let Some(lines) = self.sharing.poll(self.session, &self.host_name, live) {
            self.notice = Notice::owned(lines);
            self.redraw = true;
        }

        // What the stream is now: a host that came back may send another
        // codec.
        if let Some(now) = self.handoff.control.started().filter(|_| self.redraw) {
            self.codec = stream_words(&now);
        }
        // What the host said of its own work over the last second.
        if matches!(self.link, Link::Up) && self.host_read.elapsed() >= Duration::from_secs(1) {
            self.host_read = Instant::now();
            let said = self.session.host_said();
            let host_name = &self.host_name;
            if let Some(no_picture) = &said.no_picture
                && self.host_no_picture.is_none()
            {
                tracing::warn!("{host_name} sends no picture: {}", no_picture.reason);
            }
            self.host_no_picture = said.no_picture;
            tracing::debug!(
                "host: {:.0} fps, capture {:.2} ms, encode {:.2} ms, send {:.2} ms, {} kbps, \
                 rate {:?}",
                said.fps,
                said.capture_ms,
                said.encode_ms,
                said.send_ms,
                said.sent_kbps,
                said.rate
            );
            if let Some(words) =
                self.host_rate
                    .update(said.sent_kbps, said.rate, said.held_by, said.codec_note)
            {
                tracing::info!("{}", words.join(" "));
                Notice::news(&mut self.notice, Notice::owned(words));
                self.redraw = true;
            }
            // The picture turned down, or this device still can't keep up
            // with it: a state, a mark on the bar and a chip at the corner
            // while the bar is away, never a notice over the picture.
            let live = matches!(self.link, Link::Up) && !self.quiet;
            let state = live
                .then(|| {
                    self.session
                        .picture_state(self.host_name.clone(), "device".into())
                })
                .flatten();
            if let Some(state) = state.as_ref().filter(|s| s.cue) {
                tracing::info!("{} {}", state.title, state.detail);
                self.state_cue_until = Some(
                    Instant::now() + Duration::from_millis(pace_client::state_cue_ms().into()),
                );
            }
            if state != self.picture_state {
                self.picture_state = state;
                self.redraw = true;
            }
            if self
                .state_cue_until
                .is_some_and(|until| Instant::now() >= until)
            {
                self.state_cue_until = None;
                self.redraw = true;
            }
        }
        // Playing with a picture that favors something else.
        if matches!(self.link, Link::Up)
            && self.pictured
            && (self.relative || self.notice.is_none())
            && let Some(offer) = self.session.take_games_offer(self.relative)
        {
            self.notice = Notice::owned(vec![offer.text, offer.detail]).map(|n| Notice {
                action: Some((Action::UseGames, offer.button)),
                ..n
            });
            self.redraw = true;
        }
        // The host's monitors, or the one shown, changed.
        if self.monitors_read.elapsed() >= Duration::from_millis(250) {
            self.monitors_read = Instant::now();
            self.read_monitors();
        }
        // Someone is at the computer: ask before taking its panel.
        if let Some(question) = self.session.take_main_confirm(self.host_name.clone()) {
            self.asking = Some(question);
            self.redraw = true;
        }
        // What came of an added screen, once the computer answered.
        if let Some(lines) = self.session.take_screen_answer(self.host_name.clone()) {
            self.notice = Notice::owned(lines);
            self.redraw = true;
        }

        // How this session opened, said once it is up, with its way back.
        if matches!(self.link, Link::Up)
            && let Some(said) = self.session.restored_words(&self.host_name)
        {
            let lines = [said.text, said.detail]
                .into_iter()
                .filter(|line| !line.is_empty())
                .collect();
            let action = said
                .action
                .map(|a| (Action::Restored(a), said.action_label));
            self.notice = Notice::owned(lines).map(|n| Notice { action, ..n });
            self.redraw = true;
        }
    }

    /// Who else has the computer open, and its monitors, as the session
    /// last heard.
    fn read_monitors(&mut self) {
        let host_name = &self.host_name;
        // And who else has the computer open: said when a device
        // arrives or leaves.
        let lines = self.session.here_now_news(host_name.clone());
        let now_here = self.session.here_now();
        if !lines.is_empty() {
            tracing::info!("{}", lines.join(" "));
            Notice::news(&mut self.notice, Notice::owned(lines));
            self.redraw = true;
        }
        // A guest left with nothing to see by what this computer shows
        // now: said once, with what puts it right.
        if let Some(blank) = self.session.take_guest_blank(host_name.clone()) {
            let action = match &blank.fix {
                pace_client::GuestFix::ShowMonitor { id } => self
                    .monitor_list
                    .as_ref()
                    .and_then(|l| {
                        l.choices()
                            .iter()
                            .position(|c| *c == Shown::Monitor(id.clone()))
                    })
                    .map(|i| Action::ShowMonitor(i as u8)),
                pace_client::GuestFix::OneScreenOff => Some(Action::OneScreen),
                pace_client::GuestFix::ChooseScreens => Some(Action::Guests),
            };
            let label = blank.fix_label;
            self.notice = Notice::owned(vec![blank.title, blank.detail]).map(|n| Notice {
                action: action.map(|a| (a, label)),
                ..n
            });
            self.redraw = true;
        }
        if now_here != self.here {
            self.here = now_here;
            self.here_lines = here_now_lines(&self.here, self.args.guest.is_some());
            self.redraw = true;
        }
        let list = self.session.monitor_list();
        if let Some(list) = list.filter(|l| self.monitor_list.as_ref() != Some(l)) {
            // A monitor that went away while it was shown: say what
            // shows now, since the person did not choose it.
            let before = self.monitor_list.as_ref().map(|m| m.shown.clone());
            // Or one of every monitor shown went away: the picture
            // closes up around the others.
            let fewer = self
                .monitor_list
                .as_ref()
                .is_some_and(|m| m.monitors.len() > list.monitors.len());
            let gone = match &before {
                Some(Shown::Monitor(id)) => {
                    list.shown != Shown::Monitor(id.clone())
                        && !list.monitors.iter().any(|m| &m.id == id)
                }
                Some(Shown::All) => fewer && list.shown == Shown::All,
                Some(Shown::Fitted) | None => false,
            };
            if gone {
                self.notice = Notice::owned(says(Moment::MonitorGone {
                    host: host_name.to_owned(),
                    what: monitors::describe(&list, &list.shown),
                }));
            }
            // What came of a screen this size, or the privacy screen.
            if let Some(lines) = self.session.take_privacy_answer(host_name.to_owned()) {
                self.notice = Notice::owned(lines);
            }
            tracing::info!(
                "{host_name} has {} monitor{}; showing {}{}",
                list.monitors.len(),
                if list.monitors.len() == 1 { "" } else { "s" },
                monitors::label(&list, &list.shown),
                if list.privacy_on() {
                    ", its own monitors blanked"
                } else {
                    ""
                }
            );
            self.monitor_list = Some(list);
            self.redraw = true;
        }
    }

    /// Whether input is live: a link gone silent pauses it before QUIC
    /// gives up, and so does a link up with no picture. Then what the app
    /// that started the viewer is told of the session's state.
    pub(super) fn check_link(&mut self) {
        // A link that has gone silent says so before QUIC gives up; the
        // core drops input meanwhile, and keys held here are let go.
        let silent = matches!(self.link, Link::Up)
            && self.session.silent_ms() >= pace_client::QUIET_AFTER.as_millis() as u64;
        if silent != self.quiet {
            self.quiet = silent;
            self.redraw = true;
            if self.quiet {
                self.held.release_all(self.session);
                self.recent.note("input held: nothing heard");
            } else {
                self.recent.note("input live: heard again");
            }
        }
        // A link that is up with no picture: the host said why, or nothing
        // has come since it connected, or it sends black because the
        // screen this device chose is not there. While a live picture is
        // already showing, poll at 4 Hz instead of on every input wake.
        let check_blank = !self.pictured
            || self.blank.is_some()
            || self.host_no_picture.is_some()
            || self.no_picture_read.elapsed() >= Duration::from_millis(250);
        if check_blank {
            self.no_picture_read = Instant::now();
            let no_picture = (matches!(self.link, Link::Up) && !self.quiet)
                .then(|| self.session.no_picture(self.host_name.clone()))
                .flatten();
            if no_picture != self.blank {
                let began = self.blank.is_none();
                self.blank = no_picture;
                self.redraw = true;
                if began && self.blank.is_some() {
                    tracing::info!(
                        "no picture from {}; input is paused until one comes",
                        self.host_name
                    );
                    self.held.release_all(self.session);
                }
            }
        }

        // The session's state for the app that started the viewer, in
        // the words the window shows.
        match &self.link {
            Link::Up if self.quiet => self.reported.state("waiting", ""),
            Link::Up if self.blank.is_some() => self.reported.state("no-picture", ""),
            // Up, and the first picture not yet here: still connecting.
            Link::Up if !self.pictured => {}
            Link::Up => {
                self.reported.state("live", "");
                let m = &self.measured;
                if m.delay_ms > 0.0 {
                    self.reported.meter(m.bars, m.delay_ms as f32);
                }
            }
            Link::Reconnecting { reason, .. } => self.reported.state("reconnecting", reason),
            Link::Ended {
                kind: EndKind::TakenOver { by },
                ..
            } => self.reported.state(
                "taken-over",
                if by.is_empty() { "another device" } else { by },
            ),
            Link::Ended { panel, .. } => self.reported.state("ended", &panel.body),
        }
    }
}

/// Here Now in the More menu: the other devices that have this computer
/// open, named as the app's tabs name them. `guest`: this window is a
/// guest's, which sees the others' names plainly.
fn here_now_lines(here: &[pace_client::OtherDevice], guest: bool) -> Vec<String> {
    here.iter()
        .map(|other| pace_client::here_name(other.clone(), guest))
        .collect()
}
