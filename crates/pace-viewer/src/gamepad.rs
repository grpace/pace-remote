//! Game controllers at this computer, played on the host.
//!
//! SDL's gamepad layer does the work of knowing each controller: it maps
//! whatever is plugged in (Xbox, PlayStation, Nintendo, and the thousands
//! in its database) to one standard layout, which is the wire's. Each
//! controller takes the lowest free slot when it arrives and frees it when
//! it leaves. The session (`pace_client`) carries them: which slots the
//! host takes, telling it of each controller again after a reconnect, and
//! when each state goes out (on change, a button at once, a stick at most
//! 250 a second, repeated while held).
//!
//! What reaches the host follows the keyboard's rules: only while the
//! window has focus and the link is up. When either stops, every
//! controller is put at rest on the host and removed, and comes back when
//! they return. SDL's button events are read as well as its state, so a
//! press and release that both fall between two looks still go out as a
//! tap. Sticks and triggers go at SDL's full resolution with no dead zone:
//! the game has its own.
//!
//! Every button reaches the game as it is pressed, Guide included: a game
//! or Steam on the host has its own use for it, and holding it back to
//! learn whether it was meant for the viewer delayed every press. The
//! viewer's own menu, the overlay bar, opens from a controller when Back
//! and Start are held together for a second (the game sees them pressed
//! until then). While the bar is open, the D-pad moves along it, A
//! chooses, B closes, and the host sees the controller at rest. Holding
//! Back and the right shoulder makes the controller move the pointer, for
//! a game's menus (`pace_client`'s gamepad module, for every viewer).
//!
//! Motion and touch are read only while the host asks for them
//! (`Gamepads::features`), once each pass, and the session paces what goes
//! out. A light a game sets is shown on the controller, if it has one.

mod host_made;

use pace_client::{
    ControllerCaps, ControllerFinger, ControllerKind, ControllerMotion, ControllerState, Session,
};
use pace_protocol::gamepad::{FINGERS, MAX_SLOTS, buttons as b};
use sdl3::{
    event::Event,
    gamepad::{Axis, Button, Gamepad, GamepadType},
    joystick::JoystickId,
    keyboard::Scancode,
    sys::everything as sys,
};
use std::time::{Duration, Instant};

/// How long Back and Start are held to open the bar.
const HOLD: Duration = Duration::from_secs(1);

/// SDL's buttons with the wire's bits for them.
const BUTTONS: [(Button, u32); 21] = [
    (Button::South, b::SOUTH),
    (Button::East, b::EAST),
    (Button::West, b::WEST),
    (Button::North, b::NORTH),
    (Button::Back, b::BACK),
    (Button::Guide, b::GUIDE),
    (Button::Start, b::START),
    (Button::LeftStick, b::LEFT_STICK),
    (Button::RightStick, b::RIGHT_STICK),
    (Button::LeftShoulder, b::LEFT_SHOULDER),
    (Button::RightShoulder, b::RIGHT_SHOULDER),
    (Button::DPadUp, b::DPAD_UP),
    (Button::DPadDown, b::DPAD_DOWN),
    (Button::DPadLeft, b::DPAD_LEFT),
    (Button::DPadRight, b::DPAD_RIGHT),
    (Button::Misc1, b::SHARE),
    (Button::RightPaddle1, b::RIGHT_PADDLE1),
    (Button::LeftPaddle1, b::LEFT_PADDLE1),
    (Button::RightPaddle2, b::RIGHT_PADDLE2),
    (Button::LeftPaddle2, b::LEFT_PADDLE2),
    (Button::Touchpad, b::TOUCHPAD),
];

/// What a session's host said about its controllers, for the app, which
/// keeps them apart from its other messages until it knows which screen
/// has the controllers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadWord {
    /// Rumble for the controller in `slot`.
    Rumble {
        /// The controller's slot on the host.
        slot: u8,
        /// The low-frequency motor's strength.
        low: u16,
        /// The high-frequency motor's strength.
        high: u16,
        /// For how long, in milliseconds.
        ms: u16,
    },
    /// What the host presents of the controller in `slot`.
    Features {
        /// The controller's slot on the host.
        slot: u8,
        /// The host presents its motion sensors.
        motion: bool,
        /// The host presents its touchpad.
        touchpad: bool,
    },
    /// A game set the light of the controller in `slot`.
    Light {
        /// The controller's slot on the host.
        slot: u8,
        /// Red, 0 to 255.
        red: u8,
        /// Green, 0 to 255.
        green: u8,
        /// Blue, 0 to 255.
        blue: u8,
    },
}

