//! What the viewer draws over the stream: the status of the link, short
//! notices, errors, and the session bar. All of it sits on top of the
//! picture and never moves it, so the one transform that places the stream
//! also maps the pointer, whatever is shown (see "Scaling and Display
//! Density" in docs/architecture.md). Drawn only while visible; text and
//! shapes come from cached textures. How it looks is the brand kit's
//! (`kit.rs`, `session_bar.rs`).

use crate::{
    kit::{self, color},
    session_bar::{self, SLOTS, Slot},
    text::{Font, TextCache},
};
use sdl3::{keyboard::Scancode, sys::everything as sys};

/// A rectangle in output pixels.
#[derive(Clone, Copy, Default, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Draws shapes and text on the renderer, in output pixels. `scale` is
/// output pixels per window unit, so the overlay keeps its size on a dense
/// display.
pub struct Painter<'a> {
    pub renderer: *mut sys::SDL_Renderer,
    pub font: &'a Font,
    pub cache: &'a mut TextCache,
    pub scale: f32,
    /// What is drawn now is this opaque (0 to 1), and this far below its
    /// place in output pixels: something fading in or out, and the last
    /// points of an arrival's travel (`pace_viewer::motion`). Where it is
    /// clicked stays its place.
    pub alpha: f32,
    pub dy: f32,
}

