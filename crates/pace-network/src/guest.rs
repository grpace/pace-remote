//! Guests: one device outside the fleet, let in to one computer by an
//! invite for as long as its owner lets it (docs/protocol.md, section
//! 10.10).
//!
//! The owner makes an invite on the computer; its link
//! (`pace_protocol::guest::GuestLink`) goes to the guest however the owner
//! likes. The guest's device connects to the computer's guest port and
//! the two run SPAKE2 ([`crate::pairing`]) with the invite's secret as the
//! password and both device keys as the identities, then prove the shared
//! key with MACs bound to this TLS connection, as a machine joining a
//! fleet does, under labels of their own so that neither proof can pass
//! for the other. So the host learns the caller holds the link, on this
//! very connection, and the guest learns the computer answering made it.
//!
//! What an invite then lets in is decided here, in [`Invites`], with no
//! I/O: one device, within fifteen minutes of its making, until its end,
//! asked first unless its maker said not to, three guests at most. The
//! invites live in the host's memory and nowhere else: a host that
//! restarts has none. Nothing here touches the roster. A guest's key is
//! in no roster, so every other computer and every SSH login refuses it
//! as they refuse any stranger.

use crate::{
    Conn, DevicePublic, Fingerprint, NetError,
    exchange::{finish, recv, refuse},
    pairing::{self, Labels, Side},
    recv_control_within, send_control,
};
use pace_protocol::{
    VERSION,
    control::{
        Asker, Control, Elsewhere, GuestScreens, GuestUnseen, InviteState, MAX_GUESTS, Purpose,
        Seat,
    },
    guest::{AWAY_SECS, GuestLink, SECRET_BYTES, UNUSED_SECS, shown_name, web},
    monitor::{Monitor, Monitors, Shown},
};
use quinn::{Connection, RecvStream, SendStream};
use ring::rand::SecureRandom;
use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::sync::watch;

/// Label for the TLS exporter value a guest's proofs are bound to.
pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-paceremote-guest";

/// What each side's proof is made over: not a joining machine's labels,
/// so a proof from one exchange is never one for the other.
pub const LABELS: Labels = Labels {
    admin: b"paceremote guest device",
    joiner: b"paceremote guest host",
};

/// The same for a guest in a browser, whose proofs are bound to other
/// things (`pace_protocol::guest::web`): neither kind is ever the other.
pub const WEB_LABELS: Labels = Labels {
    admin: web::DEVICE_LABEL,
    joiner: web::HOST_LABEL,
};

/// The longest message heard from a caller that has proved nothing: a
/// name, a key and a proof are a few hundred bytes.
const UNPROVED_MESSAGE: usize = 4 * 1024;

/// Most invites a host keeps at once, used or not.
pub const MAX_INVITES: usize = 8;

/// Most devices asking to be let in with one invite at once.
pub const MAX_ASKING: usize = 4;

/// Wrong proofs for one invite after which the host notes it in its audit
/// log, once. Nothing is locked: a lock is something a stranger could
/// trip to keep the right device out.
pub const WRONG_PROOFS_NOTED: u32 = 20;

/// How long a device waits to be let in before it is told nobody answered.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(120);

/// How long the proofs of an exchange may take.
pub const PROOFS_WITHIN: Duration = Duration::from_secs(5);

/// How long a caller at the guest port has, within [`PROOFS_WITHIN`], to
/// name a live invite and start its proof.
pub const INVITE_NAMED_WITHIN: Duration = Duration::from_secs(2);

/// The SPAKE2 password of an invite: a context, its number and its secret.
pub fn password(invite: u32, secret: &[u8; SECRET_BYTES]) -> Vec<u8> {
    let mut out = b"paceremote guest v1\0".to_vec();
    out.extend_from_slice(&invite.to_be_bytes());
    out.extend_from_slice(secret);
    out
}

/// A connection's exporter value for a guest's proofs.
pub fn exporter(conn: &Connection) -> Result<[u8; 32], NetError> {
    let mut out = [0u8; 32];
    conn.export_keying_material(&mut out, EXPORTER_LABEL, b"")
        .map_err(|_| NetError::Tls("can't derive the connection's exporter value".into()))?;
    Ok(out)
}

/// What a guest may do, as the host's injector reads it for every event,
/// and which of the computer's screens it may see, as the picture reads it
/// for every frame: changed by the owner at any moment, and in force from
/// the next event and the next frame.
#[derive(Debug)]
pub struct SeatFlags {
    controller: AtomicBool,
    keyboard_mouse: AtomicBool,
    screens: Mutex<GuestScreens>,
    /// Moves whenever `screens` changes, so the picture reads it again
    /// without a lock on every frame.
    screens_epoch: AtomicU32,
}

impl SeatFlags {
    /// Flags that start as `seat` says, seeing every screen.
    pub fn new(seat: Seat) -> Self {
        Self::seeing(seat, GuestScreens::All)
    }

    /// Flags that start as `seat` and `screens` say.
    pub fn seeing(seat: Seat, screens: GuestScreens) -> Self {
        Self {
            controller: AtomicBool::new(seat.controller),
            keyboard_mouse: AtomicBool::new(seat.keyboard_mouse),
            screens: Mutex::new(screens),
            screens_epoch: AtomicU32::new(0),
        }
    }

    /// Which screens the guest may see now.
    pub fn screens(&self) -> GuestScreens {
        self.screens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// A count that moves whenever [`SeatFlags::screens`] changes.
    pub fn screens_epoch(&self) -> u32 {
        self.screens_epoch.load(Ordering::Acquire)
    }

    /// Sets which screens the guest may see. Whether that changed them.
    pub fn set_screens(&self, screens: GuestScreens) -> bool {
        let mut now = self.screens.lock().unwrap_or_else(|e| e.into_inner());
        if *now == screens {
            return false;
        }
        *now = screens;
        self.screens_epoch.fetch_add(1, Ordering::AcqRel);
        true
    }

    /// Names the main monitor, `id`, where the guest may see it alone:
    /// from now on it is that monitor, whichever is main later. Whether
    /// that changed anything.
    pub fn name_main(&self, id: &str) -> bool {
        let mut now = self.screens.lock().unwrap_or_else(|e| e.into_inner());
        if *now != GuestScreens::Main {
            return false;
        }
        *now = GuestScreens::Monitor(id.to_owned());
        self.screens_epoch.fetch_add(1, Ordering::AcqRel);
        true
    }

    /// Whether the guest may use a controller now.
    pub fn controller(&self) -> bool {
        self.controller.load(Ordering::Relaxed)
    }

    /// Whether the guest may use the keyboard and mouse now.
    pub fn keyboard_mouse(&self) -> bool {
        self.keyboard_mouse.load(Ordering::Relaxed)
    }

    /// What the guest may do now.
    pub fn seat(&self) -> Seat {
        Seat {
            controller: self.controller(),
            keyboard_mouse: self.keyboard_mouse(),
        }
    }

    fn set(&self, controller: Option<bool>, keyboard_mouse: Option<bool>) {
        if let Some(on) = controller {
            self.controller.store(on, Ordering::Relaxed);
        }
        if let Some(on) = keyboard_mouse {
            self.keyboard_mouse.store(on, Ordering::Relaxed);
        }
    }
}

/// What a guest starts with: a controller, and no keyboard or mouse.
pub const FIRST_SEAT: Seat = Seat {
    controller: true,
    keyboard_mouse: false,
};

/// Why a device holding a link is not let in. Each is said to the device
/// in [`Refusal::words`], which tell it what to do and nothing of who
/// else is here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// No such invite: it ended, was never made, or the host restarted.
    Over,
    /// The proof was wrong: not this invite's link.
    Wrong,
    /// Another device was let in with it first.
    OtherDevice,
    /// The computer has as many guests as it takes.
    Full,
    /// A person said no.
    TurnedAway,
    /// Nobody said anything in time.
    NoAnswer,
    /// As many devices are asking with this link as are heard at once.
    TooManyAsking,
}

impl Refusal {
    /// What the guest is told, for a person.
    pub fn words(self) -> &'static str {
        use pace_protocol::guest::words::refused;
        match self {
            Self::Over => refused::OVER,
            Self::Wrong => refused::WRONG,
            Self::OtherDevice => refused::OTHER_DEVICE,
            Self::Full => refused::FULL,
            Self::TurnedAway => refused::TURNED_AWAY,
            Self::NoAnswer => refused::NO_ANSWER,
            Self::TooManyAsking => refused::TOO_MANY_ASKING,
        }
    }
}

/// Why an invite could not be made, for the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MakeError {
    #[error(
        "this computer has as many invites as it keeps at once ({MAX_INVITES}): end one you no \
         longer need"
    )]
    TooMany,
    #[error("this computer has nowhere to hear a guest")]
    Nowhere,
}

/// One device asking with an invite.
struct Asking {
    id: u32,
    key: Fingerprint,
    name: String,
    from: String,
}

/// The device an invite was used by.
struct Bound {
    key: Fingerprint,
    name: String,
}