/// What a controller asks of the window, rather than of the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Open the bar, or close it if open.
    Bar,
    /// A key for the open bar: Left, Right, Return or Escape.
    BarKey(Scancode),
}

struct Pad {
    id: JoystickId,
    slot: u8,
    pad: Gamepad,
    kind: ControllerKind,
    caps: ControllerCaps,
    /// Whether the host asked for its motion and its touch surface.
    motion_on: bool,
    touch_on: bool,
    /// The last motion read, so an unchanged one is not sent.
    motion: ControllerMotion,
    /// Each finger: down at the last look, and a number that changes with
    /// each new touch.
    down: [bool; FINGERS],
    contact: [u8; FINGERS],
    said_fingers: [Option<ControllerFinger>; FINGERS],
    /// What the host was last given for it.
    said: ControllerState,
    /// Buttons physically down at the last look, for edges.
    last: u32,
    /// Buttons down as SDL's button events have it since the last look.
    events: u32,
    /// Buttons kept from the host until released: those that opened or
    /// worked the bar.
    held_back: u32,
    /// Since when Back and Start have been held, while that may still
    /// open the bar.
    hold_since: Option<Instant>,
}

impl Pad {
    /// What the controller reads now, as the wire has it.
    fn read(&self) -> ControllerState {
        let buttons = BUTTONS
            .iter()
            .filter(|(button, _)| self.pad.button(*button))
            .fold(0, |acc, (_, bit)| acc | bit);
        // SDL's triggers run 0 to 32767; the wire's to 65535.
        let trigger = |axis| (self.pad.axis(axis).max(0) as u32 * 65535 / 32767) as u16;
        ControllerState {
            buttons,
            left_x: self.pad.axis(Axis::LeftX),
            left_y: self.pad.axis(Axis::LeftY),
            right_x: self.pad.axis(Axis::RightX),
            right_y: self.pad.axis(Axis::RightY),
            left_trigger: trigger(Axis::TriggerLeft),
            right_trigger: trigger(Axis::TriggerRight),
        }
    }

    /// Turns its motion sensors and touch surface on or off for the host.
    fn sense(&mut self, motion: bool, touch: bool) {
        if motion != self.motion_on {
            for sensor in [sys::SDL_SENSOR_GYRO, sys::SDL_SENSOR_ACCEL] {
                // SAFETY: `pad.raw()` is this open gamepad.
                let ok =
                    unsafe { sys::SDL_SetGamepadSensorEnabled(self.pad.raw(), sensor, motion) };
                if !ok {
                    tracing::debug!("controller {}: a sensor did not turn on", self.slot);
                }
            }
            self.motion_on = motion;
            // The session forgot the last reading; the next one is news.
            self.motion = ControllerMotion::default();
        }
        self.touch_on = touch;
        if !touch {
            self.down = [false; FINGERS];
            self.said_fingers = [None; FINGERS];
        }
    }

    /// Gives the session what its motion sensors read now, if it changed.
    fn send_motion(&mut self, session: &Session) {
        if !self.motion_on {
            return;
        }
        let read = |sensor| {
            let mut v = [0f32; 3];
            // SAFETY: `pad.raw()` is this open gamepad, and `v` holds the
            // three values asked for.
            let ok =
                unsafe { sys::SDL_GetGamepadSensorData(self.pad.raw(), sensor, v.as_mut_ptr(), 3) };
            ok.then_some(v)
        };
        let (Some(g), Some(a)) = (read(sys::SDL_SENSOR_GYRO), read(sys::SDL_SENSOR_ACCEL)) else {
            return;
        };
        let motion = ControllerMotion {
            gyro_x: g[0],
            gyro_y: g[1],
            gyro_z: g[2],
            accel_x: a[0],
            accel_y: a[1],
            accel_z: a[2],
        };
        if motion != self.motion {
            self.motion = motion;
            session.controller_motion(self.slot, motion);
        }
    }

