//! Drawing a screen: the picture, the pointer over it, the bar and its
//! menus, and what is said over the picture while it waits.

use super::*;

/// The bar over the picture: its buttons and the room around them.
const BAR_HEIGHT: f32 = pace_brand::bar::BUTTON + pace_brand::bar::PADDING * 2.0;
/// How far down from the picture's top the pointer opens the bar.
const BAR_REACH: f32 = space::S5;
/// The handle that says the bar is there while it is closed: a short
/// pill at the top middle of the picture.
const HANDLE: Vec2 = vec2(space::S10, space::S1);
/// How long the pointer rests there first.
const BAR_REST: Duration = Duration::from_millis(120);
/// How long the pointer rests where the bar stood, over the picture,
/// before the bar comes back there.
const BAR_BAND_REST: Duration = Duration::from_millis(600);
/// How long it stays after the first picture.
const BAR_FIRST: Duration = Duration::from_secs(3);
/// How long where the bar stood calls it back after it went away: long
/// enough to find it again on the way back to it, not so long that work
/// near the top of the computer's screen keeps calling it.
const BAND_KEPT: Duration = Duration::from_secs(3);
/// How long the place a finger lifted from counts as the pointer's.
const TOUCH_LINGER: Duration = Duration::from_millis(800);
/// The Meter's width: four bars, each 2 wide and 2 apart.
const METER_W: f32 = 14.0;

/// What leads the bar.
enum Lead {
    Meter(u8, String),
    Word(&'static str),
}

/// The corners of `area`, as far as `picture` reaches into them: one with
/// ground beside it is square, as the screen it shows is.
fn corners_reached(corners: CornerRadius, area: Rect, picture: Rect) -> CornerRadius {
    let left = (picture.left() - area.left()).max(0.0);
    let right = (area.right() - picture.right()).max(0.0);
    let top = (picture.top() - area.top()).max(0.0);
    let bottom = (area.bottom() - picture.bottom()).max(0.0);
    let reached = |r: u8, x: f32, y: f32| (f32::from(r) - x.max(y)).max(0.0).round() as u8;
    CornerRadius {
        nw: reached(corners.nw, left, top),
        ne: reached(corners.ne, right, top),
        sw: reached(corners.sw, left, bottom),
        se: reached(corners.se, right, bottom),
    }
}

fn corner(r: f32) -> CornerRadius {
    CornerRadius::same(r as u8)
}

/// How a screen was drawn: where its picture is, for the pointer.
pub struct Drawn {
    /// The picture's rectangle in points; `None` while there is none.
    /// Zoomed in, it is larger than the part that shows.
    pub picture: Option<Rect>,
    /// The part of the picture that shows, in points.
    pub view: Option<Rect>,
    /// The pointer is on the picture with nothing of the app's over it.
    pub hovered: bool,
    /// The picture was pressed, or the area around it.
    pub pressed: bool,
    pub act: Option<Act>,
}

/// A button of the bar.
fn bar_button<'a>(icon: Icon, name: &'a str) -> IconButton<'a> {
    IconButton::new(icon, name).bar()
}

impl Screen {
    /// The session's widget id: the one that holds the keyboard.
    pub fn widget(&self) -> Id {
        Id::unique(("screen", self.id))
    }

    /// The picture as egui's own texture, converted to RGBA here: where
    /// the GPU can't take its planes (`picture::failed`).
    fn rgba_texture(
        &mut self,
        ctx: &egui::Context,
        planes: &super::picture::Planes,
        filter: super::picture::Filter,
    ) -> egui::TextureId {
        let options = if filter == super::picture::Filter::Exact {
            TextureOptions::NEAREST
        } else {
            TextureOptions::LINEAR
        };
        match &mut self.texture {
            Some((texture, serial)) if *serial == planes.serial => texture.id(),
            held => {
                let mut image = ColorImage::filled(planes.size, Color32::BLACK);
                planes.to_rgba(image.as_raw_mut());
                match held {
                    Some((texture, serial)) => {
                        texture.set(image, options);
                        *serial = planes.serial;
                        texture.id()
                    }
                    None => {
                        let texture =
                            ctx.load_texture(format!("screen-{}", self.id), image, options);
                        let id = texture.id();
                        *held = Some((texture, planes.serial));
                        id
                    }
                }
            }
        }
    }

    /// Whether a picture came while none was wanted: the session is live
    /// even though nothing was drawn of it.
    pub(super) fn saw_unseen(&mut self) -> bool {
        let seen = self.frames.unseen.swap(false, Ordering::Relaxed);
        if seen {
            self.pictured = true;
            if matches!(self.link, Link::Up) {
                self.live_since.get_or_insert_with(Instant::now);
            }
        }
        seen
    }

    /// Draws the picture in `area`, and over it whatever the link has to
    /// say. `focus` gives it the keyboard. `page`: it fills the page, whose
    /// right and bottom edges are the window's.
    pub fn show(&mut self, ui: &mut Ui, area: Rect, focus: bool, page: bool) -> Drawn {
        // What is said over the picture is dark in both themes, as its room
        // is; a dialog is the app's own, over all of it.
        let ctx = ui.ctx().clone();
        let drawn = theme::over_a_screen(&ctx, || self.draw(ui, area, focus, page));
        self.ask_main(&ctx);
        drawn
    }

