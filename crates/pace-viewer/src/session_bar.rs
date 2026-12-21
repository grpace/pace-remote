//! The kit's Session Bar and what goes with it: the machine's name with
//! its lamp and Meter, the delay in Mono, icon buttons with tooltips and
//! key caps, the host's monitors in a menu when it has more than one,
//! Ctrl+Alt+Del in a menu, Leave last and apart; a Statistics panel; the
//! small Grabbed marker; and the panel over the picture when the session
//! is not live, with Reconnect Now and Leave.
//!
//! `overlay::Bar` keeps the bar's state and takes its input; this module
//! draws it and holds what only the kit's bar has (the menu, the
//! statistics, when a tooltip is due).

use crate::{
    kit::{self, Icon, color},
    overlay::{Action, BarState, Painter, Rect},
};
use pace_brand as brand;
use pace_viewer::motion::{self, Kind, Tween};
use std::time::{Duration, Instant};

/// A place in the bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slot {
    /// A button that does something to the session.
    Act(Action),
    /// The host's monitors, in a menu: shown only when there is a choice.
    Monitors,
    /// What the picture favors, in a menu, as the phones' bars have it:
    /// never for a guest, who chooses nothing of it.
    Picture,
    /// How many game controllers are connected: shown only then.
    Controllers,
    /// Opens the statistics under the bar.
    Statistics,
    /// Opens the menu: Ctrl+Alt+Del, the mouse lock and the clipboard.
    More,
}

/// The bar's slots, in the kit's order: Leave last and apart.
pub const SLOTS: [Slot; 9] = [
    Slot::Act(Action::FullScreen),
    Slot::Act(Action::Grab),
    Slot::Act(Action::Sound),
    Slot::Monitors,
    Slot::Picture,
    Slot::Controllers,
    Slot::Statistics,
    Slot::More,
    Slot::Act(Action::Disconnect),
];

/// The smallest the window may be, in window units: the bar with every
/// slot, a usual name, the Meter and the delay fits across it
/// (brand/README.md, "Session Bar"), and a 16:9 picture under it.
pub const NARROWEST: (u32, u32) = (544, 306);

/// What the More menu holds, as last drawn: which of its rows are there.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct MenuShape {
    /// Back to Pace Remote: only in a window the app started.
    pub docks: bool,
    /// Guests…: in a window the app started, which draws the guests'
    /// flow, and never for a guest.
    pub guests: bool,
    /// Disconnect Others: only while other devices have the computer open.
    pub others: bool,
    /// Move Window to Next Monitor: only with more than one here.
    pub displays: bool,
    /// Use My Microphone: for all but a guest, whose microphone the
    /// computer never takes.
    pub mic: bool,
    /// It is the Picture menu, under its own button, with this preset
    /// chosen.
    pub picture: Option<pace_client::PicturePreset>,
    /// Whether the picture, smaller than the window, is drawn larger than
    /// its pixels to fill it: Fit to Window checked, else Actual Size.
    /// `None` where it is not smaller, and there is nothing to choose.
    pub filled: Option<bool>,
    /// On a touchscreen: Trackpad and Touch Controller, and Edit Layout
    /// while the controller shows.
    pub touch: Option<(bool, bool)>,
}

/// The menu's rows. More: those that act, then, after a divider, those
/// that turn something on and off. Picture: the presets, then, after a
/// divider, how a picture smaller than the window is drawn.
pub fn menu_actions(shape: &MenuShape) -> Vec<Action> {
    if shape.picture.is_some() {
        let mut rows: Vec<_> = (0..pace_client::PicturePreset::ALL.len())
            .map(|i| Action::Preset(i as u8))
            .collect();
        if shape.filled.is_some() {
            rows.extend([
                Action::Size(pace_client::monitors::PictureSize::Fit),
                Action::Size(pace_client::monitors::PictureSize::Actual),
            ]);
        }
        return rows;
    }
    let mut rows = vec![Action::CtrlAltDel];
    if shape.docks {
        rows.push(Action::Dock);
    }
    if shape.guests {
        rows.push(Action::Guests);
    }
    if shape.others {
        rows.push(Action::DisconnectOthers);
    }
    if shape.displays {
        rows.push(Action::NextDisplay);
    }
    rows.extend([Action::RelativeMouse, Action::Clipboard]);
    if shape.mic {
        rows.push(Action::Microphone);
    }
    if let Some((_, pad)) = shape.touch {
        rows.extend([Action::Trackpad, Action::TouchController]);
        if pad {
            rows.push(Action::EditLayout);
        }
    }
    rows
}

/// The More menu's least width while the presets show, in points: their
/// descriptions read in two or three lines.
const MENU_HINT_WIDTH: f32 = 320.0;

/// A menu row's corner: inside the menu's, 4 in.
const MENU_ROW_CORNER: f32 = brand::radius::concentric(brand::radius::CARD, brand::space::S1);

/// What only the kit's bar keeps.
#[derive(Default)]
pub struct Extras {
    /// Since when the pointer rests on the slot it is on: its tooltip
    /// shows after 500 ms.
    pub hover_since: Option<Instant>,
    pub menu_open: bool,
    /// Which rows the menu has, as last drawn.
    pub shape: MenuShape,
    /// The menu open is Picture's, not More's.
    pub menu_is_picture: bool,
    /// Whether the Picture slot is shown.
    pub picture: bool,
    /// The menu's rows as last drawn, and the whole menu: its padding,
    /// dividers and Here Now count as the menu too.
    pub menu_rows: Vec<Rect>,
    pub menu_area: Rect,
    pub menu_hover: Option<usize>,
    pub menu_focus: usize,
    pub stats_open: bool,
    /// Where the open statistics are, so the pointer in them is in the bar.
    pub stats_area: Rect,
    /// The widest the statistics have been since they opened: they grow
    /// and never shrink, so a changing number does not move the others.
    pub stats_width: f32,
    /// Keep in View and Copy for AI at their foot, the one the pointer is
    /// on, and the one the keyboard is on (Down, from their button).
    pub stats_foot: [Rect; 2],
    pub stats_hover: Option<usize>,
    pub stats_focus: Option<usize>,
    /// Whether the controllers slot is shown.
    pub controllers: bool,
    /// Whether the sound slot is shown: not on a second screen, which is
    /// sent no sound.
    pub sound: bool,
    /// Whether the monitors slot is shown, and its menu: one row per
    /// choice, then Next Monitor.
    pub monitors: bool,
    pub monitor_menu_open: bool,
    /// The picture is an added screen: the Monitors button stays on.
    pub on_added: bool,
    pub monitor_area: Rect,
    pub monitor_rows: Vec<Rect>,
    pub monitor_hover: Option<usize>,
    pub monitor_focus: usize,
    /// The menu just opened: focus goes to the choice shown when drawn.
    pub monitor_focus_due: bool,
    /// The row of the choice shown.
    pub monitor_shown: usize,
    /// What each row does, as last drawn.
    pub monitor_does: Vec<Action>,
    /// The map at the menu's top: each monitor's tile at its place, in
    /// the list's order (a tile's index is its row's), and the one under
    /// the pointer.
    pub monitor_tiles: Vec<Rect>,
    pub monitor_tile_hover: Option<usize>,
    /// A window too short for the whole menu scrolls it: how far down it
    /// is, how far it can go, a wheel notch, and the band of the menu its
    /// rows show in, from the top and the bottom (as last drawn).
    pub menu_scroll: f32,
    pub menu_most: f32,
    pub menu_step: f32,
    pub menu_seen: (f32, f32),
    /// What under the bar is arriving (brand/README.md, "Motion"): each
    /// menu, the statistics and the tooltip fade in while traveling their
    /// last 4 points down from the bar.
    pub menu_in: Tween,
    pub monitors_in: Tween,
    pub stats_in: Tween,
    pub tip_in: Tween,
    pub tip_slot: Option<usize>,
}

impl Extras {
    /// Whether a menu or the statistics are open under the bar: while
    /// one is, the bar stays.
    pub fn panel_open(&self) -> bool {
        self.menu_open || self.monitor_menu_open || self.stats_open
    }

    /// Whether anything under the bar is still on its way.
    pub fn moving(&self, now: f64) -> bool {
        [self.menu_in, self.monitors_in, self.stats_in, self.tip_in]
            .iter()
            .any(|t| t.moving(now))
    }

    /// Whether the bar shows `slot` now.
    pub fn shows(&self, slot: Slot) -> bool {
        match slot {
            Slot::Controllers => self.controllers,
            Slot::Monitors => self.monitors,
            Slot::Picture => self.picture,
            Slot::Act(Action::Sound) => self.sound,
            _ => true,
        }
    }

    /// Rows clipped above or below the open menu cannot take clicks.
    pub fn in_menu(&self, x: f32, y: f32) -> bool {
        ((self.menu_open && self.menu_area.contains(x, y))
            || (self.monitor_menu_open && self.monitor_area.contains(x, y)))
            && y >= self.menu_seen.0
            && y < self.menu_seen.1
    }

