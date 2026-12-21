//! Every viewer's input, put together at one injector: the thread that
//! owns the system's input (`platform::InputInjector`) for as long as the
//! picture is open, and the queue every session hands its events to.
//!
//! All of a person's devices control the computer at once, so there are no
//! turns: events are injected in the order they arrive here, and the
//! pointer goes where the last mover put it. What each viewer holds down
//! is tracked apart ([`Held`]), so a viewer that leaves or goes quiet lets
//! go of its own keys and buttons and of nobody else's, and a key two
//! viewers hold stays down until both let go.
//!
//! A guest's seat is enforced here and nowhere before: whatever its app
//! sends, a keyboard or mouse event from a guest is injected only while
//! the owner lets that guest use them, read for every event as it is
//! about to be injected ([`Held::admit`]). So taking the grant back stops
//! the guest's very next event, events already queued included.
//!
//! The same holds while the computer shows its sign-in screen, its lock
//! screen or a permission prompt (`super::gate`): a guest's events are
//! dropped, and what it held down when the screen changed is let go at
//! once ([`Held::follow_screen`]), so nothing it pressed on the desktop
//! acts on that screen.

use crate::platform::{DesktopArea, Input, InputInjector, Piece, Screen, is_local_failure};
use anyhow::Context;
use pace_network::guest::SeatFlags;
use pace_protocol::input::{InputEvent, MotionTotal, MotionTotals};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

/// Work for the input thread. The number is the viewer's
/// (`super::Viewer::id`).
pub enum InputJob {
    /// A batch of a viewer's events, as they arrived.
    Events(u32, Vec<InputEvent>),
    /// A relative motion total (protocol section 6.2).
    Motion(u32, MotionTotal),
    /// The shared screen changed size or place, or shows other monitors.
    Area(DesktopArea, Vec<Piece>),
    /// The picture is black because the screen chosen is not there
    /// (`crate::display::withhold`), or shows it again. While it is black
    /// no viewer's input reaches the computer: it would land on a screen
    /// the viewer cannot see.
    Withheld(bool),
    /// A viewer went silent: let go of every key and button it holds.
    Release(u32),
    /// A viewer left: let go of what it holds, and forget it.
    Gone(u32),
    /// A viewer is a guest: its keyboard and mouse reach the computer
    /// only while these flags say so, and while the picture shows a
    /// screen it may see (the second flag false). Sent before any of its
    /// events.
    Guest(u32, Arc<SeatFlags>, Arc<AtomicBool>),
    /// The screen the computer shows changed: look at the gate now.
    Screen,
}

/// What one viewer holds down and how far its relative motion has got.
#[derive(Default)]
struct Hands {
    viewer: u32,
    keys: Vec<u16>,
    buttons: Vec<u8>,
    totals: MotionTotals,
    /// A guest's seat; `None` for one of the owner's devices, which may
    /// do everything.
    seat: Option<Arc<SeatFlags>>,
    /// A guest's word that the picture shows a screen it may not see.
    unseen: Option<Arc<AtomicBool>>,
}

/// The keys and buttons every viewer holds down here.
///
/// A key-up that comes after the host let go of everything a viewer held
/// ([`InputJob::Release`]) is dropped rather than sent for a key that is
/// not down; one for a key another viewer still holds is kept back until
/// that viewer lets go too.
#[derive(Default)]
pub struct Held {
    viewers: Vec<Hands>,
    /// The computer shows its sign-in screen, its lock screen or a
    /// permission prompt: no guest's input reaches it meanwhile.
    blind: Option<Arc<AtomicBool>>,
    /// The gate as last acted on ([`Held::follow_screen`]).
    was_blind: bool,
    /// The picture is black in place of a screen that is not there: no
    /// viewer's input reaches the computer meanwhile.
    withheld: bool,
}

/// What to do with a key or button event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Inject,
    Drop,
}