    fn draw(&mut self, ui: &mut Ui, area: Rect, focus: bool, page: bool) -> Drawn {
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        let name = self.shown.clone();
        self.drawn_at = Instant::now();
        // Being drawn is being wanted, from this frame on: a picture wakes
        // the window only while it is. If any were skipped, a whole one
        // now, since on a still screen the next is a long time coming.
        self.frames.wanted.store(true, Ordering::Relaxed);
        self.control.keep_on_gpu.store(false, Ordering::Relaxed);
        if self.saw_unseen() | std::mem::take(&mut self.skipped) {
            self.control.want_keyframe();
        }
        // Shown again, the computer sends at once (`poll` hid it), from a
        // keyframe; and it sends no more than this tab draws, zoomed or
        // not (`Session::set_view`).
        let ppp = ctx.pixels_per_point() * self.zoom_scale.max(1.0);
        let view = [
            (area.width() * ppp).round() as u32,
            (area.height() * ppp).round() as u32,
        ];
        if let Some(session) = &self.session {
            if !ctx.input(|i| i.viewport().minimized.unwrap_or(false)) {
                session.set_stream_hidden(false);
            }
            session.set_view(view[0], view[1]);
        } else {
            *self.frames.view_ahead.locked() = Some(view);
        }
        // The kit's picture ground in both themes, as around any picture,
        // and the picture takes its corners. A tile is rounded all round.
        // Filling the page, only the corner inside the window is, where the
        // page meets the sidebar and the tabs; the one at the window's
        // corner follows the window's; the others lie along its edges. In
        // full screen all are square, so every pixel of the screen shows.
        let rounded = if ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
            CornerRadius::ZERO
        } else if page {
            CornerRadius {
                nw: radius::PAGE as u8,
                se: crate::titlebar::window_corner(&ctx) as u8,
                ..CornerRadius::ZERO
            }
        } else {
            corner(crate::titlebar::along_edge(
                ui.ctx(),
                space::S1,
                radius::CONTROL,
            ))
        };
        ui.painter()
            .rect_filled(area, rounded, theme::color(pace_brand::PICTURE_GROUND));
        // What the link says at the top keeps clear of the bar while it
        // is open.
        let below_bar = if self.bar_open {
            Rect::from_min_max(
                pos2(area.left(), area.top() + BAR_HEIGHT + space::S2),
                area.max,
            )
        } else {
            area
        };
        let response = ui.interact(area, self.widget(), Sense::click_and_drag());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Application, true, format!("Screen of {name}"))
        });
        if focus || response.clicked() || response.drag_started() {
            response.request_focus();
        }
        // A press on the picture gives it the keys back from a bar opened
        // from the keyboard.
        if response.clicked() || response.drag_started() {
            self.bar_keys = false;
        }
        if response.has_focus() {
            // Every key is the computer's: none moves the focus.
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    self.widget(),
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                )
            });
        }
        let ppp = ctx.pixels_per_point();
        let mut shown = Drawn {
            picture: None,
            view: None,
            hovered: false,
            pressed: response.is_pointer_button_down_on() || response.clicked(),
            act: None,
        };
        // The session's first picture fades in from the ground; every
        // later one (a reconnect, another monitor) is there at once
        // (brand/README.md, "Motion").
        let first = theme::animate(
            &ctx,
            Id::unique(("first-picture", self.id)),
            self.planes.is_some(),
            theme::Motion::Enter,
        );
        let zoom = (self.planes.is_some() && self.full != [0, 0]).then(|| {
            self.filled = self.fills(area, ppp);
            let (view, _) = place(self.full, area, ppp, self.filled);
            // Zoomed in, the picture is drawn larger and the part that
            // shows is `view`: input goes through the same rectangle.
            (view, self.zoomed(view))
        });
        if let (Some(planes), Some((view, rect))) = (self.planes.clone(), zoom) {
            let tint = if self.live() {
                Color32::WHITE
            } else {
                Color32::from_gray(110)
            }
            .gamma_multiply(first);
            let clip = ui.clip_rect();
            ui.set_clip_rect(view.intersect(clip));
            let corners = corners_reached(rounded, area, rect);
            // One to one, bilinear in Games, or through the sharp scaler at another size.
            let filter = super::picture::Filter::of(
                self.picture,
                rect,
                ppp,
                self.session.as_ref().is_some_and(|s| s.prefers_bilinear()),
            );
            let drawn = super::picture::paint(
                ui.painter(),
                ppp,
                &self.gpu,
                super::picture::Draw {
                    planes: planes.clone(),
                    rect,
                    corners,
                    tint,
                    filter,
                },
            );
            if !drawn {
                let texture = self.rgba_texture(&ctx, &planes, filter);
                ui.painter().add(
                    egui::epaint::RectShape::filled(rect, corners, tint)
                        .with_texture(texture, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))),
                );
            }
            // A file dragged over the window: where it goes if dropped.
            let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
            if hovering && self.live() && self.allowed.is_none_or(|(_, files)| files) {
                drop_target(
                    ui,
                    view.intersect(clip),
                    &format!("Drop to send to {name}'s Downloads"),
                );
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            shown.picture = Some(rect);
            shown.view = Some(view);
            shown.hovered =
                response.hovered() && ctx.pointer_latest_pos().is_some_and(|at| view.contains(at));
            self.remote_pointer(ui, rect);
            ui.set_clip_rect(clip);
        }
        self.draw_pad(ui, area);

        // What the link has to say, over the picture. Connecting fades
        // away as the first picture comes.
        let now = Instant::now();
        let connecting = match &self.link {
            Link::Connecting => true,
            Link::Up => self.quiet.is_none() && self.blank.is_none() && !self.pictured,
            _ => false,
        };
        let wait = theme::animate(
            &ctx,
            Id::unique(("connecting", self.id)),
            connecting,
            theme::Motion::Enter,
        );
        if !connecting && wait > 0.0 && matches!(self.link, Link::Up) {
            let mut fading = ui.new_child(egui::UiBuilder::new());
            fading.multiply_opacity(wait);
            waiting(&mut fading, area, &self.connecting.0, "", false);
        }
        // Escape, while it connects, is Cancel (docs/journeys.md): the
        // keys are not the computer's until there is a picture.
        let keys_here = response.has_focus() || (page && ctx.memory(|m| m.focused().is_none()));
        if connecting && keys_here && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            shown.act = Some(Act::Close);
        }
        match &self.link {
            Link::Connecting => {
                let (title, said) = &self.connecting;
                let mut fading = ui.new_child(egui::UiBuilder::new());
                fading.multiply_opacity(wait);
                if waiting(&mut fading, area, title, said, true) {
                    shown.act = Some(Act::Close);
                }
            }
            // Nothing heard for a while: the core's banner, Disconnect
            // alone.
            Link::Up if self.quiet.is_some() => {
                // Busy while a Reconnect Now runs: the connection is
                // given up and made again, which takes a moment where the
                // computer answers and up to its patience where it doesn't.
                let attempting = self
                    .quiet_retry
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(10));
                if let Some(quiet) = &self.quiet {
                    match reconnect_banner(ui, below_bar, quiet, attempting) {
                        Some(SessionAct::ReconnectNow) if !attempting => {
                            self.quiet_retry = Some(Instant::now());
                            if let Some(session) = &self.session {
                                session.reconnect_now();
                            }
                        }
                        Some(SessionAct::Close) => shown.act = Some(Act::Disconnect),
                        _ => {}
                    }
                }
                ctx.request_repaint_after(Duration::from_millis(250));
            }
            Link::Up if let Some(no) = &self.blank => {
                // Black for want of the screen this device chose: it can
                // be asked for again; Disconnect is always offered.
                let again: &[(&str, Act, bool)] = if no.try_again {
                    &[
                        ("Disconnect", Act::Disconnect, false),
                        ("Try Again", Act::TryAgain, true),
                    ]
                } else {
                    &[("Disconnect", Act::Disconnect, true)]
                };
                let for_ai = Some(no.for_ai.as_str()).filter(|t| !t.is_empty());
                match panel(ui, area, &no.title, &no.body, for_ai, again) {
                    Some(Act::TryAgain) => {
                        if let Some(session) = &self.session {
                            session.try_again();
                        }
                    }
                    Some(act) => shown.act = Some(act),
                    None => {}
                }
            }
            Link::Up if !self.pictured => {
                let mut fading = ui.new_child(egui::UiBuilder::new());
                fading.multiply_opacity(wait);
                if waiting(
                    &mut fading,
                    area,
                    &format!("Connecting to {name}…"),
                    "",
                    true,
                ) {
                    shown.act = Some(Act::Close);
                }
            }
            Link::Up => {}
            Link::Reconnecting {
                retry_at, banner, ..
            } => {
                // One spinner: on Reconnect Now while an attempt runs.
                let attempting = retry_at.saturating_duration_since(now).as_millis() <= 500;
                match reconnect_banner(ui, below_bar, banner, attempting) {
                    Some(SessionAct::ReconnectNow) => {
                        if let Some(session) = &self.session {
                            session.reconnect_now();
                        }
                    }
                    Some(SessionAct::Wake) => {
                        if let Some(session) = &self.session {
                            session.wake_computer();
                        }
                    }
                    Some(_) => shown.act = Some(Act::Disconnect),
                    None => {}
                }
                ctx.request_repaint_after(Duration::from_millis(250));
            }
            Link::Ended { panel: ended, .. } => {
                let buttons: Vec<(&str, Act, bool)> = ended
                    .buttons
                    .iter()
                    .filter_map(|b| Some((b.label.as_str(), super::act_of(b.act)?, b.primary)))
                    .collect();
                shown.act = panel(
                    ui,
                    area,
                    &ended.title,
                    &ended.body,
                    ended.for_ai.as_deref(),
                    &buttons,
                );
            }
        }
        self.kept_statistics(ui, area);
        // The picture's state, while the bar that carries its mark is
        // away: a chip at the corner, never a notice over the picture.
        // Its label shows there as it begins, the bar open or not; in full
        // screen that is all of it, so nothing stays over a game.
        self.chip_rect = None;
        if let Some((state, cue)) = self.state_shown()
            && (cue || self.bar_rect.is_none() && !self.full_screen)
            && let Some((rect, clicked)) = state_chip(ui, area, state, cue, self.bar_rect)
        {
            self.chip_rect = Some(rect);
            // A click on it opens the bar, where its mark stays.
            if clicked {
                self.bar_until = Some(Instant::now() + BAR_FIRST);
            }
        }
        self.notice_rect = None;
        if let Some((lines, until)) = self.notice.clone() {
            // It arrives from the foot, traveling its last 4 points up, and
            // leaves with a fade (brand/README.md, "Motion").
            let left = until.saturating_duration_since(now);
            let leaving = now >= until;
            let (fade, rise) = if leaving {
                let t = (now - until).as_secs_f32() / notice_leave().as_secs_f32().max(0.001);
                ctx.request_repaint();
                (1.0 - pace_brand::motion::ease(t), 0.0)
            } else {
                let t = theme::appear(
                    &ctx,
                    Id::unique(("screen-notice", self.id, lines.first())),
                    theme::Motion::Enter,
                );
                (t, (1.0 - t) * widgets::kit_rise())
            };
            let label = self.notice_action.as_ref().map(|(_, l)| l.as_str());
            let mut floating = ui.new_child(egui::UiBuilder::new());
            floating.multiply_opacity(fade);
            let hit = notice(
                &mut floating,
                area.translate(vec2(0.0, rise)),
                &lines,
                label,
                !leaving,
            );
            ctx.request_repaint_after(left.min(Duration::from_millis(250)));
            if !leaving {
                self.notice_rect = Some(hit.rect);
            }
            match hit.press {
                NoticePress::Action => {
                    if let Some((action, _)) = self.notice_action.take() {
                        self.notice = None;
                        if let Some(act) = self.notice_acted(action) {
                            shown.act = Some(act);
                        }
                    }
                }
                // Put away: gone at once, as what is closed is
                // (brand/README.md, "Motion").
                // The press was on the picture's notice: the keyboard
                // stays the computer's, as a press on the picture gives it.
                NoticePress::Dismiss => {
                    self.notice = None;
                    self.notice_action = None;
                    self.notice_rect = None;
                    ctx.memory_mut(|m| m.request_focus(self.widget()));
                }
                // A pointer on it holds it, with a moment more once it
                // leaves (`kit::notice_release_ms`).
                NoticePress::None if hit.held => {
                    let release =
                        Duration::from_millis(pace_client::kit::notice_release_ms().into());
                    if let Some((_, until)) = &mut self.notice {
                        *until = (*until).max(now + release);
                    }
                }
                NoticePress::None => {}
            }
        }
        let _ = p;
        shown
    }

    /// Draws the computer's pointer on the picture where another device,
    /// or someone at the computer, last put it. This device's own pointer
    /// is the window's cursor, where its own mouse is; this one shows only
    /// while this device is not the one moving it. A touchscreen used as a
    /// trackpad has no cursor of its own: the pointer is drawn where it
    /// steered it, in the same frame, without waiting for the computer.
    fn remote_pointer(&mut self, ui: &mut Ui, picture: Rect) {
        let trackpad = input::touch_prefs().trackpad;
        let at = self.session.as_ref().filter(|_| self.live()).and_then(|s| {
            if trackpad {
                s.pointer_drawn(input::finger_ms())
            } else {
                s.remote_pointer()
            }
        });
        let (Some(at), Some(cursor)) = (at, &self.cursor) else {
            self.pointer_at = None;
            return;
        };
        let ctx = ui.ctx().clone();
        if self
            .pointer_drawn
            .as_ref()
            .is_none_or(|(serial, _)| *serial != self.cursor_serial)
        {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [cursor.width as usize, cursor.height as usize],
                &cursor.rgba,
            );
            let texture = ctx.load_texture(
                format!("pointer-{}", self.id),
                image,
                egui::TextureOptions::LINEAR,
            );
            self.pointer_drawn = Some((self.cursor_serial, texture));
        }
        let Some((_, texture)) = &self.pointer_drawn else {
            return;
        };
        // The shape is in the stream's pixels: drawn at the picture's
        // scale, its hot spot on the pointer's place.
        let k = picture.width() / self.picture[0].max(1) as f32;
        let size = vec2(cursor.width as f32 * k, cursor.height as f32 * k);
        let hot = vec2(cursor.hot_x as f32 * k, cursor.hot_y as f32 * k);
        let pixels = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let at = pace_client::touch::pointer_drawn_at(
            at,
            pixels(self.picture[0]),
            pixels(self.picture[1]),
        );
        let place = picture.min
            + vec2(
                at.x as f32 * picture.width(),
                at.y as f32 * picture.height(),
            )
            - hot;
        ui.painter().with_clip_rect(picture).image(
            texture.id(),
            Rect::from_min_size(place, size),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        // Followed smoothly while it moves, and looked at now and then
        // while it rests.
        let moved = self.pointer_at.is_none_or(|(was, _)| was != (at.x, at.y));
        if moved {
            self.pointer_at = Some(((at.x, at.y), Instant::now()));
        }
        let lately = self
            .pointer_at
            .is_some_and(|(_, since)| since.elapsed() < Duration::from_secs(1));
        ctx.request_repaint_after(Duration::from_millis(if lately { 16 } else { 250 }));
    }

    /// Whether the bar over the picture is open: while the pointer rests
    /// at the picture's top or is on the bar, while a menu of its is open,
    /// and for a moment after the first picture, so it is seen once.
    fn bar_wanted(&mut self, ctx: &egui::Context, area: Rect) -> bool {
        let now = Instant::now();
        if self.pictured && !self.bar_shown_once {
            self.bar_shown_once = true;
            self.bar_until = Some(now + BAR_FIRST);
        }
        // A finger lifted leaves no pointer behind: where it last was
        // stands for a moment, so a tap on the bar's buttons, which lands
        // as the finger lifts, finds the bar still there.
        let touched = ctx.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::Touch { .. }))
        });
        let hover = ctx.pointer_hover_pos();
        if let Some(at) = hover.filter(|_| touched) {
            self.touched_at = Some((at, now));
        }
        let at = hover.or_else(|| {
            self.touched_at
                .filter(|(_, when)| now.duration_since(*when) < TOUCH_LINGER)
                .map(|(at, _)| at)
        });
        if hover.is_none() && at.is_some() {
            ctx.request_repaint_after(TOUCH_LINGER);
        }
        let on_bar = self
            .bar_rect
            .is_some_and(|r| at.is_some_and(|at| r.expand(space::S2).contains(at)));
        // The top edge, or where the bar stood: a pointer resting where
        // it was brings it back, as the 4-point handle alone did not. Over
        // the picture that takes a longer rest, so working near the top of
        // the computer's screen does not call it.
        let at_edge = at.is_some_and(|at| {
            area.x_range().contains(at.x) && at.y >= area.top() && at.y < area.top() + BAR_REACH
        });
        if self
            .bar_closed_at
            .is_some_and(|at| now.duration_since(at) >= BAND_KEPT)
        {
            self.bar_band = None;
        }
        let in_band = at.is_some_and(|at| self.bar_band.is_some_and(|band| band.contains(at)));
        let at_top = at_edge || in_band;
        let rest = if at_edge { BAR_REST } else { BAR_BAND_REST };
        if at_top {
            self.at_top_since.get_or_insert(now);
        } else {
            self.at_top_since = None;
        }
        // A pointer on its way to the tabs passes through without opening
        // it.
        let rested = self
            .at_top_since
            .is_some_and(|t| now.duration_since(t) >= rest);
        if at_top && !rested {
            ctx.request_repaint_after(rest);
        }
        let first = self.bar_until.is_some_and(|t| now < t);
        if let Some(until) = self.bar_until.filter(|_| first) {
            ctx.request_repaint_after(until - now);
        }
        let menu = self.bar_open && egui::Popup::is_any_open(ctx);
        let was = self.bar_open;
        self.bar_open = on_bar || rested || menu || first || self.bar_keys;
        if was && !self.bar_open {
            self.bar_closed_at = Some(now);
        } else if self.bar_open {
            self.bar_closed_at = None;
        }
        self.bar_open
    }

    /// While the bar is closed and the pointer is on the picture: a quiet
    /// handle at its top middle, which opens the bar when clicked or
    /// rested on. Never while keys are captured or the mouse is locked:
    /// then the picture is all there is.
    fn bar_handle(&mut self, ui: &mut Ui, area: Rect) {
        let ctx = ui.ctx().clone();
        let over = ctx.pointer_hover_pos().is_some_and(|at| area.contains(at));
        // Not over a banner either: it says what to do there.
        if !over || self.capture || !self.pictured || !self.live() {
            return;
        }
        // At the picture's middle, which a wide window leaves to one side.
        let middle = self.fitted(area, ctx.pixels_per_point()).center().x;
        let pill = Rect::from_center_size(
            pos2(middle, area.top() + space::S2 + HANDLE.y / 2.0),
            HANDLE,
        );
        // A target bigger than what is drawn, 12 above and below it.
        let target = pill.expand2(vec2(space::S3, space::S3));
        self.handle_rect = Some(target);
        let r = ui.interact(
            target,
            Id::unique(("screen-bar-handle", self.id)),
            Sense::click(),
        );
        let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
        let ink = if r.hovered() {
            Color32::WHITE.gamma_multiply(0.85)
        } else {
            Color32::WHITE.gamma_multiply(0.45)
        };
        // A dark edge, so it shows on a white picture too.
        ui.painter().rect(
            pill,
            CornerRadius::same((HANDLE.y / 2.0) as u8),
            ink,
            Stroke::new(size::BORDER, Color32::BLACK.gamma_multiply(0.35)),
            StrokeKind::Outside,
        );
        widgets::tooltip(ui, &r, "Session Bar", &[]);
        if r.clicked() {
            self.bar_until = Some(Instant::now() + BAR_FIRST);
        }
    }

    /// Once the pointer is done with the bar (a button pressed, a menu
    /// closed), the keyboard is the picture's again, as it was: a press on
    /// a button takes the focus, and what was typed next went nowhere until
    /// the picture was clicked. A bar opened from the keyboard keeps it,
    /// and so does a question the press led to.
    fn give_keys_back(&mut self, ctx: &egui::Context) {
        let menu = egui::Popup::is_any_open(ctx);
        let pressed = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|at| self.bar_rect.is_some_and(|bar| bar.contains(at)))
        });
        self.bar_used |= pressed || (menu && self.bar_open);
        let down = ctx.input(|i| i.pointer.any_down() || i.pointer.any_released());
        if self.bar_keys {
            self.bar_used = false;
        } else if self.bar_used && !menu && !down && self.asking_main.is_none() {
            self.bar_used = false;
            ctx.memory_mut(|m| m.request_focus(self.widget()));
        }
    }

    /// The bar that floats over a screen shown alone, as the viewer's
    /// Session Bar does: how the link is doing, then what can be done with
    /// it, Disconnect last and apart. The tab already says the name and
    /// the state. Returns what was asked and where the bar is, for the
    /// pointer.
    pub fn hover_bar(&mut self, ui: &mut Ui, area: Rect) -> (Option<Act>, Option<Rect>) {
        // Dark in both themes, with its menus, as the picture's room is.
        let ctx = ui.ctx().clone();
        theme::over_a_screen(&ctx, || self.draw_bar(ui, area))
    }

    fn draw_bar(&mut self, ui: &mut Ui, area: Rect) -> (Option<Act>, Option<Rect>) {
        use pace_brand::bar as B;
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        self.handle_rect = None;
        // Opened from the keyboard: Escape, or the shortcut again, gives
        // the keys back to the picture.
        if self.bar_keys
            && !egui::Popup::is_any_open(&ctx)
            && ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    || i.consume_key(
                        egui::Modifiers::CTRL | egui::Modifiers::ALT | egui::Modifiers::SHIFT,
                        egui::Key::M,
                    )
            })
        {
            self.toggle_bar_keys();
        }
        self.give_keys_back(&ctx);
        let open = self.bar_wanted(&ctx, area);
        // It arrives from the picture's top edge, traveling its last 4
        // points down, and leaves with a fade (brand/README.md, "Motion").
        let fade = theme::animate(
            &ctx,
            Id::unique(("screen-bar", self.id)),
            open,
            theme::Motion::Enter,
        );
        let travel = if open {
            -(1.0 - fade) * widgets::kit_rise()
        } else {
            0.0
        };
        if fade <= 0.0 {
            self.bar_rect = None;
            self.bar_handle(ui, area);
            return (None, None);
        }
        let dropped = self.dropped();
        // The Monitors menu: a choice of monitors, a screen this size, or
        // the privacy screen (each said even where the computer cannot).
        // A guest chooses nothing of what the picture shows, and its
        // session stays in this tab.
        let guest = self.guest.is_some();
        let choosable = !guest && self.monitors.as_ref().is_some_and(|m| m.has_menu());
        // What leads the bar: the Meter and the delay, or the state's word.
        let delay = self.delay_words();
        let lead = match (self.meter(), &delay) {
            (Some((bars, _)), Some(words)) => Lead::Meter(bars, words.clone()),
            // Live, before the first measure: the Meter's place, unlit,
            // never a status word in the delay's slot.
            _ if self.live() => Lead::Meter(0, "\u{2013} ms".to_owned()),
            _ => Lead::Word(self.status().1),
        };
        let lead_w = match &lead {
            Lead::Meter(_, words) => {
                METER_W
                    + space::S2
                    + widgets::galley(ui, words, Type::Code, Color32::PLACEHOLDER)
                        .size()
                        .x
                        .max(widgets::delay_width(ui))
            }
            Lead::Word(word) => {
                widgets::galley(ui, *word, Type::Status, Color32::PLACEHOLDER)
                    .size()
                    .x
            }
        };
        // The picture's state beside the Meter, while it lasts. Its place
        // is kept while there is none: the bar is centered, so a mark that
        // came or went would move every button under a pointer on its way
        // to one, just as the connection turns bad.
        let state = self.state_shown().map(|(state, _)| state.clone());
        let lead_w = size::LAMP + space::S2 + lead_w + space::S1 + size::ICON;
        let step = B::BUTTON + B::GAP;
        // Guests watching this computer, for its owner to see at once.
        let chip = pace_client::guest_chip(self.here.clone());
        let chip_w = if chip.is_empty() {
            0.0
        } else {
            widgets::galley(ui, &chip, Type::Status, Color32::PLACEHOLDER)
                .size()
                .x
                + space::S2 * 2.0
                + space::S1
        };
        // The game controllers connected here, while there are some.
        let pads = crate::pads::connected();
        let has_stats = self.live() && self.stats.is_some();
        // Full Screen, Pop Out, Capture Keys, Mute, Picture and More, less
        // what this session has none of.
        let buttons = 6 + usize::from(choosable) + usize::from(pads > 0) + usize::from(has_stats)
            - 2 * usize::from(guest)
            - usize::from(!self.types())
            - usize::from(self.second_screen);
        let rule = B::DIVIDER_GAP * 2.0 + size::BORDER;
        let ends = 1 + usize::from(dropped);
        let width = B::PADDING * 2.0
            + B::DELAY_INSET * 2.0
            + lead_w
            + chip_w
            + rule * 2.0
            + step * (buttons + ends) as f32
            - B::GAP * 2.0;
        let width = width.min(area.width() - space::S4);
        // Over the picture's middle, kept inside the tab.
        let middle = self.fitted(area, ctx.pixels_per_point()).center().x;
        let left = (middle - width / 2.0).clamp(
            area.left() + space::S2,
            (area.right() - space::S2 - width).max(area.left()),
        );
        let bar = Rect::from_min_size(
            pos2(left, area.top() + space::S2 + travel),
            vec2(width, BAR_HEIGHT),
        );
        self.bar_rect = Some(bar);
        self.bar_band = Some(bar.expand(space::S2));
        // Takes the pointer, so nothing reaches the picture under it.
        ui.interact(
            bar,
            Id::unique(("screen-bar-ground", self.id)),
            Sense::click(),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(bar));
        child.set_clip_rect(bar.expand(space::S6));
        child.multiply_opacity(fade);
        child.painter().add(
            egui::Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(size::BORDER, p.border_strong))
                .corner_radius(corner(radius::BAR))
                .shadow(p.float_shadow(false))
                .paint(bar),
        );
        let mut act = None;
        let w = pace_client::bar_words();
        child.horizontal_centered(|ui| {
            // Every gap is its own here (`tokens::bar`).
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(B::PADDING + B::DELAY_INSET);
            let (dot, _) = ui.allocate_exact_size(Vec2::splat(size::LAMP), Sense::hover());
            let id = Id::unique(("screen-bar-lamp", self.id));
            widgets::paint_lamp_changing(ui, id, dot.center(), self.status().0);
            ui.add_space(space::S2);
            match &lead {
                Lead::Meter(bars, words) => {
                    // The Meter's word, the delay and the round trip, on
                    // hover: the bar keeps to the bars and the number.
                    let meter = widgets::meter(ui, *bars);
                    ui.add_space(space::S2);
                    let delay = widgets::delay(ui, words, p.text);
                    let said = self.meter_words();
                    widgets::tooltip(ui, &meter.union(delay), &said, &[]);
                }
                Lead::Word(word) => {
                    widgets::text(ui, *word, Type::Status, p.text);
                }
            }
            ui.add_space(space::S1);
            match &state {
                Some(state) => {
                    state_mark(ui, state, false, Sense::hover());
                }
                // The same room, to the spacing after it.
                None => {
                    ui.allocate_exact_size(Vec2::splat(size::ICON), Sense::hover());
                }
            }
            if !chip.is_empty() {
                ui.add_space(space::S1);
                widgets::status_chip(ui, &chip);
            }
            ui.add_space(B::DELAY_INSET);
            let rule = |ui: &mut Ui| {
                ui.add_space(B::DIVIDER_GAP);
                let (line, _) =
                    ui.allocate_exact_size(vec2(size::BORDER, B::DIVIDER), Sense::hover());
                ui.painter()
                    .rect_filled(line, CornerRadius::ZERO, p.border_strong);
                ui.add_space(B::DIVIDER_GAP);
            };
            rule(ui);
            ui.spacing_mut().item_spacing.x = B::GAP;
            // Opened from the keyboard: its first button takes the keys.
            let mut first: Option<egui::Response> = None;
            let full_label = if self.full_screen {
                "Exit Full Screen".to_owned()
            } else {
                pace_client::open_words().full_screen
            };
            if !guest {
                let full = bar_button(Icon::FullScreen, &full_label)
                    .keys(&["Ctrl", "Alt", "Shift", "F"])
                    .on(self.full_screen)
                    .show(ui);
                if full.clicked() {
                    act = Some(Act::PopOut { full: true });
                }
                first.get_or_insert(full);
            }
            if !guest
                && bar_button(Icon::External, &w.pop_out)
                    .keys(&["Ctrl", "Alt", "Shift", "B"])
                    .show(ui)
                    .clicked()
            {
                act = Some(Act::PopOut { full: false });
            }
            // A guest that may only watch has no keys to capture.
            if self.types()
                && bar_button(Icon::Keyboard, &w.capture_keys)
                    .keys(&["Ctrl", "Alt", "Shift", "G"])
                    .on(self.capture)
                    .show(ui)
                    .clicked()
            {
                self.toggle_capture();
            }
            // A second screen is sent no sound: nothing to mute.
            let sound = self.audio.sound();
            let (icon, label) = match &sound {
                Sound::Off(_) => (Icon::SoundOff, &w.mute),
                _ if self.muted => (Icon::SoundOff, &w.unmute),
                _ => (Icon::Sound, &w.mute),
            };
            if !self.second_screen
                && bar_button(icon, label)
                    .keys(&["Ctrl", "Alt", "Shift", "S"])
                    .on(self.muted && !matches!(sound, Sound::Off(_)))
                    .show(ui)
                    .clicked()
            {
                self.toggle_mute();
            }
            if choosable {
                // Stays on while the picture is an added screen.
                let button = bar_button(Icon::Monitors, &w.monitors)
                    .on(self.added_status().is_some())
                    .show(ui);
                // Taller than the window at a larger Text Size: it scrolls.
                let anchor = button.rect;
                widgets::menu(&button)
                    .show(|ui| widgets::menu_fits(ui, anchor, |ui| self.monitors_menu(ui)));
            }
            // What the picture favors, one press from the bar, as the
            // phones have it.
            let button = bar_button(Icon::Settings, &w.picture).show(ui);
            let anchor = button.rect;
            widgets::menu(&button)
                .show(|ui| widgets::menu_fits(ui, anchor, |ui| self.picture_menu(ui, area)));
            // The game controllers connected here, as the window's bar
            // and the phones show them: only while there are some.
            if pads > 0 {
                let label = match pads {
                    1 => "1 Controller Connected".to_owned(),
                    n => format!("{n} Controllers Connected"),
                };
                bar_button(Icon::Controller, &label).show(ui);
            }
            if has_stats {
                let stats_btn = bar_button(Icon::Statistics, &w.statistics).show(ui);
                // Stays open on its own Copy for AI, which reads Copied.
                widgets::menu(&stats_btn)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        widgets::menu_fits(ui, stats_btn.rect, |ui| self.statistics_menu(ui))
                    });
            }
            let more = bar_button(Icon::More, &w.more).show(ui);
            widgets::menu(&more).show(|ui| {
                if widgets::menu_fits(ui, more.rect, |ui| self.more_menu(ui)) {
                    act = Some(Act::Guests);
                    self.bar_used = false;
                }
            });
            if self.bar_focus_due {
                self.bar_focus_due = false;
                match first {
                    Some(first) => first.request_focus(),
                    // A guest's bar: Tab reaches its buttons.
                    None => ui.memory_mut(|m| m.surrender_focus(self.widget())),
                }
            }
            // Set apart: what ends the session.
            // The last button's gap is not the rule's.
            ui.add_space(-B::GAP);
            ui.spacing_mut().item_spacing.x = 0.0;
            rule(ui);
            ui.spacing_mut().item_spacing.x = B::GAP;
            if dropped && bar_button(Icon::Refresh, &w.reconnect).show(ui).clicked() {
                act = self.reconnect();
            }
            if bar_button(Icon::Leave, &w.disconnect)
                .keys(&["Ctrl", "Alt", "Shift", "Q"])
                .show(ui)
                .clicked()
            {
                act = Some(Act::Disconnect);
            }
        });
        (act, Some(bar))
    }

    /// A tile's label, right above its picture: the lamp and the name,
    /// and while the pointer is on the tile, Show Alone, Reconnect and
    /// Disconnect at its right.
    pub fn caption(&mut self, ui: &mut Ui, rect: Rect, hovered: bool) -> Option<Act> {
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        let (lamp, word) = self.status();
        let c = pos2(rect.left() + space::S1 + size::LAMP / 2.0, rect.center().y);
        widgets::paint_lamp_at(ui, c, lamp);
        let g = widgets::galley(ui, &self.shown, Type::Status, p.text);
        let name_x = c.x + size::LAMP / 2.0 + space::S2;
        ui.painter().galley(
            pos2(name_x, rect.center().y - g.size().y / 2.0),
            g.clone(),
            p.text,
        );
        // The state's word only while it is not the usual one; on an
        // added screen, that it is one.
        let said = if lamp != widgets::Lamp::Live {
            Some(word)
        } else {
            self.added_status()
        };
        if let Some(word) = said {
            let w = widgets::galley(ui, word, Type::Small, p.muted);
            ui.painter().galley(
                pos2(
                    name_x + g.size().x + space::S2,
                    rect.center().y - w.size().y / 2.0,
                ),
                w,
                p.muted,
            );
        }
        if !hovered {
            return None;
        }
        let side = space::S6;
        let mut act = None;
        let w = pace_client::bar_words();
        let mut right = rect.right();
        let mut slot = |ui: &mut Ui, icon: Icon, name: &str, keys: &[&str]| {
            let r = Rect::from_center_size(
                pos2(right - side / 2.0, rect.center().y),
                egui::Vec2::splat(side),
            );
            right -= side + space::S1;
            let id = Id::unique(("tile-action", self.id, name));
            let response = ui.interact(r, id, Sense::click());
            IconButton::new(icon, name)
                .keys(keys)
                .paint(ui, r, &response);
            response.clicked()
        };
        if slot(
            ui,
            Icon::Leave,
            &w.disconnect,
            &["Ctrl", "Alt", "Shift", "Q"],
        ) {
            act = Some(Act::Disconnect);
        }
        let dropped = !matches!(self.link, Link::Up | Link::Connecting);
        let again = dropped && slot(ui, Icon::Refresh, &w.reconnect, &[]);
        if slot(ui, Icon::Tabs, &pace_client::open_words().show_alone, &[]) {
            act = Some(Act::ShowAlone);
        }
        if again {
            act = self.reconnect().or(act);
        }
        act
    }

    /// The computer's screens, by what a choice does to it: its own
    /// monitors, which change nothing there, and a screen to add. One row
    /// is checked, the one the picture shows.
    fn monitors_menu(&mut self, ui: &mut Ui) {
        let Some(list) = self.monitors.clone() else {
            return;
        };
        let width = widgets::screen_menu_width(ui.ctx());
        ui.set_min_width(width);
        ui.set_max_width(width);
        let os = self
            .session
            .as_ref()
            .map(|s| s.host_os())
            .unwrap_or_default();
        let menu = monitors::screen_menu(&self.shown, &os, &list, self.second_screen);
        let fixed = list.chosen_on_host && list.shown != Shown::Fitted;
        if menu.tiles.len() > 1 {
            let picked = widgets::monitor_map(ui, &menu.tiles, (menu.map_width, menu.map_height));
            if let (Some(id), false) = (picked, fixed) {
                if let Some(session) = &self.session {
                    session.choose_monitor(Shown::Monitor(id));
                }
                ui.close();
            }
            widgets::menu_divider(ui);
        }
        // The computer's own: every monitor it lists, even one alone
        // (the way back from a screen added for this one).
        let mut own = list.choices();
        if own.is_empty() && list.shown == Shown::Fitted {
            own.push(Shown::All);
        }
        // All Monitors first: the computer exactly as it is set up.
        if own.last() == Some(&Shown::All) {
            own.rotate_right(1);
        }
        widgets::menu_group_heading(ui, &menu.own_heading);
        widgets::menu_heading_hint(ui, &menu.own_hint);
        for choice in own {
            let (label, size) = match &choice {
                Shown::All if list.monitors.is_empty() => {
                    ("Its Own Screen".to_owned(), String::new())
                }
                _ => (
                    monitors::label(&list, &choice),
                    monitors::size(&list, &choice),
                ),
            };
            let row = MenuRow::new(&label)
                .value(&size)
                .check(choice == list.shown)
                .disabled_because(fixed, "It was chosen on the computer itself.");
            if widgets::menu_row(ui, row).clicked() {
                if let Some(session) = &self.session {
                    session.choose_monitor(choice.clone());
                }
                ui.close();
            }
        }
        if !menu.add_rows.is_empty() {
            widgets::menu_divider(ui);
            widgets::menu_group_heading(ui, &menu.add_heading);
            widgets::menu_heading_hint(ui, &menu.add_hint);
            for join in &menu.add_rows {
                let why = if join.why_not.is_empty() {
                    &menu.add_hint
                } else {
                    &join.why_not
                };
                let row = MenuRow::new(&join.label)
                    .check(join.chosen)
                    .disabled_because(!join.can, why);
                if widgets::menu_row(ui, row).clicked() {
                    if join.acts
                        && let Some(session) = &self.session
                    {
                        session.add_screen(join.way);
                    }
                    ui.close();
                }
                widgets::menu_hint(
                    ui,
                    if join.why_not.is_empty() {
                        &join.hint
                    } else {
                        &join.why_not
                    },
                );
            }
        }
        if list.choosable() {
            widgets::menu_divider(ui);
            let keys = ["Ctrl", "Alt", "Shift", "N"];
            if widgets::menu_row(
                ui,
                MenuRow::new(&pace_client::bar_words().next_monitor)
                    .check(false)
                    .keys(&keys),
            )
            .clicked()
            {
                self.next_monitor();
                ui.close();
            }
        }
        if let Some(privacy) = &list.privacy {
            widgets::menu_divider(ui);
            let why = monitors::why_not(Some(&privacy.can));
            let row = MenuRow::new(&menu.privacy)
                .check(privacy.on)
                .disabled_because(!privacy.on && !privacy.can.is_yes(), &why);
            if widgets::menu_row(ui, row).clicked() {
                if let Some(session) = &self.session {
                    session.set_privacy(!privacy.on);
                }
                ui.close();
            }
            if why.is_empty() || privacy.on {
                widgets::menu_hint(ui, &menu.privacy_hint);
            } else {
                widgets::menu_hint(ui, &why);
            }
        }
        if let Some(one) = &list.one_screen {
            widgets::menu_divider(ui);
            let why = monitors::why_not(Some(&one.can));
            let sized = one.sized || one.sized_note.is_some();
            let row = MenuRow::new(&menu.one_screen)
                .check(one.on)
                .disabled_because(!one.on && !one.can.is_yes(), &why);
            if widgets::menu_row(ui, row).clicked() {
                if let Some(session) = &self.session {
                    session.set_one_screen(!one.on, sized);
                }
                ui.close();
            }
            if why.is_empty() || one.on {
                widgets::menu_hint(ui, &menu.one_screen_hint);
            } else {
                widgets::menu_hint(ui, &why);
            }
            let row = MenuRow::new(&menu.one_screen_sized)
                .check(one.on && sized)
                .disabled_because(!one.on, "Turn on One Screen While Connected first.");
            if widgets::menu_row(ui, row).clicked() {
                if let Some(session) = &self.session {
                    session.set_one_screen(true, !sized);
                }
                ui.close();
            }
            match one.sized_note.as_deref() {
                Some(note) if one.on => widgets::menu_hint(
                    ui,
                    &if one.sized {
                        format!("Sized to {note}.")
                    } else {
                        monitors::sentence(note)
                    },
                ),
                _ => widgets::menu_hint(ui, &menu.one_screen_sized_hint),
            };
        }
    }

    /// More: Ctrl+Alt+Del, the clipboard, who else is here, and how the
    /// stream is doing. Returns whether Guests was chosen.
    fn more_menu(&mut self, ui: &mut Ui) -> bool {
        let p = theme::palette(ui.ctx());
        let mut guests = false;
        let guest = self.guest.is_some();
        let w = pace_client::bar_words();
        // What a guest may do here, as its owner has it now, in place of
        // what a guest never has.
        if guest {
            if let Some(seat) = self.session.as_ref().and_then(|s| s.guest_seat()) {
                ui.horizontal(|ui| {
                    ui.add_space(space::S3);
                    widgets::text(ui, &seat.label, Type::Small, p.text);
                    ui.add_space(space::S3);
                });
                ui.horizontal(|ui| {
                    ui.add_space(space::S3);
                    ui.vertical(|ui| {
                        ui.set_max_width(260.0);
                        widgets::text(ui, &seat.detail, Type::Small, p.muted);
                    });
                    ui.add_space(space::S3);
                });
            }
        } else {
            let keys = ["Ctrl", "Alt", "End"];
            let row = MenuRow::new(&w.ctrl_alt_del)
                .keys(&keys)
                .disabled_because(!self.live(), &w.not_connected);
            if widgets::menu_row(ui, row).clicked() {
                self.ctrl_alt_del();
                ui.close();
            }
            // Rows that act, then the ones that turn something on, after a
            // divider (the kit's Menu): the icon place holds only checks.
            if widgets::menu_row(ui, MenuRow::new(&w.invite_guest)).clicked() {
                guests = true;
                ui.close();
            }
            widgets::menu_divider(ui);
            let keys = ["Ctrl", "Alt", "Shift", "R"];
            let row = MenuRow::new(&w.lock_mouse)
                .keys(&keys)
                .check(self.mouse_locked)
                .disabled_because(!self.live(), &w.not_connected);
            if widgets::menu_row(ui, row).clicked() {
                self.toggle_mouse_lock();
                ui.close();
            }
            let there = self.allowed.map(|(clipboard, _)| clipboard);
            let clipboard = pace_client::switch_words(pace_client::SessionSwitch::Clipboard {
                host: self.shown.clone(),
                on: self.shares,
                there,
            });
            if widgets::menu_row(ui, MenuRow::new(&clipboard.label).check(self.shares)).clicked() {
                // For this session only: Settings decide the next.
                self.shares = !self.shares;
                self.known = None;
                if let Some(lines) = self
                    .session
                    .as_ref()
                    .map(|s| s.share_clipboard_here(self.shares))
                {
                    self.say(lines);
                }
                ui.close();
            }
            widgets::menu_hint(ui, &clipboard.hint);
            // Only a Linux computer or a Mac plays a microphone into its
            // programs: elsewhere the row isn't offered at all.
            let takes = self
                .session
                .as_ref()
                .is_some_and(|s| pace_client::takes_microphone(s.host_os()));
            if takes {
                let row = MenuRow::new(&w.use_microphone)
                    .check(self.audio.microphone_wanted())
                    .disabled_because(!self.live(), &w.not_connected);
                if widgets::menu_row(ui, row).clicked() {
                    if let Some(why) = self.audio.toggle_microphone() {
                        self.say(vec![why]);
                    }
                    ui.close();
                }
            }
        }
        // On a touchscreen: the trackpad, the touch controller and its
        // layout.
        self.touch_rows(ui);
        // Here Now: the other devices that have this computer open, and
        // a way to end their sessions (one left open in another room).
        if self.live() && !self.here.is_empty() {
            widgets::menu_divider(ui);
            // A group's heading and its lines, where the other rows' labels
            // start.
            widgets::menu_group_heading(ui, &w.here_now);
            for other in &self.here {
                ui.horizontal(|ui| {
                    ui.add_space(space::S2 + size::ICON + space::S2);
                    // A guest's name is its own word: always "Guest" first.
                    let name = pace_client::here_name(other.clone(), guest);
                    widgets::text(ui, &name, Type::Small, p.text);
                    ui.add_space(space::S3);
                });
            }
            // The person's own other devices: never a guest's to ask, and
            // a guest is removed under Guests, with its invite.
            if !guest
                && self.here.iter().any(|other| !other.guest)
                && widgets::menu_row(ui, MenuRow::new(&w.disconnect_others)).clicked()
            {
                if let Some(lines) = self.session.as_ref().map(|s| s.disconnect_others()) {
                    self.say(lines);
                }
                ui.close();
            }
        }
        guests
    }

    /// What this computer's picture favors, remembered for it: the core's
    /// presets, each with what it is for and what it gives and gives up;
    /// then how a picture smaller than `area` is drawn. One larger is
    /// fitted into it either way, so there is nothing to choose.
    fn picture_menu(&mut self, ui: &mut Ui, area: Rect) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let now = session.picture_preset();
        for info in &session.picture_presets() {
            let row = MenuRow::new(&info.name).check(info.preset == now);
            if widgets::menu_described(ui, row, &info.says) {
                self.choose_preset(info.preset);
                ui.close();
            }
        }
        let room = area.size() * ui.ctx().pixels_per_point();
        if self.full[0] as f32 >= room.x || self.full[1] as f32 >= room.y {
            return;
        }
        widgets::menu_divider(ui);
        for size in [monitors::PictureSize::Fit, monitors::PictureSize::Actual] {
            let on = (size == monitors::PictureSize::Fit) == self.filled;
            if widgets::menu_row(ui, MenuRow::new(size.label()).check(on)).clicked() {
                self.choose_size(size);
                ui.close();
            }
        }
    }

    /// Statistics, under its button: the core's facts, one to a line, why
    /// the picture is less than it could be while it is, and Keep in View.
    fn statistics_menu(&mut self, ui: &mut Ui) {
        let p = theme::palette(ui.ctx());
        if !self.live() {
            return;
        }
        // Its longest fact on one line: "1920 × 1080 of 3840 × 2160".
        ui.set_min_width(300.0);
        ui.add_space(space::S1);
        ui.spacing_mut().item_spacing.y = space::S1;
        // A fact is read, not pressed: a line of text tall.
        let press = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 0.0);
        for fact in &self.statistics.facts {
            ui.horizontal(|ui| {
                ui.add_space(space::S3);
                widgets::text(ui, &fact.name, Type::Small, p.muted);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(space::S3);
                    let set = if fact.number { Type::Code } else { Type::Small };
                    widgets::text(ui, &fact.value, set, p.text);
                });
            });
        }
        let state = self.picture_state.iter();
        let state = state.flat_map(|s| [(&s.title, p.text), (&s.detail, p.muted)]);
        let notes = self.statistics.notes.iter().map(|note| (note, p.muted));
        for (words, ink) in state.chain(notes) {
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(space::S3 as i8, 0))
                .show(ui, |ui| {
                    ui.set_max_width(ui.available_width().max(300.0));
                    widgets::text(ui, words, Type::Small, ink);
                });
        }
        ui.spacing_mut().interact_size.y = press;
        let Some(session) = self.session.clone() else {
            return;
        };
        widgets::menu_divider(ui);
        let kept = session.statistics_kept();
        let row = MenuRow::new(&pace_client::bar_words().keep_statistics).check(kept);
        if widgets::menu_row(ui, row).clicked() {
            session.set_statistics_kept(!kept);
        }
        // How it goes, for an assistant or a bug report.
        ui.horizontal(|ui| {
            ui.add_space(space::S3);
            let id = Id::unique(("statistics-for-ai", self.id));
            widgets::copy_for_ai(ui, id, || session.for_ai());
        });
        ui.add_space(space::S1);
    }

    /// Statistics' one line at the top left of `area`, while Keep in View
    /// is on: in a game, how it goes without a hand off the controls. It
    /// takes no pointer, and it changes once a second, so it draws no
    /// frame of its own.
    fn kept_statistics(&self, ui: &Ui, area: Rect) {
        let kept = self.session.as_ref().is_some_and(|s| s.statistics_kept());
        if !kept || !self.live() || self.statistics.brief.is_empty() {
            return;
        }
        let p = theme::palette(ui.ctx());
        let g = widgets::galley(ui, &self.statistics.brief, Type::Code, p.text);
        let rect = Rect::from_min_size(
            area.min + Vec2::splat(space::S2),
            vec2(g.size().x + space::S2 * 2.0, size::CONTROL_INLINE),
        );
        ui.painter()
            .rect_filled(rect, corner(radius::KEY), p.surface.gamma_multiply(0.85));
        let at = pos2(rect.left() + space::S2, rect.center().y - g.size().y / 2.0);
        ui.painter().galley(at, g, p.text);
    }
}