impl Painter<'_> {
    /// `color` at the painter's opacity.
    pub fn faded(&self, color: [u8; 4]) -> [u8; 4] {
        if self.alpha >= 1.0 {
            return color;
        }
        let a = (color[3] as f32 * self.alpha.clamp(0.0, 1.0)).round() as u8;
        [color[0], color[1], color[2], a]
    }

    /// Draws what `draw` draws at `alpha` (times the painter's own) and
    /// `dy` further down, then puts both back.
    pub fn with<R>(&mut self, alpha: f32, dy: f32, draw: impl FnOnce(&mut Self) -> R) -> R {
        let (was_alpha, was_dy) = (self.alpha, self.dy);
        self.alpha *= alpha;
        self.dy += dy;
        let out = draw(self);
        (self.alpha, self.dy) = (was_alpha, was_dy);
        out
    }

    /// Draws only inside `r` from now on, or everywhere again with `None`.
    pub fn clip(&self, r: Option<Rect>) {
        let rect = r.map(|r| sys::SDL_Rect {
            x: r.x.floor() as i32,
            y: (r.y + self.dy).floor() as i32,
            w: r.w.ceil() as i32,
            h: r.h.ceil() as i32,
        });
        // SAFETY: the renderer is live for the painter's lifetime, and the
        // rectangle, when there is one, lives across the call.
        unsafe {
            sys::SDL_SetRenderClipRect(
                self.renderer,
                rect.as_ref().map_or(std::ptr::null(), |r| r as *const _),
            );
        }
    }

    pub fn fill(&self, r: Rect, color: [u8; 4]) {
        let color = self.faded(color);
        let rect = sys::SDL_FRect {
            x: r.x.round(),
            y: (r.y + self.dy).round(),
            w: r.w.round(),
            h: r.h.round(),
        };
        // SAFETY: the renderer is live for the painter's lifetime.
        unsafe {
            sys::SDL_SetRenderDrawBlendMode(self.renderer, sys::SDL_BLENDMODE_BLEND);
            sys::SDL_SetRenderDrawColor(self.renderer, color[0], color[1], color[2], color[3]);
            sys::SDL_RenderFillRect(self.renderer, &rect);
        }
    }

    /// A dashed border just inside `r`.
    pub fn dashed(&self, r: Rect, width: f32, dash: f32, color: [u8; 4]) {
        let step = dash * 2.0;
        let mut x = r.x;
        while x < r.x + r.w {
            let w = dash.min(r.x + r.w - x);
            self.fill(
                Rect {
                    x,
                    y: r.y,
                    w,
                    h: width,
                },
                color,
            );
            self.fill(
                Rect {
                    x,
                    y: r.y + r.h - width,
                    w,
                    h: width,
                },
                color,
            );
            x += step;
        }
        let mut y = r.y;
        while y < r.y + r.h {
            let h = dash.min(r.y + r.h - y);
            self.fill(
                Rect {
                    x: r.x,
                    y,
                    w: width,
                    h,
                },
                color,
            );
            self.fill(
                Rect {
                    x: r.x + r.w - width,
                    y,
                    w: width,
                    h,
                },
                color,
            );
            y += step;
        }
    }

    /// A question over the picture, with its two buttons: where they are,
    /// Cancel then the action.
    pub fn confirm(
        &mut self,
        output: (f32, f32),
        title: &str,
        detail: &str,
        cancel: &str,
        action: &str,
    ) -> (Rect, Rect) {
        self.fill(
            Rect {
                x: 0.0,
                y: 0.0,
                w: output.0,
                h: output.1,
            },
            [0, 0, 0, 120],
        );
        let pad = self.px(pace_brand::space::S6);
        let gap = self.px(pace_brand::space::S2);
        let side = self.px(pace_brand::space::S4);
        let button_h = self.px(pace_brand::COMFORTABLE.control);
        let cancel_w = self.width_of(cancel, kit::LABEL) + side * 2.0;
        let action_w = self.width_of(action, kit::LABEL) + side * 2.0;
        let text_w = self
            .width_of(title, kit::HEADING)
            .max(self.width_of(detail, kit::SMALL))
            .max(cancel_w + gap + action_w);
        let (title_h, detail_h) = (self.line_of(kit::HEADING), self.line_of(kit::SMALL));
        let w = (text_w + pad * 2.0).min(output.0 - self.px(16.0));
        let h = pad * 2.0 + title_h + gap + detail_h + self.px(pace_brand::space::S4) + button_h;
        let area = Rect {
            x: ((output.0 - w) / 2.0).max(0.0),
            y: ((output.1 - h) / 2.0).max(0.0),
            w,
            h,
        };
        self.float(area, self.px(pace_brand::radius::SHEET), color::SURFACE);
        let x = area.x + pad;
        self.say(title, kit::HEADING, x, area.y + pad, color::TEXT);
        self.say(
            detail,
            kit::SMALL,
            x,
            area.y + pad + title_h + gap,
            color::MUTED,
        );
        let y = area.y + area.h - pad - button_h;
        let label_h = self.line_of(kit::LABEL);
        let radius = self.px(pace_brand::radius::CONTROL);
        let action_r = Rect {
            x: area.x + area.w - pad - action_w,
            y,
            w: action_w,
            h: button_h,
        };
        let cancel_r = Rect {
            x: action_r.x - gap - cancel_w,
            y,
            w: cancel_w,
            h: button_h,
        };
        self.round_border(
            cancel_r,
            radius,
            self.px(1.0).max(1.0),
            color::BORDER_STRONG,
        );
        self.say(
            cancel,
            kit::LABEL,
            cancel_r.x + side,
            y + (button_h - label_h) / 2.0,
            color::TEXT,
        );
        self.round_rect(action_r, radius, color::ACCENT);
        self.say(
            action,
            kit::LABEL,
            action_r.x + side,
            y + (button_h - label_h) / 2.0,
            color::ON_ACCENT,
        );
        (cancel_r, action_r)
    }

    /// Font size in pixels for a size given in window units.
    pub fn px(&self, units: f32) -> f32 {
        (units * self.scale).round()
    }

    /// A centered panel: a title, wrapped body text, and a quieter footer,
    /// on the kit's opaque surface.
    pub fn panel(&mut self, output: (f32, f32), title: &str, body: &str, footer: Option<&str>) {
        let pad = self.px(pace_brand::space::S6);
        let width = (output.0 - 2.0 * self.px(16.0)).clamp(self.px(200.0), self.px(480.0));
        let inner = width - 2.0 * pad;
        let (title_px, body_px, small_px) = (
            self.px(kit::HEADING.size),
            self.px(kit::BODY.size),
            self.px(kit::SMALL.size),
        );
        let titles = self.font.wrap_in(kit::HEADING.face, title, title_px, inner);
        let lines = self.font.wrap_in(kit::BODY.face, body, body_px, inner);
        let footers = footer.map_or_else(Vec::new, |f| {
            self.font.wrap_in(kit::SMALL.face, f, small_px, inner)
        });
        let (title_lh, body_lh, small_lh) = (
            self.line_of(kit::HEADING),
            self.line_of(kit::BODY),
            self.line_of(kit::SMALL),
        );
        let gap = self.px(pace_brand::space::S2);
        let mut height = pad * 2.0 + titles.len() as f32 * title_lh;
        if !body.is_empty() {
            height += gap + lines.len() as f32 * body_lh;
        }
        if !footers.is_empty() {
            height += gap * 2.0 + footers.len() as f32 * small_lh;
        }
        let area = Rect {
            x: ((output.0 - width) / 2.0).max(0.0),
            y: ((output.1 - height) / 2.0).max(0.0),
            w: width,
            h: height,
        };
        self.float(area, self.px(pace_brand::radius::SHEET), color::SURFACE);
        let mut y = area.y + pad;
        for line in &titles {
            self.say(line, kit::HEADING, area.x + pad, y, color::TEXT);
            y += title_lh;
        }
        if !body.is_empty() {
            y += gap;
            for line in &lines {
                self.say(line, kit::BODY, area.x + pad, y, color::MUTED);
                y += body_lh;
            }
        }
        if !footers.is_empty() {
            y += gap * 2.0;
            for line in &footers {
                self.say(line, kit::SMALL, area.x + pad, y, color::MUTED);
                y += small_lh;
            }
        }
    }

    /// A notice over the picture, at the bottom center, away from the bar
    /// and what opens under it: the kit's Notice, its first line in Label
    /// type and the rest in Small, hugging its words at most
    /// `notice::WIDTH` wide, with its close mark at its end
    /// (brand/README.md, "Notice and Banner"). It carries no lamp: the
    /// viewer's notices say what changed (a key released, a monitor shown,
    /// sharing off), and the green lamp is only for what is live, which
    /// the bar's lamp shows. Where it was drawn, its close mark and its
    /// button.
    pub fn notice(
        &mut self,
        output: (f32, f32),
        lines: &[String],
        action: Option<&str>,
    ) -> Option<NoticeAt> {
        let title = lines.first()?;
        let detail = lines.get(1).filter(|d| !d.is_empty());
        let unit = self.scale;
        let parts = pace_client::kit::NoticeParts {
            over_picture: true,
            marked: false,
            closable: true,
            action: action.map(|a| {
                (
                    self.button_width(a, None),
                    self.px(pace_brand::COMFORTABLE.control),
                )
            }),
        };
        let room = output.0 - self.px(pace_brand::space::S4);
        let wrap = pace_client::kit::notice_words_room(parts, room, unit);
        // Each line wrapped, in its style; the detail a line-gap under
        // the title.
        let mut wrapped: Vec<(String, kit::Style)> = Vec::new();
        for (text, style) in [(Some(title), kit::LABEL), (detail, kit::SMALL)] {
            for part in text.map_or_else(Vec::new, |t| {
                self.font.wrap_in(style.face, t, self.px(style.size), wrap)
            }) {
                wrapped.push((part, style));
            }
        }
        let widest = wrapped
            .iter()
            .map(|(l, style)| self.width_of(l, *style))
            .fold(0.0, f32::max)
            .ceil();
        let gap = if detail.is_some() {
            self.px(pace_brand::notice::LINE_GAP)
        } else {
            0.0
        };
        let words_h = wrapped.iter().map(|(_, s)| self.line_of(*s)).sum::<f32>() + gap;
        let f = pace_client::kit::notice_frame(
            parts,
            (widest, words_h),
            self.line_of(kit::LABEL),
            unit,
        );
        let area = Rect {
            x: ((output.0 - f.width) / 2.0).max(0.0).round(),
            y: (output.1 - f.height - self.px(pace_brand::space::S6))
                .max(0.0)
                .round(),
            w: f.width,
            h: f.height,
        };
        self.float(area, self.px(pace_brand::radius::CARD), color::POPOVER);
        let mut y = area.y + f.words_top;
        let mut last = kit::LABEL.face;
        for (line, style) in &wrapped {
            if style.face != last {
                y += gap;
                last = style.face;
            }
            let tone = if style.face == kit::LABEL.face {
                color::TEXT
            } else {
                color::MUTED
            };
            self.say(line, *style, area.x + f.words_x, y, tone);
            y += self.line_of(*style);
        }
        // The close mark, its box on the first line's middle.
        let side = self.px(pace_brand::notice::CLOSE_ICON);
        self.icon(
            kit::Icon::Close,
            area.x + f.close_x + (f.close - side) / 2.0,
            area.y + f.close_y + (f.close - side) / 2.0,
            side,
            color::MUTED,
        );
        let button = action.map(|action| {
            self.button(
                action,
                kit::Kind::Secondary,
                area.x + f.action_x,
                area.y + f.action_y,
                false,
                false,
                None,
            )
        });
        Some(NoticeAt { body: area, button })
    }
}