impl Held {
    fn of(&mut self, viewer: u32) -> &mut Hands {
        let at = match self.viewers.iter().position(|h| h.viewer == viewer) {
            Some(at) => at,
            None => {
                self.viewers.push(Hands {
                    viewer,
                    ..Hands::default()
                });
                self.viewers.len() - 1
            }
        };
        &mut self.viewers[at]
    }

    /// `viewer` is a guest, with this seat, and shut out while `unseen`.
    pub fn guest(&mut self, viewer: u32, seat: Arc<SeatFlags>, unseen: Arc<AtomicBool>) {
        let hands = self.of(viewer);
        hands.seat = Some(seat);
        hands.unseen = Some(unseen);
    }

    /// Whether `viewer` may use the keyboard and the mouse right now: any
    /// of the owner's devices, and a guest while its seat says so and the
    /// computer shows its desktop.
    pub fn may(&mut self, viewer: u32) -> bool {
        if self.withheld {
            return false;
        }
        let blind = self
            .blind
            .as_ref()
            .is_some_and(|b| b.load(Ordering::Relaxed));
        let hands = self.of(viewer);
        let unseen = hands
            .unseen
            .as_ref()
            .is_some_and(|u| u.load(Ordering::Acquire));
        match &hands.seat {
            None => true,
            Some(seat) => seat.keyboard_mouse() && !blind && !unseen,
        }
    }

    /// Whether to inject `event` from `viewer`, noting what it holds down.
    /// Nothing from a guest whose seat does not allow it is injected or
    /// noted, whatever kind of event it is.
    pub fn admit(&mut self, viewer: u32, event: &InputEvent) -> Verdict {
        if !self.may(viewer) {
            return Verdict::Drop;
        }
        fn note<T: PartialEq + Copy>(
            held: &mut Vec<T>,
            item: T,
            down: bool,
            by_another: bool,
        ) -> Verdict {
            match held.iter().position(|h| *h == item) {
                // Let go, unless another viewer still holds it.
                Some(i) if !down => {
                    held.swap_remove(i);
                    if by_another {
                        Verdict::Drop
                    } else {
                        Verdict::Inject
                    }
                }
                None if !down => Verdict::Drop,
                Some(_) => Verdict::Inject,
                None => {
                    held.push(item);
                    Verdict::Inject
                }
            }
        }
        match *event {
            InputEvent::Key { usage, down } => {
                let by_another = self
                    .viewers
                    .iter()
                    .any(|h| h.viewer != viewer && h.keys.contains(&usage));
                note(&mut self.of(viewer).keys, usage, down, by_another)
            }
            InputEvent::Button { button, down } => {
                let by_another = self
                    .viewers
                    .iter()
                    .any(|h| h.viewer != viewer && h.buttons.contains(&button));
                note(&mut self.of(viewer).buttons, button, down, by_another)
            }
            _ => Verdict::Inject,
        }
    }

    /// `viewer` lets go of everything: the key-ups and button-ups to
    /// inject, which leave out whatever another viewer still holds.
    pub fn release(&mut self, viewer: u32) -> Vec<InputEvent> {
        let Some(at) = self.viewers.iter().position(|h| h.viewer == viewer) else {
            return Vec::new();
        };
        let (keys, buttons) = {
            let hands = &mut self.viewers[at];
            (
                std::mem::take(&mut hands.keys),
                std::mem::take(&mut hands.buttons),
            )
        };
        let others = |f: &dyn Fn(&Hands) -> bool| self.viewers.iter().any(f);
        let mut ups = Vec::new();
        for usage in keys {
            if !others(&|h| h.keys.contains(&usage)) {
                ups.push(InputEvent::Key { usage, down: false });
            }
        }
        for button in buttons {
            if !others(&|h| h.buttons.contains(&button)) {
                ups.push(InputEvent::Button {
                    button,
                    down: false,
                });
            }
        }
        ups
    }

    /// Whether any viewer is a guest.
    fn guests(&self) -> bool {
        self.viewers.iter().any(|h| h.seat.is_some())
    }