    pub fn more_row_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.menu_open || !self.in_menu(x, y) {
            return None;
        }
        self.menu_rows.iter().position(|r| r.contains(x, y))
    }

    /// Keep the keyboard's selection visible in either menu.
    pub fn reveal_focus(&mut self) {
        let row = if self.menu_open {
            self.menu_rows.get(self.menu_focus)
        } else {
            self.monitor_rows.get(self.monitor_focus)
        };
        let Some(row) = row else {
            return;
        };
        let (top, bottom) = self.menu_seen;
        let by = if row.y < top {
            row.y - top
        } else if row.y + row.h > bottom {
            row.y + row.h - bottom
        } else {
            return;
        };
        self.menu_scroll = (self.menu_scroll + by).clamp(0.0, self.menu_most);
    }

    /// What the monitor menu's row `i` does: a choice, a screen this
    /// size, Next Monitor, or the privacy screen.
    pub fn monitor_action(&self, i: usize) -> Action {
        self.monitor_does
            .get(i)
            .copied()
            .unwrap_or(Action::NextMonitor)
    }
}

const TOOLTIP_DELAY: Duration = Duration::from_millis(500);

/// A slot's name in its tooltip, and its shortcut.
fn named(slot: Slot, state: &BarState) -> (String, &'static [&'static str]) {
    let w = pace_client::bar_words();
    match slot {
        Slot::Act(Action::FullScreen) if state.fullscreen => {
            ("Exit Full Screen".into(), &["Ctrl", "Alt", "Shift", "F"])
        }
        Slot::Act(Action::FullScreen) => (
            pace_client::open_words().full_screen,
            &["Ctrl", "Alt", "Shift", "F"],
        ),
        Slot::Act(Action::Grab) if state.grabbed => {
            ("Release Keys".into(), &["Ctrl", "Alt", "Shift", "G"])
        }
        Slot::Act(Action::Grab) => (w.capture_keys.clone(), &["Ctrl", "Alt", "Shift", "G"]),
        Slot::Act(Action::Sound) => (
            match state.sound {
                pace_viewer::audio::Sound::Playing => w.mute.clone(),
                pace_viewer::audio::Sound::Muted => w.unmute.clone(),
                pace_viewer::audio::Sound::Off(_) => "No Sound".into(),
            },
            &["Ctrl", "Alt", "Shift", "S"],
        ),
        Slot::Controllers => (
            match state.controllers {
                1 => "1 Controller Connected".to_owned(),
                n => format!("{n} Controllers Connected"),
            },
            &[],
        ),
        Slot::Monitors => (w.monitors.clone(), &[]),
        Slot::Picture => (w.picture.clone(), &[]),
        Slot::Statistics => (w.statistics.clone(), &[]),
        Slot::More => (w.more.clone(), &[]),
        Slot::Act(Action::Disconnect) => (w.disconnect.clone(), &["Ctrl", "Alt", "Shift", "Q"]),
        Slot::Act(_) => (String::new(), &[]),
    }
}

fn icon(slot: Slot, state: &BarState) -> Icon {
    match slot {
        Slot::Act(Action::FullScreen) if state.fullscreen => Icon::ExitFullScreen,
        Slot::Act(Action::FullScreen) => Icon::FullScreen,
        Slot::Act(Action::Grab) => Icon::Keyboard,
        Slot::Act(Action::Sound) if matches!(state.sound, pace_viewer::audio::Sound::Playing) => {
            Icon::Sound
        }
        Slot::Act(Action::Sound) => Icon::SoundOff,
        Slot::Monitors => Icon::Monitors,
        Slot::Picture => Icon::Picture,
        Slot::Controllers => Icon::Controller,
        Slot::Statistics => Icon::Statistics,
        Slot::More => Icon::More,
        Slot::Act(_) => Icon::Leave,
    }
}

/// Whether a slot is on: the accent-soft fill.
fn on(slot: Slot, state: &BarState, extras: &Extras) -> bool {
    match slot {
        Slot::Act(Action::Grab) => state.grabbed,
        Slot::Act(Action::Sound) => matches!(state.sound, pace_viewer::audio::Sound::Muted),
        Slot::Statistics => extras.stats_open,
        Slot::More => extras.menu_open && !extras.menu_is_picture,
        Slot::Picture => extras.menu_open && extras.menu_is_picture,
        Slot::Monitors => extras.monitor_menu_open || extras.on_added,
        _ => false,
    }
}

/// What the bar draws, from `overlay::Bar`'s state.
pub struct Layout<'a> {
    pub keyboard_focus: Option<usize>,
    pub hover: Option<usize>,
    pub area: &'a mut Rect,
    pub buttons: &'a mut [Rect; SLOTS.len()],
    pub extras: &'a mut Extras,
}