/// Where a notice over the picture was drawn: the whole of it, which a
/// press puts away, and its button, which does its action.
#[derive(Clone, Copy, Debug)]
pub struct NoticeAt {
    pub body: Rect,
    pub button: Option<Rect>,
}

/// Something the user asked for, by shortcut or from the bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    FullScreen,
    /// The system went into full screen (true) or out of it (false) by
    /// its own means: a Mac's green button, a desktop's window menu. The
    /// window follows, as if the bar's button did it.
    FollowFullScreen(bool),
    /// The window to this device's next monitor, in full screen there
    /// when it was, from the More menu.
    NextDisplay,
    /// Take the offer made going full screen: a screen added at this
    /// display's size.
    AddScreenHere,
    /// Grab the keyboard, or release every grab when anything is grabbed.
    Grab,
    RelativeMouse,
    Bar,
    CtrlAltDel,
    Disconnect,
    /// Mute or unmute the host's sound.
    Sound,
    /// Show the host's next monitor (or all of them, after the last).
    NextMonitor,
    /// Show the host's monitor at this place among its choices
    /// (`Monitors::choices`), from the Monitors menu.
    ShowMonitor(u8),
    /// Add a screen of this one's size to the computer, joined this way,
    /// or change how the one shown joins, from the Monitors menu.
    Join(pace_client::monitors::JoinWay),
    /// What a notice about how the session opened offers.
    Restored(pace_client::monitors::RestoredAction),
    /// Turn the privacy screen on or off (the host's own monitors
    /// blanked), from the Monitors menu.
    Privacy,
    /// Turn One Screen on or off (the host's other monitors off while this
    /// device is in), from the Monitors menu.
    OneScreen,
    /// Turn One Screen's shape of this device on or off.
    OneScreenSized,
    /// Turn this device's clipboard sharing on or off for the session,
    /// from the More menu.
    Clipboard,
    /// Turn this device's microphone on or off for the computer, from the
    /// More menu.
    Microphone,
    /// Back to Pace Remote: the session goes on in the app's own window,
    /// and this one closes. Only for a viewer the app started.
    Dock,
    /// End every other device's session on this computer, from the More
    /// menu: shown only while other devices have it open.
    DisconnectOthers,
    /// Guests…, from the More menu: the app that started this window
    /// shows Invite a Guest for this computer.
    Guests,
    /// Fit to Window or Actual Size, from the Picture menu: remembered for
    /// the computer.
    Size(pace_client::monitors::PictureSize),
    /// Choose the picture preset at this place in
    /// `pace_client::PicturePreset::ALL`, from the Picture menu.
    Preset(u8),
    /// On a touchscreen, from the More menu: steer the pointer as a
    /// trackpad does, or touch where it lands.
    Trackpad,
    /// Show the touch controller over the picture, or take it away.
    TouchController,
    /// Move and size the touch controller's controls.
    EditLayout,
    /// Use the Games picture: what the notice as play begins offers.
    UseGames,
    /// Keep Statistics' one line over the picture, or not.
    KeepStatistics,
    /// Copy how the session goes, for an assistant or a bug report: at the
    /// foot of the statistics.
    CopyForAi,
}

