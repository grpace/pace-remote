//! Input injection on X11 through the XTEST extension.

use crate::{
    keymap,
    platform::{DesktopArea, InputInjector, Piece, Screen, pointer_to_piece},
};
use anyhow::Context;
use pace_protocol::input::InputEvent;
use std::collections::{BTreeSet, HashMap};
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{
            BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConnectionExt as _, KEY_PRESS_EVENT,
            KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT,
        },
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

const KEYSYM_SHIFT_L: u32 = 0xFFE1;

pub struct X11Input {
    conn: RustConnection,
    root: u32,
    /// The picture's place on the root window: the monitor shown, or the
    /// box holding every monitor.
    area: DesktopArea,
    /// The monitors the picture shows, so a pointer aimed at a gap between
    /// them stays on one.
    pieces: Vec<Piece>,
    /// Whether the server numbers keys the evdev way (Linux code + 8).
    evdev: bool,
    min_keycode: u8,
    max_keycode: u8,
    per_keycode: u8,
    /// keysym to (keycode, needs Shift)
    by_keysym: HashMap<u32, (u8, bool)>,
    /// Keycodes with nothing bound, for characters the layout lacks.
    spare: Vec<u8>,
    next_spare: usize,
    held_keys: BTreeSet<u8>,
    held_buttons: BTreeSet<u8>,
    wheel: (i32, i32),
}

impl X11Input {
    pub fn open(display: Option<&str>, area: DesktopArea) -> anyhow::Result<Self> {
        let (conn, screen_num) =
            RustConnection::connect(display).context("cannot connect to the X display")?;
        let root = conn.setup().roots[screen_num].root;
        conn.xtest_get_version(2, 2)?
            .reply()
            .context("the X server has no XTEST extension, so input cannot be injected")?;

        let (min_keycode, max_keycode) = (conn.setup().min_keycode, conn.setup().max_keycode);
        let mapping = conn
            .get_keyboard_mapping(min_keycode, max_keycode - min_keycode + 1)?
            .reply()?;
        let per = mapping.keysyms_per_keycode as usize;
        let mut by_keysym = HashMap::new();
        let mut spare = Vec::new();
        for (i, syms) in mapping.keysyms.chunks(per).enumerate() {
            let keycode = min_keycode + i as u8;
            if syms.iter().all(|&s| s == 0) {
                spare.push(keycode);
                continue;
            }
            for (level, &sym) in syms.iter().take(2).enumerate() {
                if sym != 0 {
                    by_keysym.entry(sym).or_insert((keycode, level == 1));
                }
            }
        }
        let at = |keycode: u8| {
            mapping
                .keysyms
                .get((keycode.wrapping_sub(min_keycode)) as usize * per)
                .copied()
        };
        let evdev = at(9) == Some(0xFF1B) && at(36) == Some(0xFF0D) && at(38) == Some('a' as u32);

        Ok(Self {
            conn,
            root,
            area,
            pieces: vec![Piece::whole(area)],
            evdev,
            min_keycode,
            max_keycode,
            per_keycode: mapping.keysyms_per_keycode,
            by_keysym,
            // Bind from the top so real keys are the last to be touched.
            spare: spare.into_iter().rev().collect(),
            next_spare: 0,
            held_keys: BTreeSet::new(),
            held_buttons: BTreeSet::new(),
            wheel: (0, 0),
        })
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) -> anyhow::Result<()> {
        self.conn
            .xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, self.root, x, y, 0)?;
        Ok(())
    }

    fn key(&mut self, keycode: u8, down: bool) -> anyhow::Result<()> {
        if down {
            self.held_keys.insert(keycode);
        } else {
            self.held_keys.remove(&keycode);
        }
        self.fake(
            if down {
                KEY_PRESS_EVENT
            } else {
                KEY_RELEASE_EVENT
            },
            keycode,
            0,
            0,
        )
    }

    fn button(&mut self, button: u8, down: bool) -> anyhow::Result<()> {
        if down {
            self.held_buttons.insert(button);
        } else {
            self.held_buttons.remove(&button);
        }
        self.fake(
            if down {
                BUTTON_PRESS_EVENT
            } else {
                BUTTON_RELEASE_EVENT
            },
            button,
            0,
            0,
        )
    }

    fn keycode_for_usage(&self, usage: u16) -> Option<u8> {
        if self.evdev {
            let keycode = keymap::hid_to_evdev(usage)?.checked_add(8)?;
            return (self.min_keycode..=self.max_keycode)
                .contains(&keycode)
                .then_some(keycode);
        }
        let keysym = keymap::hid_to_keysym(usage)?;
        self.by_keysym.get(&keysym).map(|&(keycode, _)| keycode)
    }

    /// Finds or creates a key that types `keysym`.
    fn key_for_keysym(&mut self, keysym: u32) -> anyhow::Result<Option<(u8, bool)>> {
        if let Some(&found) = self.by_keysym.get(&keysym) {
            return Ok(Some(found));
        }
        if self.spare.is_empty() {
            return Ok(None);
        }
        // Reuse spare keycodes in a ring, so any amount of unusual text can
        // be typed with a handful of them.
        let keycode = self.spare[self.next_spare % self.spare.len()];
        self.next_spare += 1;
        self.by_keysym.retain(|_, &mut (k, _)| k != keycode);
        let syms = vec![keysym; self.per_keycode as usize];
        self.conn
            .change_keyboard_mapping(1, keycode, self.per_keycode, &syms)?;
        // A round trip, so the server has applied the mapping before the
        // key press that depends on it.
        self.conn.get_input_focus()?.reply()?;
        self.by_keysym.insert(keysym, (keycode, false));
        Ok(Some((keycode, false)))
    }

    fn type_text(&mut self, text: &str) -> anyhow::Result<()> {
        let shift = self.by_keysym.get(&KEYSYM_SHIFT_L).map(|&(k, _)| k);
        for c in text.chars() {
            let Some(keysym) = keymap::char_to_keysym(c) else {
                continue;
            };
            let Some((keycode, shifted)) = self.key_for_keysym(keysym)? else {
                continue;
            };
            let shift = shift.filter(|_| shifted);
            if let Some(shift) = shift {
                self.fake(KEY_PRESS_EVENT, shift, 0, 0)?;
            }
            self.fake(KEY_PRESS_EVENT, keycode, 0, 0)?;
            self.fake(KEY_RELEASE_EVENT, keycode, 0, 0)?;
            if let Some(shift) = shift {
                self.fake(KEY_RELEASE_EVENT, shift, 0, 0)?;
            }
        }
        Ok(())
    }

    fn scroll(&mut self, dx: i16, dy: i16) -> anyhow::Result<()> {
        // X scrolls in whole notches as button clicks: 4 up, 5 down,
        // 6 left, 7 right. Fractions carry over to the next event.
        self.wheel.0 += dx as i32;
        self.wheel.1 += dy as i32;
        let click = |this: &Self, button: u8| -> anyhow::Result<()> {
            this.fake(BUTTON_PRESS_EVENT, button, 0, 0)?;
            this.fake(BUTTON_RELEASE_EVENT, button, 0, 0)
        };
        while self.wheel.1 >= 120 {
            self.wheel.1 -= 120;
            click(self, 4)?;
        }
        while self.wheel.1 <= -120 {
            self.wheel.1 += 120;
            click(self, 5)?;
        }
        while self.wheel.0 >= 120 {
            self.wheel.0 -= 120;
            click(self, 7)?;
        }
        while self.wheel.0 <= -120 {
            self.wheel.0 += 120;
            click(self, 6)?;
        }
        Ok(())
    }
}