    /// Whether `viewer` is a guest.
    fn is_guest(&self, viewer: u32) -> bool {
        self.viewers
            .iter()
            .any(|h| h.viewer == viewer && h.seat.is_some())
    }

    /// The computer stopped showing its desktop since this was last
    /// asked: the key-ups and button-ups that let go of everything every
    /// guest holds, which leave out whatever one of the owner's devices
    /// still holds. Its own key-ups are dropped from then on, so this is
    /// the only way what it held comes up.
    pub fn follow_screen(&mut self) -> Vec<InputEvent> {
        let blind = self
            .blind
            .as_ref()
            .is_some_and(|b| b.load(Ordering::Relaxed));
        let lost = blind && !self.was_blind;
        self.was_blind = blind;
        if !lost {
            return Vec::new();
        }
        let guests: Vec<u32> = self
            .viewers
            .iter()
            .filter(|h| h.seat.is_some())
            .map(|h| h.viewer)
            .collect();
        guests.into_iter().flat_map(|g| self.release(g)).collect()
    }

    /// Forgets `viewer`, after [`Held::release`].
    fn forget(&mut self, viewer: u32) {
        self.viewers.retain(|h| h.viewer != viewer);
    }

    /// Whether nobody holds anything.
    fn empty(&self) -> bool {
        self.viewers
            .iter()
            .all(|h| h.keys.is_empty() && h.buttons.is_empty())
    }
}

/// The thread that injects every viewer's input, and how the picture
/// hears that it failed.
pub struct InputThread {
    pub events: std::sync::mpsc::Sender<InputJob>,
    /// Gets an error if injection failed in a way that will not pass.
    pub failed: oneshot::Receiver<anyhow::Error>,
    pub thread: std::thread::JoinHandle<()>,
}

impl InputThread {
    /// Opens the injector on its own thread and returns once it is ready,
    /// or with the reason it could not open.
    pub async fn start(
        screen: Screen,
        area: DesktopArea,
        pieces: Vec<Piece>,
        stop: Arc<AtomicBool>,
        blind: Arc<AtomicBool>,
    ) -> anyhow::Result<Self> {
        let (events, queue) = std::sync::mpsc::channel::<InputJob>();
        let (opened_tx, opened) = oneshot::channel();
        let (failed_tx, failed) = oneshot::channel();
        let thread = std::thread::Builder::new()
            .name("input".into())
            .spawn(move || {
                pace_network::frame_path::raise(pace_network::frame_path::Work::Picture);
                let mut input = match Input::for_screen(&screen, area) {
                    Ok(mut input) => {
                        input.set_area(area, pieces);
                        let _ = opened_tx.send(Ok(()));
                        input
                    }
                    Err(e) => {
                        let _ = opened_tx.send(Err(e));
                        return;
                    }
                };
                if let Err(e) = inject(&mut input, &queue, &stop, blind) {
                    let _ = failed_tx.send(e);
                }
                input.release_all();
            })
            .context("cannot start the input thread")?;
        opened.await.context("the input thread stopped")??;
        Ok(Self {
            events,
            failed,
            thread,
        })
    }
}