/// The shortcut a key press makes, if any. Ctrl+Alt+Shift with a letter
/// for the viewer's own commands, which no common program uses, and
/// Ctrl+Alt+End for Ctrl+Alt+Del, as Windows' own remote desktop does.
pub fn shortcut(code: Scancode, keymod: sdl3::keyboard::Mod) -> Option<Action> {
    use sdl3::keyboard::Mod;
    let ctrl = keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD);
    let alt = keymod.intersects(Mod::LALTMOD | Mod::RALTMOD);
    let shift = keymod.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD);
    if !(ctrl && alt) {
        return None;
    }
    match (shift, code) {
        (true, Scancode::G) => Some(Action::Grab),
        (true, Scancode::F) => Some(Action::FullScreen),
        (true, Scancode::R) => Some(Action::RelativeMouse),
        (true, Scancode::M) => Some(Action::Bar),
        (true, Scancode::Q) => Some(Action::Disconnect),
        (true, Scancode::S) => Some(Action::Sound),
        (true, Scancode::N) => Some(Action::NextMonitor),
        (true, Scancode::B) => Some(Action::Dock),
        (false, Scancode::End) => Some(Action::CtrlAltDel),
        _ => None,
    }
}

/// How the bar was opened, which decides how it closes: opened by the
/// pointer, it closes when the pointer moves away; opened by keyboard, it
/// takes the keyboard until Escape.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    Pointer,
    Keyboard,
}