struct Invite {
    number: u32,
    secret: [u8; SECRET_BYTES],
    made: u64,
    /// When its guest last left, or was let in and has not come yet:
    /// it ends [`AWAY_SECS`] after, unless the guest is there.
    left: u64,
    ask: bool,
    at: Vec<SocketAddr>,
    bound: Option<Bound>,
    asking: Vec<Asking>,
    /// Askers turned away, so each learns it was, not that it timed out.
    turned_away: Vec<u32>,
    seat: Arc<SeatFlags>,
    wrong: u32,
    /// Sessions its guest has open now.
    here: u32,
    /// Its guest is here and sent nothing of the picture now, and why, as
    /// the picture last judged it.
    unseen: Option<GuestUnseen>,
    /// Made for someone elsewhere: how the way in from the internet
    /// stands. The router holds the guest port while one of these lives.
    elsewhere: Option<Elsewhere>,
    /// The fleet devices it stands on: its maker first, then any that let
    /// its guest in or gave that guest more. It ends when the roster stops
    /// admitting one of them ([`Invites::end_unvouched`]).
    vouched: Vec<Fingerprint>,
    /// The computer's name as its owner showed it when this was made
    /// ("Family PC"), for its link.
    name: String,
    /// The certificates its link names for a guest's browser
    /// ([`Invites::web_as`]).
    web: Vec<[u8; 32]>,
}

impl Invite {
    fn over(&self, now: u64) -> bool {
        self.ends().is_some_and(|ends| now >= ends)
    }

    /// When it ends unless something changes: unused, when its link stops
    /// working; used, a while after its guest left. None while its guest
    /// is there: only its owner, or the guest leaving, ends it then.
    fn ends(&self) -> Option<u64> {
        match (&self.bound, self.here) {
            (None, _) => Some(self.made + UNUSED_SECS),
            (Some(_), 0) => Some(self.left + AWAY_SECS),
            (Some(_), _) => None,
        }
    }

    /// Where its link says to try: the public addresses first, once there
    /// are any, since this guest is elsewhere.
    fn places(&self) -> Vec<SocketAddr> {
        let mut places = Vec::with_capacity(self.at.len() + 2);
        if let Some(Elsewhere::Open { at, also, .. }) = self.elsewhere {
            places.push(at);
            places.extend(also.map(|also| also.at));
        }
        for place in &self.at {
            if !places.contains(place) {
                places.push(*place);
            }
        }
        places.truncate(pace_protocol::guest::MAX_PLACES);
        places
    }

    fn link(&self) -> GuestLink {
        GuestLink {
            at: self.places(),
            invite: self.number,
            secret: self.secret,
            ends: self.made + UNUSED_SECS,
            name: self.name.clone(),
            web: self.web.clone(),
        }
    }

    fn state(&self) -> InviteState {
        InviteState {
            invite: self.number,
            link: self.link().to_text(),
            ends: self.ends(),
            ask: self.ask,
            guest: self.bound.as_ref().map(|b| b.name.clone()),
            here: self.here > 0,
            unseen: self.unseen.filter(|_| self.here > 0),
            seat: self.seat.seat(),
            screens: self.seat.screens(),
            asking: self
                .asking
                .iter()
                .map(|a| Asker {
                    id: a.id,
                    name: a.name.clone(),
                    from: a.from.clone(),
                })
                .collect(),
            elsewhere: self.elsewhere,
        }
    }
}

#[derive(Default)]
struct State {
    invites: Vec<Invite>,
    next_asker: u32,
    /// The computer's name as its owner shows it, for the links of the
    /// invites made from now on ([`Invites::name_as`]).
    name: String,
    /// The certificates links name ([`Invites::web_as`]).
    web: Vec<[u8; 32]>,
}

/// What a device that proved an invite's secret is to it.
#[derive(Debug, Clone)]
pub enum Proved {
    /// Let in: the key the invite is bound to, or the first to prove an
    /// invite that asks nobody.
    In(Admitted),
    /// A person must say so: it asks under this number.
    Ask { asker: u32 },
}

/// A guest that is let in.
#[derive(Debug, Clone)]
pub struct Admitted {
    pub invite: u32,
    /// The name the device gave itself when it was let in.
    pub name: String,
    /// What it may do, as the injector reads it.
    pub seat: Arc<SeatFlags>,
    /// This is the moment it was let in, not a return.
    pub first: bool,
}

/// An invite that is no more, for the host to end its session and say so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub invite: u32,
    /// The guest it was used by, if any.
    pub guest: Option<String>,
    pub key: Option<Fingerprint>,
}

/// What changed when a guest's seat was set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Granted {
    pub guest: String,
    pub key: Option<Fingerprint>,
    pub was: Seat,
    pub now: Seat,
    pub screens_was: GuestScreens,
    pub screens: GuestScreens,
}

/// A host's invites. Every decision about who an invite lets in is made
/// here, from the clock it is handed (seconds since the Unix epoch).
pub struct Invites {
    state: Mutex<State>,
    /// Moves whenever anything changes: an invite made or ended, a device
    /// asking, an answer, a seat.
    changed: watch::Sender<u64>,
}

impl Default for Invites {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            changed: watch::Sender::new(0),
        }
    }
}

impl Invites {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn touch(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    /// Hears of every change.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Something the owner's devices are told beside the invites changed
    /// (the computer's monitors): everything that watches hears it.
    pub fn told_elsewhere(&self) {
        self.touch();
    }

    /// Names the computer in the links of the invites made from now on:
    /// the name its owner gave it ("Family PC"), so a guest knows whom
    /// they are asking.
    pub fn name_as(&self, name: &str) {
        self.lock().name = name.to_owned();
    }

    /// Names, in every invite's link from now on, the certificates this
    /// computer shows a guest's browser (`crate::web::Door`), so that a
    /// link handed over late still opens. Empty while it takes none.
    pub fn web_as(&self, certificates: Vec<[u8; 32]>) {
        // Heard of only where a link changed: with no invite out there is
        // nothing to tell the owner's devices.
        let changed = {
            let mut state = self.lock();
            let changed = state.web != certificates && !state.invites.is_empty();
            for invite in &mut state.invites {
                invite.web.clone_from(&certificates);
            }
            state.web = certificates;
            changed
        };
        if changed {
            self.touch();
        }
    }

    /// Makes an invite heard at `at`, in the name
    /// of the fleet device `maker`. Its number and secret are drawn from
    /// the system's random source.
    pub fn make(
        &self,
        now: u64,
        ask: bool,
        screens: GuestScreens,
        at: Vec<SocketAddr>,
        maker: Fingerprint,
    ) -> Result<InviteState, MakeError> {
        let rng = ring::rand::SystemRandom::new();
        let mut secret = [0u8; SECRET_BYTES];
        let mut number = [0u8; 4];
        loop {
            rng.fill(&mut number)
                .and_then(|()| rng.fill(&mut secret))
                .expect("the system's random source works");
            let number = u32::from_be_bytes(number);
            // Never zero, and never one in use.
            if number != 0 && !self.lock().invites.iter().any(|i| i.number == number) {
                return self.make_as(now, ask, screens, at, number, secret, maker);
            }
        }
    }

    /// [`Invites::make`] with the number and the secret given.
    #[allow(clippy::too_many_arguments)]
    pub fn make_as(
        &self,
        now: u64,
        ask: bool,
        screens: GuestScreens,
        mut at: Vec<SocketAddr>,
        number: u32,
        secret: [u8; SECRET_BYTES],
        maker: Fingerprint,
    ) -> Result<InviteState, MakeError> {
        at.truncate(pace_protocol::guest::MAX_PLACES);
        if at.is_empty() {
            return Err(MakeError::Nowhere);
        }
        let made = {
            let mut state = self.lock();
            state.invites.retain(|i| !i.over(now));
            if state.invites.len() >= MAX_INVITES {
                return Err(MakeError::TooMany);
            }
            let invite = Invite {
                number,
                secret,
                made: now,
                left: now,
                ask,
                at,
                bound: None,
                asking: Vec::new(),
                turned_away: Vec::new(),
                seat: Arc::new(SeatFlags::seeing(FIRST_SEAT, screens)),
                wrong: 0,
                here: 0,
                unseen: None,
                elsewhere: None,
                vouched: vec![maker],
                name: state.name.clone(),
                web: state.web.clone(),
            };
            let state_of = invite.state();
            state.invites.push(invite);
            state_of
        };
        self.touch();
        Ok(made)
    }

    /// The secret a caller naming `invite` must prove, while the invite
    /// lives.
    pub fn secret(&self, invite: u32, now: u64) -> Result<[u8; SECRET_BYTES], Refusal> {
        self.lock()
            .invites
            .iter()
            .find(|i| i.number == invite && !i.over(now))
            .map(|i| i.secret)
            .ok_or(Refusal::Over)
    }

    /// A proof for `invite` was wrong. True the one time the count reaches
    /// [`WRONG_PROOFS_NOTED`], for the host to note it.
    pub fn wrong_proof(&self, invite: u32) -> bool {
        let mut state = self.lock();
        let Some(found) = state.invites.iter_mut().find(|i| i.number == invite) else {
            return false;
        };
        found.wrong = found.wrong.saturating_add(1);
        found.wrong == WRONG_PROOFS_NOTED
    }

    /// The device with `key` proved `invite`'s secret, on its own
    /// connection: what it is to the invite now. `name` is what it calls
    /// itself and `from` where it calls from, for the person who is asked.
    pub fn proved(
        &self,
        invite: u32,
        key: Fingerprint,
        name: &str,
        from: &str,
        now: u64,
    ) -> Result<Proved, Refusal> {
        let name = shown_name(name);
        let proved = {
            let mut state = self.lock();
            let guests = state
                .invites
                .iter()
                .filter(|i| i.bound.is_some() && !i.over(now))
                .count();
            let next = state.next_asker.wrapping_add(1).max(1);
            let Some(found) = state
                .invites
                .iter_mut()
                .find(|i| i.number == invite && !i.over(now))
            else {
                return Err(Refusal::Over);
            };
            match &found.bound {
                Some(bound) if bound.key == key => {
                    return Ok(Proved::In(Admitted {
                        invite,
                        name: bound.name.clone(),
                        seat: found.seat.clone(),
                        first: false,
                    }));
                }
                Some(_) => return Err(Refusal::OtherDevice),
                None => {}
            }
            if guests >= MAX_GUESTS {
                return Err(Refusal::Full);
            }
            if !found.ask {
                found.bound = Some(Bound {
                    key,
                    name: name.clone(),
                });
                found.left = now;
                found.asking.clear();
                Proved::In(Admitted {
                    invite,
                    name,
                    seat: found.seat.clone(),
                    first: true,
                })
            } else if let Some(asking) = found.asking.iter_mut().find(|a| a.key == key) {
                // The same device asking again takes its own place.
                asking.name = name;
                asking.from = from.to_owned();
                Proved::Ask { asker: asking.id }
            } else if found.asking.len() >= MAX_ASKING {
                return Err(Refusal::TooManyAsking);
            } else {
                found.asking.push(Asking {
                    id: next,
                    key,
                    name,
                    from: from.to_owned(),
                });
                state.next_asker = next;
                Proved::Ask { asker: next }
            }
        };
        self.touch();
        Ok(proved)
    }

    /// A person answered the device asking as `asker` with `invite`: let
    /// in, the invite is that device's from now on and every other device
    /// asking with it is refused; turned away, the invite stays open.
    /// The device's name and key, when there was such a device to answer.
    pub fn answer(
        &self,
        invite: u32,
        asker: u32,
        let_in: bool,
        now: u64,
    ) -> Result<(String, Fingerprint), &'static str> {
        let answered = {
            let mut state = self.lock();
            let guests = state
                .invites
                .iter()
                .filter(|i| i.bound.is_some() && !i.over(now))
                .count();
            let Some(found) = state
                .invites
                .iter_mut()
                .find(|i| i.number == invite && !i.over(now))
            else {
                return Err("that invite is over");
            };
            let Some(at) = found.asking.iter().position(|a| a.id == asker) else {
                return Err("that device is no longer asking");
            };
            if let_in && found.bound.is_some() {
                return Err("that invite was already used by another device");
            }
            if let_in && guests >= MAX_GUESTS {
                return Err("this computer has as many guests as it takes at once");
            }
            let asking = found.asking.remove(at);
            if let_in {
                found.bound = Some(Bound {
                    key: asking.key,
                    name: asking.name.clone(),
                });
                found.left = now;
                found.asking.clear();
            } else {
                found.turned_away.push(asking.id);
            }
            (asking.name, asking.key)
        };
        self.touch();
        Ok(answered)
    }