/// Draws the bar at the top of the window, centered, 8 from the edge.
pub fn draw(p: &mut Painter, output: (f32, f32), state: &BarState, l: Layout) {
    let scale = p.scale;
    let px = |v: f32| (v * scale).round();
    // 4 around the buttons, so their 8 is concentric with the bar's 12.
    let pad = px(brand::space::S1);
    let button = px(brand::size::ICON_BUTTON);
    let gap = px(brand::space::S1);
    let apart = px(brand::space::S1);
    let height = button + pad * 2.0;
    l.extras.controllers = state.controllers > 0;
    l.extras.sound = !state.second_screen;
    l.extras.monitors = state.monitors.is_some();
    l.extras.picture = state.picture.is_some();
    if !l.extras.picture && l.extras.menu_is_picture {
        l.extras.menu_open = false;
    }
    if !l.extras.monitors {
        l.extras.monitor_menu_open = false;
    }

    // The name with its lamp and Meter, and the delay.
    let name_w = p.width_of(state.host, kit::LABEL);
    // On an added screen, said beside the name for as long as it lasts.
    let added = state
        .monitors
        .is_some_and(|m| m.shown == pace_protocol::monitor::Shown::Fitted);
    l.extras.on_added = added;
    let chip_pad = px(brand::space::S2);
    let chip_w = if added {
        p.width_of(pace_client::monitors::ADDED_STATUS, kit::STATUS) + chip_pad * 2.0
    } else {
        0.0
    };
    // Guests watching, beside the name, for the computer's owner.
    let guests_w = if state.guest_chip.is_empty() {
        0.0
    } else {
        p.width_of(&state.guest_chip, kit::STATUS) + chip_pad * 2.0
    };
    let delay = state.delay;
    // Held at the width of its usual longest, so the bar, which is
    // centered, does not move as the number changes.
    let delay_w = delay.map_or(0.0, |d| {
        p.width_of(d, kit::CODE)
            .max(p.width_of("000 ms", kit::CODE))
    });
    let lamp = px(brand::size::LAMP);
    let meter_w = px(2.0).max(1.0) * 4.0 + px(brand::space::S0_5).max(1.0) * 3.0;
    let mut head = px(brand::space::S1) + lamp + px(brand::space::S2) + name_w;
    if added {
        head += px(brand::space::S2) + chip_w;
    }
    if guests_w > 0.0 {
        head += px(brand::space::S2) + guests_w;
    }
    if state.meter.is_some() {
        head += px(brand::space::S2) + meter_w;
    }
    if delay.is_some() {
        head += px(brand::space::S2) + delay_w;
    }
    // The picture's state beside the delay, while it lasts, without its
    // label, and its place kept while there is none: the bar is centered,
    // so a mark that came or went would move every button under a pointer
    // on its way to one, just as the connection turns bad.
    if delay.is_some() {
        head += px(brand::space::S2) + px(brand::size::ICON);
    }
    head += px(brand::space::S3);
    let shown: Vec<usize> = (0..SLOTS.len())
        .filter(|i| l.extras.shows(SLOTS[*i]))
        .collect();
    let width = pad
        + head
        + (shown.len() as f32 - 1.0) * button
        + (shown.len() as f32 - 2.0) * gap
        + apart * 2.0
        + px(1.0)
        + button
        + pad;
    let top = state.top + px(brand::space::S2);
    *l.area = Rect {
        x: ((output.0 - width) / 2.0).max(0.0),
        y: top,
        w: width,
        h: height,
    };
    let area = *l.area;
    p.float(area, px(brand::radius::CARD), color::BAR);

    let cy = area.y + area.h / 2.0;
    let mut x = area.x + pad + px(brand::space::S1);
    let lamp_color = match state.link {
        crate::overlay::BarLink::Live => color::LIVE,
        crate::overlay::BarLink::Waiting => color::WARNING,
        crate::overlay::BarLink::Down => color::DANGER,
    };
    p.lamp(x + lamp / 2.0, cy, lamp_color);
    x += lamp + px(brand::space::S2);
    let lh = p.line_of(kit::LABEL);
    p.say(state.host, kit::LABEL, x, cy - lh / 2.0, color::TEXT);
    x += name_w;
    if added {
        x += px(brand::space::S2);
        let sh = p.line_of(kit::STATUS);
        let chip = Rect {
            x,
            y: cy - (sh + px(brand::space::S1)) / 2.0,
            w: chip_w,
            h: sh + px(brand::space::S1),
        };
        p.round_rect(chip, px(brand::radius::KEY), color::ACCENT_SOFT);
        p.say(
            pace_client::monitors::ADDED_STATUS,
            kit::STATUS,
            x + chip_pad,
            cy - sh / 2.0,
            color::ACCENT_TEXT,
        );
        x += chip_w;
    }
    if guests_w > 0.0 {
        x += px(brand::space::S2);
        let sh = p.line_of(kit::STATUS);
        let chip = Rect {
            x,
            y: cy - (sh + px(brand::space::S1)) / 2.0,
            w: guests_w,
            h: sh + px(brand::space::S1),
        };
        p.round_rect(chip, px(brand::radius::KEY), color::BORDER);
        p.say(
            &state.guest_chip,
            kit::STATUS,
            x + chip_pad,
            cy - sh / 2.0,
            color::TEXT,
        );
        x += guests_w;
    }
    if let Some(lit) = state.meter {
        x += px(brand::space::S2);
        x += p.meter(lit, x, cy + px(brand::space::S2));
    }
    if let Some(d) = delay {
        x += px(brand::space::S2);
        let ch = p.line_of(kit::CODE);
        let at = x + delay_w - p.width_of(d, kit::CODE);
        p.say(d, kit::CODE, at, cy - ch / 2.0, color::MUTED);
        x += delay_w;
    }
    if delay.is_some() {
        x += px(brand::space::S2);
        if let Some((s, _)) = state.picture_state {
            state_mark(p, s, false, x, cy);
        }
        x += px(brand::size::ICON);
    }
    x += px(brand::space::S3);

    *l.buttons = Default::default();
    for (n, i) in shown.iter().enumerate() {
        let slot = SLOTS[*i];
        if slot == Slot::Act(Action::Disconnect) {
            // Leave, apart: a divider between.
            x += apart - gap;
            p.fill(
                Rect {
                    x,
                    y: area.y + pad,
                    w: px(1.0).max(1.0),
                    h: button,
                },
                color::BORDER_STRONG,
            );
            x += px(1.0).max(1.0) + apart;
        } else if n > 0 {
            x += gap;
        }
        let r = Rect {
            x,
            y: area.y + pad,
            w: button,
            h: button,
        };
        l.buttons[*i] = r;
        let radius = px(brand::radius::concentric(
            brand::radius::CARD,
            brand::space::S1,
        ));
        if on(slot, state, l.extras) {
            p.round_rect(r, radius, color::ACCENT_SOFT);
        } else if l.hover == Some(*i) {
            p.round_rect(r, radius, color::HOVER);
        }
        let fg = if on(slot, state, l.extras) {
            color::ACCENT_TEXT
        } else if l.hover == Some(*i) {
            color::TEXT
        } else {
            color::MUTED
        };
        let side = px(brand::size::ICON);
        p.icon(
            icon(slot, state),
            r.x + (button - side) / 2.0,
            r.y + (button - side) / 2.0,
            side,
            fg,
        );
        if l.keyboard_focus == Some(*i) {
            p.focus_ring(r, radius);
        }
        x += button;
    }

    // Under the bar, 8 from its edge, each under its own button: the
    // menus and the statistics. Each arrives down from the bar.
    let under = area.y + area.h + px(brand::space::S2);
    let slot_at = |slot: Slot| l.buttons[SLOTS.iter().position(|s| *s == slot).unwrap_or(0)];
    let now = motion::now();
    let rise = px(motion::rise());
    let e = &mut *l.extras;
    e.menu_in.toward(e.menu_open, now, Kind::Enter);
    let monitors_open = e.monitor_menu_open && state.monitors.is_some();
    e.monitors_in.toward(monitors_open, now, Kind::Enter);
    e.stats_in.toward(e.stats_open, now, Kind::Enter);
    let arriving = |t: &Tween| {
        let t = t.value(now);
        (t, -(1.0 - t) * rise)
    };
    if l.extras.menu_open {
        let anchor = slot_at(if l.extras.menu_is_picture {
            Slot::Picture
        } else {
            Slot::More
        });
        let (alpha, dy) = arriving(&l.extras.menu_in);
        p.with(alpha, dy, |p| {
            menu(
                p,
                anchor.x,
                under,
                output,
                state,
                l.extras,
                l.keyboard_focus.is_some(),
            )
        });
    } else {
        l.extras.menu_rows.clear();
        l.extras.menu_area = Rect::default();
    }
    match state.monitors {
        Some(list) if l.extras.monitor_menu_open => {
            let anchor = slot_at(Slot::Monitors);
            let (alpha, dy) = arriving(&l.extras.monitors_in);
            p.with(alpha, dy, |p| {
                monitor_menu(
                    p,
                    (anchor.x, under),
                    output,
                    (state.host, state.host_os, state.second_screen),
                    list,
                    l.extras,
                    l.keyboard_focus.is_some(),
                )
            });
        }
        _ => {
            l.extras.monitor_rows.clear();
            l.extras.monitor_tiles.clear();
            l.extras.monitor_area = Rect::default();
        }
    }
    l.extras.stats_area = Rect::default();
    if l.extras.stats_open && !state.quality.is_empty() {
        let anchor = slot_at(Slot::Statistics);
        let (alpha, dy) = arriving(&l.extras.stats_in);
        let held = &mut l.extras.stats_width;
        let foot = Foot {
            kept: state.statistics_kept,
            copied: state.copied,
            hover: l.extras.stats_hover,
            focus: l.extras.stats_focus,
        };
        (l.extras.stats_area, l.extras.stats_foot) = p.with(alpha, dy, |p| {
            statistics(p, anchor.x, under, output, state.quality, foot, held)
        });
    } else {
        l.extras.stats_width = 0.0;
        l.extras.stats_foot = Default::default();
        l.extras.stats_hover = None;
        l.extras.stats_focus = None;
    }

    // The tooltip of the slot under the pointer, or with keyboard focus.
    let due = l
        .extras
        .hover_since
        .is_some_and(|t| t.elapsed() >= TOOLTIP_DELAY);
    let tip = match (l.hover, l.keyboard_focus) {
        (Some(i), _) if due => Some(i),
        (None, Some(i)) => Some(i),
        _ => None,
    };
    // The menus and the statistics open where a tooltip would show: while
    // one is open there is none.
    let open = l.extras.menu_open || l.extras.stats_open || l.extras.monitor_menu_open;
    let tip = tip.filter(|_| !open);
    // A tooltip arrives again for each slot it names.
    if tip != l.extras.tip_slot {
        l.extras.tip_slot = tip;
        l.extras.tip_in.jump(0.0);
    }
    l.extras.tip_in.toward(tip.is_some(), now, Kind::Enter);
    if let Some(i) = tip {
        let (name, keys) = named(SLOTS[i], state);
        // 8 from the bar's edge, not from the button inside it.
        let button = l.buttons[i];
        let anchor = Rect {
            y: l.area.y,
            h: l.area.h,
            ..button
        };
        let (alpha, dy) = arriving(&l.extras.tip_in);
        p.with(alpha, dy, |p| p.tooltip(anchor, &name, keys, output));
    }
}

/// How the statistics' foot stands: Keep in View (0) and Copy for AI (1).
#[derive(Clone, Copy, Default)]
struct Foot {
    /// Keep in View is on.
    kept: bool,
    /// Copy for AI was pressed a moment ago.
    copied: bool,
    hover: Option<usize>,
    focus: Option<usize>,
}

/// The least width a sentence under the statistics wraps at.
const NOTE_WIDTH: f32 = 280.0;

