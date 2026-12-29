//! Input on Wayland through the sharing session the capture opened, by its
//! route: Mutter's or KWin's own input, or the portal's RemoteDesktop.
//!
//! Positions arrive as fractions of the picture and land on a pixel of one
//! of the monitors it shows (`pointer_to_piece`: in a gap between monitors,
//! the nearest monitor's edge), which `Sharing::point` gives the route in
//! the coordinates it takes: the compositor's logical pixels, followed by
//! `compositor`, which differ from the picture's by the display scale. Keys
//! go by Linux key code; typed text goes by the key that makes it in the
//! desk's layout, and otherwise by keysym. KWin types any keysym, loading a
//! keymap with it for the moment. Mutter types only what the layout has and
//! drops the rest.

use super::{
    layout,
    sharing::{self, Sharing},
};
use crate::{
    keymap,
    platform::{DesktopArea, InputInjector, Piece, Screen, pointer_to_piece},
};
use anyhow::Context;
use pace_protocol::input::InputEvent;
use std::{collections::BTreeSet, sync::Arc};

// From <linux/input-event-codes.h>.
const BTN_LEFT: i32 = 0x110;
const BTN_RIGHT: i32 = 0x111;
const BTN_MIDDLE: i32 = 0x112;
const BTN_SIDE: i32 = 0x113;
const BTN_EXTRA: i32 = 0x114;

/// Linux key codes of Shift, Ctrl, Alt and Super, left and right.
const MODIFIERS: [i32; 8] = [42, 54, 29, 97, 56, 100, 125, 126];

const AXIS_VERTICAL: u32 = 0;
const AXIS_HORIZONTAL: u32 = 1;

pub struct WaylandInput {
    session: Arc<Sharing>,
    /// What the picture's capture reads, which the input follows.
    lane: sharing::Lane,
    /// The picture's place on the desktop, and the monitors it shows.
    area: DesktopArea,
    pieces: Vec<Piece>,
    keyboard: bool,
    pointer: bool,
    held_keys: BTreeSet<i32>,
    held_buttons: BTreeSet<i32>,
    wheel: (i32, i32),
    warned: bool,
    /// Said once: GNOME dropped a character the layout does not have.
    said_dropped: bool,
}

impl WaylandInput {
    pub fn open(lane: sharing::Lane, area: DesktopArea) -> anyhow::Result<Self> {
        let session = lane
            .current()
            .context("the screen-sharing session the input belongs to is not open")?;
        let keyboard = session.devices & 1 != 0;
        let pointer = session.devices & 2 != 0;
        if !keyboard || !pointer {
            tracing::warn!(
                "the owner allowed {}: the viewer's {} will be ignored",
                match (keyboard, pointer) {
                    (true, false) => "the keyboard but not the pointer",
                    (false, true) => "the pointer but not the keyboard",
                    _ => "viewing only",
                },
                match (keyboard, pointer) {
                    (true, false) => "pointer",
                    (false, true) => "keys",
                    _ => "pointer and keys",
                }
            );
        }
        Ok(Self {
            session,
            lane,
            area,
            pieces: vec![Piece::whole(area)],
            keyboard,
            pointer,
            held_keys: BTreeSet::new(),
            held_buttons: BTreeSet::new(),
            wheel: (0, 0),
            warned: false,
            said_dropped: false,
        })
    }

    fn key(&mut self, code: i32, down: bool) -> anyhow::Result<()> {
        if down {
            self.held_keys.insert(code);
        } else {
            self.held_keys.remove(&code);
        }
        self.session.key(code, down)
    }

    fn button(&mut self, code: i32, down: bool) -> anyhow::Result<()> {
        if down {
            self.held_buttons.insert(code);
        } else {
            self.held_buttons.remove(&code);
        }
        self.session.button(code, down)
    }

    fn scroll(&mut self, dx: i16, dy: i16) -> anyhow::Result<()> {
        // The wire's positive dy scrolls up, every route's positive steps
        // down.
        if self.session.glides() {
            if dy != 0 {
                self.session.glide(AXIS_VERTICAL, -(dy as f64) / 120.0)?;
            }
            if dx != 0 {
                self.session.glide(AXIS_HORIZONTAL, dx as f64 / 120.0)?;
            }
            return Ok(());
        }
        // Whole notches, as on X11; fractions carry over.
        self.wheel.0 += dx as i32;
        self.wheel.1 += dy as i32;
        let (steps_x, steps_y) = (self.wheel.0 / 120, self.wheel.1 / 120);
        self.wheel.0 -= steps_x * 120;
        self.wheel.1 -= steps_y * 120;
        if steps_y != 0 {
            self.session.axis(AXIS_VERTICAL, -steps_y)?;
        }
        if steps_x != 0 {
            self.session.axis(AXIS_HORIZONTAL, steps_x)?;
        }
        Ok(())
    }