/// A panel in the middle of `area`: a title, a sentence, Copy for AI where
/// something went wrong (`for_ai`, its text), and buttons.
pub(super) fn panel(
    ui: &mut Ui,
    area: Rect,
    title: &str,
    body: &str,
    for_ai: Option<&str>,
    buttons: &[(&str, Act, bool)],
) -> Option<Act> {
    let ctx = ui.ctx().clone();
    let p = theme::palette(&ctx);
    let width = (area.width() - space::S8).clamp(160.0, 440.0);
    let pad = space::S5;
    let inner = width - pad * 2.0;
    let title_h = widgets::wrapped_height(ui, title, Type::Heading, inner);
    let body_h = if body.is_empty() {
        0.0
    } else {
        widgets::wrapped_height(ui, body, Type::Body, inner) + space::S2
    };
    let buttons_h = if buttons.is_empty() {
        0.0
    } else {
        theme::density(&ctx).control + space::S4
    };
    // The inline Copy, as tall as its words' line (`Button::inline`).
    let copy_h = if for_ai.is_some() {
        size::CONTROL_INLINE + space::S2
    } else {
        0.0
    };
    let height = (pad * 2.0 + title_h + body_h + copy_h + buttons_h).min(area.height() - space::S2);
    let rect = Rect::from_center_size(area.center(), vec2(width, height));
    ui.painter()
        .add(p.float_shadow(false).as_shape(rect, corner(radius::SHEET)));
    ui.painter().rect(
        rect,
        corner(radius::SHEET),
        p.surface,
        Stroke::new(size::BORDER, p.float_border()),
        StrokeKind::Inside,
    );
    let mut act = None;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(pad)));
    child.set_clip_rect(rect);
    child.spacing_mut().item_spacing.y = space::S2;
    widgets::text(&mut child, title, Type::Heading, p.text);
    if !body.is_empty() {
        widgets::text(&mut child, body, Type::Body, p.muted);
    }
    if let Some(text) = for_ai {
        widgets::copy_for_ai(&mut child, Id::unique(("copy-for-ai", title)), || {
            text.to_owned()
        });
    }
    if !buttons.is_empty() {
        child.add_space(space::S2);
        child.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S2;
            for (label, what, primary) in buttons {
                let button = if *primary {
                    Button::primary(label)
                } else {
                    Button::secondary(label)
                };
                if button.show(ui).clicked() {
                    act = Some(*what);
                }
            }
        });
    }
    act
}

