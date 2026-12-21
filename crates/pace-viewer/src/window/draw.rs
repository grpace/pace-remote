//! Drawing: the picture, the host's pointer and the touch controller over
//! it, and what the window shows over them (the Session Bar, the
//! reconnecting banner, the not-live panel, notices and questions), with
//! how each moves in and out.

use super::*;
use pace_network::lock::Locked;

/// What dims a frozen picture under a banner: black at about half, as the
/// app's tab draws its picture at a gray of 110.
const FROZEN_SHADE: [u8; 4] = [0, 0, 0, 145];

/// What a pass draws over the picture, and when it next needs drawing for
/// what moves there.
pub(super) struct Look {
    pub(super) now: Instant,
    clock: f64,
    /// How long a notice takes to leave.
    pub(super) leave: Duration,
    /// The marker that every key goes to the computer.
    grabbed: bool,
    /// The cover over the picture as it settles after a switch to or from
    /// full screen.
    pub(super) settling: Option<u8>,
    banner_up: bool,
    bar_shown: f32,
    banner_shown: f32,
    /// Whether anything is drawn over the picture, and whether any of it
    /// is drawn again by the clock, with no picture or change to ask it.
    pub(super) overlay: bool,
    pub(super) clocked: bool,
    /// Whether something is on its way in or out.
    pub(super) moving: bool,
    /// How often what is over the picture is drawn again, for its clock
    /// and numbers.
    pub(super) every: Duration,
}