/// The statistics under their button: one fact to a line, its name in
/// Small at the left and its value in Mono at the right. `text` is a line
/// each, "Name\tValue"; a line without a tab is a sentence (why the
/// picture is less than it could be), set apart under a divider. Keep in
/// View and Copy for AI are at the foot; returns where the panel is, and
/// where those are.
fn statistics(
    p: &mut Painter,
    x: f32,
    top: f32,
    output: (f32, f32),
    text: &str,
    foot: Foot,
    held: &mut f32,
) -> (Rect, [Rect; 2]) {
    let scale = p.scale;
    let px = |v: f32| (v * scale).round();
    let pad = px(brand::space::S3);
    let gap = px(brand::space::S6);
    let facts: Vec<(&str, &str)> = text.lines().filter_map(|l| l.split_once('\t')).collect();
    let notes: Vec<&str> = text
        .lines()
        .filter(|l| !l.contains('\t') && !l.trim().is_empty())
        .collect();
    let (lh, ch) = (p.line_of(kit::SMALL), p.line_of(kit::CODE));
    let row = lh.max(ch) + px(brand::space::S1);
    let names = facts
        .iter()
        .map(|(n, _)| p.width_of(n, kit::SMALL))
        .fold(0.0, f32::max);
    let values = facts
        .iter()
        .map(|(_, v)| p.width_of(v, kit::CODE))
        .fold(0.0, f32::max);
    let mut inner = (names + gap + values).max(*held - pad * 2.0);
    if !notes.is_empty() {
        inner = inner.max(px(NOTE_WIDTH));
    }
    let notes: Vec<String> = notes
        .iter()
        .flat_map(|note| p.wrap(note, kit::SMALL, inner))
        .collect();
    let divider = if notes.is_empty() || facts.is_empty() {
        0.0
    } else {
        px(brand::space::S2) * 2.0 + px(1.0).max(1.0)
    };
    *held = held.max(inner + pad * 2.0);
    let w = *held;
    let r = Rect {
        x: x.min(output.0 - px(brand::space::S2) - w).max(0.0),
        y: top,
        w,
        h: facts.len() as f32 * row
            + divider
            + notes.len() as f32 * lh
            + px(brand::space::S2)
            + px(brand::size::ICON_BUTTON)
            + px(brand::space::S1)
            + p.copy_height()
            + pad * 2.0,
    };
    p.float(r, px(brand::radius::CARD), color::SURFACE);
    let mut y = r.y + pad;
    for (name, value) in &facts {
        let cy = y + row / 2.0;
        p.say(name, kit::SMALL, r.x + pad, cy - lh / 2.0, color::MUTED);
        let vw = p.width_of(value, kit::CODE);
        p.say(
            value,
            kit::CODE,
            r.x + r.w - pad - vw,
            cy - ch / 2.0,
            color::TEXT,
        );
        y += row;
    }
    if divider > 0.0 {
        y += px(brand::space::S2);
        p.fill(
            Rect {
                x: r.x + pad,
                y,
                w: r.w - pad * 2.0,
                h: px(1.0).max(1.0),
            },
            color::BORDER,
        );
        y += divider - px(brand::space::S2);
    }
    for note in &notes {
        p.say(note, kit::SMALL, r.x + pad, y, color::TEXT);
        y += lh;
    }
    y += px(brand::space::S2);
    // Keep in View, a menu's checkable row the panel's width.
    let edge = px(brand::space::S1);
    let keep = Rect {
        x: r.x + edge,
        y,
        w: r.w - edge * 2.0,
        h: px(brand::size::ICON_BUTTON),
    };
    if foot.hover == Some(0) || foot.focus == Some(0) {
        p.round_rect(keep, px(MENU_ROW_CORNER), color::HOVER);
    }
    let side = px(brand::size::ICON);
    let cy = keep.y + keep.h / 2.0;
    let words = &pace_client::bar_words().keep_statistics;
    p.say(
        words,
        kit::LABEL,
        r.x + pad,
        cy - p.line_of(kit::LABEL) / 2.0,
        if foot.kept {
            color::ACCENT_TEXT
        } else {
            color::TEXT
        },
    );
    if foot.kept {
        let x = r.x + r.w - pad - side;
        p.icon(Icon::Check, x, cy - side / 2.0, side, color::ACCENT_TEXT);
    }
    let copy = p.copy_button(
        &pace_client::for_ai_words().label,
        r.x + pad,
        keep.y + keep.h + px(brand::space::S1),
        foot.copied,
        foot.hover == Some(1),
        foot.focus == Some(1),
    );
    (r, [keep, copy])
}

/// Statistics' one line at the window's top left, 8 from its edges, while
/// Keep in View is on: in a game, how it goes without a hand off the
/// controls. It takes no pointer.
pub fn kept_statistics(p: &mut Painter, line: &str) {
    let pad = p.px(brand::space::S2);
    let r = Rect {
        x: pad,
        y: pad,
        w: p.width_of(line, kit::CODE) + pad * 2.0,
        h: p.px(brand::size::CONTROL_INLINE),
    };
    p.with(0.85, 0.0, |p| {
        p.round_rect(r, p.px(brand::radius::KEY), color::BAR)
    });
    let y = r.y + (r.h - p.line_of(kit::CODE)) / 2.0;
    p.say(line, kit::CODE, r.x + pad, y, color::TEXT);
}

/// The menu under More, or under Picture: rows 32 tall, an icon, a label and key caps;
/// then a divider and Lock the Mouse, Share the Clipboard and Use My
/// Microphone, checkable:
/// the check in the icon place and the label in the accent's text color
/// while on, and a label that never changes.
fn menu(
    p: &mut Painter,
    x: f32,
    top: f32,
    output: (f32, f32),
    state: &BarState,
    extras: &mut Extras,
    keyboard: bool,
) {
    let scale = p.scale;
    let px = |v: f32| (v * scale).round();
    let pad = px(brand::space::S1);
    let row = px(brand::size::ICON_BUTTON);
    let gap = px(brand::space::S2);
    let divider = gap + px(1.0).max(1.0);
    type Row = (
        Option<Icon>,
        std::borrow::Cow<'static, str>,
        &'static [&'static str],
        bool,
    );
    let shape = MenuShape {
        docks: state.docks,
        guests: state.guests,
        others: state.others,
        displays: state.displays,
        mic: state.microphone.is_some(),
        picture: state.picture.filter(|_| extras.menu_is_picture),
        filled: state.filled,
        touch: state.touch,
    };
    let mut rows: Vec<Row> = Vec::with_capacity(16);
    let w = pace_client::bar_words();
    // Each row as `menu_actions` lists it, so a click and a key do what
    // the row says.
    for action in menu_actions(&shape) {
        let row: Row = match action {
            Action::CtrlAltDel => (
                Some(Icon::Keyboard),
                w.ctrl_alt_del.as_str().into(),
                &["Ctrl", "Alt", "End"],
                false,
            ),
            Action::Dock => (
                Some(Icon::ExitFullScreen),
                "Back to Pace Remote".into(),
                &["Ctrl", "Alt", "Shift", "B"],
                false,
            ),
            // Invite a Guest to this computer, and look after its guests:
            // in the app, which draws that flow.
            Action::Guests => (Some(Icon::Link), w.invite_guest.as_str().into(), &[], false),
            Action::DisconnectOthers => (
                Some(Icon::Leave),
                w.disconnect_others.as_str().into(),
                &[],
                false,
            ),
            Action::NextDisplay => (
                Some(Icon::FullScreen),
                "Move Window to Next Monitor".into(),
                &[],
                false,
            ),
            Action::RelativeMouse => (
                state.relative.then_some(Icon::Check),
                w.lock_mouse.as_str().into(),
                &["Ctrl", "Alt", "Shift", "R"],
                state.relative,
            ),
            Action::Clipboard => (
                state.clipboard.then_some(Icon::Check),
                w.share_clipboard.as_str().into(),
                &[],
                state.clipboard,
            ),
            Action::Microphone => {
                let on = state.microphone.unwrap_or(false);
                (
                    on.then_some(Icon::Check),
                    w.use_microphone.as_str().into(),
                    &[],
                    on,
                )
            }
            Action::Trackpad => {
                let on = shape.touch.is_some_and(|(t, _)| t);
                (
                    on.then_some(Icon::Check),
                    pace_viewer::touch_prefs::words::TRACKPAD.into(),
                    &[],
                    on,
                )
            }
            Action::TouchController => {
                let on = shape.touch.is_some_and(|(_, p)| p);
                (
                    on.then_some(Icon::Check),
                    pace_viewer::touch_prefs::words::TOUCH_CONTROLLER.into(),
                    &[],
                    on,
                )
            }
            Action::EditLayout => (
                None,
                pace_viewer::touch_prefs::words::EDIT_LAYOUT.into(),
                &[],
                false,
            ),
            Action::Preset(i) => {
                let preset = pace_client::PicturePreset::ALL[i as usize];
                let on = shape.picture == Some(preset);
                (on.then_some(Icon::Check), preset.name().into(), &[], on)
            }
            Action::Size(size) => {
                let on = (size == pace_client::monitors::PictureSize::Fit)
                    == (shape.filled == Some(true));
                (on.then_some(Icon::Check), size.label().into(), &[], on)
            }
            _ => continue,
        };
        rows.push(row);
    }
    // A divider before the rows that turn something on and off, or
    // before the picture's size.
    let actions = menu_actions(&shape);
    let checkable = actions
        .iter()
        .position(|a| *a == Action::RelativeMouse)
        .unwrap_or(rows.len());
    let size_at = actions.iter().position(|a| matches!(a, Action::Size(_)));
    extras.shape = shape;
    extras.menu_rows.clear();
    // Here Now, under the rows: who else has this computer open.
    let lh = p.line_of(kit::SMALL);
    let here = if shape.picture.is_some() {
        &[]
    } else {
        state.here
    };
    let here_h = if here.is_empty() {
        0.0
    } else {
        divider + lh * (here.len() + 1) as f32 + px(brand::space::S1)
    };
    let side = px(brand::size::ICON);
    let inner = rows
        .iter()
        .map(|(_, label, keys, _)| {
            side + gap * 3.0
                + p.width_of(label, kit::LABEL)
                + if keys.is_empty() {
                    0.0
                } else {
                    px(brand::space::S6) + p.keys_width(keys)
                }
        })
        .fold(0.0, f32::max)
        .max(
            here.iter()
                .map(|l| gap * 2.0 + p.width_of(l, kit::SMALL))
                .fold(0.0, f32::max),
        )
        .max(px(brand::size::SIDEBAR) - pad * 2.0);
    // The presets say what each gives and gives up, under its name,
    // before one is chosen: wide enough for that to read in a few lines.
    let presets_open = actions.iter().any(|a| matches!(a, Action::Preset(_)));
    let inner = if presets_open {
        inner.max(px(MENU_HINT_WIDTH))
    } else {
        inner
    };
    let hint_w = inner - side - gap * 3.0;
    let small = p.line_of(kit::SMALL);
    let hints: Vec<Vec<String>> = actions
        .iter()
        .map(|a| match a {
            Action::Preset(i) => p.wrap(
                state
                    .presets
                    .get(*i as usize)
                    .map_or("", |preset| &preset.says),
                kit::SMALL,
                hint_w,
            ),
            _ => Vec::new(),
        })
        .collect();
    let heights: Vec<f32> = hints
        .iter()
        .map(|h| {
            if h.is_empty() {
                row
            } else {
                row + small * h.len() as f32 + px(brand::space::S1)
            }
        })
        .collect();
    let w = inner + pad * 2.0;
    let whole = heights.iter().sum::<f32>()
        + divider * (usize::from(checkable < rows.len()) + usize::from(size_at.is_some())) as f32
        + here_h
        + pad * 2.0;
    let r = begin_menu(p, extras, (x, top), output, w, whole);
    extras.menu_area = r;
    let mut y = r.y + pad - extras.menu_scroll;
    for (i, (icon, label, keys, chosen)) in rows.iter().enumerate() {
        let chosen = *chosen;
        if i == checkable || Some(i) == size_at {
            y += px(brand::space::S1);
            p.fill(
                Rect {
                    x: r.x + pad + gap,
                    y,
                    w: r.w - pad * 2.0 - gap * 2.0,
                    h: px(1.0).max(1.0),
                },
                color::BORDER,
            );
            y += divider - px(brand::space::S1);
        }
        let rr = Rect {
            x: r.x + pad,
            y,
            w: r.w - pad * 2.0,
            h: heights[i],
        };
        y += heights[i];
        extras.menu_rows.push(rr);
        if extras.menu_hover == Some(i) || (keyboard && extras.menu_focus == i) {
            p.round_rect(rr, px(MENU_ROW_CORNER), color::HOVER);
        }
        let cy = rr.y + row / 2.0;
        let x = rr.x + gap;
        if let Some(icon) = icon {
            p.icon(
                *icon,
                x,
                cy - side / 2.0,
                side,
                if chosen {
                    color::ACCENT_TEXT
                } else {
                    color::MUTED
                },
            );
        }
        let lh = p.line_of(kit::LABEL);
        p.say(
            label,
            kit::LABEL,
            x + side + gap,
            cy - lh / 2.0,
            if chosen {
                color::ACCENT_TEXT
            } else {
                color::TEXT
            },
        );
        if !keys.is_empty() {
            let kw = p.keys_width(keys);
            p.keys(keys, rr.x + rr.w - gap - kw, cy, false);
        }
        let mut hy = rr.y + row - px(brand::space::S1);
        for line in &hints[i] {
            p.say(line, kit::SMALL, x + side + gap, hy, color::MUTED);
            hy += small;
        }
    }
    // Here Now: the other devices that have this computer open, as the
    // app's tabs list them. Disconnect Others is among the rows above.
    if !here.is_empty() {
        y += px(brand::space::S1);
        p.fill(
            Rect {
                x: r.x + pad + gap,
                y,
                w: r.w - pad * 2.0 - gap * 2.0,
                h: px(1.0).max(1.0),
            },
            color::BORDER,
        );
        y += divider - px(brand::space::S1);
        p.say(
            &pace_client::bar_words().here_now,
            kit::SMALL,
            r.x + pad + gap,
            y,
            color::MUTED,
        );
        y += lh;
        for line in here {
            p.say(line, kit::SMALL, r.x + pad + gap, y, color::TEXT);
            y += lh;
        }
    }
    end_menu(p, extras, r);
}