    /// Types `text`: each character by the key and modifiers that make it
    /// in the desk's layout, else by keysym.
    fn type_text(&mut self, text: &str) -> anyhow::Result<()> {
        let s = self.session.clone();
        let press = |code: i32, down: bool| s.key(code, down);
        for c in text.chars() {
            let Some(keysym) = keymap::char_to_keysym(c) else {
                continue;
            };
            let stroke = s
                .stroke(keysym)
                .or_else(|| layout::keysym_for_char(c).and_then(|k| s.stroke(k)));
            match stroke {
                Some(stroke) => {
                    // Modifiers the viewer holds would change the
                    // character; they are let go for it and pressed again.
                    let held: Vec<i32> = self
                        .held_keys
                        .iter()
                        .copied()
                        .filter(|k| MODIFIERS.contains(k))
                        .collect();
                    for &k in &held {
                        press(k, false)?;
                    }
                    if stroke.shift {
                        press(layout::LEFT_SHIFT, true)?;
                    }
                    if stroke.altgr {
                        press(layout::RIGHT_ALT, true)?;
                    }
                    press(stroke.code, true)?;
                    press(stroke.code, false)?;
                    if stroke.altgr {
                        press(layout::RIGHT_ALT, false)?;
                    }
                    if stroke.shift {
                        press(layout::LEFT_SHIFT, false)?;
                    }
                    for &k in &held {
                        press(k, true)?;
                    }
                }
                None => {
                    if !self.said_dropped && super::desktop() == super::Desktop::Gnome {
                        self.said_dropped = true;
                        tracing::warn!(
                            "GNOME types only what its keyboard layout has, so a character \
                             outside it is not typed: add a layout that has it in Settings"
                        );
                    }
                    for down in [true, false] {
                        s.keysym(keysym, down)?;
                    }
                }
            }
        }
        Ok(())
    }
}

impl Drop for WaylandInput {
    fn drop(&mut self) {
        self.release_all();
    }
}

impl InputInjector for WaylandInput {
    fn for_screen(screen: &Screen, area: DesktopArea) -> anyhow::Result<Self> {
        Self::open(screen.lane.clone(), area)
    }

    fn apply(&mut self, event: &InputEvent) -> anyhow::Result<()> {
        let allowed = match event {
            InputEvent::Key { .. } | InputEvent::Text(_) => self.keyboard,
            _ => self.pointer,
        };
        if !allowed {
            if !self.warned {
                self.warned = true;
                tracing::info!("input the owner did not allow is dropped");
            }
            return Ok(());
        }
        match event {
            InputEvent::PointerAbs { x, y } => {
                // The pixel the viewer pointed at, at its corner, on the
                // monitor it is on, as a fraction of that monitor's stream.
                let (piece, p) = pointer_to_piece(*x, *y, self.area, &self.pieces);
                let Some(piece) = piece else { return Ok(()) };
                let (fx, fy) = piece.fraction(p);
                self.session.point(piece.key as usize, fx, fy, piece.source)
            }
            InputEvent::PointerRel { dx, dy } => self.session.motion(*dx as f64, *dy as f64),
            InputEvent::Button { button, down } => {
                let code = match button {
                    1 => BTN_LEFT,
                    2 => BTN_MIDDLE,
                    3 => BTN_RIGHT,
                    4 => BTN_SIDE,
                    5 => BTN_EXTRA,
                    _ => return Ok(()),
                };
                self.button(code, *down)
            }
            InputEvent::Wheel { dx, dy } => self.scroll(*dx, *dy),
            InputEvent::Key { usage, down } => match keymap::hid_to_evdev(*usage) {
                Some(code) => self.key(code as i32, *down),
                None => Ok(()),
            },
            InputEvent::Text(text) => self.type_text(text),
            // Game controllers have their own thread (`crate::gamepad`), and
            // the session turns motion marks into motion before they get here.
            InputEvent::GamepadArrived { .. }
            | InputEvent::GamepadLeft { .. }
            | InputEvent::GamepadState { .. }
            | InputEvent::GamepadButtons { .. }
            | InputEvent::MotionMark { .. } => Ok(()),
        }
    }

    fn flush(&mut self) -> anyhow::Result<()> {
        Ok(())
    }

    fn set_area(&mut self, area: DesktopArea, pieces: Vec<Piece>) {
        // The capture may have moved to another session (a screen made for
        // the viewer, or back to the computer's own): input goes where the
        // picture comes from, with nothing left held on the old.
        if let Some(now) = self.lane.current()
            && !Arc::ptr_eq(&now, &self.session)
        {
            self.release_all();
            self.keyboard = now.devices & 1 != 0;
            self.pointer = now.devices & 2 != 0;
            self.session = now;
        }
        (self.area, self.pieces) = (area, pieces);
    }

    fn release_all(&mut self) {
        for code in std::mem::take(&mut self.held_keys) {
            let _ = self.key(code, false);
        }
        for code in std::mem::take(&mut self.held_buttons) {
            let _ = self.button(code, false);
        }
    }
}