    /// Gives the session the fingers on its touch surface, when they moved.
    fn send_touch(&mut self, session: &Session) {
        if !self.touch_on {
            return;
        }
        let mut fingers: [Option<ControllerFinger>; FINGERS] = [None; FINGERS];
        for (i, finger) in fingers.iter_mut().enumerate() {
            let (mut down, mut x, mut y, mut pressure) = (false, 0f32, 0f32, 0f32);
            // SAFETY: `pad.raw()` is this open gamepad, and each pointer is
            // to a local that lives across the call.
            let ok = unsafe {
                sys::SDL_GetGamepadTouchpadFinger(
                    self.pad.raw(),
                    0,
                    i as i32,
                    &raw mut down,
                    &raw mut x,
                    &raw mut y,
                    &raw mut pressure,
                )
            };
            let down = ok && down;
            if down && !self.down[i] {
                self.contact[i] = self.contact[i].wrapping_add(1) & 0x7F;
            }
            self.down[i] = down;
            if down {
                *finger = Some(ControllerFinger {
                    id: self.contact[i] * 2 + i as u8,
                    x,
                    y,
                });
            }
        }
        if fingers != self.said_fingers {
            self.said_fingers = fingers;
            session.controller_touch(self.slot, fingers[0], fingers[1]);
        }
    }
}

/// This device's game controllers, through SDL: which are connected,
/// what they send to a session, and what the host sends back to them.
pub struct Gamepads {
    subsystem: sdl3::GamepadSubsystem,
    pads: Vec<Pad>,
    /// Whether the session has been given the controllers: the window has
    /// focus and the link is up.
    live: bool,
    focused: bool,
    /// Whether the bar had the controllers at the last look.
    bar_open: bool,
}

impl Gamepads {
    /// Starts SDL's gamepad layer. `None` when it cannot start; the
    /// program goes on without controllers.
    pub fn new(sdl: &sdl3::Sdl) -> Option<Self> {
        match sdl.gamepad() {
            Ok(subsystem) => Some(Self {
                subsystem,
                pads: Vec::new(),
                live: false,
                focused: true,
                bar_open: false,
            }),
            Err(e) => {
                tracing::warn!("no game controllers: {e}");
                None
            }
        }
    }

    /// How many controllers are connected here.
    pub fn count(&self) -> usize {
        self.pads.len()
    }

