//! Input injection on Windows through `SendInput`.
//!
//! Keys go in as scan codes, so the host's keyboard layout decides what
//! they type, as it would for a local keyboard. The pointer is placed in
//! absolute coordinates over the whole virtual desktop.
//!
//! Text is typed with the keys of the host's layout where it has them, and
//! as Unicode (`KEYEVENTF_UNICODE`) only for characters it lacks, one
//! character at a time with `TYPING_GAP` after each. Windows 11 Notepad
//! reads an injected character, and the state of Shift, when it gets to
//! the key press rather than when the key was pressed, so a fast burst
//! types the wrong text. Measured in a Windows 11 virtual machine: a batch
//! of Unicode characters came out as U+FFFD after the first; 10 ms between
//! them still garbled one in sixteen; a batched Shift+; came out as `;`;
//! 20 ms after each character lost one of about 470. Real keys carry
//! their own identity, so they are used wherever the layout allows,
//! leaving Unicode for the few characters that need it. See
//! docs/windows.md.
//!
//! Windows refuses injected input into windows of programs running as
//! administrator from a program that is not (UIPI), and into the secure
//! desktop (sign-in, lock and UAC prompts) from anything but a service.
//! Both show up as `flush` errors.

use super::{
    convert::desktop_to_absolute,
    scancode::{Stroke, WinKey, hid_to_key, layout_key, text_strokes},
};
use crate::platform::{DesktopArea, InputInjector, Piece, Screen, pointer_to_piece};
use pace_protocol::input::InputEvent;
use std::collections::{BTreeSet, HashSet};
use std::time::Duration;
use windows::Win32::UI::{
    Input::KeyboardAndMouse::{
        GetKeyState, GetKeyboardLayout, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE,
        KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE,
        KEYEVENTF_UNICODE, MAPVK_VK_TO_CHAR, MAPVK_VK_TO_VSC_EX, MOUSE_EVENT_FLAGS,
        MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
        MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
        MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
        MOUSEEVENTF_XUP, MOUSEINPUT, MapVirtualKeyExW, SendInput, VIRTUAL_KEY, VK_CAPITAL,
        VK_PAUSE, VkKeyScanExW,
    },
    WindowsAndMessaging::{
        GetForegroundWindow, GetSystemMetrics, GetWindowThreadProcessId, SM_CXSCREEN,
        SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        XBUTTON1, XBUTTON2,
    },
};

pub struct WinInput {
    /// Where the shared screen sits on the desktop, and the monitors it
    /// shows (so a pointer aimed at a gap between them stays on one).
    screen: DesktopArea,
    pieces: Vec<Piece>,
    held_keys: HashSet<WinKey>,
    held_buttons: BTreeSet<u8>,
    /// Events queued by `apply`, sent by `flush`.
    queue: Vec<INPUT>,
    /// Queue lengths after which `flush` waits `TYPING_GAP`.
    pauses: Vec<usize>,
}

/// The wait after each character of typed text. See the module notes.
/// Text from a viewer is short (a word from a phone keyboard, a phrase
/// from an IME), so the pace costs little.
const TYPING_GAP: Duration = Duration::from_millis(30);

const LEFT_SHIFT: WinKey = WinKey::Scan {
    code: 0x2A,
    extended: false,
};

/// The primary monitor's place on the desktop, for when nothing is being
/// captured to say which screen is shared.
pub fn primary_screen() -> DesktopArea {
    super::prepare_process();
    // SAFETY: plain metrics queries.
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    DesktopArea {
        left: 0,
        top: 0,
        width: w.max(1) as u32,
        height: h.max(1) as u32,
    }
}