/// How the link is, for the bar's lamp.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BarLink {
    Live,
    /// Connected, but nothing heard for a while.
    Waiting,
    Down,
}

/// What the bar shows.
pub struct BarState<'a> {
    pub host: &'a str,
    /// Guests watching this computer, for its owner ("Guest Watching");
    /// empty while none is.
    pub guest_chip: String,
    /// The host's system (`linux`, `windows`, `macos`), or empty.
    pub host_os: &'a str,
    /// The statistics: the connection in words, a line each.
    pub quality: &'a str,
    /// Copy for AI was pressed a moment ago.
    pub copied: bool,
    pub fullscreen: bool,
    /// How far down the bar opens, past what the system draws over the
    /// window's top (a Mac's menu bar in full screen), in output pixels.
    pub top: f32,
    /// This device has more than one monitor and the window can move to
    /// another: the More menu offers it.
    pub displays: bool,
    pub grabbed: bool,
    /// The mouse is locked to the window.
    pub relative: bool,
    pub sound: pace_viewer::audio::Sound,
    /// Game controllers connected here.
    pub controllers: usize,
    pub link: BarLink,
    /// The Meter's lit bars, 1 to 4, while connected.
    pub meter: Option<u8>,
    /// The delay in the core's words, while connected.
    pub delay: Option<&'a str>,
    /// The picture's state beside the delay while it lasts, and whether
    /// its label shows now (in its chip), as it begins (`pace_client::PictureState`).
    pub picture_state: Option<(&'a pace_client::PictureState, bool)>,
    /// The host's monitors, when there is a choice to make.
    pub monitors: Option<&'a pace_protocol::monitor::Monitors>,
    /// This device shares its clipboard in this session.
    pub clipboard: bool,
    /// Use My Microphone is on; `None` for a guest, whose menu has no
    /// such row.
    pub microphone: Option<bool>,
    /// The app started this window, and can take the session back.
    pub docks: bool,
    /// Other devices have this computer open too: the More menu offers
    /// Disconnect Others.
    pub others: bool,
    /// The app that started this window draws Invite a Guest for this
    /// computer: the More menu offers Guests….
    pub guests: bool,
    /// This computer's picture preset; `None` for a guest, who chooses
    /// nothing of the picture.
    pub picture: Option<pace_client::PicturePreset>,
    /// The presets, as each reads on this device.
    pub presets: &'a [pace_client::PresetInfo],
    /// Statistics' one line stays over the picture (Keep in View).
    pub statistics_kept: bool,
    /// Here Now: the other devices that have this computer open, a line
    /// each, while connected.
    pub here: &'a [String],
    /// This device has a touchscreen: whether it is a trackpad, and
    /// whether the touch controller shows. `None` without one.
    pub touch: Option<(bool, bool)>,
    /// This window is the computer's second screen: it is sent no sound,
    /// and the screen added for it goes when it disconnects.
    pub second_screen: bool,
    /// Whether a picture smaller than the window is drawn larger than its
    /// pixels to fill it: Fit to Window, else Actual Size, in the Picture
    /// menu. `None` where it is not smaller.
    pub filled: Option<bool>,
}