    /// Where the device asking as `asker` stands: let in, still waiting
    /// (`Ok(None)`), or refused.
    pub fn standing(
        &self,
        invite: u32,
        asker: u32,
        key: Fingerprint,
        now: u64,
    ) -> Result<Option<Admitted>, Refusal> {
        let state = self.lock();
        let Some(found) = state
            .invites
            .iter()
            .find(|i| i.number == invite && !i.over(now))
        else {
            return Err(Refusal::Over);
        };
        match &found.bound {
            Some(bound) if bound.key == key => Ok(Some(Admitted {
                invite,
                name: bound.name.clone(),
                seat: found.seat.clone(),
                first: true,
            })),
            Some(_) => Err(Refusal::OtherDevice),
            None if found.turned_away.contains(&asker) => Err(Refusal::TurnedAway),
            None if found.asking.iter().any(|a| a.id == asker) => Ok(None),
            None => Err(Refusal::NoAnswer),
        }
    }

    /// The device asking as `asker` gave up, went away or waited too long.
    pub fn withdraw(&self, invite: u32, asker: u32) {
        let changed = {
            let mut state = self.lock();
            state
                .invites
                .iter_mut()
                .find(|i| i.number == invite)
                .is_some_and(|found| {
                    let before = found.asking.len();
                    found.asking.retain(|a| a.id != asker);
                    found.turned_away.retain(|id| *id != asker);
                    found.asking.len() != before
                })
        };
        if changed {
            self.touch();
        }
    }

    /// Sets what `invite`'s guest may do and see; a part left `None`
    /// stays. In force from the injector's next event and the picture's
    /// next frame.
    pub fn grant(
        &self,
        invite: u32,
        controller: Option<bool>,
        keyboard_mouse: Option<bool>,
        screens: Option<GuestScreens>,
    ) -> Option<Granted> {
        let granted = {
            let state = self.lock();
            let found = state.invites.iter().find(|i| i.number == invite)?;
            let was = found.seat.seat();
            let screens_was = found.seat.screens();
            found.seat.set(controller, keyboard_mouse);
            if let Some(screens) = screens {
                found.seat.set_screens(screens);
            }
            Granted {
                guest: found
                    .bound
                    .as_ref()
                    .map_or_else(String::new, |b| b.name.clone()),
                key: found.bound.as_ref().map(|b| b.key),
                was,
                now: found.seat.seat(),
                screens_was,
                screens: found.seat.screens(),
            }
        };
        if granted.was != granted.now || granted.screens_was != granted.screens {
            self.touch();
        }
        Some(granted)
    }

    /// The computer listed its monitors: every invite whose guest may see
    /// the main monitor alone names it now ([`main_of`]), so the guest's
    /// screen never moves to another monitor that becomes main later.
    pub fn name_main(&self, list: &Monitors) {
        let Some(main) = main_of(&list.monitors) else {
            return;
        };
        let changed = self
            .lock()
            .invites
            .iter()
            .fold(false, |changed, i| i.seat.name_main(&main.id) | changed);
        if changed {
            self.touch();
        }
    }

    /// The fleet device with `key` let `invite`'s guest in or gave it more:
    /// the invite now stands on that device too. Said before the thing is
    /// done, so nothing given is ever without its giver.
    pub fn vouch(&self, invite: u32, key: Fingerprint) {
        let mut state = self.lock();
        if let Some(found) = state.invites.iter_mut().find(|i| i.number == invite)
            && !found.vouched.contains(&key)
        {
            found.vouched.push(key);
        }
    }

    /// Ends every invite that stands on a device `admitted` no longer
    /// accepts, and says which they were: what a device gave a guest does
    /// not outlive its place in the fleet.
    pub fn end_unvouched(&self, admitted: impl Fn(&Fingerprint) -> bool) -> Vec<Ended> {
        let over: Vec<Ended> = {
            let mut state = self.lock();
            let (live, over) = std::mem::take(&mut state.invites)
                .into_iter()
                .partition(|i| i.vouched.iter().all(&admitted));
            state.invites = live;
            over.into_iter().map(ended).collect()
        };
        if !over.is_empty() {
            self.touch();
        }
        over
    }

    /// Ends `invite` now.
    pub fn end(&self, invite: u32) -> Option<Ended> {
        let ended = {
            let mut state = self.lock();
            let at = state.invites.iter().position(|i| i.number == invite)?;
            ended(state.invites.remove(at))
        };
        self.touch();
        Some(ended)
    }

    /// Ends every invite: the host is stopping, or its person chose
    /// Disconnect Everyone.
    pub fn end_all(&self) -> Vec<Ended> {
        let all: Vec<Ended> = self.lock().invites.drain(..).map(ended).collect();
        if !all.is_empty() {
            self.touch();
        }
        all
    }

    /// Forgets the invites whose time is up, and says which they were.
    pub fn expire(&self, now: u64) -> Vec<Ended> {
        let over: Vec<Ended> = {
            let mut state = self.lock();
            let (over, live) = std::mem::take(&mut state.invites)
                .into_iter()
                .partition(|i| i.over(now));
            state.invites = live;
            over.into_iter().map(ended).collect()
        };
        if !over.is_empty() {
            self.touch();
        }
        over
    }

    /// The moment the next invite's time is up, seconds since the Unix
    /// epoch.
    pub fn next_end(&self) -> Option<u64> {
        self.lock().invites.iter().filter_map(Invite::ends).min()
    }

    /// Whether `invite` still lets the device with `key` in.
    pub fn admits(&self, invite: u32, key: &Fingerprint, now: u64) -> bool {
        self.lock().invites.iter().any(|i| {
            i.number == invite && !i.over(now) && i.bound.as_ref().is_some_and(|b| b.key == *key)
        })
    }

    /// A session of `invite`'s guest opened (`true`) or closed, at `now`.
    /// While one is open the invite has no end; the last to close starts
    /// the [`AWAY_SECS`] it waits for the guest to come back.
    pub fn here(&self, invite: u32, opened: bool, now: u64) {
        let changed = {
            let mut state = self.lock();
            state
                .invites
                .iter_mut()
                .find(|i| i.number == invite)
                .is_some_and(|found| {
                    let was = found.here > 0;
                    found.here = if opened {
                        found.here + 1
                    } else {
                        found.here.saturating_sub(1)
                    };
                    if !opened && found.here == 0 {
                        found.left = now;
                        // Judged again when it comes back.
                        found.unseen = None;
                    }
                    was != (found.here > 0)
                })
        };
        if changed {
            self.touch();
        }
    }