    /// Tells it whether the window has focus: controllers go to a session
    /// only while it does.
    pub fn set_focus(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// Handles an SDL event if it is about controllers; `session` is the
    /// one they play on now, if any. Returns a notice for the user, if
    /// there is one.
    pub fn on_event(&mut self, event: &Event, session: Option<&Session>) -> Option<String> {
        match event {
            Event::GamepadAdded { which, .. } => self.add(*which, session),
            Event::GamepadButtonDown { which, button, .. }
            | Event::GamepadButtonUp { which, button, .. } => {
                let down = matches!(event, Event::GamepadButtonDown { .. });
                self.button_event(*which, *button, down, session);
                None
            }
            Event::GamepadRemoved { which, .. } => {
                let i = self.pads.iter().position(|p| p.id == *which)?;
                let pad = self.pads.remove(i);
                if let Some(session) = session.filter(|_| self.live) {
                    session.controller_left(pad.slot);
                }
                tracing::info!("controller {} left", pad.slot);
                None
            }
            _ => None,
        }
    }

    /// A button went down or up. The state read at the next look may
    /// already show it undone (a tap shorter than a pass of the loop), so
    /// the state it makes is handed to the session now, which sends every
    /// button change in order.
    fn button_event(
        &mut self,
        id: JoystickId,
        button: Button,
        down: bool,
        session: Option<&Session>,
    ) {
        if self.bar_open {
            return;
        }
        let Some(pad) = self.pads.iter_mut().find(|p| p.id == id) else {
            return;
        };
        let Some(&(_, bit)) = BUTTONS.iter().find(|(b, _)| *b == button) else {
            return;
        };
        if down {
            pad.events |= bit;
        } else {
            pad.events &= !bit;
        }
        pad.said.buttons = pad.events & !pad.held_back;
        if let Some(session) = session.filter(|_| self.live) {
            session.controller_state(pad.slot, pad.said);
        }
    }

    fn add(&mut self, id: JoystickId, session: Option<&Session>) -> Option<String> {
        if self.pads.iter().any(|p| p.id == id) {
            return None;
        }
        let path = self.subsystem.path_for_id(id).ok();
        tracing::debug!("a controller arrived at {path:?}");
        if path.as_deref().is_some_and(host_made::made_by_a_host) {
            tracing::info!("a virtual controller a host made on this machine is left alone");
            return None;
        }
        let slot = (0..MAX_SLOTS).find(|s| self.pads.iter().all(|p| p.slot != *s))?;
        let pad = match self.subsystem.open(id) {
            Ok(pad) => pad,
            Err(e) => {
                tracing::warn!("a controller could not be opened: {e}");
                return None;
            }
        };
        let kind = match pad.r#type() {
            GamepadType::Xbox360 | GamepadType::XboxOne => ControllerKind::Xbox,
            GamepadType::PS3 | GamepadType::PS4 | GamepadType::PS5 => ControllerKind::PlayStation,
            GamepadType::NintendoSwitchPro
            | GamepadType::NintendoSwitchJoyconLeft
            | GamepadType::NintendoSwitchJoyconRight
            | GamepadType::NintendoSwitchJoyconPair => ControllerKind::Nintendo,
            _ => ControllerKind::Generic,
        };
        // SAFETY: `pad.raw()` is the open gamepad; the property set is
        // SDL's and only read.
        let caps = unsafe {
            let props = sys::SDL_GetGamepadProperties(pad.raw());
            let has = |name| sys::SDL_GetBooleanProperty(props, name, false);
            ControllerCaps {
                rumble: has(sys::SDL_PROP_GAMEPAD_CAP_RUMBLE_BOOLEAN),
                motion: sys::SDL_GamepadHasSensor(pad.raw(), sys::SDL_SENSOR_GYRO)
                    && sys::SDL_GamepadHasSensor(pad.raw(), sys::SDL_SENSOR_ACCEL),
                touchpad: sys::SDL_GetNumGamepadTouchpads(pad.raw()) > 0,
                light: has(sys::SDL_PROP_GAMEPAD_CAP_RGB_LED_BOOLEAN),
            }
        };
        let name = pad.name().unwrap_or_else(|| "A controller".into());
        tracing::info!("controller {slot}: {name} ({kind:?}, {caps:?})");
        self.pads.push(Pad {
            id,
            slot,
            pad,
            kind,
            caps,
            motion_on: false,
            touch_on: false,
            motion: ControllerMotion::default(),
            down: [false; FINGERS],
            contact: [0; FINGERS],
            said_fingers: [None; FINGERS],
            said: ControllerState::default(),
            last: 0,
            events: 0,
            held_back: 0,
            hold_since: None,
        });
        let session = session?;
        if self.live {
            session.controller_arrived(slot, kind, caps);
        }
        if let Some(refused) = session.controller_refused(slot, name.clone()) {
            return Some(refused);
        }
        (slot < session.controller_slots()).then(|| {
            format!(
                "{name} connected as player {}. Hold Back and Start to open the menu, Back and RB to move the pointer.",
                slot + 1
            )
        })
    }

    /// Lets go of every controller on `session`'s host: as the session
    /// ends, or as the controllers move to another session.
    pub fn release_all(&mut self, session: &Session) {
        if std::mem::take(&mut self.live) {
            for pad in &mut self.pads {
                pad.sense(false, false);
                session.controller_left(pad.slot);
            }
        }
    }

    /// What the host presents of the controller in `slot`: its sensors are
    /// read only while it asks for them.
    pub fn features(&mut self, slot: u8, motion: bool, touchpad: bool) {
        if let Some(pad) = self.pads.iter_mut().find(|p| p.slot == slot) {
            pad.sense(motion && pad.caps.motion, touchpad && pad.caps.touchpad);
        }
    }

