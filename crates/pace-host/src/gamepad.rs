//! Game controllers: a controller held at the viewer becomes a virtual one
//! here, which games take for a real controller plugged into this
//! computer, and the rumble games ask of it goes back to the viewer.
//!
//! A session whose viewer offered controllers (and whose host allows them,
//! the `gamepads` setting) starts one thread that owns the platform's
//! virtual controllers (`platform::VirtualGamepads`). The input task hands
//! it the controller events it reads, apart from every other kind of input,
//! and the datagram task the controller state datagrams, so a controller
//! never waits behind typed text and nothing here shares a lock or a queue
//! with video. Each slot's stream events and datagrams are put together by
//! `pace_protocol::gamepad::PadMerge`: the newest state wins, and every
//! button change is shown once, in order. The thread also:
//!
//! - puts a controller back at rest when it has been away from rest for
//!   `HOLD_TIMEOUT` without a state from the viewer (a viewer repeats a held
//!   state four times a second), so a viewer that stopped talking leaves
//!   nothing held;
//! - passes rumble back as `Control::Rumble`, when the viewer plays it,
//!   and a game's light as `Control::PadLight`;
//! - tells the viewer what each virtual controller carries of motion and
//!   touch (`Control::PadFeatures`), takes the sensor datagrams it then
//!   sends, newest first, and lifts every finger and stops any turning
//!   when they stop coming;
//! - when the session ends, puts every controller at rest and unplugs it.
//!
//! A guest's session ([`Guest`]) has one controller, in slot 0, whose
//! Guide button never reaches the computer (it opens the system's own
//! overlay), and only while the owner lets that guest use one: taken
//! back, the controller is put at rest and unplugged at once, and
//! plugged in again when the owner gives it back.

use crate::platform::{Gamepads, VirtualGamepads};
use pace_protocol::{
    control::Control,
    gamepad::{
        GamepadAnswer, GamepadKind, GamepadOffer, GamepadState, HOLD_TIMEOUT, MAX_SLOTS, PadMerge,
        PadSensors,
    },
    input::{GamepadDatagram, InputEvent, SensorsDatagram, seq_newer},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// What holds a guest's controller to its seat.
#[derive(Clone)]
pub struct Guest {
    pub seat: Arc<pace_network::guest::SeatFlags>,
    /// The computer shows its sign-in screen, its lock screen or a
    /// permission prompt: no guest's input reaches it meanwhile.
    pub blind: Arc<AtomicBool>,
    /// The picture shows a screen this guest may not see: its controller
    /// would play what it cannot see.
    pub unseen: Arc<AtomicBool>,
}

impl Guest {
    /// Whether the guest's controller may be plugged in right now.
    fn may(&self) -> bool {
        self.seat.controller()
            && !self.blind.load(Ordering::Relaxed)
            && !self.unseen.load(Ordering::Relaxed)
    }
}

/// Slots a guest's session has: one controller.
pub const GUEST_SLOTS: u8 = 1;

/// How often a guest's thread looks at its seat while it has a controller
/// waiting to be let in.
const SEAT_TICK: Duration = Duration::from_millis(100);

/// A controller's state as the computer is given it: a guest's without
/// its Guide button.
fn given(state: GamepadState, guest: bool) -> GamepadState {
    if guest {
        GamepadState {
            buttons: state.buttons & !pace_protocol::gamepad::buttons::GUIDE,
            ..state
        }
    } else {
        state
    }
}

/// Motor strengths for a controller, 0 to 65535, for `ms` milliseconds; 0
/// stops them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rumble {
    pub low: u16,
    pub high: u16,
    pub ms: u16,
}

impl Rumble {
    /// What a controller's two motors were set to, the strong one then the
    /// weak one, 0 to 255 each: they run until the next setting changes
    /// them.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn held((strong, weak): (u8, u8)) -> Self {
        let running = (strong, weak) != (0, 0);
        Self {
            low: strong as u16 * 257,
            high: weak as u16 * 257,
            ms: if running { u16::MAX } else { 0 },
        }
    }
}