    /// Says whether `invite`'s guest is sent nothing of the picture now,
    /// and why, as the picture judged it: the owner's devices say so.
    pub fn set_unseen(&self, invite: u32, unseen: Option<Unseen>) {
        let changed = {
            let mut state = self.lock();
            state
                .invites
                .iter_mut()
                .find(|i| i.number == invite)
                .is_some_and(|found| std::mem::replace(&mut found.unseen, unseen) != unseen)
        };
        if changed {
            self.touch();
        }
    }

    /// Every device asking now to be let in, with any invite that lives.
    pub fn asking(&self, now: u64) -> Vec<Asker> {
        self.lock()
            .invites
            .iter()
            .filter(|i| !i.over(now))
            .flat_map(|i| i.state().asking)
            .collect()
    }

    /// The names the guests that have the screen open now gave
    /// themselves, in the order their invites were made.
    pub fn watching(&self, now: u64) -> Vec<String> {
        self.list(now)
            .into_iter()
            .filter(|i| i.here)
            .filter_map(|i| i.guest)
            .collect()
    }

    /// Every invite that lives, as the owner's devices are told them.
    pub fn list(&self, now: u64) -> Vec<InviteState> {
        self.lock()
            .invites
            .iter()
            .filter(|i| !i.over(now))
            .map(Invite::state)
            .collect()
    }

    /// One invite, while it lives.
    pub fn get(&self, invite: u32, now: u64) -> Option<InviteState> {
        self.lock()
            .invites
            .iter()
            .find(|i| i.number == invite && !i.over(now))
            .map(Invite::state)
    }

    /// What `invite`'s guest may do, as the injector reads it.
    pub fn seat(&self, invite: u32) -> Option<Arc<SeatFlags>> {
        self.lock()
            .invites
            .iter()
            .find(|i| i.number == invite)
            .map(|i| i.seat.clone())
    }

    /// Says how the way in from the internet stands for `invite`, which
    /// makes it an invite for someone elsewhere. Its link names the public
    /// address only while that is open. The invite as it now stands, or
    /// `None` if it has ended.
    pub fn set_elsewhere(&self, invite: u32, state: Elsewhere) -> Option<InviteState> {
        let now = {
            let mut all = self.lock();
            let found = all.invites.iter_mut().find(|i| i.number == invite)?;
            found.elsewhere = Some(state);
            found.state()
        };
        self.touch();
        Some(now)
    }

    /// Says the same of every invite for someone elsewhere: the router
    /// lost the port, or the public address moved.
    pub fn set_all_elsewhere(&self, state: Elsewhere) {
        let changed = {
            let mut all = self.lock();
            let mut changed = false;
            for invite in all.invites.iter_mut().filter(|i| i.elsewhere.is_some()) {
                changed |= invite.elsewhere != Some(state);
                invite.elsewhere = Some(state);
            }
            changed
        };
        if changed {
            self.touch();
        }
    }

    /// Whether an invite for someone elsewhere lives at `now`: the one
    /// condition for the router to hold the guest port.
    pub fn wants_router(&self, now: u64) -> bool {
        self.lock()
            .invites
            .iter()
            .any(|i| i.elsewhere.is_some() && !i.over(now))
    }

    /// Whether an invite lives at `now`: the one condition for a browser
    /// to be answered at the guest port.
    pub fn any(&self, now: u64) -> bool {
        self.lock().invites.iter().any(|i| !i.over(now))
    }

    /// How many invites are held, lived out or not: the guest port stays
    /// open for as long as there is one.
    pub fn count(&self) -> usize {
        self.lock().invites.len()
    }
}

fn ended(invite: Invite) -> Ended {
    Ended {
        invite: invite.number,
        guest: invite.bound.as_ref().map(|b| b.name.clone()),
        key: invite.bound.map(|b| b.key),
    }
}

/// The main monitor of a list: the one its system calls primary, or its
/// only monitor. `None` for several monitors none of which is primary
/// (Sway, Hyprland, an X11 desk without one): the first of them is only
/// the leftmost, and a guest is never shown a guess.
pub fn main_of(monitors: &[Monitor]) -> Option<&Monitor> {
    match monitors {
        [only] => Some(only),
        _ => monitors.iter().find(|m| m.primary),
    }
}

/// Why a guest is sent nothing of the picture as it is now.
pub use pace_protocol::control::GuestUnseen as Unseen;

/// What the guest is told of why it sees nothing, as a sentence's end
/// without a full stop.
pub fn unseen_words(why: Unseen) -> &'static str {
    match why {
        Unseen::Gone => "the screen you were invited to see isn't connected to the computer now",
        Unseen::Elsewhere => "the computer is showing another of its screens just now",
        Unseen::OneScreen => "the computer has put every window on one screen for now",
    }
}

/// Whether a guest that may see `screens` may be sent the picture as
/// `list` (the host's whole list, as its owner's devices are told it)
/// says it is now. One monitor is seen only while the picture shows that
/// monitor alone and nothing was moved onto it: never another monitor,
/// a monitor plugged in later, every monitor as one picture, a made
/// screen, or the one kept by One Screen.
pub fn sees(screens: &GuestScreens, list: &Monitors) -> Result<(), Unseen> {
    let id = match screens {
        GuestScreens::All => return Ok(()),
        GuestScreens::Main => &main_of(&list.monitors).ok_or(Unseen::Gone)?.id,
        GuestScreens::Monitor(id) => id,
    };
    if !list.monitors.iter().any(|m| m.id == *id) {
        return Err(Unseen::Gone);
    }
    if list.one_screen_on() {
        return Err(Unseen::OneScreen);
    }
    match &list.shown {
        Shown::Monitor(shown) if shown == id => Ok(()),
        _ => Err(Unseen::Elsewhere),
    }
}

/// The monitor list as a guest that may see `screens` is told it. Every
/// screen: the list as it is. One monitor: that monitor alone, so there
/// is nothing to switch to and nothing told of the others or of the
/// owner's choices, shown, or black with why (`withheld`) while the
/// picture shows anything else.
pub fn told(screens: &GuestScreens, list: &Monitors) -> Monitors {
    let id = match screens {
        GuestScreens::All => return list.clone(),
        GuestScreens::Main => main_of(&list.monitors).map(|m| m.id.clone()),
        GuestScreens::Monitor(id) => Some(id.clone()),
    };
    let unseen = sees(screens, list).err();
    Monitors {
        monitors: list
            .monitors
            .iter()
            .filter(|m| Some(&m.id) == id.as_ref())
            .cloned()
            .collect(),
        shown: Shown::Monitor(id.unwrap_or_default()),
        all: false,
        chosen_on_host: list.chosen_on_host,
        all_size: None,
        added: None,
        fitted: None,
        join: None,
        // Nothing of the owner's choices either: a guest changes none,
        // and with nothing to choose its app shows no Monitors menu.
        privacy: None,
        one_screen: None,
        withheld: match unseen {
            Some(why) => Some(unseen_words(why).to_owned()),
            None => list.withheld.clone(),
        },
        only_screen: false,
    }
}

/// What a guest that is let in is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Welcome {
    /// The computer's own name for itself: its own word, made plain.
    pub name: String,
    pub seat: Seat,
}

/// The guest's side of the exchange, on a connection to one of the link's
/// addresses: proves the invite's secret, checks the computer's proof of
/// it, and waits to be let in. `waiting` is called when the computer says
/// a person is being asked. `own` and `host` are the two keys of the
/// connection.
pub async fn knock(
    conn: &Connection,
    link: &GuestLink,
    own: Fingerprint,
    host: Fingerprint,
    name: &str,
    mut waiting: impl FnMut(),
) -> Result<Welcome, NetError> {
    let (mut send, mut recv_stream) = conn.open_bi().await?;
    send_control(
        &mut send,
        &Control::FleetHello {
            version: VERSION,
            purpose: Purpose::Guest,
            fleet: None,
            invite: Some(link.invite),
        },
    )
    .await?;
    let (pake, own_msg) = pairing::start_as(
        Side::Admin,
        &password(link.invite, &link.secret),
        &own,
        &host,
        LABELS,
    );
    send_control(
        &mut send,
        &Control::PairStart {
            name: name.to_owned(),
            spake: own_msg,
            host: None,
            label: None,
            key: None,
        },
    )
    .await?;
    let host_msg = match recv(&mut recv_stream).await? {
        Control::PairStart { spake, .. } => spake,
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        other => {
            return Err(NetError::Control(format!(
                "unexpected answer to a guest's hello: {other:?}"
            )));
        }
    };
    let proofs = pake
        .finish(&host_msg, &exporter(conn)?)
        .map_err(|e| NetError::Control(e.to_string()))?;
    send_control(
        &mut send,
        &Control::PairConfirm {
            mac: proofs.mine(),
            viewer: None,
            vouch: None,
        },
    )
    .await?;
    let _ = send.finish();
    match recv(&mut recv_stream).await? {
        Control::PairConfirm { mac, .. } if proofs.check(&mac) => {}
        Control::PairConfirm { .. } => {
            return Err(NetError::Fleet(
                "the computer that answered didn't prove it made this invite, so nothing was \
                 shown to it. Something else may be answering in its place"
                    .into(),
            ));
        }
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        other => {
            return Err(NetError::Control(format!(
                "unexpected answer to a guest's proof: {other:?}"
            )));
        }
    }
    loop {
        match recv(&mut recv_stream).await? {
            Control::GuestWaiting => waiting(),
            Control::GuestWelcome { name, seat } => {
                return Ok(Welcome {
                    name: pace_protocol::text::shown_within(&name, 64).into_owned(),
                    seat,
                });
            }
            Control::Bye { reason } => return Err(NetError::Refused(reason)),
            other => {
                return Err(NetError::Control(format!(
                    "unexpected message while waiting to be let in: {other:?}"
                )));
            }
        }
    }
}