/// What the statistics' foot holds, in order.
const STATS_FOOT: [Action; 2] = [Action::KeepStatistics, Action::CopyForAi];

#[derive(Default)]
pub struct Bar {
    pub opened: Option<Opened>,
    /// The slot keyboard focus is on.
    focus: usize,
    hover: Option<usize>,
    /// Where it was last drawn, for the pointer.
    area: Rect,
    buttons: [Rect; SLOTS.len()],
    kit: session_bar::Extras,
}

impl Bar {
    pub fn open(&mut self, how: Opened) {
        self.opened = Some(how);
        self.area = Rect::default();
        self.buttons = Default::default();
        self.hover = None;
        self.kit.menu_open = false;
        self.kit.monitor_menu_open = false;
        self.kit.menu_area = Rect::default();
        if how == Opened::Keyboard {
            self.focus = 0;
        }
    }

    pub fn close(&mut self) {
        self.opened = None;
        self.hover = None;
        self.kit.menu_open = false;
        self.kit.monitor_menu_open = false;
        self.kit.stats_open = false;
    }

    pub fn is_open(&self) -> bool {
        self.opened.is_some()
    }

    /// Whether a menu, the statistics or a tooltip under it is still
    /// arriving.
    pub fn moving(&self, now: f64) -> bool {
        self.kit.moving(now)
    }

    pub fn has_keyboard(&self) -> bool {
        self.opened == Some(Opened::Keyboard)
    }

    /// Whether a menu or the statistics are open under the bar. While
    /// one is, the bar stays wherever the pointer goes, and the keys go
    /// to it: Escape closes the menu, the arrows walk it.
    pub fn holds(&self) -> bool {
        self.is_open() && self.kit.panel_open()
    }

    /// Whether the More or the Monitors menu is open.
    pub fn menu_open(&self) -> bool {
        self.is_open() && (self.kit.menu_open || self.kit.monitor_menu_open)
    }

    /// The keyboard came to a bar the pointer opened, while a menu was
    /// open: from now on the bar is the keyboard's, its focus shown, and
    /// it stays when the pointer leaves.
    pub fn take_keyboard(&mut self) {
        if self.is_open() {
            self.opened = Some(Opened::Keyboard);
        }
    }