/// What a virtual controller carries of its motion and touch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PadFeatures {
    pub motion: bool,
    pub touchpad: bool,
}

impl PadFeatures {
    /// A reading with only what this controller carries.
    fn keep(self, sensors: PadSensors) -> PadSensors {
        PadSensors {
            motion: sensors.motion.filter(|_| self.motion),
            fingers: if self.touchpad {
                sensors.fingers
            } else {
                Default::default()
            },
        }
    }
}

/// The controllers every viewer's session has plugged in here, together.
/// Each session has controllers of its own, in its own slots, and they
/// take the computer's as they arrive: four in all (`MAX_SLOTS`), as many
/// as games expect, whichever devices hold them.
static PLUGGED_IN: AtomicU32 = AtomicU32::new(0);

/// Takes one of the computer's controller places, if one is free.
fn take_place() -> bool {
    PLUGGED_IN
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            (n < MAX_SLOTS as u32).then_some(n + 1)
        })
        .is_ok()
}

fn give_place_back() {
    let _ = PLUGGED_IN.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
}

/// How often the thread looks for rumble and for a silent viewer while a
/// controller exists. Games wait for an answer when they set up rumble.
const TICK: Duration = Duration::from_millis(5);

/// The host's controller options.
#[derive(Debug, Clone, Copy, Default, clap::Args)]
pub struct GamepadArgs {
    /// Do not offer viewers' game controllers to games here.
    #[arg(long)]
    pub no_gamepads: bool,
    /// Present each controller as its own kind (the setting
    /// `gamepads-as-themselves`); otherwise every one is an Xbox
    /// controller.
    #[arg(skip)]
    pub as_themselves: bool,
}

/// What `doctor` says, and the fix, when controllers cannot be made.
pub fn probe() -> anyhow::Result<String> {
    Gamepads::open().map(|g| g.describe())
}

#[cfg(target_os = "linux")]
pub const FIX: &str = "Games see a viewer's controller through /dev/uinput, which this user \
    cannot open. On a distribution with systemd, run `sudo pace share controllers on`: it \
    gives the device to whoever is signed in at this computer, every account that signs in \
    here included (docs/linux.md, \"Game Controllers\"). Steam's device rules (the \
    steam-devices package) grant the same already where they are installed. A system service \
    needs none of this. Without systemd, use a group: `groupadd -f uinput && usermod -aG uinput \
    <user>`, the rule `KERNEL==\"uinput\", GROUP=\"uinput\", MODE=\"0660\"`, and sign in \
    again. If /dev/uinput does not exist, run `modprobe uinput`.";
#[cfg(windows)]
pub const FIX: &str = "Install the ViGEmBus driver (github.com/nefarius/ViGEmBus, releases), \
    then start the host again. Steam and many controller tools install it too.";
#[cfg(target_os = "macos")]
pub const FIX: &str = "macOS lets a program add a virtual controller only when Apple has \
    entitled it to (com.apple.developer.hid.virtual.device, granted to an app through a \
    provisioning profile), and asks the same of the system service and of root. This copy has \
    no such signature, and nothing on this Mac can add one: it takes a release signed by the \
    project once Apple grants it. With it, each controller is a DualShock 4 here, with rumble \
    (docs/macos.md, \"Game Controllers\").";

/// What the controller thread is handed.
enum Job {
    /// Controller events from the input stream, in order.
    Events(Vec<InputEvent>),
    /// A state datagram.
    Datagram(GamepadDatagram),
    /// A motion and touch datagram.
    Sensors(SensorsDatagram),
}

/// The session's controller thread. Dropping it lets go of every
/// controller and stops the thread.
pub struct Session {
    events: mpsc::Sender<Job>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Closing the queue ends the thread, which unplugs everything.
        let (closed, _) = mpsc::channel();
        drop(std::mem::replace(&mut self.events, closed));
        // Waited for where waiting holds nothing up: a session drops this
        // on the thread its connection runs on, wherever it ends.
        if let Some(thread) = self.thread.take() {
            pace_network::join_elsewhere(thread);
        }
    }
}