fn virtual_desktop() -> DesktopArea {
    // SAFETY: plain metrics queries.
    unsafe {
        DesktopArea {
            left: GetSystemMetrics(SM_XVIRTUALSCREEN),
            top: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1) as u32,
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1) as u32,
        }
    }
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                // A signed amount for the wheel, carried in an unsigned field.
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn keyboard(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn key_input(key: WinKey, down: bool) -> INPUT {
    let up = if down {
        KEYBD_EVENT_FLAGS(0)
    } else {
        KEYEVENTF_KEYUP
    };
    match key {
        WinKey::Scan { code, extended } => {
            let mut flags = KEYEVENTF_SCANCODE | up;
            if extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            keyboard(0, code, flags)
        }
        WinKey::Pause => keyboard(VK_PAUSE.0, 0, up),
    }
}

impl WinInput {
    /// `screen` is the shared screen's place on the desktop: the capture's
    /// `area()`, or `primary_screen()`.
    pub fn open(screen: DesktopArea) -> anyhow::Result<Self> {
        super::prepare_process();
        Ok(Self {
            screen,
            pieces: vec![Piece::whole(screen)],
            held_keys: HashSet::new(),
            held_buttons: BTreeSet::new(),
            queue: Vec::with_capacity(64),
            pauses: Vec::new(),
        })
    }

    fn key(&mut self, key: WinKey, down: bool) {
        if down {
            self.held_keys.insert(key);
        } else {
            self.held_keys.remove(&key);
        }
        self.queue.push(key_input(key, down));
    }

    fn button(&mut self, button: u8, down: bool) {
        let (flags, data) = match (button, down) {
            (1, true) => (MOUSEEVENTF_LEFTDOWN, 0),
            (1, false) => (MOUSEEVENTF_LEFTUP, 0),
            (2, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
            (2, false) => (MOUSEEVENTF_MIDDLEUP, 0),
            (3, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
            (3, false) => (MOUSEEVENTF_RIGHTUP, 0),
            (4, true) => (MOUSEEVENTF_XDOWN, XBUTTON1),
            (4, false) => (MOUSEEVENTF_XUP, XBUTTON1),
            (5, true) => (MOUSEEVENTF_XDOWN, XBUTTON2),
            (5, false) => (MOUSEEVENTF_XUP, XBUTTON2),
            _ => return,
        };
        if down {
            self.held_buttons.insert(button);
        } else {
            self.held_buttons.remove(&button);
        }
        self.queue.push(mouse(0, 0, data as i32, flags));
    }

    /// Queues the keystrokes that type `c`.
    fn type_char(&mut self, c: char, layout: HKL, caps_lock: bool) {
        let mut units = [0u16; 2];
        let units = c.encode_utf16(&mut units);
        if let [unit] = units {
            // SAFETY: plain layout queries.
            let (scan, code, dead) = unsafe {
                let scan = VkKeyScanExW(*unit, layout);
                let vk = (scan & 0xFF) as u32;
                (
                    scan,
                    MapVirtualKeyExW(vk, MAPVK_VK_TO_VSC_EX, Some(layout)),
                    // A dead key (an accent waiting for its letter) has the
                    // top bit set; it would not type the character alone.
                    MapVirtualKeyExW(vk, MAPVK_VK_TO_CHAR, Some(layout)) & 0x8000_0000 != 0,
                )
            };
            if let Some((_, shift)) = layout_key(scan, caps_lock, c)
                && code != 0
                && !dead
            {
                let key = WinKey::Scan {
                    code: (code & 0xFF) as u16,
                    extended: code & 0xFF00 == 0xE000,
                };
                if shift {
                    self.queue.push(key_input(LEFT_SHIFT, true));
                }
                self.queue.push(key_input(key, true));
                self.queue.push(key_input(key, false));
                // Shift stays down until the character has landed.
                self.pauses.push(self.queue.len());
                if shift {
                    self.queue.push(key_input(LEFT_SHIFT, false));
                }
                return;
            }
        }
        for &unit in units.iter() {
            self.queue.push(keyboard(0, unit, KEYEVENTF_UNICODE));
            self.queue
                .push(keyboard(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
        }
        self.pauses.push(self.queue.len());
    }
}

impl InputInjector for WinInput {
    fn for_screen(_: &Screen, area: DesktopArea) -> anyhow::Result<Self> {
        WinInput::open(area)
    }

    fn set_area(&mut self, area: DesktopArea, pieces: Vec<Piece>) {
        (self.screen, self.pieces) = (area, pieces);
    }

    /// Queues one event. Call `flush` after a batch.
    fn apply(&mut self, event: &InputEvent) -> anyhow::Result<()> {
        match event {
            InputEvent::PointerAbs { x, y } => {
                let (_, (px, py)) = pointer_to_piece(*x, *y, self.screen, &self.pieces);
                let (nx, ny) = desktop_to_absolute(px, py, virtual_desktop());
                self.queue.push(mouse(
                    nx,
                    ny,
                    0,
                    MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                ));
            }
            // Relative motion goes through the user's pointer speed and
            // acceleration settings, as a real mouse's does.
            InputEvent::PointerRel { dx, dy } => {
                self.queue
                    .push(mouse(*dx as i32, *dy as i32, 0, MOUSEEVENTF_MOVE));
            }
            InputEvent::Button { button, down } => self.button(*button, *down),
            // Both use 1/120 of a notch, positive up and right, as the wire
            // does.
            InputEvent::Wheel { dx, dy } => {
                if *dy != 0 {
                    self.queue.push(mouse(0, 0, *dy as i32, MOUSEEVENTF_WHEEL));
                }
                if *dx != 0 {
                    self.queue.push(mouse(0, 0, *dx as i32, MOUSEEVENTF_HWHEEL));
                }
            }
            InputEvent::Key { usage, down } => {
                if let Some(key) = hid_to_key(*usage) {
                    self.key(key, *down);
                }
            }
            InputEvent::Text(text) => {
                // The layout of the window being typed into, which is what
                // turns its key presses into characters.
                // SAFETY: plain queries; a missing window gives thread 0,
                // which means this thread's layout.
                let (layout, caps_lock) = unsafe {
                    let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
                    (
                        GetKeyboardLayout(thread),
                        GetKeyState(VK_CAPITAL.0 as i32) & 1 != 0,
                    )
                };
                for stroke in text_strokes(text) {
                    match stroke {
                        Stroke::Key(key) => {
                            self.queue.push(key_input(key, true));
                            self.queue.push(key_input(key, false));
                            self.pauses.push(self.queue.len());
                        }
                        Stroke::Char(c) => self.type_char(c, layout, caps_lock),
                    }
                }
            }
            // Game controllers have their own thread (`crate::gamepad`), and
            // the session turns motion marks into motion before they get here.
            InputEvent::GamepadArrived { .. }
            | InputEvent::GamepadLeft { .. }
            | InputEvent::GamepadState { .. }
            | InputEvent::GamepadButtons { .. }
            | InputEvent::MotionMark { .. } => {}
        }
        Ok(())
    }

    /// Sends what `apply` queued.
    fn flush(&mut self) -> anyhow::Result<()> {
        if self.queue.is_empty() {
            return Ok(());
        }
        let total = self.queue.len();
        let send = |events: &[INPUT]| -> usize {
            if events.is_empty() {
                return 0;
            }
            // SAFETY: a slice of fully initialized INPUT structures, with
            // their size as Windows expects.
            unsafe { SendInput(events, size_of::<INPUT>() as i32) as usize }
        };
        let (mut start, mut sent) = (0, 0);
        // Each typed character, the last one included, is given time to
        // land before anything after it.
        for end in std::mem::take(&mut self.pauses) {
            sent += send(&self.queue[start..end]);
            start = end;
            std::thread::sleep(TYPING_GAP);
        }
        sent += send(&self.queue[start..]);
        self.queue.clear();
        if sent < total {
            let why = std::io::Error::last_os_error();
            anyhow::bail!(
                "Windows accepted {sent} of {total} input events ({why}). It blocks input to \
                 programs running as administrator and to the sign-in, lock and UAC screens"
            );
        }
        Ok(())
    }

    /// Releases everything still held, so a dropped session never leaves a
    /// modifier or mouse button stuck down on the host.
    fn release_all(&mut self) {
        self.queue.clear();
        self.pauses.clear();
        for key in std::mem::take(&mut self.held_keys) {
            self.queue.push(key_input(key, false));
        }
        for button in std::mem::take(&mut self.held_buttons) {
            self.button(button, false);
        }
        if let Err(e) = self.flush() {
            tracing::warn!("could not release held keys and buttons: {e:#}");
        }
    }
}

impl Drop for WinInput {
    fn drop(&mut self) {
        self.release_all();
    }
}