/// The spinner and a line, the detail line beneath (its place kept while it
/// is empty, so nothing moves when it comes or goes), and with `cancel`
/// the way out, Cancel (docs/journeys.md, "Opening a Computer"): in the
/// middle of `area`. Whether Cancel was pressed.
fn waiting(ui: &mut Ui, area: Rect, title: &str, body: &str, cancel: bool) -> bool {
    let ctx = ui.ctx().clone();
    let g = widgets::galley(ui, title, Type::Label, Color32::from_gray(230));
    let body_color = Color32::from_gray(175);
    let max_w = (area.width() - space::S8).clamp(160.0, 440.0);
    let body_galley = {
        let job = egui::text::LayoutJob::simple(
            body.to_owned(),
            theme::font(&ctx, Type::Small),
            body_color,
            max_w,
        );
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let side = size::LAMP + space::S2;
    let title_h = g.size().y;
    let row_h = title_h.max(side);
    let width = side + space::S3 + g.size().x;
    // One line's height at least, empty or not.
    let line_h = theme::font(&ctx, Type::Small).size * 1.3;
    let body_h = body_galley.size().y.max(line_h);
    let button = Button::secondary("Cancel");
    let button_h = if cancel {
        space::S4 + theme::density(&ctx).control
    } else {
        0.0
    };
    let total_h = row_h + space::S2 + body_h + button_h;
    let top_y = area.center().y - total_h / 2.0;
    let left = area.center().x - width / 2.0;
    let cy = top_y + row_h / 2.0;
    widgets::paint_spinner(
        ui.painter(),
        &ctx,
        Rect::from_center_size(pos2(left + side / 2.0, cy), egui::Vec2::splat(side)),
        Color32::from_gray(200),
    );
    ui.painter().galley(
        pos2(left + side + space::S3, cy - title_h / 2.0),
        g,
        Color32::from_gray(230),
    );
    let by = top_y + row_h + space::S2;
    if !body.is_empty() {
        let bx = area.center().x - body_galley.size().x / 2.0;
        ui.painter().galley(pos2(bx, by), body_galley, body_color);
    }
    if !cancel {
        return false;
    }
    let bw = button.width(ui);
    let at = Rect::from_min_size(
        pos2(area.center().x - bw / 2.0, by + body_h + space::S4),
        vec2(bw, theme::density(&ctx).control),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(at));
    button.show(&mut child).clicked()
}

/// Where a file dragged over a picture goes: the picture outlined in the
/// accent, and the words in a chip at its middle.
fn drop_target(ui: &mut Ui, picture: Rect, words: &str) {
    let p = theme::palette(ui.ctx());
    ui.painter().rect_filled(
        picture,
        CornerRadius::ZERO,
        Color32::BLACK.gamma_multiply(0.35),
    );
    ui.painter().rect_stroke(
        picture.shrink(space::S1),
        corner(radius::PANEL),
        Stroke::new(2.0, p.accent),
        StrokeKind::Inside,
    );
    let g = widgets::galley(ui, words, Type::Label, p.text);
    let chip = Rect::from_center_size(
        picture.center(),
        g.size() + vec2(space::S4 * 2.0, space::S3 * 2.0),
    );
    ui.painter().add(
        egui::Frame::new()
            .fill(p.surface)
            .stroke(Stroke::new(size::BORDER, p.border_strong))
            .corner_radius(corner(radius::PANEL))
            .shadow(p.float_shadow(false))
            .paint(chip),
    );
    ui.painter()
        .galley(chip.center() - g.size() / 2.0, g, p.text);
}

/// A session's banner across the top of `area` (`pace_client`'s, while it
/// reconnects or hears nothing): its words, and its buttons in the core's
/// order, Disconnect first (Quiet) and the main step last, at the right.
/// What was pressed.
fn reconnect_banner(
    ui: &mut Ui,
    area: Rect,
    banner: &pace_client::ReconnectingBanner,
    attempting: bool,
) -> Option<SessionAct> {
    let width = (area.width() - space::S4).clamp(160.0, 680.0);
    let rect = Rect::from_min_size(
        pos2(area.center().x - width / 2.0, area.top() + space::S2),
        vec2(width, area.height() - space::S4),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    child.set_clip_rect(area);
    // While an attempt runs, Reconnect Now is busy: its words, the one
    // spinner, no press.
    fn button<'a>(
        b: &'a pace_client::SessionButton,
        attempting: &'a str,
        busy: bool,
    ) -> Button<'a> {
        if b.act == SessionAct::Close {
            return Button::quiet(&b.label);
        }
        Button::secondary(&b.label).busy(busy && b.act == SessionAct::ReconnectNow, attempting)
    }
    let button = |b| button(b, &banner.attempting, attempting);
    let widths: f32 = banner
        .buttons
        .iter()
        .map(|b| button(b).width(&child) + space::S2)
        .sum::<f32>();
    let mut choice = None;
    widgets::banner_with_button(
        &mut child,
        widgets::Tone::Attention,
        &banner.title,
        &banner.body,
        false,
        Some(widths),
        |ui| {
            // Right to left: the last at the far right.
            for b in banner.buttons.iter().rev() {
                if button(b).show(ui).clicked() {
                    choice = Some(b.act);
                }
            }
            choice.is_some()
        },
    );
    choice
}