impl Session {
    /// Takes the controller events out of `batch` and hands them to the
    /// controller thread; the rest stay for the input thread.
    pub fn take_from(&self, batch: &mut Vec<InputEvent>) {
        if !batch.iter().any(is_gamepad) {
            return;
        }
        let (pads, rest) = std::mem::take(batch).into_iter().partition(is_gamepad);
        *batch = rest;
        let _ = self.events.send(Job::Events(pads));
    }

    /// Hands a controller state datagram to the controller thread.
    pub fn datagram(&self, d: GamepadDatagram) {
        let _ = self.events.send(Job::Datagram(d));
    }

    /// Hands a motion and touch datagram to the controller thread.
    pub fn sensors(&self, d: SensorsDatagram) {
        let _ = self.events.send(Job::Sensors(d));
    }
}

fn is_gamepad(e: &InputEvent) -> bool {
    matches!(
        e,
        InputEvent::GamepadArrived { .. }
            | InputEvent::GamepadLeft { .. }
            | InputEvent::GamepadState { .. }
            | InputEvent::GamepadButtons { .. }
    )
}

/// Throws away the controller events in `batch`, for a session that did
/// not accept controllers: a viewer that sends them anyway gets nothing.
pub fn drop_from(batch: &mut Vec<InputEvent>) {
    batch.retain(|e| !is_gamepad(e));
}

/// Starts controllers for a session: the answer for the viewer's `Welcome`
/// (`None` when it did not offer), and the thread, when there is one.
/// Rumble, lights and each controller's features go out through `control`.
/// `guest` is what holds a guest's session to its seat; `None` for one of
/// the owner's devices.
pub fn start(
    offer: Option<GamepadOffer>,
    args: GamepadArgs,
    control: tokio::sync::mpsc::Sender<Control>,
    guest: Option<Guest>,
) -> (Option<GamepadAnswer>, Option<Session>) {
    let Some(offer) = offer else {
        return (None, None);
    };
    if args.no_gamepads {
        return (
            Some(GamepadAnswer::Off(
                "game controllers are turned off on this computer".into(),
            )),
            None,
        );
    }
    let pads = match Gamepads::open() {
        Ok(pads) => pads,
        Err(e) => {
            tracing::info!("no game controllers: {e:#}");
            return (Some(GamepadAnswer::Off(format!("{e:#}"))), None);
        }
    };
    let rumble = offer.rumble && pads.rumble();
    let (events, queue) = mpsc::channel();
    let thread = std::thread::Builder::new().name("gamepads".into()).spawn({
        let guest = guest.clone();
        let as_themselves = args.as_themselves;
        move || {
            pace_network::frame_path::raise(pace_network::frame_path::Work::Picture);
            run(pads, queue, control, rumble, guest, as_themselves)
        }
    });
    match thread {
        Ok(thread) => (
            Some(GamepadAnswer::On {
                slots: if guest.is_some() {
                    GUEST_SLOTS
                } else {
                    MAX_SLOTS
                },
                rumble,
            }),
            Some(Session {
                events,
                thread: Some(thread),
            }),
        ),
        Err(e) => (Some(GamepadAnswer::Off(e.to_string())), None),
    }
}

/// A controller the viewer has here: when it was last heard of, and what
/// the virtual controller was last given.
struct Pad {
    heard: Instant,
    given: GamepadState,
    /// What the virtual controller carries of motion and touch.
    features: PadFeatures,
    /// The newest reading taken, what the controller was last given of
    /// it, and when a sensor datagram was last heard.
    sensors: PadSensors,
    sensors_given: PadSensors,
    sensors_heard: Instant,
}

impl Pad {
    fn new(now: Instant, features: PadFeatures) -> Self {
        Self {
            heard: now,
            given: GamepadState::default(),
            features,
            sensors: PadSensors::default(),
            sensors_given: PadSensors::default(),
            sensors_heard: now,
        }
    }
}