/// The menu under Monitors: a map of the monitors at their places (each a
/// tile; a click shows that monitor), then a row 32 tall for each monitor
/// and All Monitors where the host can show them as one picture, each
/// with its name and its size in Mono, the one shown with the check, and
/// the ways to add a screen where the host says whether it makes one; then, after
/// a divider, Next Monitor with its key caps, and Privacy Screen, checked
/// while the host's own monitors are blank. A row the host cannot do is
/// muted, and choosing it says why. A tile and its row light together
/// under the pointer or the keyboard's focus.
fn monitor_menu(
    p: &mut Painter,
    (x, top): (f32, f32),
    output: (f32, f32),
    (host, os, second): (&str, &str, bool),
    list: &pace_protocol::monitor::Monitors,
    extras: &mut Extras,
    keyboard: bool,
) {
    let scale = p.scale;
    let px = |v: f32| (v * scale).round();
    let pad = px(brand::space::S1);
    let row = px(brand::size::ICON_BUTTON);
    let side = px(brand::size::ICON);
    let gap = px(brand::space::S2);
    let next_keys: &[&str] = &["Ctrl", "Alt", "Shift", "N"];
    use pace_client::monitors as words;
    use pace_protocol::monitor::Shown;
    let menu = words::screen_menu(host, os, list, second);
    // A clickable row, with what it does and a line or two under it.
    struct Row {
        name: String,
        value: String,
        keys: &'static [&'static str],
        chosen: bool,
        muted: bool,
        does: Action,
        hint: Vec<String>,
    }
    // The menu from the top: a group's heading with its hint, its rows,
    // and a line between groups.
    enum Item {
        Line,
        Heading(String, Vec<String>),
        Row(Row),
    }
    let lead = side + gap * 2.0;
    let fixed = list.chosen_on_host && list.shown != Shown::Fitted;
    let own = list.choices();
    let mut rows: Vec<Row> = own
        .iter()
        .enumerate()
        .map(|(i, c)| Row {
            name: words::label(list, c),
            value: words::size(list, c),
            keys: &[],
            chosen: *c == list.shown,
            muted: fixed,
            does: Action::ShowMonitor(i as u8),
            hint: Vec::new(),
        })
        .collect();
    // All Monitors first: the computer exactly as it is set up.
    let all_first = usize::from(own.last() == Some(&Shown::All));
    rows.rotate_right(all_first);
    rows.extend(menu.add_rows.iter().map(|j| Row {
        name: j.label.clone(),
        value: String::new(),
        keys: &[],
        chosen: j.chosen,
        muted: !j.can,
        does: Action::Join(j.way),
        hint: Vec::new(),
    }));
    let privacy = list.privacy.as_ref();
    extras.monitor_shown = rows.iter().position(|r| r.chosen).unwrap_or(0);
    if std::mem::take(&mut extras.monitor_focus_due) {
        extras.monitor_focus = extras.monitor_shown;
    }
    let own_rows = own.len();
    let widest = rows
        .iter()
        .map(|r| {
            lead + p.width_of(&r.name, kit::LABEL)
                + px(brand::space::S6)
                + p.width_of(&r.value, kit::CODE)
        })
        .chain([lead
            + p.width_of(&pace_client::bar_words().next_monitor, kit::LABEL)
            + px(brand::space::S6)
            + p.keys_width(next_keys)])
        .fold(0.0, f32::max)
        + gap;
    // The kit's menu is the sidebar's width unless a row needs more, and
    // wide enough that a hint takes two lines at most.
    let inner = widest.max(px(300.0) - pad * 2.0);
    let divider = px(brand::space::S2) + px(1.0).max(1.0);
    let wrapped = |p: &mut Painter, text: &str, width: f32| -> Vec<String> {
        let mut lines = Vec::new();
        let mut line = String::new();
        for word in text.split_whitespace() {
            let longer = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if p.width_of(&longer, kit::SMALL) > width && !line.is_empty() {
                lines.push(std::mem::replace(&mut line, word.to_owned()));
            } else {
                line = longer;
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
        lines
    };
    let under_heading = inner - gap * 2.0;
    let under_row = inner - lead - gap;
    for (row, join) in rows[own_rows..].iter_mut().zip(&menu.add_rows) {
        let text = if join.why_not.is_empty() {
            &join.hint
        } else {
            &join.why_not
        };
        row.hint = wrapped(p, text, under_row);
    }
    let mut add = rows.split_off(own_rows);
    let mut items = vec![Item::Heading(
        menu.own_heading.clone(),
        wrapped(p, &menu.own_hint, under_heading),
    )];
    items.extend(rows.drain(..).map(Item::Row));
    if !add.is_empty() {
        items.push(Item::Line);
        items.push(Item::Heading(
            menu.add_heading.clone(),
            wrapped(p, &menu.add_hint, under_heading),
        ));
        items.extend(add.drain(..).map(Item::Row));
    }
    if list.choosable() || privacy.is_some() || list.one_screen.is_some() {
        items.push(Item::Line);
    }
    // Nothing to step through with one monitor.
    if list.choosable() {
        items.push(Item::Row(Row {
            name: pace_client::bar_words().next_monitor.clone(),
            value: String::new(),
            keys: next_keys,
            chosen: false,
            muted: false,
            does: Action::NextMonitor,
            hint: Vec::new(),
        }));
    }
    if let Some(privacy) = privacy {
        let text = match (!privacy.on).then(|| privacy.can.why_not()).flatten() {
            Some(why) => words::sentence(why),
            None => menu.privacy_hint.clone(),
        };
        items.push(Item::Row(Row {
            name: menu.privacy.clone(),
            value: String::new(),
            keys: &[],
            chosen: privacy.on,
            muted: !privacy.on && !privacy.can.is_yes(),
            does: Action::Privacy,
            hint: wrapped(p, &text, under_row),
        }));
    }
    if let Some(one) = &list.one_screen {
        let text = match (!one.on).then(|| one.can.why_not()).flatten() {
            Some(why) => words::sentence(why),
            None => menu.one_screen_hint.clone(),
        };
        items.push(Item::Row(Row {
            name: menu.one_screen.clone(),
            value: String::new(),
            keys: &[],
            chosen: one.on,
            muted: !one.on && !one.can.is_yes(),
            does: Action::OneScreen,
            hint: wrapped(p, &text, under_row),
        }));
        let sized = one.sized || one.sized_note.is_some();
        let text = match one.sized_note.as_deref().filter(|_| one.on) {
            Some(note) if one.sized => format!("Sized to {note}."),
            Some(note) => words::sentence(note),
            None => menu.one_screen_sized_hint.clone(),
        };
        items.push(Item::Row(Row {
            name: menu.one_screen_sized.clone(),
            value: String::new(),
            keys: &[],
            chosen: one.on && sized,
            muted: !one.on,
            does: Action::OneScreenSized,
            hint: wrapped(p, &text, under_row),
        }));
    }
    extras.monitor_does = items
        .iter()
        .filter_map(|item| match item {
            Item::Row(r) => Some(r.does),
            _ => None,
        })
        .collect();
    let small = p.line_of(kit::SMALL);
    let heading = p.line_of(kit::LABEL) + px(brand::space::S2);
    let hint_h = |lines: &[String]| {
        if lines.is_empty() {
            0.0
        } else {
            lines.len() as f32 * small + px(brand::space::S1)
        }
    };
    let items_h: f32 = items
        .iter()
        .map(|item| match item {
            Item::Line => divider,
            Item::Heading(_, hint) => heading + hint_h(hint),
            Item::Row(r) => row + hint_h(&r.hint),
        })
        .sum();
    // The map: the desktop's shape within the menu's width, at most 88
    // tall, with an added screen at its real place.
    let map_w = inner - gap * 2.0;
    let (map_pw, map_ph) = (menu.map_width.max(1) as f32, menu.map_height.max(1) as f32);
    let fit = (map_w / map_pw).min(px(88.0) / map_ph);
    let map_h = if menu.tiles.len() > 1 {
        (map_ph * fit).round()
    } else {
        0.0
    };
    let map_block = if map_h > 0.0 {
        px(brand::space::S2) + map_h + px(brand::space::S2) + divider
    } else {
        0.0
    };
    let w = inner + pad * 2.0;
    let whole = map_block + items_h + pad * 2.0;
    let r = begin_menu(p, extras, (x, top), output, w, whole);
    extras.monitor_area = r;
    extras.monitor_rows.clear();
    extras.monitor_tiles.clear();
    let lh = p.line_of(kit::LABEL);
    let ch = p.line_of(kit::CODE);
    let mut y = r.y + pad - extras.menu_scroll;
    let focus = |i: usize| keyboard && extras.monitor_focus == i;
    // The monitor lit in both the map and the rows.
    let lit = extras
        .monitor_tile_hover
        .map(|tile| tile + all_first)
        .or(extras.monitor_hover)
        .or(keyboard.then_some(extras.monitor_focus));
    let line = |p: &mut Painter, y: &mut f32| {
        *y += px(brand::space::S1);
        p.fill(
            Rect {
                x: r.x + pad + gap,
                y: *y,
                w: r.w - pad * 2.0 - gap * 2.0,
                h: px(1.0).max(1.0),
            },
            color::BORDER,
        );
        *y += divider - px(brand::space::S1);
    };
    if map_h > 0.0 {
        y += px(brand::space::S2);
        let left = r.x + pad + gap + (map_w - map_pw * fit) / 2.0;
        let inset = px(1.0).max(1.0);
        for (i, tile) in menu.tiles.iter().enumerate() {
            let t = Rect {
                x: (left + tile.x * map_pw * fit + inset).round(),
                y: (y + tile.y * map_ph * fit + inset).round(),
                w: (tile.width * map_pw * fit - inset * 2.0).round().max(2.0),
                h: (tile.height * map_ph * fit - inset * 2.0).round().max(2.0),
            };
            let radius = px(brand::radius::KEY);
            p.round_rect(
                t,
                radius,
                if tile.chosen {
                    color::ACCENT_SOFT
                } else {
                    color::HOVER
                },
            );
            // The tile under the pointer or the focus: a heavier border.
            // The added screen is not a row of its own to go to.
            let hot = tile.monitor.is_some() && lit == Some(i + all_first);
            let edge = if hot { 2.0 } else { 1.0 };
            let border = if hot {
                color::ACCENT_TEXT
            } else if tile.chosen {
                color::ACCENT
            } else {
                color::BORDER_STRONG
            };
            if tile.monitor.is_some() {
                p.round_border(t, radius, px(edge).max(edge), border);
            } else {
                // What Pace Remote made, not a monitor the computer has.
                p.dashed(t, px(1.0).max(1.0), px(4.0), border);
            }
            // Its number, as its row names it ("Monitor 2"), where it fits.
            if !tile.label.is_empty() {
                let (lw, lh) = (p.width_of(&tile.label, kit::LABEL), p.line_of(kit::LABEL));
                if lw < t.w && lh < t.h {
                    let ink = if tile.chosen {
                        color::ACCENT_TEXT
                    } else {
                        color::MUTED
                    };
                    p.say(
                        &tile.label,
                        kit::LABEL,
                        (t.x + (t.w - lw) / 2.0).round(),
                        (t.y + (t.h - lh) / 2.0).round(),
                        ink,
                    );
                }
            }
            if tile.monitor.is_some() {
                extras.monitor_tiles.push(t);
            }
        }
        y += map_h + px(brand::space::S2);
        line(p, &mut y);
    }
    let mut i = 0;
    for item in &items {
        match item {
            Item::Line => line(p, &mut y),
            Item::Heading(text, hint) => {
                let x = r.x + pad + gap;
                p.say(text, kit::LABEL, x, y + px(brand::space::S1), color::TEXT);
                y += heading;
                for l in hint {
                    p.say(l, kit::SMALL, x, y, color::MUTED);
                    y += small;
                }
                if !hint.is_empty() {
                    y += px(brand::space::S1);
                }
            }
            Item::Row(item) => {
                let rr = Rect {
                    x: r.x + pad,
                    y,
                    w: r.w - pad * 2.0,
                    h: row,
                };
                if lit == Some(i) || focus(i) {
                    p.round_rect(rr, px(MENU_ROW_CORNER), color::HOVER);
                }
                let cy = rr.y + row / 2.0;
                let x = rr.x + gap;
                if item.chosen {
                    p.icon(Icon::Check, x, cy - side / 2.0, side, color::ACCENT_TEXT);
                }
                p.say(
                    &item.name,
                    kit::LABEL,
                    x + side + gap,
                    cy - lh / 2.0,
                    if item.chosen {
                        color::ACCENT_TEXT
                    } else if item.muted {
                        color::MUTED
                    } else {
                        color::TEXT
                    },
                );
                if item.keys.is_empty() {
                    let vw = p.width_of(&item.value, kit::CODE);
                    p.say(
                        &item.value,
                        kit::CODE,
                        rr.x + rr.w - gap - vw,
                        cy - ch / 2.0,
                        color::MUTED,
                    );
                } else {
                    let kw = p.keys_width(item.keys);
                    p.keys(item.keys, rr.x + rr.w - gap - kw, cy, false);
                }
                extras.monitor_rows.push(rr);
                y += row;
                for l in &item.hint {
                    p.say(l, kit::SMALL, r.x + pad + lead, y, color::MUTED);
                    y += small;
                }
                if !item.hint.is_empty() {
                    y += px(brand::space::S1);
                }
                i += 1;
            }
        }
    }
    end_menu(p, extras, r);
}

/// More and Monitors share the same space under the bar. Only one is open.
fn begin_menu(
    p: &mut Painter,
    extras: &mut Extras,
    (x, top): (f32, f32),
    output: (f32, f32),
    w: f32,
    whole: f32,
) -> Rect {
    let scale = p.scale;
    let px = |v: f32| (v * scale).round();
    let pad = px(brand::space::S1);
    let row = px(brand::size::ICON_BUTTON);
    // Down to 8 from the window's bottom; taller than that, it scrolls.

    let room = (output.1 - top - px(brand::space::S2)).max(row * 3.0);
    let r = Rect {
        x: x.min(output.0 - px(brand::space::S2) - w).max(0.0),
        y: top,
        w,
        h: whole.min(room),
    };
    extras.menu_most = whole - r.h;
    extras.menu_step = row;
    extras.menu_scroll = extras.menu_scroll.clamp(0.0, extras.menu_most);
    extras.menu_seen = (r.y + pad, r.y + r.h - pad);
    let scrolls = extras.menu_most > 0.0;
    p.float(r, px(brand::radius::CARD), color::SURFACE);
    if scrolls {
        p.clip(Some(Rect {
            x: r.x,
            y: r.y + pad,
            w: r.w,
            h: r.h - pad * 2.0,
        }));
    }
    r
}

fn end_menu(p: &mut Painter, extras: &Extras, r: Rect) {
    let scale = p.scale;
    let px = |v: f32| (v * scale).round();
    let pad = px(brand::space::S1);
    let row = extras.menu_step;
    if extras.menu_most > 0.0 {
        p.clip(None);
        // Where the rows in view are among them all: a thumb at the
        // right edge, as a scrolling list shows it.
        let (seen_top, seen_bottom) = extras.menu_seen;
        let track = seen_bottom - seen_top;
        let content = track + extras.menu_most;
        let thumb = (track * track / content).max(row);
        let at = (track - thumb) * extras.menu_scroll / extras.menu_most;
        let side = px(brand::space::S1);
        p.round_rect(
            Rect {
                x: r.x + r.w - side - px(2.0),
                y: seen_top + at,
                w: side,
                h: thumb,
            },
            side / 2.0,
            color::BORDER_STRONG,
        );
        // A hairline where rows are cut off, above or below, so a line cut
        // in half reads as more to scroll to, not as the menu's end.
        let line = |p: &mut Painter, y: f32| {
            p.fill(
                Rect {
                    x: r.x + pad,
                    y,
                    w: r.w - pad * 2.0,
                    h: px(1.0).max(1.0),
                },
                color::BORDER,
            )
        };
        if extras.menu_scroll > 0.0 {
            line(p, seen_top);
        }
        if extras.menu_scroll < extras.menu_most {
            line(p, seen_bottom - px(1.0).max(1.0));
        }
    }
}

/// How wide a picture state's mark is: the gauge, and its label beside it
/// while it begins.
fn state_mark_width(p: &Painter, state: &pace_client::PictureState, cue: bool) -> f32 {
    let side = p.px(brand::size::ICON);
    if cue {
        side + p.px(brand::space::S1) + p.width_of(&state.label, kit::STATUS)
    } else {
        side
    }
}

/// A picture state's mark (brand/README.md, "Picture State"): the gauge in
/// amber with its left edge at `x`, centered on `cy`, and its label beside
/// it while it begins. Returns its width.
fn state_mark(
    p: &mut Painter,
    state: &pace_client::PictureState,
    cue: bool,
    x: f32,
    cy: f32,
) -> f32 {
    let side = p.px(brand::size::ICON);
    p.icon(Icon::Gauge, x, cy - side / 2.0, side, color::WARNING);
    if cue {
        let lh = p.line_of(kit::STATUS);
        p.say(
            &state.label,
            kit::STATUS,
            x + side + p.px(brand::space::S1),
            cy - lh / 2.0,
            color::TEXT,
        );
    }
    state_mark_width(p, state, cue)
}

/// The picture state's chip while the bar that carries its mark is away:
/// at the top right, 8 from the edges, between `room`'s two sides (past
/// the open bar, left of the keyboard's marker), or not at all where it
/// doesn't fit. Returns where it was drawn, for the pointer; under it, its
/// title shows (`over`).
pub fn state_chip(
    p: &mut Painter,
    output: (f32, f32),
    state: &pace_client::PictureState,
    cue: bool,
    room: (f32, f32),
    over: bool,
) -> Option<Rect> {
    let pad = p.px(brand::space::S2);
    let w = pad * 2.0 + state_mark_width(p, state, cue);
    let h = p.px(brand::size::CONTROL_INLINE);
    let r = Rect {
        x: room.1 - w - p.px(brand::space::S2),
        y: p.px(brand::space::S2),
        w,
        h,
    };
    if r.x < room.0 + p.px(brand::space::S2) {
        return None;
    }
    p.float(r, h / 2.0, color::BAR);
    state_mark(p, state, cue, r.x + pad, r.y + h / 2.0);
    if over {
        p.tooltip(r, &state.title, &[], output);
    }
    Some(r)
}

/// The small marker that the keyboard is grabbed, while the bar is away:
/// at the top right, 8 from the edges. Returns where it was drawn.
pub fn grabbed(p: &mut Painter, output: (f32, f32)) -> Rect {
    let pad = p.px(brand::space::S2);
    let side = p.px(brand::size::ICON);
    let words = "Keys Captured";
    let w = pad
        + side
        + p.px(brand::space::S2)
        + p.width_of(words, kit::STATUS)
        + pad
        + p.px(brand::space::S1);
    let h = p.px(brand::size::CONTROL_INLINE + brand::space::S1);
    let r = Rect {
        x: output.0 - w - p.px(brand::space::S2),
        y: p.px(brand::space::S2),
        w,
        h,
    };
    p.float(r, h / 2.0, color::BAR);
    let cy = r.y + h / 2.0;
    p.icon(
        Icon::Keyboard,
        r.x + pad,
        cy - side / 2.0,
        side,
        color::TEXT,
    );
    let lh = p.line_of(kit::STATUS);
    p.say(
        words,
        kit::STATUS,
        r.x + pad + side + p.px(brand::space::S2),
        cy - lh / 2.0,
        color::TEXT,
    );
    r
}

/// What the not-live panel's buttons do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PanelAct {
    Reconnect,
    Leave,
    /// Open the computer again once the session ended: joining whoever
    /// is there, or disconnecting them (`others`).
    Again {
        others: bool,
    },
    /// Ask the computer to make this device's screen again, while the
    /// picture is black for want of it.
    TryAgain,
    /// Wake the computer while reconnecting (`Session::wake_computer`).
    Wake,
    /// Copy what happened, for an assistant or a bug report.
    CopyForAi,
}