    /// The bar, and its menu or statistics while open, with the gap
    /// between the two: the pointer on its way down into a menu never
    /// reaches the computer, and a click there closes nothing.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let k = &self.kit;
        let bridged = |panel: &Rect| {
            let bottom = self.area.y + self.area.h;
            panel.w > 0.0
                && panel.y > bottom
                && Rect {
                    x: panel.x,
                    y: bottom,
                    w: panel.w,
                    h: panel.y - bottom,
                }
                .contains(x, y)
        };
        self.is_open()
            && (self.area.contains(x, y)
                || k.menu_area.contains(x, y)
                || k.monitor_area.contains(x, y)
                || k.stats_area.contains(x, y)
                || [&k.menu_area, &k.monitor_area, &k.stats_area]
                    .into_iter()
                    .any(bridged))
    }

    /// Scrolls the open menu by `notches` of a wheel (up is
    /// positive), while the pointer at `x`, `y` is over it and it is
    /// taller than the window has room for. True when it moved.
    pub fn scroll(&mut self, x: f32, y: f32, notches: f32) -> bool {
        if !self.is_open() || !self.kit.in_menu(x, y) {
            return false;
        }
        let k = &mut self.kit;
        let to = (k.menu_scroll - notches * k.menu_step).clamp(0.0, k.menu_most);
        let moved = to != k.menu_scroll;
        k.menu_scroll = to;
        moved
    }

    pub fn bottom(&self) -> f32 {
        self.area.y + self.area.h
    }

    pub fn right(&self) -> f32 {
        self.area.x + self.area.w
    }

    /// Follows the pointer. True when what is shown changed.
    pub fn point(&mut self, x: f32, y: f32) -> bool {
        let hover = self.buttons.iter().position(|b| b.contains(x, y));
        let menu_hover = self.kit.more_row_at(x, y);
        let in_menu = self.kit.monitor_menu_open && self.kit.in_menu(x, y);
        let monitor_hover = self
            .kit
            .monitor_rows
            .iter()
            .position(|r| in_menu && r.contains(x, y));
        let tile_hover = self
            .kit
            .monitor_tiles
            .iter()
            .position(|r| in_menu && r.contains(x, y));
        let stats_hover = self.kit.stats_foot.iter().position(|r| r.contains(x, y));
        let changed = self.hover != hover
            || self.kit.menu_hover != menu_hover
            || self.kit.monitor_hover != monitor_hover
            || self.kit.monitor_tile_hover != tile_hover
            || self.kit.stats_hover != stats_hover;
        self.kit.stats_hover = stats_hover;
        self.kit.monitor_hover = monitor_hover;
        self.kit.monitor_tile_hover = tile_hover;
        if self.hover != hover {
            self.kit.hover_since = hover.map(|_| std::time::Instant::now());
        }
        self.hover = hover;
        self.kit.menu_hover = menu_hover;
        changed
    }

    /// The action a click at `x`, `y` asks for. The menu and the
    /// statistics open and close here.
    pub fn click(&mut self, x: f32, y: f32) -> Option<Action> {
        if let Some(i) = self.kit.more_row_at(x, y) {
            let action = session_bar::menu_actions(&self.kit.shape).get(i).copied();
            self.kit.menu_open = false;
            return action;
        }
        // Rows scrolled out of the menu are not there to click.
        let in_menu = self.kit.monitor_menu_open && self.kit.in_menu(x, y);
        if let Some(i) = self
            .kit
            .monitor_rows
            .iter()
            .position(|r| in_menu && r.contains(x, y))
        {
            self.kit.monitor_menu_open = false;
            return Some(self.kit.monitor_action(i));
        }
        // A monitor's tile in the map shows that monitor.
        if let Some(i) = self
            .kit
            .monitor_tiles
            .iter()
            .position(|r| in_menu && r.contains(x, y))
        {
            self.kit.monitor_menu_open = false;
            return Some(Action::ShowMonitor(i as u8));
        }
        if self.kit.monitor_area.contains(x, y) {
            return None;
        }
        if let Some(i) = self.kit.stats_foot.iter().position(|r| r.contains(x, y)) {
            return Some(STATS_FOOT[i]);
        }
        let i = self.buttons.iter().position(|b| b.contains(x, y))?;
        // A press puts the tooltip away until the pointer moves to
        // another button.
        self.kit.hover_since = None;
        self.press(i)
    }

    fn press(&mut self, i: usize) -> Option<Action> {
        match SLOTS[i] {
            Slot::Act(action) => {
                self.kit.menu_open = false;
                self.kit.monitor_menu_open = false;
                Some(action)
            }
            slot @ (Slot::More | Slot::Picture) => {
                // One thing open under the bar at a time.
                let picture = slot == Slot::Picture;
                self.kit.menu_open = !self.kit.menu_open || self.kit.menu_is_picture != picture;
                self.kit.menu_is_picture = picture;
                self.kit.monitor_menu_open = false;
                self.kit.stats_open = false;
                self.kit.menu_focus = 0;
                self.kit.menu_scroll = 0.0;
                None
            }
            Slot::Monitors => {
                self.kit.monitor_menu_open = !self.kit.monitor_menu_open;
                self.kit.menu_scroll = 0.0;
                self.kit.menu_open = false;
                self.kit.stats_open = false;
                // Keyboard focus starts on the choice shown, known once
                // the menu is drawn.
                self.kit.monitor_focus_due = true;
                None
            }
            Slot::Statistics => {
                self.kit.stats_open = !self.kit.stats_open;
                self.kit.menu_open = false;
                self.kit.monitor_menu_open = false;
                None
            }
            Slot::Controllers => None,
        }
    }

    /// A key pressed while the bar has the keyboard.
    pub fn key(&mut self, code: Scancode, shift: bool) -> Option<Action> {
        if self.kit.monitor_menu_open {
            let n = self.kit.monitor_rows.len().max(1);
            let at = &mut self.kit.monitor_focus;
            match code {
                Scancode::Up => *at = (*at + n - 1) % n,
                Scancode::Down | Scancode::Tab => *at = (*at + 1) % n,
                Scancode::Return | Scancode::KpEnter | Scancode::Space => {
                    self.kit.monitor_menu_open = false;
                    return Some(self.kit.monitor_action(self.kit.monitor_focus));
                }
                Scancode::Escape => self.kit.monitor_menu_open = false,
                _ => {}
            }
            self.kit.reveal_focus();
            return None;
        }
        if self.kit.menu_open {
            let menu = session_bar::menu_actions(&self.kit.shape);
            let n = menu.len();
            match code {
                Scancode::Up => self.kit.menu_focus = (self.kit.menu_focus + n - 1) % n,
                Scancode::Down | Scancode::Tab => {
                    self.kit.menu_focus = (self.kit.menu_focus + 1) % n
                }
                Scancode::Return | Scancode::KpEnter | Scancode::Space => {
                    let action = menu.get(self.kit.menu_focus).copied();
                    self.kit.menu_open = false;
                    return action;
                }
                Scancode::Escape => self.kit.menu_open = false,
                _ => {}
            }
            self.kit.reveal_focus();
            return None;
        }
        // Keep in View and Copy for AI, at the foot of the open
        // statistics: Down from their button, Up back to it.
        if self.kit.stats_open {
            match code {
                Scancode::Escape => {
                    self.kit.stats_open = false;
                    self.kit.stats_focus = None;
                    return None;
                }
                Scancode::Down => {
                    let next = self.kit.stats_focus.map_or(0, |i| i + 1);
                    self.kit.stats_focus = Some(next.min(STATS_FOOT.len() - 1));
                    return None;
                }
                Scancode::Up => {
                    self.kit.stats_focus = self.kit.stats_focus.and_then(|i| i.checked_sub(1));
                    return None;
                }
                Scancode::Return | Scancode::KpEnter | Scancode::Space
                    if let Some(i) = self.kit.stats_focus =>
                {
                    return Some(STATS_FOOT[i]);
                }
                _ => self.kit.stats_focus = None,
            }
        }
        // Slots the bar shows, in order.
        let shown: Vec<usize> = (0..SLOTS.len())
            .filter(|i| self.kit.shows(SLOTS[*i]))
            .collect();
        let at = shown.iter().position(|i| *i == self.focus).unwrap_or(0);
        let n = shown.len();
        match code {
            Scancode::Left => self.focus = shown[(at + n - 1) % n],
            Scancode::Tab if shift => self.focus = shown[(at + n - 1) % n],
            Scancode::Right | Scancode::Tab => self.focus = shown[(at + 1) % n],
            Scancode::Return | Scancode::KpEnter | Scancode::Space => {
                return self.press(self.focus);
            }
            Scancode::Escape => self.close(),
            _ => {}
        }
        None
    }

    pub fn draw(&mut self, p: &mut Painter, output: (f32, f32), state: &BarState) {
        session_bar::draw(
            p,
            output,
            state,
            session_bar::Layout {
                // One ring at a time: the statistics' foot has it while it
                // has the keys.
                keyboard_focus: (self.has_keyboard() && self.kit.stats_focus.is_none())
                    .then_some(self.focus),
                hover: self.hover,
                area: &mut self.area,
                buttons: &mut self.buttons,
                extras: &mut self.kit,
            },
        );
    }
}