impl Screen {
    /// The picture's state, while it is less than it could be and the
    /// session is live, and whether its label shows now, as it begins.
    fn state_shown(&self) -> Option<(&pace_client::PictureState, bool)> {
        let state = self.picture_state.as_ref().filter(|_| self.live())?;
        let cue = self
            .state_cue_until
            .is_some_and(|until| Instant::now() < until);
        Some((state, cue))
    }
}

/// How wide a picture state's mark is: the gauge, and its label beside it
/// while it begins.
fn state_mark_width(ui: &Ui, state: &pace_client::PictureState, cue: bool) -> f32 {
    size::ICON
        + if cue {
            space::S1
                + widgets::galley(ui, &state.label, Type::Status, Color32::PLACEHOLDER)
                    .size()
                    .x
        } else {
            0.0
        }
}

/// A picture state's mark (brand/README.md, "Picture State"): the gauge in
/// amber, its label beside it while it begins, and what it means under the
/// pointer.
fn state_mark(
    ui: &mut Ui,
    state: &pace_client::PictureState,
    cue: bool,
    sense: Sense,
) -> egui::Response {
    let p = theme::palette(ui.ctx());
    let w = state_mark_width(ui, state, cue);
    let (rect, response) = ui.allocate_exact_size(vec2(w, size::ICON), sense);
    widgets::draw_icon(
        ui.painter(),
        Icon::Gauge,
        Rect::from_min_size(rect.min, Vec2::splat(size::ICON)),
        p.warning,
    );
    if cue {
        let g = widgets::galley(ui, &state.label, Type::Status, p.text);
        let at = pos2(
            rect.left() + size::ICON + space::S1,
            rect.center().y - g.size().y / 2.0,
        );
        ui.painter().galley(at, g, p.text);
    }
    let said = format!("{}\n{}", state.title, state.detail);
    widgets::tooltip(ui, &response, &said, &[]);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
    response
}