/// Injects batches of events until the queue closes or the picture stops.
///
/// What has arrived by the time the thread gets to it is injected
/// together, with one flush: relative motion from the datagrams and the
/// stream is summed into one movement until the next event that is not
/// motion, so a backend that makes a call per event (the Wayland portal)
/// makes one per burst rather than one per datagram. A viewer's motion
/// totals and the marks on its stream meet here, in the order they
/// arrived, so a click follows all the motion its mark names
/// (`MotionTotals`).
fn inject(
    input: &mut Input,
    queue: &std::sync::mpsc::Receiver<InputJob>,
    stop: &AtomicBool,
    blind: Arc<AtomicBool>,
) -> anyhow::Result<()> {
    let mut warned: Option<Instant> = None;
    let mut held = Held {
        blind: Some(blind),
        ..Held::default()
    };
    // Whether the events the injector is given now are a guest's.
    let mut guest_events = false;
    loop {
        // While a guest is here the gate is looked at now and then too,
        // so what a guest holds comes up when the screen changes even if
        // nobody sends anything (a screen that cannot be named closes
        // the gate without a word to this thread).
        let job = if held.guests() {
            match queue.recv_timeout(SCREEN_LOOK) {
                Ok(job) => Some(job),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match queue.recv() {
                Ok(job) => Some(job),
                Err(_) => break,
            }
        };
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let mut motion = (0i64, 0i64);
        let mut failed: Option<anyhow::Error> = None;
        let mut note = |r: anyhow::Result<()>| {
            if let Err(e) = r {
                failed.get_or_insert(e);
            }
        };
        // Tells the injector whose events come next, the motion summed so
        // far going first as the events it came with.
        let mut whose =
            |input: &mut Input, motion: &mut (i64, i64), guest: bool| -> anyhow::Result<()> {
                if guest != guest_events {
                    move_by(input, motion)?;
                    input.for_guest(guest)?;
                    guest_events = guest;
                }
                Ok(())
            };
        // The screen stopped being the desktop: what every guest holds
        // comes up first, before anything else is done.
        let ups = held.follow_screen();
        if !ups.is_empty() {
            note(whose(input, &mut motion, false));
            for up in &ups {
                note(input.apply(up));
            }
            if held.empty() {
                input.release_all();
            }
        }
        let mut next = job;
        // A bound, so a steady stream of input is still flushed now and
        // then.
        let mut taken = 0;
        while let Some(job) = next {
            taken += 1;
            let gone = matches!(job, InputJob::Gone(_));
            // The gate may have closed since the last job.
            for up in held.follow_screen() {
                note(whose(input, &mut motion, false));
                note(input.apply(&up));
            }
            match job {
                InputJob::Events(viewer, batch) => {
                    crate::display::join::note_input();
                    note(whose(input, &mut motion, held.is_guest(viewer)));
                    for event in &batch {
                        match *event {
                            // Motion is summed before it is injected, so
                            // it is judged here, as each piece arrives.
                            InputEvent::PointerRel { .. } | InputEvent::MotionMark { .. }
                                if !held.may(viewer) => {}
                            InputEvent::PointerRel { dx, dy } => {
                                motion.0 += dx as i64;
                                motion.1 += dy as i64;
                            }
                            InputEvent::MotionMark { seq, x, y } => {
                                if let Some((dx, dy)) = held.of(viewer).totals.take(seq, x, y) {
                                    motion.0 += dx as i64;
                                    motion.1 += dy as i64;
                                }
                            }
                            _ if held.admit(viewer, event) == Verdict::Drop => {}
                            _ => {
                                note(move_by(input, &mut motion));
                                note(input.apply(event));
                            }
                        }
                    }
                }
                InputJob::Release(viewer) | InputJob::Gone(viewer) => {
                    note(whose(input, &mut motion, false));
                    note(move_by(input, &mut motion));
                    for up in held.release(viewer) {
                        note(input.apply(&up));
                    }
                    if gone {
                        held.forget(viewer);
                    }
                    // Nobody holds anything now: whatever the injector
                    // itself still has down goes too.
                    if held.empty() {
                        input.release_all();
                    }
                }
                InputJob::Guest(viewer, seat, unseen) => held.guest(viewer, seat, unseen),
                InputJob::Screen => {}
                InputJob::Motion(viewer, _) if !held.may(viewer) => {}
                InputJob::Motion(viewer, d) => {
                    note(whose(input, &mut motion, held.is_guest(viewer)));
                    if let Some((dx, dy)) = held.of(viewer).totals.take(d.seq, d.x, d.y) {
                        motion.0 += dx as i64;
                        motion.1 += dy as i64;
                    }
                }
                InputJob::Area(area, pieces) => {
                    note(move_by(input, &mut motion));
                    input.set_area(area, pieces);
                }
                InputJob::Withheld(on) => {
                    note(whose(input, &mut motion, false));
                    note(move_by(input, &mut motion));
                    // Whatever is held down comes up first: nothing more
                    // will, while it lasts.
                    if on && !held.withheld {
                        for viewer in held.viewers.iter().map(|h| h.viewer).collect::<Vec<_>>() {
                            for up in held.release(viewer) {
                                note(input.apply(&up));
                            }
                        }
                        input.release_all();
                    }
                    held.withheld = on;
                }
            }
            next = if taken < 64 {
                queue.try_recv().ok()
            } else {
                None
            };
        }
        note(move_by(input, &mut motion));
        note(input.flush());
        match failed {
            None => {}
            // The display is gone: nothing more can be injected.
            Some(e) if is_local_failure(&e) => return Err(e),
            // Refused for now (on Windows, a window of a program running
            // as administrator, or the sign-in or UAC screen, has the
            // focus): later input may land, so say so now and then.
            Some(e) if warned.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) => {
                tracing::warn!("input not delivered: {e:#}");
                warned = Some(Instant::now());
            }
            Some(_) => {}
        }
        // The job that wakes this thread to stop may have been taken with
        // the burst above: waiting for another would keep the injector,
        // and the devices it holds, for good.
        if stop.load(Ordering::Relaxed) {
            break;
        }
    }
    Ok(())
}