impl PanelAct {
    /// What a button of the core's panel or banner does here.
    pub fn of(act: pace_client::SessionAct) -> Self {
        use pace_client::SessionAct as A;
        match act {
            A::Close => Self::Leave,
            A::OpenAgain => Self::Again { others: false },
            A::DisconnectOthers => Self::Again { others: true },
            A::Wake => Self::Wake,
            A::ReconnectNow => Self::Reconnect,
        }
    }
}

/// The centered panel over the dimmed picture when the session has no
/// picture to keep (connected, but nothing comes) or has ended: what
/// happened, one sentence, and its buttons. Works with the mouse, and
/// with Enter (the right button), Escape (Leave) and C (Copy for AI). A
/// session that
/// dropped and is coming back keeps its picture under a [`Banner`]
/// instead.
#[derive(Default)]
pub struct NotLive {
    /// As drawn; Copy for AI first, where there is one.
    buttons: Vec<(Rect, PanelAct)>,
    hover: Option<usize>,
}

impl NotLive {
    /// Draws it, with `buttons` (label, act, whether it is the main one)
    /// in their order at the bottom right, and Copy for AI under the words
    /// where something went wrong (`copy`: whether it was just pressed).
    pub fn draw(
        &mut self,
        p: &mut Painter,
        output: (f32, f32),
        title: &str,
        sentence: &str,
        copy: Option<bool>,
        buttons: &[(&str, PanelAct, bool)],
    ) {
        p.fill(
            Rect {
                x: 0.0,
                y: 0.0,
                w: output.0,
                h: output.1,
            },
            color::BACKDROP,
        );
        let pad = p.px(brand::space::S6);
        let width = (output.0 - 2.0 * p.px(brand::space::S4)).clamp(p.px(240.0), p.px(440.0));
        let inner = width - 2.0 * pad;
        let title_px = p.px(kit::HEADING.size);
        let body_px = p.px(kit::BODY.size);
        let titles = p.font.wrap_in(kit::HEADING.face, title, title_px, inner);
        let lines = p.font.wrap_in(kit::BODY.face, sentence, body_px, inner);
        let (th, bh) = (p.line_of(kit::HEADING), p.line_of(kit::BODY));
        let button_h = p.px(brand::COMFORTABLE.control);
        let gap = p.px(brand::space::S2);
        let height = pad * 2.0
            + titles.len() as f32 * th
            + if sentence.is_empty() {
                0.0
            } else {
                gap + lines.len() as f32 * bh
            }
            + copy.map_or(0.0, |_| gap + p.copy_height())
            + p.px(brand::space::S6)
            + button_h;
        let area = Rect {
            x: ((output.0 - width) / 2.0).max(0.0),
            y: ((output.1 - height) / 2.0).max(0.0),
            w: width,
            h: height,
        };
        p.float(area, p.px(brand::radius::SHEET), color::SURFACE);
        let mut y = area.y + pad;
        for line in &titles {
            p.say(line, kit::HEADING, area.x + pad, y, color::TEXT);
            y += th;
        }
        if !sentence.is_empty() {
            y += gap;
            for line in &lines {
                p.say(line, kit::BODY, area.x + pad, y, color::MUTED);
                y += bh;
            }
        }
        let hover = self.hover;
        self.buttons.clear();
        if let Some(copied) = copy {
            let label = pace_client::for_ai_words().label;
            let r = p.copy_button(
                &label,
                area.x + pad,
                y + gap,
                copied,
                hover == Some(0),
                false,
            );
            self.buttons.push((r, PanelAct::CopyForAi));
        }
        // The buttons at the bottom right, in their order: the main one
        // last.
        let by = area.y + area.h - pad - button_h;
        let widths: Vec<f32> = buttons
            .iter()
            .map(|(l, _, _)| p.button_width(l, None))
            .collect();
        let mut x = area.x + area.w
            - pad
            - widths.iter().sum::<f32>()
            - gap * buttons.len().saturating_sub(1) as f32;
        let first = self.buttons.len();
        for (i, (label, act, main)) in buttons.iter().enumerate() {
            let kind = if *main {
                kit::Kind::Primary
            } else {
                kit::Kind::Secondary
            };
            let on = hover == Some(first + i);
            let r = p.button(label, kind, x, by, on, false, None);
            self.buttons.push((r, *act));
            x += widths[i] + gap;
        }
    }
}