    /// Shows the color a game set on the controller in `slot`.
    pub fn light(&mut self, slot: u8, red: u8, green: u8, blue: u8) {
        if let Some(pad) = self.pads.iter_mut().find(|p| p.slot == slot)
            && pad.caps.light
            && let Err(e) = pad.pad.set_led(red, green, blue)
        {
            tracing::debug!("light on controller {slot}: {e}");
        }
    }

    /// Acts on what a session's host said.
    pub fn hear(&mut self, word: PadWord) {
        match word {
            PadWord::Rumble {
                slot,
                low,
                high,
                ms,
            } => self.rumble(slot, low, high, ms),
            PadWord::Features {
                slot,
                motion,
                touchpad,
            } => self.features(slot, motion, touchpad),
            PadWord::Light {
                slot,
                red,
                green,
                blue,
            } => self.light(slot, red, green, blue),
        }
    }

    /// Plays rumble the host sent on the controller in `slot`.
    pub fn rumble(&mut self, slot: u8, low: u16, high: u16, ms: u16) {
        if let Some(pad) = self.pads.iter_mut().find(|p| p.slot == slot)
            && pad.caps.rumble
            && let Err(e) = pad.pad.set_rumble(low, high, ms as u32)
        {
            tracing::debug!("rumble on controller {slot}: {e}");
        }
    }

    /// When a controller next needs a look of its own accord: Back and
    /// Start held toward the bar. Every change of a controller is an SDL
    /// event, which wakes the window.
    pub fn next_due(&self) -> Option<Instant> {
        self.pads
            .iter()
            .filter_map(|p| p.hold_since)
            .min()
            .map(|t| t + HOLD)
    }

    /// Looks at every controller and gives `session` what changed.
    /// `link_up` says whether input reaches the host; `bar_open` whether
    /// the bar has the controllers. Adds what the controllers ask of the
    /// window to `asks`.
    pub fn tick(
        &mut self,
        now: Instant,
        link_up: bool,
        bar_open: bool,
        session: &Session,
        asks: &mut Vec<Ask>,
    ) {
        self.bar_open = bar_open;
        let live = link_up && self.focused;
        if live != self.live {
            if live {
                self.live = true;
                for pad in &self.pads {
                    session.controller_arrived(pad.slot, pad.kind, pad.caps);
                    session.controller_state(pad.slot, pad.said);
                }
            } else {
                self.release_all(session);
            }
        }
        for pad in &mut self.pads {
            let read = pad.read();
            let physical = read.buttons;
            let pressed = physical & !pad.last;
            pad.last = physical;
            pad.events = physical;
            pad.held_back &= physical;

            // Back and Start held, toward the bar.
            let combo = b::BACK | b::START;
            if physical & combo == combo {
                let since = *pad.hold_since.get_or_insert(now);
                if now - since >= HOLD {
                    pad.hold_since = None;
                    pad.held_back |= combo;
                    asks.push(Ask::Bar);
                }
            } else {
                pad.hold_since = None;
            }

            let state = if bar_open {
                for (bit, key) in [
                    (b::DPAD_LEFT, Scancode::Left),
                    (b::DPAD_RIGHT, Scancode::Right),
                    (b::SOUTH, Scancode::Return),
                    (b::EAST, Scancode::Escape),
                ] {
                    if pressed & bit != 0 {
                        asks.push(Ask::BarKey(key));
                    }
                }
                // Whatever works the bar stays away from the game until
                // it is let go, and meanwhile the game sees it at rest.
                pad.held_back |= physical;
                ControllerState::default()
            } else {
                ControllerState {
                    buttons: physical & !pad.held_back,
                    ..read
                }
            };
            if state != pad.said {
                pad.said = state;
                if live {
                    session.controller_state(pad.slot, state);
                }
            }
            // Motion and touch follow what the game can see: none while
            // the bar has the controller.
            if live && !bar_open {
                pad.send_motion(session);
                pad.send_touch(session);
            } else if pad.said_fingers != [None; FINGERS] {
                pad.said_fingers = [None; FINGERS];
                pad.down = [false; FINGERS];
                session.controller_touch(pad.slot, None, None);
            }
        }
    }
}