impl View<'_> {
    /// What is drawn over the picture, if anything. While something is,
    /// it is redrawn a few times a second for its clock and numbers.
    pub(super) fn look(&mut self, pass: &Pass) -> Look {
        let now = Instant::now();
        let clock = motion::now();
        let leave = Duration::from_secs_f32(motion::seconds(Kind::Enter, false));
        // A pointer on the notice holds it, and it has a moment more once
        // the pointer leaves (`kit::notice_release_ms`).
        let (px, py) = self.pointer.at;
        if let Some(n) = &mut self.notice
            && now < n.until
            && self.notice_at.is_some_and(|at| at.body.contains(px, py))
        {
            let release = Duration::from_millis(pace_client::kit::notice_release_ms().into());
            n.until = n.until.max(now + release);
        }
        if self.notice.as_ref().is_some_and(|n| now >= n.until + leave) {
            self.notice = None;
            if std::mem::take(&mut self.offer_due) && self.fullscreen {
                self.notice = fit_offer(
                    self.canvas.window(),
                    self.session,
                    &self.host_name,
                    self.args,
                );
            }
            self.redraw = true;
        }
        // In full screen every key goes to the computer: that needs no
        // marker, and the picture stays alone.
        let grabbed = (self.keyboard_grab || self.relative)
            && !self.bar.is_open()
            && pass.live
            && !self.fullscreen;
        if self.pictured {
            self.full.pictured();
        }
        let settling = self.full.cover(now);
        if settling.is_some() {
            self.redraw = true;
        }
        let link = &self.link;
        let banner_up =
            matches!(link, Link::Reconnecting { .. }) || (matches!(link, Link::Up) && self.quiet);
        let panel_up = matches!(link, Link::Ended { .. })
            || (matches!(link, Link::Up) && self.blank.is_some());
        self.bar_in.toward(self.bar.is_open(), clock, Kind::Enter);
        self.banner_in.toward(banner_up, clock, Kind::Enter);
        self.panel_in.toward(panel_up, clock, Kind::Enter);
        let (bar_shown, banner_shown) = (self.bar_in.value(clock), self.banner_in.value(clock));
        let overlay = bar_shown > 0.0
            || self.notice.is_some()
            || self.asking.is_some()
            || self.quiet
            || self.blank.is_some()
            || banner_shown > 0.0
            || !matches!(self.link, Link::Up)
            || grabbed
            || gallery();
        // Something on its way is drawn about every frame of a fast
        // display, until it is in place.
        let moving = self.bar_in.moving(clock)
            || self.banner_in.moving(clock)
            || self.panel_in.moving(clock)
            || self.picture_in.moving(clock)
            || self.bar.moving(clock)
            || self
                .notice
                .as_ref()
                .is_some_and(|n| now - n.since < leave * 2 || now >= n.until);
        if moving && now - self.motion_drawn >= Duration::from_millis(8) {
            self.redraw = true;
        }
        // A spinner (the banner's, or Reconnect Now's while an attempt
        // runs) turns smoothly.
        let spinning = matches!(&self.link, Link::Reconnecting { .. });
        let every = Duration::from_millis(if spinning { 33 } else { 250 });
        if overlay && now - self.overlay_drawn >= every {
            self.redraw = true;
        }
        // The picture state's chip and Statistics' line are drawn with each
        // picture and when they change, and need no clock. In full screen
        // the chip shows only as the state begins; the bar keeps the mark.
        let clocked = overlay;
        let cued = self.state_cue_until.is_some_and(|until| now < until);
        let chip = self.picture_state.is_some() && (cued || !self.fullscreen);
        let overlay = overlay || (pass.live && (chip || self.session.statistics_kept()));
        Look {
            clocked,
            now,
            clock,
            leave,
            grabbed,
            settling,
            banner_up,
            bar_shown,
            banner_shown,
            overlay,
            moving,
            every,
        }
    }

    /// Draws the window and presents it. `frame` is the pass's new
    /// picture, if one came.
    pub(super) fn draw(&mut self, pass: &Pass, look: &Look, frame: Option<&Decoded>) {
        let renderer = self.renderer;
        let placement = pass.placement;
        let (out_w, out_h) = pass.out;
        let (win_w, win_h) = pass.win;
        let (density, ui_scale) = (pass.density, pass.ui_scale);
        let (now, clock) = (look.now, look.clock);
        self.redraw = false;
        self.motion_drawn = now;
        // A new picture in this drawing: noted when it reaches the
        // screen (`glass.rs`), once the warm-up is over.
        if self.watching_glass
            && self.started.elapsed() >= WARM_UP
            && let Some(meta) = frame.and_then(|f| f.meta)
        {
            glass::tag((meta.capture_us as i64 - self.session.clock_offset_us()).max(1) as u64);
        }
        let dst = sys::SDL_FRect {
            x: placement.x,
            y: placement.y,
            w: placement.w,
            h: placement.h,
        };
        // A software rasterizer spends most of its time filtering, which
        // a picture shown pixel for pixel does not need.
        if let Some(texture) = self.texture.as_mut() {
            texture.filter(self.software && texture.pixel_for_pixel(&dst));
        }
        // A picture on the GPU may be held in a texture larger than it
        // (`GpuTextures`): only the picture is drawn.
        let direct_texture = self
            .direct
            .as_ref()
            .filter(|_| self.direct_shown)
            .and_then(|d| d.texture());
        let (picture, src, size) = match (self.gpu_shown, &self.gpu_textures, &self.texture) {
            _ if self.direct_shown => match direct_texture {
                Some((texture, size)) => (Some(texture), None, size),
                None => (None, None, (0, 0)),
            },
            (Some(index), Some(textures), _) => (
                Some(textures.raw[index]),
                Some(sys::SDL_FRect {
                    x: 0.0,
                    y: 0.0,
                    w: textures.size.0 as f32,
                    h: textures.size.1 as f32,
                }),
                textures.size,
            ),
            (_, _, Some(texture)) => (Some(texture.raw), None, (texture.width, texture.height)),
            _ => (None, None, (0, 0)),
        };
        // Skip clearing the whole swapchain when an opaque live picture
        // covers every pixel of the drawable (saves GPU bandwidth and avoids
        // an extra Metal pass before direct drawing).
        let covered = (picture.is_some() || self.direct_shown)
            && placement.x <= 0.0
            && placement.y <= 0.0
            && placement.w >= out_w as f32
            && placement.h >= out_h as f32;
        if !covered {
            // The kit's picture ground around a picture of another shape.
            let [r, g, b, _] = crate::full_screen::GROUND;
            self.canvas
                .set_draw_color(sdl3::pixels::Color::RGB(r, g, b));
            self.canvas.clear();
        }
        let prefer_bilinear = self.session.prefers_bilinear();
        self.scaling.set_prefer_bilinear(prefer_bilinear);
        if let Some(direct) = self.direct.as_mut() {
            direct.set_prefer_bilinear(prefer_bilinear);
        }
        if let Some(picture) = picture {
            // The presenter's picture, scaled on its own device where it
            // is shown at another size; any other through the renderer.
            let scaled = match (self.gpu_shown, &self.gpu_textures, self.presenter.as_mut()) {
                (Some(index), Some(textures), Some(presenter)) if !self.direct_shown => {
                    self.scaling.draw_vulkan(
                        renderer,
                        presenter,
                        index,
                        self.picture_serial,
                        size,
                        textures.color,
                        &dst,
                    )
                }
                _ => false,
            };
            if !scaled {
                self.scaling
                    .draw_texture(renderer, picture, src.as_ref(), size, &dst, pass.out);
            }
        }
        // The renderer's own way with a picture on the GPU. One that
        // cannot be drawn is lost, and the next come through system
        // memory.
        if self.direct_shown
            && direct_texture.is_none()
            && let Some(Err(e)) = self.direct.as_mut().map(|direct| direct.draw(&dst))
        {
            tracing::warn!(
                "a picture could not be drawn from the GPU ({e:#}); copying them \
                 through system memory from here on"
            );
            if let Some(mut direct) = self.direct.take() {
                direct.give_up(self.handoff);
            }
            self.direct_shown = false;
        }
        // The session's first picture fades in from the picture's
        // ground; every later one is there at once.
        if picture.is_some() || self.direct_shown {
            self.picture_in.toward(true, clock, Kind::Enter);
            let shown = self.picture_in.value(clock);
            if shown < 1.0 {
                let [r, g, b, _] = crate::full_screen::GROUND;
                self.canvas.set_blend_mode(sdl3::render::BlendMode::Blend);
                self.canvas.set_draw_color(sdl3::pixels::Color::RGBA(
                    r,
                    g,
                    b,
                    ((1.0 - shown) * 255.0).round() as u8,
                ));
                let _ = self.canvas.fill_rect(sdl3::render::FRect::new(
                    placement.x,
                    placement.y,
                    placement.w,
                    placement.h,
                ));
            }
        }
        if let Some(at) = self.pointer_shown {
            if self.pointer_sprite.is_none() {
                self.pointer_sprite = self
                    .cursor_image
                    .as_ref()
                    .and_then(|image| PointerSprite::new(renderer, image));
            }
            if let Some(sprite) = &self.pointer_sprite {
                let at = pace_client::touch::pointer_drawn_at(
                    pace_client::StreamPoint { x: at.0, y: at.1 },
                    self.video_size.0,
                    self.video_size.1,
                );
                sprite.draw(renderer, (at.x, at.y), &dst, self.video_size.0);
            }
        }
        self.touchscreen.draw(renderer, density.0.max(0.5));
        // The touch controller, over the picture and under the bar.
        if self.touchscreen.pad_shown() {
            let mut painter = crate::overlay::Painter {
                renderer,
                font: &self.font,
                cache: &mut self.text_cache,
                scale: ui_scale,
                alpha: 1.0,
                dy: 0.0,
            };
            self.touchscreen
                .draw_pad(&mut painter, (win_w, win_h), density.0);
        }
        // After a switch to or from full screen, the picture settles in
        // from the ground.
        if let Some(cover) = look.settling {
            let [r, g, b, _] = crate::full_screen::GROUND;
            let all = crate::overlay::Rect {
                x: 0.0,
                y: 0.0,
                w: out_w as f32,
                h: out_h as f32,
            };
            crate::overlay::Painter {
                renderer,
                font: &self.font,
                cache: &mut self.text_cache,
                scale: ui_scale,
                alpha: 1.0,
                dy: 0.0,
            }
            .fill(all, [r, g, b, cover]);
        }
        if look.overlay {
            self.overlay_drawn = now;
            self.draw_overlay(pass, look);
            self.text_cache.sweep();
        } else {
            self.text_cache.clear();
        }
        self.canvas.present();
        if self.paced {
            // The swap waited for the refresh: this is one.
            self.handoff
                .pacer
                .locked()
                .vsync(crate::pacing_ns(), self.refresh_ns);
        }
        // A drawing that took no drawable (a hidden window) leaves no
        // tag for a later one to carry.
        if self.watching_glass {
            glass::tag(0);
        }
    }

    /// What is over the picture: the banner or the panel, a notice, the
    /// Session Bar (or the marker that every key goes to the computer),
    /// and the question before taking the computer's panel.
    fn draw_overlay(&mut self, pass: &Pass, look: &Look) {
        let renderer = self.renderer;
        let (out_w, out_h) = pass.out;
        let (density, ui_scale) = (pass.density, pass.ui_scale);
        let (now, clock) = (look.now, look.clock);
        let (bar_shown, banner_shown) = (look.bar_shown, look.banner_shown);
        let host_name = &self.host_name;
        let copied = self.copied_at.is_some();
        let picture_state = self.picture_state.as_ref().map(|state| {
            let cue = self.state_cue_until.is_some_and(|until| now < until);
            (state, cue)
        });
        let output = (out_w as f32, out_h as f32);
        let mut painter = Painter {
            renderer,
            font: &self.font,
            cache: &mut self.text_cache,
            scale: ui_scale,
            alpha: 1.0,
            dy: 0.0,
        };
        let rise = painter.px(motion::rise());
        // Under a banner the last picture stays, dimmed as the app's tab
        // dims it: it is not what the computer shows now.
        if banner_shown > 0.0 {
            let at = pass.placement;
            painter.with(banner_shown, 0.0, |p| {
                p.fill(
                    crate::overlay::Rect {
                        x: at.x,
                        y: at.y,
                        w: at.w,
                        h: at.h,
                    },
                    FROZEN_SHADE,
                )
            });
        }
        // Floating things travel their last 4 points the way they
        // open: the bar and the banner down from the top edge, the
        // panel and a notice up into place.
        let from_top = |t: f32| -(1.0 - t) * rise;
        let from_below = |t: f32| (1.0 - t) * rise;
        // The banner sits under the bar while the bar is open, so
        // the bar stays reachable.
        let top = if self.bar.is_open() && self.bar.bottom() > 0.0 {
            self.bar.bottom() + painter.px(pace_brand::space::S2)
        } else {
            painter.px(pace_brand::space::S2)
        };
        match &self.link {
            Link::Up if self.quiet => {
                if let Some(quiet) =
                    pace_client::quiet_banner(host_name.clone(), self.session.silent_ms())
                {
                    let offers: Vec<_> = quiet
                        .buttons
                        .iter()
                        .map(|b| (b.label.as_str(), crate::session_bar::PanelAct::of(b.act)))
                        .collect();
                    // Busy while a Reconnect Now runs.
                    let attempting = self
                        .quiet_retry
                        .is_some_and(|at| at.elapsed() < Duration::from_secs(10));
                    painter.with(banner_shown, from_top(banner_shown), |p| {
                        self.banner.draw(
                            p,
                            output,
                            top,
                            &quiet.title,
                            &quiet.body,
                            &offers,
                            attempting,
                            &quiet.attempting,
                        )
                    });
                    self.last_banner = Some((quiet.title.clone(), quiet.body.clone()));
                }
            }
            Link::Up if let Some(panel) = &self.blank => {
                let (title, words) = (&panel.title, &panel.body);
                // Black for want of the screen this device chose: it can
                // be asked for again.
                let again = panel
                    .try_again
                    .then_some(("Try Again", crate::session_bar::PanelAct::TryAgain));
                let shown = self.panel_in.value(clock);
                let leave = (
                    "Close",
                    crate::session_bar::PanelAct::Leave,
                    again.is_none(),
                );
                let buttons: Vec<_> = std::iter::once(leave)
                    .chain(again.map(|(label, act)| (label, act, true)))
                    .collect();
                painter.with(shown, from_below(shown), |p| {
                    let copy = (!panel.for_ai.is_empty()).then_some(copied);
                    self.not_live.draw(p, output, title, words, copy, &buttons)
                });
            }
            Link::Up => {}
            Link::Reconnecting {
                retry_at, banner, ..
            } => {
                let attempting = retry_at.saturating_duration_since(now).as_millis() <= 500;
                let offers: Vec<_> = banner
                    .buttons
                    .iter()
                    .map(|b| (b.label.as_str(), crate::session_bar::PanelAct::of(b.act)))
                    .collect();
                painter.with(banner_shown, from_top(banner_shown), |p| {
                    self.banner.draw(
                        p,
                        output,
                        top,
                        &banner.title,
                        &banner.body,
                        &offers,
                        attempting,
                        &banner.attempting,
                    )
                });
                self.last_banner = Some((banner.title.clone(), banner.body.clone()));
            }
            Link::Ended { panel, .. } => {
                let shown = self.panel_in.value(clock);
                let buttons: Vec<_> = panel
                    .buttons
                    .iter()
                    .map(|b| {
                        (
                            b.label.as_str(),
                            crate::session_bar::PanelAct::of(b.act),
                            b.primary,
                        )
                    })
                    .collect();
                painter.with(shown, from_below(shown), |p| {
                    self.not_live.draw(
                        p,
                        output,
                        &panel.title,
                        &panel.body,
                        panel.for_ai.as_ref().map(|_| copied),
                        &buttons,
                    )
                });
            }
        }
        // The banner, its cause gone (the link back), fades where
        // it was.
        if !look.banner_up
            && banner_shown > 0.0
            && let Some((title, words)) = &self.last_banner
        {
            painter.with(banner_shown, 0.0, |p| {
                self.banner
                    .draw(p, output, top, title, words, &[], false, "")
            });
        }
        // A notice arrives from the foot and fades where it is when
        // its time is up; only one that has arrived takes a press.
        self.notice_at = self.notice.as_ref().and_then(|n| {
            let (alpha, dy) = if now >= n.until {
                (1.0 - motion::left((now - n.until).as_secs_f64()), 0.0)
            } else {
                let t = motion::arrived((now - n.since).as_secs_f64());
                (t, from_below(t))
            };
            let at = painter.with(alpha, dy, |p| {
                p.notice(
                    output,
                    &n.lines,
                    n.action.as_ref().map(|(_, label)| label.as_str()),
                )
            });
            at.filter(|_| now < n.until)
        });
        // The component gallery (`PACE_GALLERY=1`): every notice over the
        // picture in its states at once, stacked from the foot, for
        // side-by-side shots beside the apps' galleries.
        if gallery() {
            // On the picture's ground, so they read the same on any
            // picture and can be measured.
            let room = painter.px(pace_brand::notice::WIDTH + 80.0);
            painter.fill(
                crate::overlay::Rect {
                    x: (output.0 - room) / 2.0,
                    y: output.1 * 0.4,
                    w: room,
                    h: output.1 * 0.6,
                },
                crate::kit::rgba(pace_brand::PICTURE_GROUND),
            );
            let mut lift = 0.0;
            for n in pace_client::gallery_notices()
                .iter()
                .filter(|n| n.over_picture)
                .rev()
            {
                let lines: Vec<String> = [&n.title, &n.detail]
                    .into_iter()
                    .filter(|l| !l.is_empty())
                    .cloned()
                    .collect();
                let action = (!n.action.is_empty()).then_some(n.action.as_str());
                let at = painter.with(1.0, -lift, |p| p.notice(output, &lines, action));
                lift += at.map_or(0.0, |at| at.body.h) + painter.px(16.0);
            }
        }
        if bar_shown > 0.0 {
            let link = &self.link;
            let quiet = self.quiet;
            let session = self.session;
            let up = matches!(link, Link::Up) && !quiet;
            let quality = match link {
                Link::Up if !quiet => {
                    let mut words = self.measured.facts.clone();
                    // Why the picture is less than it could be.
                    if let Some((state, _)) = picture_state {
                        words.push_str(&format!("\n{}\n{}", state.title, state.detail));
                    }
                    // Here Now: who else has it open.
                    let also = pace_client::here_now_label(self.here.clone());
                    if !also.is_empty() {
                        words.push('\n');
                        words.push_str(&also);
                    }
                    // What a guest may do here, as the computer's
                    // owner has it now.
                    if let Some(seat) = session.guest_seat() {
                        words.push('\n');
                        words.push_str(&seat.label);
                    }
                    words
                }
                Link::Up => "No Answer".to_owned(),
                Link::Reconnecting { banner, .. } => banner.chip.clone(),
                Link::Ended { .. } => "Not Connected".to_owned(),
            };
            // Before the first reading: the Meter unlit, no delay.
            let delay = match self.measured.delay.as_str() {
                "" => "\u{2013} ms",
                delay => delay,
            };
            let own = self.window_for;
            // It arrives down from the top edge, and fades in
            // place as it leaves.
            painter.alpha = bar_shown;
            painter.dy = if self.bar.is_open() {
                from_top(bar_shown)
            } else {
                0.0
            };
            let (fullscreen, relative, args) = (self.fullscreen, self.relative, self.args);
            self.bar.draw(
                &mut painter,
                output,
                &BarState {
                    host: host_name,
                    guest_chip: if args.guest.is_none() {
                        pace_client::guest_chip(self.here.clone())
                    } else {
                        String::new()
                    },
                    host_os: &session.host_os(),
                    quality: &quality,
                    copied,
                    fullscreen,
                    // A Mac's menu bar comes down over the top of
                    // a full screen: the bar opens under it.
                    top: crate::full_screen::menu_bar_cover(self.canvas.window(), fullscreen)
                        * density.1,
                    displays: self.video.displays().is_ok_and(|d| d.len() > 1)
                        && (fullscreen || !self.wayland),
                    grabbed: self.keyboard_grab || relative,
                    relative,
                    sound: self.audio.sound(),
                    second_screen: args.second_screen,
                    controllers: self.gamepads.as_ref().map_or(0, |g| g.count()),
                    // Amber while it may come back, red once over.
                    link: match link {
                        Link::Up if !quiet => BarLink::Live,
                        Link::Up | Link::Reconnecting { .. } => BarLink::Waiting,
                        Link::Ended { .. } => BarLink::Down,
                    },
                    meter: up.then_some(self.measured.bars),
                    delay: up.then_some(delay),
                    picture_state: picture_state.filter(|_| up),
                    // A guest chooses nothing of what the
                    // picture shows.
                    monitors: self
                        .monitor_list
                        .as_ref()
                        .filter(|m| m.has_menu() && args.guest.is_none()),
                    clipboard: self.sharing.shares(),
                    // A guest's microphone is never taken, and only
                    // a Linux computer or a Mac plays one into its
                    // programs.
                    microphone: (args.guest.is_none()
                        && pace_client::takes_microphone(session.host_os()))
                    .then(|| self.audio.microphone_wanted()),
                    docks: crate::report::watched(),
                    // The person's own other devices: a guest is
                    // not swept out with them, and a guest has
                    // nobody to disconnect.
                    others: up && self.here.iter().any(|d| !d.guest && !d.owner),
                    guests: crate::report::watched() && args.guest.is_none(),
                    picture: args.guest.is_none().then(|| session.picture_preset()),
                    here: if up { &self.here_lines } else { &[] },
                    touch: self
                        .touchscreen
                        .present()
                        .then(|| (self.touchscreen.trackpad(), self.touchscreen.pad_shown())),
                    presets: &self.presets,
                    statistics_kept: session.statistics_kept(),
                    filled: (own.0 < out_w && own.1 < out_h).then_some(self.filled),
                },
            );
            (painter.alpha, painter.dy) = (1.0, 0.0);
            // The state's label as it begins, beside the bar where there
            // is room: in the bar it would move the buttons.
            let bar_right = self.bar.right();
            self.state_chip =
                picture_state
                    .filter(|(_, cue)| up && *cue)
                    .and_then(|(state, cue)| {
                        let over = self.over_state_chip;
                        let output = (output.0, output.1);
                        crate::session_bar::state_chip(
                            &mut painter,
                            output,
                            state,
                            cue,
                            (bar_right, output.0),
                            over,
                        )
                    });
        } else {
            // While the bar is away: Statistics' line at the top left,
            // where it is kept, the keyboard's marker at the top right, and
            // the picture's state left of it, never a notice over the
            // picture. In full screen the state shows only as it begins.
            let up = matches!(self.link, Link::Up) && !self.quiet;
            if up && self.session.statistics_kept() && !self.measured.brief.is_empty() {
                crate::session_bar::kept_statistics(&mut painter, &self.measured.brief);
            }
            let right = if look.grabbed {
                crate::session_bar::grabbed(&mut painter, output).x
            } else {
                output.0
            };
            let full = self.fullscreen;
            self.state_chip = picture_state
                .filter(|(_, cue)| up && (*cue || !full))
                .and_then(|(state, cue)| {
                    crate::session_bar::state_chip(
                        &mut painter,
                        output,
                        state,
                        cue,
                        (0.0, right),
                        self.over_state_chip,
                    )
                });
        }
        self.asking_buttons = self
            .asking
            .as_ref()
            .map(|q| painter.confirm(output, &q.title, &q.detail, &q.cancel, &q.confirm));
    }
}

/// Whether the viewer was started to show the component gallery's notices
/// (`PACE_GALLERY=1`, docs/development.md, "The Component Gallery").
fn gallery() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("PACE_GALLERY").is_some_and(|v| v == "1"))
}