/// What the guest port says to a caller that came for anything but an
/// invite.
pub const DOOR_REASON: &str = "this port takes guests with an invite and nothing else";

/// A caller at the guest port that proved an invite's secret.
pub struct Proven {
    pub invite: u32,
    /// The name it gave itself, made plain and cut short.
    pub name: String,
    pub send: SendStream,
    pub recv: RecvStream,
}

/// How a caller at the guest port failed to prove an invite.
#[derive(Debug)]
pub enum NotProven {
    /// Told why, in the refusal's words.
    Refused(Refusal),
    /// A wrong proof, and whether it was the one the host notes.
    Wrong { invite: u32, noted: bool },
    /// Something other than a guest's exchange.
    Other(NetError),
}

impl From<NetError> for NotProven {
    fn from(e: NetError) -> Self {
        Self::Other(e)
    }
}

/// What a caller at the guest port is held to prove, by how it came. Each
/// is its own exchange from the password up: a proof made for one is
/// wrong for the other, and neither is a joining machine's
/// (`crate::pairing`).
#[derive(Debug, Clone, Copy)]
pub enum Calling {
    /// The app: the key it showed in TLS and this host's own, and the
    /// connection's exporter value.
    App { own: Fingerprint, peer: Fingerprint },
    /// A browser: a key it names and signs with, and the certificate this
    /// host showed it, by its SHA-256.
    Browser { certificate: [u8; 32] },
}

/// Reads a message of a caller that has proved nothing yet.
async fn recv_unproved(stream: &mut RecvStream) -> Result<Control, NetError> {
    recv_control_within(stream, UNPROVED_MESSAGE)
        .await?
        .ok_or_else(|| NetError::Control("the caller left its proof early".into()))
}

/// The host's side of the proofs, for one caller at the guest port: reads
/// its hello, runs SPAKE2 with the invite it names, and judges its proof
/// as `calling` says. The key it is known by from then on comes with it.
/// Whoever calls this bounds it in time ([`PROOFS_WITHIN`]).
pub async fn host_proofs(
    conn: &Conn,
    invites: &Invites,
    calling: Calling,
    now: u64,
) -> Result<(Proven, Fingerprint), NotProven> {
    // A guest's app or page names its invite and starts its proof at once:
    // a caller that is silent, or names none, is not kept waiting for.
    let named = async {
        let (mut send, mut recv_stream) = conn.accept_bi().await.map_err(NetError::from)?;
        let invite = match recv_unproved(&mut recv_stream).await? {
            Control::FleetHello { version, .. } | Control::Hello { version, .. }
                if version != VERSION =>
            {
                let reason = format!(
                    "this computer speaks protocol version {VERSION}, the caller {version}"
                );
                refuse(&mut send, &reason).await;
                return Err(NetError::Refused(reason).into());
            }
            Control::FleetHello {
                purpose: Purpose::Guest,
                invite: Some(invite),
                ..
            } => invite,
            _ => {
                refuse(&mut send, DOOR_REASON).await;
                return Err(NetError::Refused(DOOR_REASON.into()).into());
            }
        };
        // A browser names its key here, having shown none; an app showed one,
        // and naming another is refused.
        let started = match recv_unproved(&mut recv_stream).await? {
            Control::PairStart {
                spake, name, key, ..
            } => match (key, calling) {
                (None, Calling::App { .. }) => Some((spake, shown_name(&name), None)),
                (Some(key), Calling::Browser { .. }) => {
                    DevicePublic::from_spki(key).map(|key| (spake, shown_name(&name), Some(key)))
                }
                _ => None,
            },
            _ => None,
        };
        let Some((guest_msg, name, browser)) = started else {
            refuse(&mut send, "expected a pairing message").await;
            return Err(NetError::Control("expected a pairing message".into()).into());
        };
        let secret = match invites.secret(invite, now) {
            Ok(secret) => secret,
            Err(refusal) => {
                refuse(&mut send, refusal.words()).await;
                return Err(NotProven::Refused(refusal));
            }
        };
        Ok::<_, NotProven>((send, recv_stream, invite, guest_msg, name, browser, secret))
    };
    let (mut send, mut recv_stream, invite, guest_msg, name, browser, secret) =
        tokio::time::timeout(INVITE_NAMED_WITHIN, named)
            .await
            .map_err(|_| NetError::Control("it named no invite in time".into()))??;
    let (password, peer, own, labels) = match (calling, &browser) {
        (Calling::App { own, peer }, _) => (password(invite, &secret), peer, own, LABELS),
        (Calling::Browser { certificate }, Some(key)) => (
            web::password(invite, &secret),
            key.fingerprint(),
            Fingerprint::from_bytes(certificate),
            WEB_LABELS,
        ),
        (Calling::Browser { .. }, None) => unreachable!("a browser without a key is refused above"),
    };
    let (pake, own_msg) = pairing::start_as(Side::Joiner, &password, &peer, &own, labels);
    // What the proofs are bound to besides the two ends: this connection,
    // for an app; this very exchange, for a browser, whose connection was
    // bound when it took this host's certificate and no other.
    let bound = match (conn.app(), calling) {
        (Some(conn), Calling::App { .. }) => exporter(conn)?,
        (None, Calling::Browser { certificate }) => {
            match web_binding(&certificate, &peer, &guest_msg, &own_msg) {
                Some(bound) => bound,
                None => {
                    refuse(&mut send, "expected a pairing message").await;
                    return Err(NetError::Control("expected a pairing message".into()).into());
                }
            }
        }
        _ => return Err(NetError::Control("a caller of another kind".into()).into()),
    };
    send_control(
        &mut send,
        &Control::PairStart {
            name: String::new(),
            spake: own_msg,
            host: None,
            label: None,
            key: None,
        },
    )
    .await?;
    let proofs = pake.finish(&guest_msg, &bound);
    let (mac, signature) = match recv_unproved(&mut recv_stream).await? {
        Control::PairConfirm { mac, viewer, .. } => (mac, viewer),
        _ => {
            refuse(&mut send, "expected a pairing proof").await;
            return Err(NetError::Control("expected a pairing proof".into()).into());
        }
    };
    let holds_its_key = match &browser {
        None => true,
        Some(key) => signature.is_some_and(|signed| {
            signed.key == key.spki() && key.verify(web::SIGNED, &bound, &signed.proof)
        }),
    };
    let proofs = match proofs {
        Ok(proofs) if proofs.check(&mac) && holds_its_key => proofs,
        _ => {
            let noted = invites.wrong_proof(invite);
            refuse(&mut send, Refusal::Wrong.words()).await;
            return Err(NotProven::Wrong { invite, noted });
        }
    };
    send_control(
        &mut send,
        &Control::PairConfirm {
            mac: proofs.mine(),
            viewer: None,
            vouch: None,
        },
    )
    .await?;
    Ok((
        Proven {
            invite,
            name,
            send,
            recv: recv_stream,
        },
        peer,
    ))
}

/// What a browser's proofs are bound to, and its key signs
/// (`pace_protocol::guest::web::binding`).
pub fn web_binding(
    certificate: &[u8; 32],
    browser: &Fingerprint,
    from_browser: &[u8],
    from_host: &[u8],
) -> Option<[u8; 32]> {
    use sha2::{Digest, Sha256};
    web::binding(certificate, browser.as_bytes(), from_browser, from_host)
        .map(|text| Sha256::digest(text).into())
}

/// Waits, for a caller that proved an invite, until it is let in or
/// refused: at once for the invite's own device and for an invite that
/// asks nobody, otherwise when a person answers, the invite ends, the
/// caller goes away or [`ANSWER_WITHIN`] passes. Says `guest_waiting`
/// while a person is asked. `clock` is the time, seconds since the Unix
/// epoch; `from` where the caller calls from.
pub async fn host_decide(
    conn: &Conn,
    invites: &Invites,
    proven: &mut Proven,
    peer: Fingerprint,
    from: &str,
    clock: impl Fn() -> u64,
) -> Result<Admitted, Refusal> {
    let invite = proven.invite;
    let asker = match invites.proved(invite, peer, &proven.name, from, clock())? {
        Proved::In(admitted) => return Ok(admitted),
        Proved::Ask { asker } => asker,
    };
    let mut changed = invites.watch();
    // Its place in the asking is given up however this ends.
    let waited = async {
        if send_control(&mut proven.send, &Control::GuestWaiting)
            .await
            .is_err()
        {
            return Err(Refusal::NoAnswer);
        }
        loop {
            match invites.standing(invite, asker, peer, clock()) {
                Ok(Some(admitted)) => return Ok(admitted),
                Ok(None) => {}
                Err(refusal) => return Err(refusal),
            }
            // An invite's time can be up with nothing else changing.
            let _ = tokio::time::timeout(Duration::from_secs(1), changed.changed()).await;
        }
    };
    let decided = tokio::select! {
        decided = waited => decided,
        _ = conn.closed() => Err(Refusal::NoAnswer),
        () = tokio::time::sleep(ANSWER_WITHIN) => Err(Refusal::NoAnswer),
    };
    invites.withdraw(invite, asker);
    decided
}