/// The picture state's chip at the top right of `area`, 8 from its edges,
/// on the bar's surface: where the bar's mark is while the bar is away.
/// Not where it would lie over the open `bar`, in a narrow window.
/// Over the picture, it takes the pointer (for its words) and a click,
/// which opens the bar: whether it was clicked.
fn state_chip(
    ui: &mut Ui,
    area: Rect,
    state: &pace_client::PictureState,
    cue: bool,
    bar: Option<Rect>,
) -> Option<(Rect, bool)> {
    let p = theme::palette(ui.ctx());
    let pad = space::S2;
    let w = state_mark_width(ui, state, cue) + pad * 2.0;
    let h = size::CONTROL_INLINE;
    let rect = Rect::from_min_size(
        pos2(area.right() - space::S2 - w, area.top() + space::S2),
        vec2(w, h),
    );
    if !area.contains_rect(rect) || bar.is_some_and(|bar| bar.intersects(rect)) {
        return None;
    }
    ui.painter().add(
        egui::Frame::new()
            .fill(p.surface)
            .stroke(Stroke::new(size::BORDER, p.border_strong))
            .corner_radius(CornerRadius::same((h / 2.0) as u8))
            .shadow(p.float_shadow(false))
            .paint(rect),
    );
    let mut inside = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(pad, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let chip = ui.interact(rect, ui.scope_id().with("state-chip"), Sense::click());
    let mark = state_mark(&mut inside, state, cue, Sense::hover());
    if chip.hovered() && !mark.hovered() {
        let said = format!("{}\n{}", state.title, state.detail);
        widgets::tooltip(ui, &chip, &said, &[]);
    }
    let clicked = chip
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked();
    Some((rect, clicked))
}

/// What was done to a notice over the picture.
pub(crate) enum NoticePress {
    None,
    /// Its action's button.
    Action,
    /// Put away: a click or a tap on it, its close mark, or a swipe down
    /// toward the foot it came from.
    Dismiss,
}

/// A notice drawn over the picture: where it is, what was done to it, and
/// whether a pointer is on it.
pub(crate) struct NoticeHit {
    pub rect: Rect,
    pub press: NoticePress,
    pub held: bool,
}

/// A notice over the picture, at the bottom center of `area`: it hugs its
/// words, at most `notice::WIDTH` wide, with its close mark at its
/// end and a button when it offers something to do (brand/README.md,
/// "Notice and Banner"). Only one that has arrived (`live`) takes a press.
pub(crate) fn notice(
    ui: &mut Ui,
    area: Rect,
    lines: &[String],
    action: Option<&str>,
    live: bool,
) -> NoticeHit {
    let look = widgets::NoticeLook {
        mark: None,
        title: lines.first().map_or("", String::as_str),
        detail: lines.get(1).map_or("", String::as_str),
        action,
        over_picture: true,
    };
    let shape = widgets::notice_shape(ui, &look, area.width() - space::S6);
    let outer = shape.size();
    let rect = Rect::from_min_size(
        pos2(
            (area.center().x - outer.x / 2.0).round(),
            (area.bottom() - space::S4 - outer.y).round(),
        ),
        outer,
    );
    // The whole notice takes a click (put away) and a drag (a swipe
    // toward the foot puts it away); its close mark and its button sit
    // over it.
    let id = ui.scope_id().with("notice");
    let body = ui.interact(
        rect,
        id,
        if live {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
    child.set_clip_rect(area);
    let pressed = widgets::paint_notice(&mut child, rect, shape, id, live);
    let swiped = body.drag_stopped()
        && ui.ctx().input(|i| {
            let from = i.pointer.press_origin();
            let to = i.pointer.interact_pos();
            from.zip(to)
                .is_some_and(|(a, b)| b.y - a.y >= pace_brand::notice::SWIPE)
        });
    let press = if !live {
        NoticePress::None
    } else if pressed.action {
        NoticePress::Action
    } else if pressed.close || body.clicked() || swiped {
        NoticePress::Dismiss
    } else {
        NoticePress::None
    };
    let held = live && ui.rect_contains_pointer(rect);
    if live {
        body.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    NoticeHit { rect, press, held }
}

/// What a touchscreen's gestures draw over a picture: the ring that fills
/// before a held right click, and a fading mark where a click landed.
/// Places are in physical pixels.
pub fn draw_touch_marks(ctx: &egui::Context, marks: &input::TouchMarks, ppp: f32) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("touch-marks"),
    ));
    for (x, y, t) in &marks.marks {
        // There at once and fading on the kit's curve; nothing grows.
        let fade = 1.0 - pace_brand::motion::ease(*t);
        let center = pos2(x / ppp, y / ppp);
        let radius = 20.0;
        painter.circle(
            center,
            radius,
            Color32::from_white_alpha((90.0 * fade) as u8),
            egui::Stroke::new(1.5, Color32::from_white_alpha((205.0 * fade) as u8)),
        );
    }
    if let Some((x, y, progress)) = marks.ring {
        let center = pos2(x / ppp, y / ppp);
        let turn = progress.clamp(0.0, 1.0) * std::f32::consts::TAU;
        let points: Vec<_> = (0..=48)
            .map(|i| {
                let angle = turn * i as f32 / 48.0 - std::f32::consts::FRAC_PI_2;
                center + egui::vec2(angle.cos(), angle.sin()) * 34.0
            })
            .collect();
        painter.add(egui::Shape::line(
            points,
            egui::Stroke::new(3.0, Color32::WHITE),
        ));
    }
    ctx.request_repaint_after(Duration::from_millis(16));
}

/// The pointer the window wears over this screen's picture.
pub fn worn(image: &CursorImage, scale: f32) -> input::Pointer {
    input::Pointer::Remote(pace_viewer::cursor::sized_cursor(image, scale))
}

/// How long a notice over the picture takes to fade when its time is up.
pub(super) fn notice_leave() -> Duration {
    Duration::from_secs_f32(pace_viewer::motion::seconds(theme::Motion::Enter, false))
}