impl Drop for X11Input {
    fn drop(&mut self) {
        self.release_all();
    }
}

impl InputInjector for X11Input {
    fn for_screen(screen: &Screen, area: DesktopArea) -> anyhow::Result<Self> {
        X11Input::open(screen.display.as_deref(), area)
    }

    fn set_area(&mut self, area: DesktopArea, pieces: Vec<Piece>) {
        (self.area, self.pieces) = (area, pieces);
    }

    /// Applies one event. Call `flush` after a batch.
    fn apply(&mut self, event: &InputEvent) -> anyhow::Result<()> {
        match event {
            InputEvent::PointerAbs { x, y } => {
                // Root window coordinates: the monitor shown starts at its
                // own corner of the root window; in a gap between monitors,
                // the nearest monitor's edge.
                let (_, (px, py)) = pointer_to_piece(*x, *y, self.area, &self.pieces);
                self.fake(MOTION_NOTIFY_EVENT, 0, px as i16, py as i16)
            }
            InputEvent::PointerRel { dx, dy } => self.fake(MOTION_NOTIFY_EVENT, 1, *dx, *dy),
            InputEvent::Button { button, down } => {
                let x_button = match button {
                    1..=3 => *button,
                    4 => 8,
                    5 => 9,
                    _ => return Ok(()),
                };
                self.button(x_button, *down)
            }
            InputEvent::Wheel { dx, dy } => self.scroll(*dx, *dy),
            InputEvent::Key { usage, down } => match self.keycode_for_usage(*usage) {
                Some(keycode) => self.key(keycode, *down),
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
        self.conn.flush()?;
        Ok(())
    }

    /// Releases everything still held, so a dropped session never leaves a
    /// modifier or mouse button stuck down on the host.
    fn release_all(&mut self) {
        for keycode in std::mem::take(&mut self.held_keys) {
            let _ = self.fake(KEY_RELEASE_EVENT, keycode, 0, 0);
        }
        for button in std::mem::take(&mut self.held_buttons) {
            let _ = self.fake(BUTTON_RELEASE_EVENT, button, 0, 0);
        }
        // A round trip, not just a flush: this runs as the session ends,
        // just before the connection closes, and a release written and
        // closed on at once was found lost (Xvnc kept a Ctrl held down
        // after the session that pressed it had ended). An answer to a
        // later request means the server has handled the releases.
        let _ = self.conn.get_input_focus().map(|cookie| cookie.reply());
    }
}