/// How often the input thread looks at the gate while a guest is here
/// and nothing else wakes it.
const SCREEN_LOOK: Duration = Duration::from_millis(50);

/// Applies the relative motion summed so far as one movement (in steps an
/// event can carry), and clears it.
fn move_by(input: &mut Input, motion: &mut (i64, i64)) -> anyhow::Result<()> {
    while *motion != (0, 0) {
        let step = |v: i64| v.clamp(i16::MIN as i64, i16::MAX as i64);
        let (dx, dy) = (step(motion.0), step(motion.1));
        motion.0 -= dx;
        motion.1 -= dy;
        input.apply(&InputEvent::PointerRel {
            dx: dx as i16,
            dy: dy as i16,
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(usage: u16, down: bool) -> InputEvent {
        InputEvent::Key { usage, down }
    }

    /// The decision that keeps one viewer's leaving from letting go of
    /// what another holds, and from leaving its own keys stuck down.
    #[test]
    fn each_viewer_lets_go_of_its_own_keys_and_of_nobody_elses() {
        let mut held = Held::default();
        // Laptop holds Shift (0xE1) and A (4); tablet holds Shift too.
        assert_eq!(held.admit(1, &key(0xE1, true)), Verdict::Inject);
        assert_eq!(held.admit(1, &key(4, true)), Verdict::Inject);
        assert_eq!(held.admit(2, &key(0xE1, true)), Verdict::Inject);
        // Tablet's Shift comes up while the laptop still holds it: kept.
        assert_eq!(held.admit(2, &key(0xE1, false)), Verdict::Drop);
        // The laptop leaves: its Shift and its A come up.
        let ups = held.release(1);
        assert_eq!(ups.len(), 2);
        assert!(ups.contains(&key(0xE1, false)) && ups.contains(&key(4, false)));
        // Its key-ups that arrive late are for keys no longer down.
        assert_eq!(held.admit(1, &key(4, false)), Verdict::Drop);
        assert!(held.empty());

        // One viewer goes quiet while another holds the same button: the
        // button stays down for the one still there.
        let button = |down| InputEvent::Button { button: 1, down };
        assert_eq!(held.admit(1, &button(true)), Verdict::Inject);
        assert_eq!(held.admit(2, &button(true)), Verdict::Inject);
        assert!(held.release(1).is_empty());
        assert_eq!(held.admit(2, &button(false)), Verdict::Inject);
        // A viewer that holds nothing has nothing to let go.
        assert!(held.release(7).is_empty());
    }

    /// While the picture is black in place of a screen that is not there,
    /// no device's pointer, keys or text reach the computer, its owner's
    /// included: a tap would land on a monitor nobody chose to show.
    #[test]
    fn nothing_reaches_the_computer_while_the_picture_is_withheld() {
        let mut held = Held::default();
        let events = [
            key(4, true),
            InputEvent::Button {
                button: 1,
                down: true,
            },
            InputEvent::PointerAbs { x: 10, y: 10 },
            InputEvent::Wheel { dx: 0, dy: 120 },
            InputEvent::Text("hello".into()),
        ];
        held.withheld = true;
        for event in &events {
            assert_eq!(held.admit(1, event), Verdict::Drop, "{event:?}");
        }
        assert!(!held.may(1));
        held.withheld = false;
        for event in &events {
            assert_eq!(held.admit(1, event), Verdict::Inject, "{event:?}");
        }
    }

    /// A guest's keyboard and mouse reach the computer only while the
    /// owner lets them, and the answer is read for each event: a grant
    /// taken back stops the next one.
    #[test]
    fn a_guests_seat_is_enforced_where_input_is_injected() {
        use pace_network::guest::Invites;
        use pace_protocol::guest::SECRET_BYTES;
        let invites = Invites::default();
        invites
            .make_as(
                0,
                false,
                pace_protocol::control::GuestScreens::All,
                vec!["127.0.0.1:1".parse().unwrap()],
                7,
                [7; SECRET_BYTES],
                pace_network::Fingerprint::from_bytes([9; 32]),
            )
            .unwrap();
        let seat = invites.seat(7).unwrap();
        let blind = Arc::new(AtomicBool::new(false));
        let mut held = Held {
            blind: Some(blind.clone()),
            ..Held::default()
        };
        // Viewer 1 is the owner's laptop, viewer 2 the guest.
        let unseen = Arc::new(AtomicBool::new(false));
        held.guest(2, seat, unseen.clone());
        let events = [
            key(4, true),
            InputEvent::Button {
                button: 1,
                down: true,
            },
            InputEvent::PointerAbs { x: 10, y: 10 },
            InputEvent::Wheel { dx: 0, dy: 120 },
            InputEvent::Text("rm -rf".into()),
        ];
        // Before any grant: nothing of the guest's is injected, and the
        // owner's device is untouched by that.
        for event in &events {
            assert_eq!(held.admit(2, event), Verdict::Drop, "{event:?}");
            assert_eq!(held.admit(1, event), Verdict::Inject, "{event:?}");
        }
        assert!(!held.may(2) && held.may(1));
        held.release(1);

        // Granted: the guest types and holds a key.
        invites.grant(7, None, Some(true), None).unwrap();
        assert_eq!(held.admit(2, &key(4, true)), Verdict::Inject);
        assert_eq!(held.admit(2, &key(0xE1, true)), Verdict::Inject);
        assert!(held.may(2));

        // Taken back: its very next event is dropped, with no word from
        // its session and nothing else changing, and what it held is let
        // go when its session says so.
        invites.grant(7, None, Some(false), None).unwrap();
        assert_eq!(held.admit(2, &key(5, true)), Verdict::Drop);
        assert!(!held.may(2));
        let ups = held.release(2);
        assert_eq!(ups.len(), 2);
        assert!(ups.contains(&key(4, false)) && ups.contains(&key(0xE1, false)));
        // Its own key-ups, arriving late, are not injected either.
        assert_eq!(held.admit(2, &key(4, false)), Verdict::Drop);

        // Granted again, but the computer shows its lock screen: nothing
        // from a guest, everything from the owner.
        invites.grant(7, None, Some(true), None).unwrap();
        blind.store(true, Ordering::Relaxed);
        assert_eq!(held.admit(2, &key(4, true)), Verdict::Drop);
        assert_eq!(held.admit(1, &key(4, true)), Verdict::Inject);
        blind.store(false, Ordering::Relaxed);
        assert_eq!(held.admit(2, &key(6, true)), Verdict::Inject);

        // Granted, but the picture shows a screen this guest may not see
        // (`super::Picture::judge`): nothing from it, everything from
        // the owner, until its screen is shown again.
        unseen.store(true, Ordering::Release);
        for event in &events {
            assert_eq!(held.admit(2, event), Verdict::Drop, "{event:?}");
        }
        assert_eq!(held.admit(1, &key(8, true)), Verdict::Inject);
        unseen.store(false, Ordering::Release);
        assert_eq!(held.admit(2, &key(9, true)), Verdict::Inject);

        // An invite that ended leaves its flags as they were, so the end
        // is the session's to enforce; a seat with everything off is what
        // a reconnect then finds.
        invites.grant(7, Some(false), Some(false), None).unwrap();
        assert_eq!(held.admit(2, &key(7, true)), Verdict::Drop);
    }

    /// When the computer stops showing its desktop, what a guest holds is
    /// let go at once: nothing it pressed there acts on the sign-in
    /// screen, the lock screen or a prompt, and its own key-ups, which
    /// are dropped meanwhile, are not needed for that.
    #[test]
    fn a_guest_lets_go_of_everything_when_the_desktop_goes() {
        use pace_network::guest::SeatFlags;
        use pace_protocol::control::Seat;
        let seat = Arc::new(SeatFlags::new(Seat {
            controller: false,
            keyboard_mouse: true,
        }));
        let blind = Arc::new(AtomicBool::new(false));
        let mut held = Held {
            blind: Some(blind.clone()),
            ..Held::default()
        };
        let button = |down| InputEvent::Button { button: 1, down };
        // Viewer 1 is the owner's laptop, viewer 5 a guest. The guest
        // holds Ctrl (0xE0), X (0x1B) and the left button; the owner
        // holds Shift (0xE1) and X too.
        held.guest(5, seat, Arc::new(AtomicBool::new(false)));
        for event in [key(0xE0, true), key(0x1B, true), button(true)] {
            assert_eq!(held.admit(5, &event), Verdict::Inject);
        }
        for event in [key(0xE1, true), key(0x1B, true)] {
            assert_eq!(held.admit(1, &event), Verdict::Inject);
        }
        // On the desktop there is nothing to let go of.
        assert!(held.follow_screen().is_empty());

        // The lock screen: the guest's Ctrl and button come up, and its X
        // stays down for the owner, who still holds it.
        blind.store(true, Ordering::Relaxed);
        let ups = held.follow_screen();
        assert_eq!(ups.len(), 2, "{ups:?}");
        assert!(ups.contains(&key(0xE0, false)) && ups.contains(&button(false)));
        // Once only, however often it is asked while the screen stays.
        assert!(held.follow_screen().is_empty());
        // The guest's own key-ups and anything else of its are dropped;
        // the owner's are not.
        assert_eq!(held.admit(5, &key(0xE0, false)), Verdict::Drop);
        assert_eq!(held.admit(5, &key(0x14, true)), Verdict::Drop);
        assert_eq!(held.admit(1, &key(0x1B, false)), Verdict::Inject);
        assert_eq!(held.admit(1, &key(0xE1, false)), Verdict::Inject);
        assert!(held.empty());

        // The desktop again: the guest holds nothing, so a late key-up of
        // its is for a key no longer down, and it starts afresh.
        blind.store(false, Ordering::Relaxed);
        assert!(held.follow_screen().is_empty());
        assert_eq!(held.admit(5, &key(0x1B, false)), Verdict::Drop);
        assert_eq!(held.admit(5, &key(0x1B, true)), Verdict::Inject);
        // And it is let go again the next time the screen changes.
        blind.store(true, Ordering::Relaxed);
        assert_eq!(held.follow_screen(), vec![key(0x1B, false)]);
    }
}
