//! SDL's events: keys, the mouse, touches and the window's own, turned into
//! the computer's input or into what the window does itself.

use super::*;
use std::ops::ControlFlow;

impl View<'_> {
    /// One event from SDL. `Break` ends the session.
    pub(super) fn on_event(&mut self, event: Event, pass: &Pass) -> ControlFlow<()> {
        let (density, live) = (pass.density, pass.live);
        // Over: the panel's buttons (Enter the main one at the right,
        // Escape Close). Opening it again closes this window and connects
        // anew.
        if matches!(self.link, Link::Ended { .. }) {
            if matches!(event, Event::Quit { .. }) {
                return ControlFlow::Break(());
            }
            if let Event::Window { .. } = event {
                self.redraw = true;
            }
            match not_live_input(&mut self.not_live, &event, density, &mut self.redraw) {
                Some(crate::session_bar::PanelAct::Again { others }) => {
                    self.again = Some(others);
                    return ControlFlow::Break(());
                }
                Some(crate::session_bar::PanelAct::CopyForAi) => {
                    if let Link::Ended { panel, .. } = &self.link
                        && let Some(text) = panel.for_ai.clone()
                    {
                        self.copy_for_ai(&text);
                    }
                }
                Some(_) => return ControlFlow::Break(()),
                None => {}
            }
            return ControlFlow::Continue(());
        }
        // The banner's button, or the not-live panel's: the mouse,
        // Enter, and Escape for the panel's Leave. A session that is
        // reconnecting, or a host gone quiet, keeps its picture under
        // the banner; one with no picture has the panel.
        // A person at the keyboard or the mouse while reconnecting:
        // the network task tries now rather than wait out its timer.
        if matches!(self.link, Link::Reconnecting { .. })
            && matches!(
                event,
                Event::KeyDown { repeat: false, .. }
                    | Event::MouseMotion { .. }
                    | Event::MouseButtonDown { .. }
                    | Event::MouseWheel { .. }
            )
        {
            self.session.nudge();
        }
        let pressable: &mut dyn crate::session_bar::Pressable =
            if self.quiet || matches!(self.link, Link::Reconnecting { .. }) {
                &mut self.banner
            } else {
                &mut self.not_live
            };
        if !live && let Some(act) = not_live_input(pressable, &event, density, &mut self.redraw) {
            match act {
                crate::session_bar::PanelAct::Leave => return ControlFlow::Break(()),
                crate::session_bar::PanelAct::Reconnect => {
                    if self.quiet {
                        self.quiet_retry = Some(Instant::now());
                    }
                    self.session.reconnect_now();
                }
                crate::session_bar::PanelAct::TryAgain => self.session.try_again(),
                crate::session_bar::PanelAct::Wake => self.session.wake_computer(),
                crate::session_bar::PanelAct::CopyForAi => {
                    if let Some(text) = self.blank.as_ref().map(|b| b.for_ai.clone()) {
                        self.copy_for_ai(&text);
                    }
                }
                crate::session_bar::PanelAct::Again { .. } => {}
            }
            return ControlFlow::Continue(());
        }
        if self.on_touch(&event, pass) {
            return ControlFlow::Continue(());
        }
        // Clipboard changes and dropped files.
        let (taken, said) = self
            .sharing
            .on_sdl(&event, self.session, &self.host_name, live);
        if let Some(lines) = said {
            self.notice = Notice::owned(lines);
            self.redraw = true;
        }
        if taken {
            return ControlFlow::Continue(());
        }
        if let Some(g) = &mut self.gamepads
            && let Some(text) = g.on_event(&event, Some(self.session))
        {
            self.notice = Notice::owned(vec![text]);
            self.redraw = true;
        }
        match event {
            Event::Quit { .. } => return ControlFlow::Break(()),
            Event::RenderDeviceReset { .. } => self.device_reset = true,
            Event::Window { win_event, .. } => self.on_window_event(win_event, pass),
            Event::KeyDown {
                scancode: Some(code),
                keymod,
                repeat,
                ..
            } => self.on_key_down(code, keymod, repeat, live),
            Event::KeyUp {
                scancode: Some(code),
                ..
            } => {
                if let Some(usage) = wire_usage(code) {
                    self.held.key(usage, false, self.session);
                }
            }
            Event::MouseMotion {
                x, y, xrel, yrel, ..
            } => self.on_mouse_motion((x, y), (xrel, yrel), pass),
            Event::MouseButtonDown {
                mouse_btn, x, y, ..
            } => self.on_mouse_button(mouse_btn, true, (x, y), pass),
            Event::MouseButtonUp {
                mouse_btn, x, y, ..
            } => self.on_mouse_button(mouse_btn, false, (x, y), pass),
            // Over the Monitors menu, in a window too short for it, the
            // wheel scrolls the menu.
            Event::MouseWheel { y, .. }
                if self.bar.contains(self.pointer.at.0, self.pointer.at.1) =>
            {
                if self.bar.scroll(self.pointer.at.0, self.pointer.at.1, y) {
                    self.redraw = true;
                }
            }
            Event::MouseWheel { x, y, .. } if live => {
                // A trackpad's fine scroll comes in fractions of a
                // notch, a Mac's coasting included. What is too small
                // for a 1/120th is carried to the next event.
                self.wheel_rest.0 += x * 120.0;
                self.wheel_rest.1 += y * 120.0;
                let (dx, dy) = (self.wheel_rest.0.trunc(), self.wheel_rest.1.trunc());
                self.wheel_rest = (self.wheel_rest.0 - dx, self.wheel_rest.1 - dy);
                if dx != 0.0 || dy != 0.0 {
                    self.session.input(InputEvent::Wheel {
                        dx: dx.clamp(i16::MIN as f32, i16::MAX as f32) as i16,
                        dy: dy.clamp(i16::MIN as f32, i16::MAX as f32) as i16,
                    });
                }
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }

    /// A press at this place in output pixels, if it lands on the notice:
    /// on its button it does its action, anywhere else on it (its close
    /// mark included) it puts it away (brand/README.md, "Notice and
    /// Banner"). The press, and its release, are the notice's; the
    /// computer hears neither. Whether it landed there.
    fn press_notice(&mut self, ox: f32, oy: f32) -> bool {
        let Some(at) = self.notice_at.filter(|at| at.body.contains(ox, oy)) else {
            return false;
        };
        let notice = self.notice.take();
        if at.button.is_some_and(|b| b.contains(ox, oy))
            && let Some((action, _)) = notice.and_then(|n| n.action)
        {
            self.actions.push(action);
        }
        self.notice_at = None;
        self.notice_pressed = true;
        self.redraw = true;
        true
    }

    /// A touchscreen: fingers on the picture go through the gestures every
    /// device shares. The mouse events the system makes up from them are
    /// dropped here, and kept for the bar and the panels. Whether the
    /// event was taken.
    fn on_touch(&mut self, event: &Event, pass: &Pass) -> bool {
        let (win_w, win_h) = pass.win;
        let live = pass.live;
        let takes_touch = live && !self.bar.is_open() && !self.relative;
        if let Some(change) = crate::touchscreen::finger(event) {
            // A finger on a notice puts it away (or does its action), and
            // is the notice's until it lifts.
            let (id, fx, fy, phase) = change;
            if self.notice_finger == Some(id) {
                if matches!(phase, TouchPhase::Up | TouchPhase::Canceled) {
                    self.notice_finger = None;
                }
                return true;
            }
            let (ox, oy) = (
                fx * win_w as f32 * pass.density.0,
                fy * win_h as f32 * pass.density.1,
            );
            if phase == TouchPhase::Down && self.press_notice(ox, oy) {
                self.notice_finger = Some(id);
                return true;
            }
            // A finger on the window's top edge opens the bar, as the
            // pointer resting there does.
            if takes_touch {
                if change.3 != TouchPhase::Up
                    && change.3 != TouchPhase::Canceled
                    && change.2 * win_h as f32 <= TOUCH_TOP_EDGE
                {
                    self.pointer.on_edge_since.get_or_insert_with(Instant::now);
                } else {
                    self.pointer.on_edge_since = None;
                }
            }
            // The touch controller takes the fingers that land on it,
            // and every finger while its layout is edited.
            if live
                && self
                    .touchscreen
                    .pad_feed(change, (win_w, win_h), takes_touch)
            {
                self.redraw = true;
                return true;
            }
            let time = crate::touchscreen::finger_time(event);
            if let Some(output) = self
                .touchscreen
                .feed(change, time, (win_w, win_h), takes_touch)
            {
                touch_actions(
                    output,
                    &mut self.touchscreen,
                    &pass.placement,
                    pass.density,
                    &mut self.held,
                    self.session,
                );
            }
            return true;
        }
        if crate::touchscreen::made_from_touch(event)
            && (takes_touch || self.touchscreen.touching())
        {
            return true;
        }
        // The mouse edits the touch controller's layout too.
        if live && !self.bar.is_open() && self.touchscreen.pad_mouse(event) {
            self.redraw = true;
            return true;
        }
        false
    }

    fn on_window_event(&mut self, win_event: WindowEvent, pass: &Pass) {
        self.redraw = true;
        match win_event {
            // Keys held as focus leaves would never see their
            // key-up here.
            WindowEvent::FocusLost => {
                self.session.set_focused(false);
                self.touchscreen.reset();
                if pass.live {
                    self.held.release_all(self.session);
                }
                self.pointer.on_edge_since = None;
                if let Some(g) = &mut self.gamepads {
                    g.set_focus(false);
                }
            }
            WindowEvent::FocusGained => {
                self.session.set_focused(true);
                // The app may have changed the touch settings.
                self.touchscreen.reload();
                if let Some(g) = &mut self.gamepads {
                    g.set_focus(true);
                }
            }
            // A Mac in full screen shows its menu bar when the
            // pointer reaches the top, and the pointer is then
            // over the menu bar, not the window: the Session
            // Bar still opens, under it.
            WindowEvent::MouseLeave
                if cfg!(target_os = "macos")
                    && self.fullscreen
                    && self.pointer.at.1 <= pass.density.1 * 2.0 => {}
            WindowEvent::MouseLeave => self.pointer.on_edge_since = None,
            // The system's own full screen: a Mac's green
            // button, a desktop's window menu or key. The
            // window follows it as if the bar's button did it.
            WindowEvent::EnterFullscreen if !self.fullscreen => {
                self.actions.push(Action::FollowFullScreen(true));
            }
            // The system can take full screen away (another
            // window raised on top, a display change).
            WindowEvent::LeaveFullscreen if self.fullscreen => {
                self.actions.push(Action::FollowFullScreen(false));
            }
            WindowEvent::DisplayChanged(_) => self.display_moved = true,
            // A size this window did not ask for, in a plain window: the
            // person resized it, and it keeps that size from now on, the
            // picture scaled into it, whatever the computer shows next.
            WindowEvent::Resized(w, h) => {
                let size = (w.max(0) as u32, h.max(0) as u32);
                if !self.fullscreen
                    && !self.canvas.window().is_maximized()
                    && self.asked_size.is_some_and(|asked| asked != size)
                    && !self.sized_by_person
                {
                    tracing::info!("the window was resized to {w}x{h}; it keeps that size");
                    self.sized_by_person = true;
                }
            }
            // A minimized window's picture is seen by nobody: the computer
            // sends nothing meanwhile, and starts again from a keyframe
            // when the window comes back. The session stays.
            WindowEvent::Minimized | WindowEvent::Hidden => self.session.set_stream_hidden(true),
            WindowEvent::Restored | WindowEvent::Maximized | WindowEvent::Shown => {
                self.session.set_stream_hidden(false);
            }
            _ => {}
        }
    }

    fn on_key_down(
        &mut self,
        code: sdl3::keyboard::Scancode,
        keymod: Mod,
        repeat: bool,
        live: bool,
    ) {
        // The question has the keyboard while it is up.
        if self.asking.is_some() {
            match code {
                sdl3::keyboard::Scancode::Escape => self.asking = None,
                sdl3::keyboard::Scancode::Return | sdl3::keyboard::Scancode::KpEnter => {
                    self.session.confirm_main();
                    self.asking = None;
                }
                _ => {}
            }
            self.redraw = true;
            return;
        }
        if let Some(action) = shortcut(code, keymod) {
            // The shortcut's own keys stop here, and the modifiers it
            // took, held back until now, never reach the host.
            self.session.chord_taken();
            if !repeat {
                self.actions.push(action);
            }
            return;
        }
        // What is open under a bar the pointer opened takes Escape, which
        // closes it; a menu also takes the arrows, Tab and Enter, which
        // give the bar the keyboard, so it stays where the pointer goes.
        // Other keys still go to the computer.
        if self.bar.holds() && !self.bar.has_keyboard() {
            use sdl3::keyboard::Scancode as S;
            match code {
                S::Escape => {
                    if !repeat && let Some(action) = self.bar.key(code, false) {
                        self.actions.push(action);
                    }
                    self.redraw = true;
                    return;
                }
                S::Up
                | S::Down
                | S::Left
                | S::Right
                | S::Tab
                | S::Return
                | S::KpEnter
                | S::Space
                    if self.bar.menu_open() =>
                {
                    self.bar.take_keyboard()
                }
                _ => {}
            }
        }
        if self.bar.has_keyboard() {
            if !repeat {
                let shift = keymod
                    .intersects(sdl3::keyboard::Mod::LSHIFTMOD | sdl3::keyboard::Mod::RSHIFTMOD);
                if let Some(action) = self.bar.key(code, shift) {
                    self.actions.push(action);
                }
                self.redraw = true;
            }
            return;
        }
        // A paste on the host while the clipboard does not
        // cross: the key goes, and the window says why once.
        if !repeat
            && code == sdl3::keyboard::Scancode::V
            && keymod.intersects(
                sdl3::keyboard::Mod::LCTRLMOD
                    | sdl3::keyboard::Mod::RCTRLMOD
                    | sdl3::keyboard::Mod::LGUIMOD
                    | sdl3::keyboard::Mod::RGUIMOD,
            )
            && let Some(lines) = self.sharing.on_paste_key(&self.host_name, live)
        {
            self.notice = Notice::owned(lines);
            self.redraw = true;
        }
        // Held keys repeat on the host, by its own settings.
        let usage = wire_usage(code);
        // The Super (Windows) keys are this computer's until the
        // keyboard is grabbed: GNOME, KDE and Windows open their
        // own launcher on one, so sent on, it opened both, and
        // what was typed next went to this computer's. A Mac's
        // Command keys are its shortcuts, and go.
        if !self.keyboard_grab
            && cfg!(not(target_os = "macos"))
            && matches!(usage, Some(0xE3 | 0xE7))
        {
            return;
        }
        if !repeat
            && live
            && let Some(usage) = usage
        {
            self.held.key(usage, true, self.session);
        }
    }

    fn on_mouse_motion(&mut self, (x, y): (f32, f32), (xrel, yrel): (f32, f32), pass: &Pass) {
        let (density, live) = (pass.density, pass.live);
        if self.relative {
            // Raw motion for games and 3D programs, which
            // read movement, not a position.
            if live {
                self.motion_rest.0 += xrel;
                self.motion_rest.1 += yrel;
                let (dx, dy) = (self.motion_rest.0.trunc(), self.motion_rest.1.trunc());
                self.motion_rest = (self.motion_rest.0 - dx, self.motion_rest.1 - dy);
                if dx != 0.0 || dy != 0.0 {
                    self.session.input(InputEvent::PointerRel {
                        dx: dx.clamp(i16::MIN as f32, i16::MAX as f32) as i16,
                        dy: dy.clamp(i16::MIN as f32, i16::MAX as f32) as i16,
                    });
                }
            }
            return;
        }
        let (ox, oy) = (x * density.0, y * density.1);
        self.pointer.at = (ox, oy);
        // The picture state's chip says what it means under the pointer.
        let over = self.state_chip.is_some_and(|r| r.contains(ox, oy));
        if over != self.over_state_chip {
            self.over_state_chip = over;
            self.redraw = true;
        }
        self.full.pointer_moved();
        if self.full.pointer_hidden {
            self.full.pointer_hidden = false;
            self.mouse.show_cursor(true);
        }
        // Past the window's edge with the button held: is
        // that a file being dragged out?
        if live && self.drag_surface.is_some() {
            let held_left = self.held.buttons.contains(&1);
            let (w, h) = self.canvas.window().size();
            let outside = x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32;
            self.drag_out.pointer(self.session, held_left, outside);
        }
        // The top edge, in window units, opens the bar: in a window, a
        // band a few units deep, since the title bar just above takes a
        // pointer that overshoots the last row.
        let edge = if self.fullscreen {
            1.0
        } else {
            super::pointer::WINDOW_TOP_EDGE
        };
        if y <= edge {
            self.pointer.on_edge_since.get_or_insert_with(Instant::now);
        } else {
            self.pointer.on_edge_since = None;
        }
        if self.bar.is_open() {
            self.redraw |= self.bar.point(ox, oy);
            if self.bar.contains(ox, oy) {
                return;
            }
            // A bar the pointer opened closes when it leaves:
            // when the mouse moves away, not when the system
            // says again where it rests, as Wayland does after
            // a touch (a finger opened the bar there). Never while
            // one of its menus is open: the pointer on its way into
            // the menu crosses dividers and padding, and the bar
            // goes only once the menu has closed.
            if self.bar.opened == Some(Opened::Pointer)
                && !self.bar.holds()
                && oy > self.bar.bottom() + 48.0 * pass.ui_scale
                && (xrel != 0.0 || yrel != 0.0)
            {
                self.bar.close();
                self.redraw = true;
            }
        }
        if live {
            let (x, y) = pass.placement.normalize(ox, oy);
            self.session.input(InputEvent::PointerAbs { x, y });
        }
    }

    fn on_mouse_button(
        &mut self,
        mouse_btn: MouseButton,
        down: bool,
        (x, y): (f32, f32),
        pass: &Pass,
    ) {
        let (placement, density, live) = (pass.placement, pass.density, pass.live);
        let relative = self.relative;
        let (ox, oy) = (x * density.0, y * density.1);
        // While the question is up it takes every click.
        if self.asking.is_some() {
            if down
                && mouse_btn == MouseButton::Left
                && let Some((cancel, confirm)) = self.asking_buttons
            {
                if confirm.contains(ox, oy) {
                    self.session.confirm_main();
                    self.asking = None;
                } else if cancel.contains(ox, oy) {
                    self.asking = None;
                }
                self.redraw = true;
            }
            self.notice_pressed = true;
            return;
        }
        // A notice's button takes its press and that press's
        // release, and the computer hears neither.
        if !down && std::mem::take(&mut self.notice_pressed) {
            return;
        }
        if down && !relative && self.press_notice(ox, oy) {
            return;
        }
        // The picture state's chip opens the bar, where its mark stays;
        // the computer hears neither the press nor its release.
        if down
            && !relative
            && !self.bar.is_open()
            && self.state_chip.is_some_and(|r| r.contains(ox, oy))
        {
            if mouse_btn == MouseButton::Left {
                self.bar.open(Opened::Pointer);
                self.bar.point(ox, oy);
                self.redraw = true;
            }
            self.notice_pressed = true;
            return;
        }
        // Ctrl+Alt+Shift and a click on the picture: from every
        // monitor, to the one clicked; from one, back to all.
        // The click stays here, release included.
        if mouse_btn == MouseButton::Left && !relative {
            if !down && std::mem::take(&mut self.picking) {
                return;
            }
            let chord = self.sdl.keyboard().mod_state();
            let chord = chord.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD)
                && chord.intersects(Mod::LALTMOD | Mod::RALTMOD)
                && chord.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD);
            let list = self.monitor_list.as_ref().filter(|m| m.choosable());
            if down
                && chord
                && let Some(list) = list
                && !self.bar.contains(ox, oy)
            {
                let (fx, fy) = placement.normalize(ox, oy);
                let to = match list.shown {
                    Shown::All => list.at_fraction(fx as f32 / 65535.0, fy as f32 / 65535.0),
                    Shown::Monitor(_) if list.all => Some(list.monitors.len()),
                    Shown::Monitor(_) | Shown::Fitted => None,
                };
                if let Some(i) = to {
                    self.session.chord_taken();
                    self.actions.push(Action::ShowMonitor(i as u8));
                    self.picking = true;
                    return;
                }
            }
        }
        if self.bar.is_open() && !relative {
            if self.bar.contains(ox, oy) {
                if down
                    && mouse_btn == MouseButton::Left
                    && let Some(action) = self.bar.click(ox, oy)
                {
                    self.actions.push(action);
                }
                return;
            }
            // A click elsewhere closes the bar, and only that.
            if down {
                self.bar.close();
                self.redraw = true;
                return;
            }
        }
        let button = match mouse_btn {
            MouseButton::Left => 1,
            MouseButton::Middle => 2,
            MouseButton::Right => 3,
            MouseButton::X1 => 4,
            MouseButton::X2 => 5,
            _ => return,
        };
        if down && !live {
            return;
        }
        // Position first, so the click lands where it was made
        // even if no motion event came before it.
        if !relative && live {
            let (x, y) = placement.normalize(ox, oy);
            self.session.input(InputEvent::PointerAbs { x, y });
        }
        self.held.button(button, down, self.session);
    }

    /// After the pass's events: the touchscreen's gestures that came due,
    /// the bar opened by a pointer resting on the top edge, and the
    /// controllers' input.
    pub(super) fn after_input(&mut self, pass: &Pass) {
        // What the touchscreen's gestures have come due for.
        if let Some(output) = self.touchscreen.tick(Instant::now()) {
            touch_actions(
                output,
                &mut self.touchscreen,
                &pass.placement,
                pass.density,
                &mut self.held,
                self.session,
            );
        }
        self.redraw |=
            self.touchscreen.wants_frame(Instant::now()) || self.touchscreen.pad_moving();
        // A session that ended holds no touch controller.
        if matches!(self.link, Link::Ended { .. }) && self.touchscreen.pad_shown() {
            self.touchscreen.set_pad(false, self.session, "");
        }

        // The pointer resting on the top edge opens the bar.
        if !self.bar.is_open()
            && !self.relative
            && self
                .pointer
                .on_edge_since
                .is_some_and(|t| t.elapsed() >= HOT_EDGE_DWELL)
        {
            self.pointer.on_edge_since = None;
            // A finger resting there opened it: it is not a held touch.
            self.touchscreen.reset();
            self.bar.open(Opened::Pointer);
            self.bar.point(self.pointer.at.0, self.pointer.at.1);
            self.redraw = true;
        }

        // Controllers: what is due goes to the host, and what they ask of
        // the window (the bar) is done here.
        if let Some(g) = &mut self.gamepads {
            g.tick(
                Instant::now(),
                pass.live,
                self.bar.has_keyboard(),
                self.session,
                &mut self.asks,
            );
            for ask in self.asks.drain(..) {
                self.redraw = true;
                match ask {
                    pace_viewer::gamepad::Ask::Bar => self.actions.push(Action::Bar),
                    pace_viewer::gamepad::Ask::BarKey(code) => {
                        if let Some(action) = self.bar.key(code, false) {
                            self.actions.push(action);
                        }
                    }
                }
            }
        }
    }
}

/// What the not-live panel or the banner makes of an event, if it is for
/// it.
fn not_live_input(
    panel: &mut dyn crate::session_bar::Pressable,
    event: &Event,
    density: (f32, f32),
    redraw: &mut bool,
) -> Option<crate::session_bar::PanelAct> {
    match event {
        Event::MouseMotion { x, y, .. } => {
            *redraw |= panel.point(x * density.0, y * density.1);
            None
        }
        Event::MouseButtonDown {
            mouse_btn: MouseButton::Left,
            x,
            y,
            ..
        } => panel.click(x * density.0, y * density.1),
        Event::KeyDown {
            scancode: Some(code),
            repeat: false,
            ..
        } => panel.key(*code),
        _ => None,
    }
}