/// What the controller thread has not yet got onto the control queue,
/// which may be full: the latest of each, per slot, so a stop or the last
/// color is never lost.
#[derive(Default)]
struct Unsent {
    rumble: [Option<Rumble>; MAX_SLOTS as usize],
    features: [Option<PadFeatures>; MAX_SLOTS as usize],
    light: [Option<[u8; 3]>; MAX_SLOTS as usize],
}

impl Unsent {
    /// Hands over what the queue has room for. Features go first: they
    /// are what a viewer needs before it sends anything else.
    fn send(&mut self, control: &tokio::sync::mpsc::Sender<Control>) {
        use tokio::sync::mpsc::error::TrySendError::Full;
        for (slot, u) in self.features.iter_mut().enumerate() {
            if let Some(f) = *u {
                let sent = control.try_send(Control::PadFeatures {
                    slot: slot as u8,
                    motion: f.motion,
                    touchpad: f.touchpad,
                });
                if !matches!(sent, Err(Full(_))) {
                    *u = None;
                }
            }
        }
        for (slot, u) in self.rumble.iter_mut().enumerate() {
            if let Some(r) = *u {
                let sent = control.try_send(Control::Rumble {
                    slot: slot as u8,
                    low: r.low,
                    high: r.high,
                    ms: r.ms,
                });
                if !matches!(sent, Err(Full(_))) {
                    *u = None;
                }
            }
        }
        for (slot, u) in self.light.iter_mut().enumerate() {
            if let Some([red, green, blue]) = *u {
                let sent = control.try_send(Control::PadLight {
                    slot: slot as u8,
                    red,
                    green,
                    blue,
                });
                if !matches!(sent, Err(Full(_))) {
                    *u = None;
                }
            }
        }
    }
}