impl Pressable for NotLive {
    fn point(&mut self, x: f32, y: f32) -> bool {
        let hover = self.buttons.iter().position(|(r, _)| r.contains(x, y));
        std::mem::replace(&mut self.hover, hover) != hover
    }

    fn click(&self, x: f32, y: f32) -> Option<PanelAct> {
        self.buttons
            .iter()
            .find(|(r, _)| r.contains(x, y))
            .map(|(_, a)| *a)
    }

    /// Enter: the button at the right. Escape: Leave. C: Copy for AI.
    fn key(&self, code: sdl3::keyboard::Scancode) -> Option<PanelAct> {
        use sdl3::keyboard::Scancode;
        match code {
            Scancode::Return | Scancode::KpEnter => self.buttons.last().map(|(_, a)| *a),
            Scancode::Escape => Some(PanelAct::Leave),
            Scancode::C => self
                .buttons
                .iter()
                .map(|(_, a)| *a)
                .find(|a| *a == PanelAct::CopyForAi),
            _ => None,
        }
    }
}

/// What takes the mouse and keys while the session is not live: the
/// not-live panel or the banner.
pub trait Pressable {
    /// The pointer moved: true when what is shown changed.
    fn point(&mut self, x: f32, y: f32) -> bool;
    /// A click at `x`, `y`.
    fn click(&self, x: f32, y: f32) -> Option<PanelAct>;
    /// A key pressed.
    fn key(&self, code: sdl3::keyboard::Scancode) -> Option<PanelAct>;
}