/// Says a caller that was let in so: the computer's name and its seat. Nothing of the fleet.
pub async fn host_welcome(
    proven: &mut Proven,
    name: &str,
    admitted: &Admitted,
) -> Result<(), NetError> {
    send_control(
        &mut proven.send,
        &Control::GuestWelcome {
            name: name.to_owned(),
            seat: admitted.seat.seat(),
        },
    )
    .await?;
    let _ = proven.send.finish();
    Ok(())
}

/// Says a caller that proved an invite and is not let in why.
pub async fn host_refuse(proven: &mut Proven, refusal: Refusal) {
    refuse(&mut proven.send, refusal.words()).await;
    finish(&mut proven.send).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3600;
    const T0: u64 = 1_795_000_000;
    /// The fleet device that makes the invites these tests use.
    const MAKER: Fingerprint = Fingerprint::from_bytes([200; 32]);

    fn key(n: u8) -> Fingerprint {
        Fingerprint::from_bytes([n; 32])
    }

    fn at() -> Vec<SocketAddr> {
        vec!["192.168.1.20:47603".parse().unwrap()]
    }

    /// An invite that asks, numbered `n`.
    fn asking(invites: &Invites, n: u32) {
        invites
            .make_as(
                T0,
                true,
                GuestScreens::All,
                at(),
                n,
                [n as u8; SECRET_BYTES],
                MAKER,
            )
            .unwrap();
    }

    fn asker(proved: Result<Proved, Refusal>) -> u32 {
        match proved {
            Ok(Proved::Ask { asker }) => asker,
            other => panic!("not asked: {other:?}"),
        }
    }

    /// The router is asked to hold the port only for an invite to someone
    /// elsewhere, for as long as one lives, and only an invite whose port
    /// really is open names the public address.
    #[test]
    fn the_router_holds_the_port_only_while_an_invite_elsewhere_lives() {
        use pace_protocol::control::{DoorBlocked, OpenedBy};
        let invites = Invites::default();
        let public: SocketAddr = "203.0.113.7:47603".parse().unwrap();
        let open = Elsewhere::Open {
            at: public,
            by: OpenedBy::Upnp,
            also: None,
            no_ipv4: None,
        };
        let names =
            |state: &InviteState| GuestLink::parse(&state.link).unwrap().at.contains(&public);
        // An invite for the same network never wants the router.
        asking(&invites, 7);
        assert!(!invites.wants_router(T0));

        asking(&invites, 8);
        assert!(invites.set_elsewhere(8, Elsewhere::Asking).is_some());
        assert!(invites.wants_router(T0));
        let made = invites.set_elsewhere(8, open).unwrap();
        assert_eq!(GuestLink::parse(&made.link).unwrap().at[0], public);
        assert!(!names(&invites.get(7, T0).unwrap()));

        // A refusal takes the public address back out of the link.
        let blocked = Elsewhere::Blocked {
            why: DoorBlocked::Lost,
        };
        invites.set_all_elsewhere(blocked);
        assert!(!names(&invites.get(8, T0).unwrap()));
        assert_eq!(invites.get(7, T0).unwrap().elsewhere, None);
        invites.set_elsewhere(8, open).unwrap();

        // Nobody used it in time: over, even before it is swept away.
        assert!(invites.wants_router(T0 + UNUSED_SECS - 1));
        assert!(!invites.wants_router(T0 + UNUSED_SECS));
        // Ended by hand, with another plain invite still alive.
        assert!(invites.end(8).is_some());
        assert!(!invites.wants_router(T0));
        assert_eq!(invites.count(), 1);
        assert!(invites.set_elsewhere(8, open).is_none());
    }

    /// An invite open on both IPv4 and IPv6 names both, the first way in
    /// first, ahead of the addresses a neighbor would use.
    #[test]
    fn a_link_names_both_public_addresses() {
        use pace_protocol::control::{AlsoOpen, OpenedBy};
        let invites = Invites::default();
        asking(&invites, 9);
        let (six, four): (SocketAddr, SocketAddr) = (
            "[2a0e:77:7700:1::2]:47603".parse().unwrap(),
            "203.0.113.7:47603".parse().unwrap(),
        );
        let made = invites
            .set_elsewhere(
                9,
                Elsewhere::Open {
                    at: six,
                    by: OpenedBy::Pcp,
                    also: Some(AlsoOpen {
                        at: four,
                        by: OpenedBy::Upnp,
                    }),
                    no_ipv4: None,
                },
            )
            .unwrap();
        let at = GuestLink::parse(&made.link).unwrap().at;
        assert_eq!(&at[..2], &[six, four]);
    }

    /// The whole life of one invite: it opens for the device a person lets
    /// in, for that device only, and for nobody once it has ended.
    #[test]
    fn an_invite_opens_for_one_device_while_it_stays() {
        let invites = Invites::default();
        asking(&invites, 7);
        assert_eq!(invites.secret(7, T0), Ok([7; SECRET_BYTES]));
        // A number nobody made is the same refusal as an invite that ended.
        assert_eq!(invites.secret(8, T0), Err(Refusal::Over));

        // Sam's phone proves the link and waits for a person.
        let sam = asker(invites.proved(7, key(1), "Sam (iPhone)", "192.168.1.30", T0 + 60));
        assert!(matches!(
            invites.standing(7, sam, key(1), T0 + 61),
            Ok(None)
        ));
        let listed = invites.list(T0 + 61);
        assert_eq!(listed[0].asking[0].name, "Sam (iPhone)");
        assert_eq!(listed[0].asking[0].from, "192.168.1.30");
        assert_eq!(listed[0].guest, None);

        // Let in: the invite is that key's, with a controller and no
        // keyboard or mouse.
        assert_eq!(
            invites.answer(7, sam, true, T0 + 70),
            Ok(("Sam (iPhone)".to_owned(), key(1)))
        );
        let admitted = invites.standing(7, sam, key(1), T0 + 71).unwrap().unwrap();
        assert_eq!(admitted.seat.seat(), FIRST_SEAT);
        assert!(invites.admits(7, &key(1), T0 + 71));
        // Its session opens.
        invites.here(7, true, T0 + 80);

        // A reconnect proves the secret again and is not asked again.
        assert!(matches!(
            invites.proved(7, key(1), "Sam (iPhone)", "192.168.1.30", T0 + HOUR),
            Ok(Proved::In(Admitted { first: false, .. }))
        ));
        // Anyone else who got hold of the link is refused, whatever name
        // they give.
        assert_eq!(
            invites
                .proved(7, key(2), "Sam (iPhone)", "192.168.1.31", T0 + HOUR)
                .err(),
            Some(Refusal::OtherDevice)
        );

        // While its guest is there it has no end, however long the visit.
        assert_eq!(invites.list(T0 + HOUR)[0].ends, None);
        assert_eq!(invites.next_end(), None);
        assert!(invites.expire(T0 + 100 * HOUR).is_empty());
        assert!(invites.admits(7, &key(1), T0 + 100 * HOUR));
        // A second session (a reconnect overlapping the first) closing
        // leaves it there.
        invites.here(7, true, T0 + 100 * HOUR);
        invites.here(7, false, T0 + 100 * HOUR + 1);
        assert_eq!(invites.next_end(), None);

        // Its guest gone, it waits a while for them to come back, then lets
        // nobody in, its own device included.
        let left = T0 + 101 * HOUR;
        invites.here(7, false, left);
        let end = left + AWAY_SECS;
        assert_eq!(invites.next_end(), Some(end));
        assert!(invites.admits(7, &key(1), end - 1));
        assert!(!invites.admits(7, &key(1), end));
        assert_eq!(
            invites.proved(7, key(1), "Sam", "", end).err(),
            Some(Refusal::Over)
        );
        assert_eq!(invites.secret(7, end), Err(Refusal::Over));
        assert_eq!(
            invites.expire(end),
            vec![Ended {
                invite: 7,
                guest: Some("Sam (iPhone)".to_owned()),
                key: Some(key(1)),
            }]
        );
        assert_eq!(invites.count(), 0);
    }

    #[test]
    fn an_invite_nobody_used_is_dead_after_fifteen_minutes() {
        let invites = Invites::default();
        asking(&invites, 7);
        assert_eq!(invites.next_end(), Some(T0 + UNUSED_SECS));
        // Asking in time is not using it: nobody was let in.
        let sam = asker(invites.proved(7, key(1), "Sam", "", T0 + UNUSED_SECS - 1));
        assert_eq!(
            invites.standing(7, sam, key(1), T0 + UNUSED_SECS).err(),
            Some(Refusal::Over)
        );
        assert_eq!(
            invites.answer(7, sam, true, T0 + UNUSED_SECS),
            Err("that invite is over")
        );
        assert_eq!(
            invites.proved(7, key(1), "Sam", "", T0 + UNUSED_SECS).err(),
            Some(Refusal::Over)
        );
        assert_eq!(invites.expire(T0 + UNUSED_SECS).len(), 1);

        // Let in within the fifteen minutes, it waits for its guest's
        // first session as for one coming back, and then lasts while they
        // stay.
        asking(&invites, 9);
        let sam = asker(invites.proved(9, key(1), "Sam", "", T0 + 10));
        invites.answer(9, sam, true, T0 + 20).unwrap();
        assert_eq!(invites.next_end(), Some(T0 + 20 + AWAY_SECS));
        assert!(invites.expire(T0 + UNUSED_SECS + 1).is_empty());
        invites.here(9, true, T0 + 30);
        assert!(invites.admits(9, &key(1), T0 + 2 * HOUR));
        assert!(invites.expire(T0 + 50 * HOUR).is_empty());
    }

    #[test]
    fn turning_a_device_away_leaves_the_invite_for_the_right_one() {
        let invites = Invites::default();
        asking(&invites, 7);
        // Someone who saw the link in a chat asks first.
        let other = asker(invites.proved(7, key(9), "laptop", "203.0.113.5", T0 + 5));
        let sam = asker(invites.proved(7, key(1), "Sam", "192.168.1.30", T0 + 6));
        assert_ne!(other, sam);
        assert_eq!(invites.list(T0 + 6)[0].asking.len(), 2);
        invites.answer(7, other, false, T0 + 7).unwrap();
        assert_eq!(
            invites.standing(7, other, key(9), T0 + 8).err(),
            Some(Refusal::TurnedAway)
        );
        // The invite is still open, and still Sam's to be let in with.
        assert!(matches!(invites.standing(7, sam, key(1), T0 + 8), Ok(None)));
        invites.answer(7, sam, true, T0 + 9).unwrap();
        assert!(invites.admits(7, &key(1), T0 + 10));
        assert!(!invites.admits(7, &key(9), T0 + 10));
        // An answer for a device that is no longer asking does nothing.
        assert_eq!(
            invites.answer(7, other, true, T0 + 11),
            Err("that device is no longer asking")
        );
        // A device that gave up, or that nobody answered, is told so.
        asking(&invites, 8);
        let late = asker(invites.proved(8, key(3), "Pat", "", T0 + 12));
        invites.withdraw(8, late);
        assert_eq!(
            invites.standing(8, late, key(3), T0 + 13).err(),
            Some(Refusal::NoAnswer)
        );
        assert!(invites.list(T0 + 13)[1].asking.is_empty());
    }

    #[test]
    fn an_invite_that_asks_nobody_takes_the_first_device_only() {
        let invites = Invites::default();
        invites
            .make_as(
                T0,
                false,
                GuestScreens::All,
                at(),
                5,
                [5; SECRET_BYTES],
                MAKER,
            )
            .unwrap();
        assert!(matches!(
            invites.proved(5, key(1), "Sam", "", T0 + 1),
            Ok(Proved::In(Admitted { first: true, .. }))
        ));
        assert_eq!(
            invites.proved(5, key(2), "Pat", "", T0 + 2).err(),
            Some(Refusal::OtherDevice)
        );
        // One hour was asked for.
        assert!(!invites.admits(5, &key(1), T0 + HOUR));
    }

    #[test]
    fn a_computer_takes_three_guests_and_keeps_eight_invites() {
        let invites = Invites::default();
        for n in 1..=4 {
            invites
                .make_as(
                    T0,
                    false,
                    GuestScreens::All,
                    at(),
                    n,
                    [n as u8; SECRET_BYTES],
                    MAKER,
                )
                .unwrap();
        }
        for n in 1..=3 {
            assert!(invites.proved(n, key(n as u8), "g", "", T0 + 1).is_ok());
        }
        // A fourth device is refused, with its own invite in hand.
        assert_eq!(
            invites.proved(4, key(4), "g", "", T0 + 2).err(),
            Some(Refusal::Full)
        );
        // The three who are in come back as they like.
        assert!(invites.proved(2, key(2), "g", "", T0 + 3).is_ok());
        // One leaves for good: there is room again.
        assert!(invites.end(1).is_some());
        assert!(invites.proved(4, key(4), "g", "", T0 + 4).is_ok());

        for n in 5..=9 {
            invites
                .make_as(
                    T0 + 5,
                    true,
                    GuestScreens::All,
                    at(),
                    n,
                    [n as u8; SECRET_BYTES],
                    MAKER,
                )
                .unwrap();
        }
        assert_eq!(
            invites.make_as(
                T0 + 5,
                true,
                GuestScreens::All,
                at(),
                10,
                [10; SECRET_BYTES],
                MAKER
            ),
            Err(MakeError::TooMany)
        );
        // Never with nowhere to come.
        assert_eq!(
            Invites::default().make_as(
                T0,
                true,
                GuestScreens::All,
                Vec::new(),
                1,
                [1; SECRET_BYTES],
                MAKER
            ),
            Err(MakeError::Nowhere)
        );
        // Only so many devices ask with one link at once.
        let crowd = Invites::default();
        asking(&crowd, 1);
        for n in 0..MAX_ASKING as u8 {
            crowd.proved(1, key(n), "g", "", T0 + 1).unwrap();
        }
        assert_eq!(
            crowd.proved(1, key(99), "g", "", T0 + 1).err(),
            Some(Refusal::TooManyAsking)
        );
        // One of them asking again is not one more.
        assert!(crowd.proved(1, key(0), "g", "", T0 + 1).is_ok());
    }

    #[test]
    fn ending_an_invite_ends_what_it_opened() {
        let invites = Invites::default();
        asking(&invites, 7);
        let sam = asker(invites.proved(7, key(1), "Sam", "", T0 + 1));
        invites.answer(7, sam, true, T0 + 2).unwrap();
        let mut changed = invites.watch();
        changed.mark_unchanged();
        assert_eq!(
            invites.end(7),
            Some(Ended {
                invite: 7,
                guest: Some("Sam".to_owned()),
                key: Some(key(1)),
            })
        );
        // Whoever watches hears of it, and the device is let in nowhere.
        assert!(changed.has_changed().unwrap());
        assert!(!invites.admits(7, &key(1), T0 + 3));
        assert_eq!(
            invites.proved(7, key(1), "Sam", "", T0 + 3).err(),
            Some(Refusal::Over)
        );
        assert_eq!(invites.end(7), None);
    }

    #[test]
    fn a_seat_changes_at_once_and_keeps_to_its_invite() {
        let invites = Invites::default();
        asking(&invites, 7);
        let sam = asker(invites.proved(7, key(1), "Sam", "", T0 + 1));
        invites.answer(7, sam, true, T0 + 2).unwrap();
        // What the injector holds is the very flags the owner sets.
        let seat = invites.seat(7).unwrap();
        assert!(!seat.keyboard_mouse() && seat.controller());
        let granted = invites.grant(7, None, Some(true), None).unwrap();
        assert_eq!(
            (granted.was, granted.now.keyboard_mouse),
            (FIRST_SEAT, true)
        );
        assert!(seat.keyboard_mouse() && seat.controller());
        invites.grant(7, Some(false), Some(false), None).unwrap();
        assert!(!seat.keyboard_mouse() && !seat.controller());
        // A reconnect finds the seat as the owner left it.
        match invites.proved(7, key(1), "Sam", "", T0 + 3).unwrap() {
            Proved::In(admitted) => assert_eq!(admitted.seat.seat(), Seat::default()),
            Proved::Ask { .. } => panic!("asked again"),
        }
        assert!(invites.grant(99, None, Some(true), None).is_none());
    }

    /// What a device gave a guest does not outlive its place in the fleet:
    /// an invite ends with its maker, and with any device that let its
    /// guest in or gave it more, and takes the router's port with it.
    /// Nothing else about it matters, and no other invite is touched.
    #[test]
    fn an_invite_ends_with_any_device_it_stands_on() {
        let (stolen, phone) = (key(100), key(101));
        let invites = Invites::default();
        let make = |n: u32, by| {
            invites
                .make_as(
                    T0,
                    false,
                    GuestScreens::All,
                    at(),
                    n,
                    [n as u8; SECRET_BYTES],
                    by,
                )
                .unwrap();
        };
        // The stolen device's own invite, for someone elsewhere, with its
        // guest in; one of the phone's, whose guest the stolen device gave
        // the keyboard; and one of the phone's it never touched.
        make(1, stolen);
        invites.set_elsewhere(1, Elsewhere::Asking).unwrap();
        assert!(invites.proved(1, key(1), "Thief's", "", T0 + 1).is_ok());
        make(2, phone);
        assert!(invites.proved(2, key(2), "Sam", "", T0 + 1).is_ok());
        invites.vouch(2, stolen);
        make(3, phone);
        assert!(invites.proved(3, key(3), "Pat", "", T0 + 1).is_ok());
        assert!(invites.wants_router(T0 + 2));

        // While the roster admits them all, nothing ends.
        assert!(invites.end_unvouched(|_| true).is_empty());
        assert_eq!(invites.count(), 3);

        let mut changed = invites.watch();
        changed.mark_unchanged();
        let ended = invites.end_unvouched(|k| *k != stolen);
        assert_eq!(
            ended.iter().map(|e| e.invite).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(ended[0].key, Some(key(1)));
        // Whoever watches hears of it: the guests' sessions and the router.
        assert!(changed.has_changed().unwrap());
        assert!(!invites.wants_router(T0 + 3));
        for (n, guest) in [(1, key(1)), (2, key(2))] {
            assert!(!invites.admits(n, &guest, T0 + 3));
            assert_eq!(
                invites.proved(n, guest, "g", "", T0 + 3).err(),
                Some(Refusal::Over)
            );
        }
        assert!(invites.admits(3, &key(3), T0 + 3));

        // A roster that admits nobody ends what is left.
        assert_eq!(invites.end_unvouched(|_| false).len(), 1);
        assert_eq!(invites.count(), 0);
    }

    #[test]
    fn twenty_wrong_proofs_are_noted_once_and_lock_nothing() {
        let invites = Invites::default();
        asking(&invites, 7);
        let noted: Vec<bool> = (0..WRONG_PROOFS_NOTED + 5)
            .map(|_| invites.wrong_proof(7))
            .collect();
        assert_eq!(noted.iter().filter(|n| **n).count(), 1);
        assert!(noted[WRONG_PROOFS_NOTED as usize - 1]);
        // The right device still gets in.
        assert_eq!(invites.secret(7, T0 + 1), Ok([7; SECRET_BYTES]));
        assert!(invites.proved(7, key(1), "Sam", "", T0 + 1).is_ok());
        assert!(!invites.wrong_proof(99));
    }

    /// A guest's proofs are its own: the same secret under a joining
    /// machine's labels, or another invite's number, proves nothing here.
    #[test]
    fn a_guests_proof_passes_for_nothing_else() {
        let (guest, host) = (key(1), key(2));
        let secret = [7u8; SECRET_BYTES];
        let run = |a_pw: &[u8], b_pw: &[u8], a_labels, b_labels| {
            let (a, msg_a) = pairing::start_as(Side::Admin, a_pw, &guest, &host, a_labels);
            let (b, msg_b) = pairing::start_as(Side::Joiner, b_pw, &guest, &host, b_labels);
            let a = a.finish(&msg_b, b"tls").unwrap();
            let b = b.finish(&msg_a, b"tls").unwrap();
            (b.check(&a.mine()), a.check(&b.mine()))
        };
        let pw = password(7, &secret);
        assert_eq!(run(&pw, &pw, LABELS, LABELS), (true, true));
        assert_eq!(
            run(&pw, &password(8, &secret), LABELS, LABELS),
            (false, false)
        );
        assert_eq!(
            run(&pw, &password(7, &[8; SECRET_BYTES]), LABELS, LABELS),
            (false, false)
        );
        assert_eq!(run(&pw, &pw, pairing::JOIN_LABELS, LABELS), (false, false));
    }

    /// Three monitors left to right, the middle one the system's primary,
    /// with the picture showing `shown`.
    fn desk(shown: Shown) -> Monitors {
        let monitor = |id: &str, x: i32, primary: bool| Monitor {
            id: id.into(),
            name: format!("Dell U2720Q ({id})"),
            x,
            y: 0,
            width: 2560,
            height: 1440,
            primary,
            arranged: None,
        };
        Monitors {
            monitors: vec![
                monitor("DP-1", 0, false),
                monitor("DP-2", 2560, true),
                monitor("HDMI-1", 5120, false),
            ],
            shown,
            all: true,
            chosen_on_host: false,
            all_size: None,
            added: None,
            fitted: None,
            join: None,
            privacy: None,
            one_screen: None,
            withheld: None,
            only_screen: false,
        }
    }

    fn one(id: &str) -> GuestScreens {
        GuestScreens::Monitor(id.into())
    }

    /// A guest invited to one monitor is sent the picture only while it
    /// shows that monitor alone: not while another is shown on request,
    /// not every monitor as one picture, not a screen made for a viewer,
    /// not a monitor plugged in later, not once its own is unplugged, and
    /// not while One Screen has moved every window onto one screen.
    #[test]
    fn a_guest_sees_only_the_monitor_it_was_invited_to() {
        let left = one("DP-1");
        let mon = |id: &str| Shown::Monitor(id.into());
        assert_eq!(sees(&left, &desk(mon("DP-1"))), Ok(()));
        // Another monitor, asked for by one of the owner's devices.
        assert_eq!(sees(&left, &desk(mon("DP-2"))), Err(Unseen::Elsewhere));
        assert_eq!(sees(&left, &desk(mon("HDMI-1"))), Err(Unseen::Elsewhere));
        // Every monitor as one picture, and a made screen.
        assert_eq!(sees(&left, &desk(Shown::All)), Err(Unseen::Elsewhere));
        assert_eq!(sees(&left, &desk(Shown::Fitted)), Err(Unseen::Elsewhere));
        // A monitor plugged in later, shown: never the guest's.
        let mut plugged = desk(mon("DP-3"));
        plugged.monitors.push(Monitor {
            id: "DP-3".into(),
            name: "LG 27GL650F".into(),
            x: 7680,
            y: 0,
            width: 1920,
            height: 1080,
            primary: false,
            arranged: None,
        });
        assert_eq!(sees(&left, &plugged), Err(Unseen::Elsewhere));
        // Its own monitor unplugged: the picture falls back elsewhere, or
        // says it shows that id still.
        let mut gone = desk(mon("DP-1"));
        gone.monitors.retain(|m| m.id != "DP-1");
        assert_eq!(sees(&left, &gone), Err(Unseen::Gone));
        // One Screen kept its monitor and moved every window onto it.
        let mut gathered = desk(mon("DP-1"));
        gathered.one_screen = Some(pace_protocol::monitor::OneScreen {
            on: true,
            sized: false,
            sized_note: None,
            can: pace_protocol::monitor::Offer::Yes,
            failed: None,
        });
        assert_eq!(sees(&left, &gathered), Err(Unseen::OneScreen));
        // A guest of every screen sees whatever is shown.
        for shown in [mon("DP-2"), Shown::All, Shown::Fitted] {
            assert_eq!(sees(&GuestScreens::All, &desk(shown)), Ok(()));
        }
        // The main monitor, not yet named: the primary only.
        assert_eq!(sees(&GuestScreens::Main, &desk(mon("DP-2"))), Ok(()));
        assert_eq!(
            sees(&GuestScreens::Main, &desk(Shown::All)),
            Err(Unseen::Elsewhere)
        );
        let mut none = desk(Shown::All);
        none.monitors.clear();
        assert_eq!(sees(&GuestScreens::Main, &none), Err(Unseen::Gone));
        // Several monitors and none primary: there is no main one, and
        // the leftmost is never taken for it.
        let mut unsaid = desk(mon("DP-1"));
        for m in &mut unsaid.monitors {
            m.primary = false;
        }
        assert_eq!(main_of(&unsaid.monitors), None);
        assert_eq!(sees(&GuestScreens::Main, &unsaid), Err(Unseen::Gone));
        // One monitor is the main one, whatever it says.
        unsaid.monitors.truncate(1);
        assert_eq!(sees(&GuestScreens::Main, &unsaid), Ok(()));
    }

    /// What a guest of one monitor is told names no other monitor and
    /// leaves nothing to switch to, and says why the picture is black
    /// while it shows something else.
    #[test]
    fn a_guest_of_one_monitor_is_told_of_that_monitor_alone() {
        let list = told(&one("HDMI-1"), &desk(Shown::All));
        assert_eq!(list.monitors.len(), 1);
        assert_eq!(list.monitors[0].id, "HDMI-1");
        assert_eq!(list.shown, Shown::Monitor("HDMI-1".into()));
        assert!(!list.all && !list.choosable() && !list.has_menu());
        assert_eq!(
            list.withheld.as_deref(),
            Some(unseen_words(Unseen::Elsewhere))
        );
        let seen = told(&one("HDMI-1"), &desk(Shown::Monitor("HDMI-1".into())));
        assert_eq!(seen.withheld, None);
        // Every screen: the list as it is.
        assert_eq!(
            told(&GuestScreens::All, &desk(Shown::All)),
            desk(Shown::All)
        );
    }

    /// The main monitor is named the first time the computer lists its
    /// monitors, and stays that monitor when another becomes main.
    #[test]
    fn the_main_monitor_is_named_once() {
        let invites = Invites::default();
        invites
            .make_as(
                T0,
                true,
                GuestScreens::Main,
                at(),
                7,
                [7; SECRET_BYTES],
                MAKER,
            )
            .unwrap();
        let seat = invites.seat(7).unwrap();
        let epoch = seat.screens_epoch();
        invites.name_main(&desk(Shown::All));
        assert_eq!(seat.screens(), one("DP-2"));
        assert_ne!(seat.screens_epoch(), epoch);
        assert_eq!(invites.get(7, T0).unwrap().screens, one("DP-2"));
        let mut moved = desk(Shown::All);
        for m in &mut moved.monitors {
            m.primary = m.id == "DP-1";
        }
        invites.name_main(&moved);
        assert_eq!(seat.screens(), one("DP-2"));
    }

    /// The owner changes what a guest sees at once: the flags the picture
    /// reads change, and their count moves so it reads them again.
    #[test]
    fn the_screens_a_guest_sees_change_at_once() {
        let invites = Invites::default();
        invites
            .make_as(T0, false, one("DP-1"), at(), 7, [7; SECRET_BYTES], MAKER)
            .unwrap();
        let seat = invites.seat(7).unwrap();
        let epoch = seat.screens_epoch();
        let granted = invites
            .grant(7, None, None, Some(GuestScreens::All))
            .unwrap();
        assert_eq!(
            (granted.screens_was, granted.screens),
            (one("DP-1"), GuestScreens::All)
        );
        assert_eq!(seat.screens(), GuestScreens::All);
        assert_ne!(seat.screens_epoch(), epoch);
        // A grant that leaves the screens out leaves them as they are.
        invites.grant(7, Some(false), None, None).unwrap();
        assert_eq!(seat.screens(), GuestScreens::All);
    }
}