fn run(
    mut pads: Gamepads,
    queue: mpsc::Receiver<Job>,
    control: tokio::sync::mpsc::Sender<Control>,
    plays_rumble: bool,
    guest: Option<Guest>,
    as_themselves: bool,
) {
    tracing::info!("game controllers: {}", pads.describe());
    let is_guest = guest.is_some();
    // The controller a guest announced and has not taken away. It is
    // plugged in only while the guest's seat has one, and plugged in again
    // when the owner gives the seat back.
    let mut announced: Option<(GamepadKind, u16)> = None;
    let mut slots: [Option<Pad>; MAX_SLOTS as usize] = Default::default();
    // Kept across a controller leaving and arriving again in a slot, so a
    // late datagram of the one before is still known for what it is.
    let mut merged: [PadMerge; MAX_SLOTS as usize] = Default::default();
    // Kept like `merged`: a late sensor datagram of the controller before
    // is still known for what it is.
    let mut sensor_seq: [Option<u32>; MAX_SLOTS as usize] = Default::default();
    let mut rumbles = Vec::new();
    let mut lights = Vec::new();
    let mut unsent = Unsent::default();
    let mut warned: Option<Instant> = None;
    let mut warn = |what: &str, e: anyhow::Error| {
        if warned.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
            tracing::warn!("{what}: {e:#}");
            warned = Some(Instant::now());
        }
    };
    loop {
        // A guest's seat is read every turn: taken back, its controller
        // is put at rest and unplugged before anything else is applied;
        // given back, the controller it announced is plugged in.
        if let Some(guest) = &guest {
            let may = guest.may();
            if !may && slots[0].take().is_some() {
                let _ = pads.set(0, &GamepadState::default());
                pads.remove(0);
                give_place_back();
                merged[0].rest();
                tracing::info!("a guest's controller was unplugged: its seat no longer has one");
            } else if may
                && slots[0].is_none()
                && let Some((kind, caps)) = announced
            {
                let arrived = InputEvent::GamepadArrived {
                    slot: 0,
                    kind,
                    caps,
                };
                apply_event(
                    arrived,
                    &mut slots,
                    &mut merged,
                    &mut pads,
                    &mut warn,
                    &mut unsent,
                    Instant::now(),
                    as_themselves,
                );
            }
        }
        // With no controller there is nothing to look after between events.
        let job = if slots.iter().any(Option::is_some) {
            // A button change waiting its turn is shown at its time.
            let now = Instant::now();
            let wait = merged
                .iter()
                .filter_map(PadMerge::next_due)
                .map(|due| due.saturating_duration_since(now))
                .fold(TICK, Duration::min);
            match queue.recv_timeout(wait) {
                Ok(job) => Some(job),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else if announced.is_some() {
            match queue.recv_timeout(SEAT_TICK) {
                Ok(job) => Some(job),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match queue.recv() {
                Ok(job) => Some(job),
                Err(_) => break,
            }
        };
        let now = Instant::now();
        // Everything that has arrived meanwhile is taken, in order, before
        // the virtual controllers are written once.
        let mut next = job;
        while let Some(job) = next {
            match job {
                Job::Events(events) => {
                    for event in events {
                        // A guest has slot 0 and no other, and its
                        // controller is plugged in only while its seat
                        // has one: until then it waits, and what it
                        // sends is dropped.
                        if let Some(guest) = &guest {
                            match event {
                                InputEvent::GamepadArrived {
                                    slot: 0,
                                    kind,
                                    caps,
                                } => {
                                    announced = Some((kind, caps));
                                    if !guest.may() {
                                        continue;
                                    }
                                }
                                InputEvent::GamepadLeft { slot: 0 } => announced = None,
                                InputEvent::GamepadState { slot: 0, .. }
                                | InputEvent::GamepadButtons { slot: 0, .. } => {
                                    if !guest.may() {
                                        continue;
                                    }
                                }
                                _ => continue,
                            }
                        }
                        apply_event(
                            event,
                            &mut slots,
                            &mut merged,
                            &mut pads,
                            &mut warn,
                            &mut unsent,
                            now,
                            as_themselves,
                        );
                    }
                }
                Job::Datagram(d)
                    if is_guest && (d.slot != 0 || !guest.as_ref().is_some_and(Guest::may)) => {}
                Job::Datagram(d) if d.slot < MAX_SLOTS => {
                    let i = d.slot as usize;
                    if let Some(pad) = &mut slots[i]
                        && merged[i].datagram(d.seq, d.edges, d.state, &d.earlier, now)
                    {
                        pad.heard = now;
                    }
                }
                Job::Datagram(_) => {}
                Job::Sensors(d)
                    if is_guest && (d.slot != 0 || !guest.as_ref().is_some_and(Guest::may)) => {}
                Job::Sensors(d) if d.slot < MAX_SLOTS => {
                    let i = d.slot as usize;
                    if let Some(pad) = &mut slots[i]
                        && (pad.features.motion || pad.features.touchpad)
                        && sensor_seq[i].is_none_or(|newest| seq_newer(d.seq, newest))
                    {
                        sensor_seq[i] = Some(d.seq);
                        pad.sensors = pad.features.keep(d.sensors);
                        pad.sensors_heard = now;
                    }
                }
                Job::Sensors(_) => {}
            }
            next = queue.try_recv().ok();
        }
        // Button changes waiting their turn, then whatever changed goes to
        // the virtual controller.
        for (i, pad) in slots.iter_mut().enumerate() {
            let Some(pad) = pad else { continue };
            merged[i].drain(now);
            let state = given(merged[i].state(), is_guest);
            if state != pad.given {
                pad.given = state;
                if let Err(e) = pads.set(i as u8, &state) {
                    warn("a controller's state was not delivered", e);
                }
            }
        }
        // A controller held with no word from the viewer is let go.
        for (slot, pad) in slots.iter_mut().enumerate() {
            if let Some(pad) = pad
                && !pad.given.at_rest()
                && pad.heard.elapsed() >= HOLD_TIMEOUT
            {
                tracing::info!("controller {slot}: nothing heard from the viewer, let go");
                merged[slot].rest();
                pad.given = GamepadState::default();
                let _ = pads.set(slot as u8, &pad.given);
            }
        }
        // Motion and touch: the newest reading, and when the viewer has
        // gone quiet, no finger down and no turning.
        for (slot, pad) in slots.iter_mut().enumerate() {
            let Some(pad) = pad else { continue };
            if pad.sensors_heard.elapsed() >= HOLD_TIMEOUT {
                pad.sensors = pad.sensors.let_go();
            }
            if pad.sensors != pad.sensors_given {
                pad.sensors_given = pad.sensors;
                if let Err(e) = pads.set_sensors(slot as u8, &pad.sensors) {
                    warn("a controller's motion or touch was not delivered", e);
                }
            }
        }
        rumbles.clear();
        pads.poll_rumble(&mut rumbles);
        if plays_rumble {
            for &(slot, r) in &rumbles {
                if let Some(u) = unsent.rumble.get_mut(slot as usize) {
                    *u = Some(r);
                }
            }
        }
        lights.clear();
        pads.poll_lights(&mut lights);
        for &(slot, color) in &lights {
            if let Some(u) = unsent.light.get_mut(slot as usize) {
                *u = Some(color);
            }
        }
        unsent.send(&control);
    }
    // The session is over: nothing stays held, nothing stays plugged in.
    for (slot, pad) in slots.iter_mut().enumerate() {
        if pad.take().is_some() {
            let _ = pads.set(slot as u8, &GamepadState::default());
            pads.remove(slot as u8);
            give_place_back();
        }
    }
    tracing::debug!("game controllers released");
}

/// Takes one controller event from the stream.
#[allow(clippy::too_many_arguments)]
fn apply_event(
    event: InputEvent,
    slots: &mut [Option<Pad>; MAX_SLOTS as usize],
    merged: &mut [PadMerge; MAX_SLOTS as usize],
    pads: &mut Gamepads,
    warn: &mut impl FnMut(&str, anyhow::Error),
    unsent: &mut Unsent,
    now: Instant,
    as_themselves: bool,
) {
    match event {
        InputEvent::GamepadArrived { slot, kind, caps } if slot < MAX_SLOTS => {
            let i = slot as usize;
            if slots[i].take().is_some() {
                pads.remove(slot);
                give_place_back();
            }
            merged[i].arrived();
            // Every viewer's controllers share the computer's four places.
            if !take_place() {
                warn(
                    "a controller was not added",
                    anyhow::anyhow!(
                        "the devices viewing this computer already have {MAX_SLOTS} controllers \
                         plugged in here between them"
                    ),
                );
                return;
            }
            let shown = if as_themselves {
                kind
            } else {
                GamepadKind::Xbox
            };
            match pads.add(slot, shown, caps) {
                Ok(()) => {
                    let features = pads.features(slot);
                    tracing::info!(
                        "controller {slot} arrived ({kind:?}, caps {caps:#x}, motion {}, \
                         touchpad {})",
                        features.motion,
                        features.touchpad
                    );
                    unsent.features[i] = Some(features);
                    slots[i] = Some(Pad::new(now, features));
                }
                Err(e) => {
                    give_place_back();
                    warn("a controller could not be added", e);
                }
            }
        }
        InputEvent::GamepadState { slot, state } if slot < MAX_SLOTS => {
            if let Some(pad) = &mut slots[slot as usize] {
                pad.heard = now;
                merged[slot as usize].whole(state);
            }
        }
        InputEvent::GamepadButtons {
            slot,
            edges,
            buttons,
        } if slot < MAX_SLOTS => {
            if let Some(pad) = &mut slots[slot as usize] {
                pad.heard = now;
                merged[slot as usize].buttons(edges, buttons, now);
            }
        }
        InputEvent::GamepadLeft { slot } if slot < MAX_SLOTS => {
            let Some(_) = slots[slot as usize].take() else {
                return;
            };
            let _ = pads.set(slot, &GamepadState::default());
            pads.remove(slot);
            give_place_back();
            tracing::info!("controller {slot} left");
        }
        _ => {}
    }
}