/// A session that dropped and is coming back, or a host gone quiet: a
/// slim banner at the top of the window, over the picture, which stays as
/// it was, undimmed, so what was on the screen can still be read. What
/// happened, since when and why; then Leave and Reconnect Now. It floats,
/// so it takes the strong border, on the warning's soft tint. One spinner,
/// on what is working: at the start of the banner while it waits for the
/// next attempt, on Reconnect Now while an attempt runs (which then takes
/// no press, and the banner shows its amber lamp instead).
#[derive(Default)]
pub struct Banner {
    buttons: Vec<(Rect, PanelAct)>,
    hover: Option<usize>,
    attempting: bool,
}

impl Banner {
    /// Draws it, its top edge at `top`, with `offers` (the core's banner's
    /// buttons, Disconnect first, drawn Quiet). While `attempting`,
    /// Reconnect Now says `busy` and takes no press. Returns its bottom
    /// edge.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        p: &mut Painter,
        output: (f32, f32),
        top: f32,
        title: &str,
        detail: &str,
        offers: &[(&str, PanelAct)],
        attempting: bool,
        busy: &str,
    ) -> f32 {
        self.attempting = attempting;
        let edge = p.px(brand::space::S2);
        let (pad_x, pad_y) = (p.px(brand::space::S3), p.px(brand::space::S2));
        let gap = p.px(brand::space::S3);
        let between = p.px(brand::space::S2);
        let side = p.px(brand::size::ICON);
        let width = (output.0 - 2.0 * edge).min(p.px(600.0)).max(p.px(200.0));
        let widths: Vec<f32> = offers
            .iter()
            .map(|(l, a)| p.button_width(l, (*a == PanelAct::Reconnect).then_some(busy)))
            .collect();
        let offers_w: f32 = widths.iter().map(|w| w + between).sum::<f32>() - between;
        let buttons_w = offers_w + gap;
        let text_w = (width - 2.0 * pad_x - side - gap - buttons_w).max(p.px(80.0));
        let small = p
            .font
            .wrap_in(kit::SMALL.face, detail, p.px(kit::SMALL.size), text_w);
        let small: Vec<String> = small.into_iter().take(2).collect();
        let (label_lh, small_lh) = (p.line_of(kit::LABEL), p.line_of(kit::SMALL));
        let words_h = label_lh + p.px(brand::space::S0_5) + small.len() as f32 * small_lh;
        let button_h = p.px(brand::COMFORTABLE.control);
        let inner = words_h.max(button_h);
        let area = Rect {
            x: ((output.0 - width) / 2.0).max(0.0),
            y: top,
            w: width,
            h: inner + 2.0 * pad_y,
        };
        p.float(area, p.px(brand::radius::CARD), color::WARNING_SOFT);
        let cy = area.y + area.h / 2.0;
        let lead_x = area.x + pad_x + side / 2.0;
        // One spinner: here while it waits, on Reconnect Now during an
        // attempt.
        let reconnects = offers.iter().any(|(_, a)| *a == PanelAct::Reconnect);
        if reconnects && !attempting {
            p.spinner(lead_x, cy, side, color::WARNING);
        } else {
            p.lamp(lead_x, cy, color::WARNING);
        }
        let x = area.x + pad_x + side + gap;
        let mut y = area.y + (area.h - words_h) / 2.0;
        p.say(title, kit::LABEL, x, y, color::TEXT);
        y += label_lh + p.px(brand::space::S0_5);
        for line in &small {
            p.say(line, kit::SMALL, x, y, color::MUTED);
            y += small_lh;
        }
        // At the right, in the core's order: Disconnect (Quiet), then
        // what helps.
        let by = cy - button_h / 2.0;
        let mut bx = area.x + area.w - pad_x - offers_w;
        self.buttons.clear();
        for (i, (label, act)) in offers.iter().enumerate() {
            let r = p.button(
                label,
                if *act == PanelAct::Leave {
                    kit::Kind::Quiet
                } else {
                    kit::Kind::Secondary
                },
                bx,
                by,
                self.hover == Some(i),
                false,
                (*act == PanelAct::Reconnect).then_some((busy, attempting)),
            );
            self.buttons.push((r, *act));
            bx += widths[i] + between;
        }
        if self.hover.is_some_and(|i| i >= self.buttons.len()) {
            self.hover = None;
        }
        area.y + area.h
    }
}

impl Pressable for Banner {
    fn point(&mut self, x: f32, y: f32) -> bool {
        let hover = self.buttons.iter().position(|(r, _)| r.contains(x, y));
        std::mem::replace(&mut self.hover, hover) != hover
    }

    /// Leave, or Reconnect Now unless an attempt runs.
    fn click(&self, x: f32, y: f32) -> Option<PanelAct> {
        self.buttons
            .iter()
            .find(|(r, _)| r.contains(x, y))
            .map(|(_, a)| *a)
            .filter(|a| !(*a == PanelAct::Reconnect && self.attempting))
    }

    /// Enter: Reconnect Now, unless an attempt runs. Input is held from
    /// the host while the banner shows, so the key is free. Leave takes a
    /// click only: an Escape meant for the remote program must not end
    /// the session.
    fn key(&self, code: sdl3::keyboard::Scancode) -> Option<PanelAct> {
        use sdl3::keyboard::Scancode;
        let can_reconnect =
            self.buttons.iter().any(|(_, a)| *a == PanelAct::Reconnect) && !self.attempting;
        match code {
            Scancode::Return | Scancode::KpEnter if can_reconnect => Some(PanelAct::Reconnect),
            _ => None,
        }
    }
}
