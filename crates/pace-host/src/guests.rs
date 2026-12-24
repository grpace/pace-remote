//! Guests at this computer: the invites it holds, who asks with them, who
//! is in, and what each may do.
//!
//! The rules are `pace_network::guest`'s, which decides with no I/O who an
//! invite lets in. This module is what happens around a decision: the
//! audit log's line before it takes effect, the session that ends with
//! its invite, the connected sign that names a guest and asks a person at
//! the computer to let one in, and the stream on which one of the owner's
//! devices does the same from wherever it is ([`Guests::manage`]).
//!
//! Invites are memory: a host that restarts has none, and a guest's key
//! is written nowhere but in the audit log. Where guests are heard (the
//! guest port, open only while there is an invite) is `main`'s, beside
//! the other listeners.

use crate::{router::Router, sign::GuestLine, witness::Record};
use pace_network::{
    Conn, Fingerprint,
    fleet::FleetDir,
    guest::{Ended, Invites},
    quinn, recv_control, send_control, web,
};
use pace_protocol::{
    control::{
        CLOSE_DISCONNECTED, CLOSE_INVITE_ENDED, Control, Elsewhere, GuestScreens, InviteState,
        OpenedBy,
    },
    monitor::{Monitor, Monitors},
};
use std::{
    net::{SocketAddr, SocketAddrV4},
    path::Path,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

/// What the audit log calls what happens to guests
/// (docs/protocol.md, section 11.1).
pub mod action {
    pub const INVITE: &str = "guest_invite";
    pub const JOIN: &str = "guest_join";
    pub const GRANT: &str = "guest_grant";
    pub const REVOKE: &str = "guest_revoke";
    pub const END: &str = "guest_end";
    pub const REFUSED: &str = "guest_refused";
    pub const SCREENS: &str = "guest_screens";
}

/// Who did something about a guest: one of the owner's devices, by its
/// name in the fleet, or the person at this computer.
#[derive(Debug, Clone)]
pub struct By {
    pub name: String,
    pub key: Option<Fingerprint>,
    /// Where it called from; empty for the person at the computer.
    pub node: String,
}

impl By {
    /// The person at this computer, through its connected sign.
    pub fn here() -> Self {
        Self {
            name: "this computer".to_owned(),
            key: None,
            node: String::new(),
        }
    }
}

/// Where the guest port is open, and the public address a person
/// forwarded to it by hand, if they named one.
pub struct DoorPlaces {
    pub at: Vec<SocketAddr>,
    /// Its public IPv6 addresses, which a link names only for someone
    /// elsewhere.
    pub at_v6: Vec<SocketAddr>,
    pub by_hand: Option<SocketAddrV4>,
}

/// A request to open the guest port, answered with where guests are
/// heard, or why nowhere.
pub type DoorAsk = oneshot::Sender<Result<DoorPlaces, String>>;

pub struct Guests {
    pub invites: Arc<Invites>,
    /// The way in for guests in a browser, which the guest port's
    /// listeners answer by (`pace_network::web`).
    pub web: Arc<web::Door>,
    settings: tokio::sync::watch::Receiver<crate::settings::Resolved>,
    record: Arc<Record>,
    /// The sessions guests have open, by invite, to end with it.
    sessions: Mutex<Vec<(u32, Conn)>>,
    /// What the guest of an invite that was ended on purpose is told, set
    /// before the invite goes: whichever task closes its session says it.
    told: Mutex<Vec<(u32, &'static str)>>,
    /// Asks whoever holds the listeners to open the guest port.
    door: mpsc::Sender<DoorAsk>,
    /// The far end of `door`, for the host's loop to take while it serves.
    pub door_asks: tokio::sync::Mutex<mpsc::Receiver<DoorAsk>>,
    /// Holds the guest port open on the home router while an invite to
    /// someone elsewhere lives.
    pub router: Router,
    /// Woken after every fleet exchange, when a newer roster may have
    /// arrived: an invite a removed device stood behind ends at once.
    pub roster_news: Arc<tokio::sync::Notify>,
    /// The monitors as the picture last listed them for its viewers, or
    /// as the system listed them while no picture was open
    /// ([`Guests::list_now`]), for the owner's devices to choose which one
    /// a guest may see. Empty until either has happened.
    seen: Mutex<Vec<Monitor>>,
    /// A picture is open, and `seen` is its list as it changes.
    live: AtomicBool,
    /// The screen this host shares, to list its monitors while no picture
    /// is open.
    screen: crate::platform::Screen,
}

/// The picture listed its monitors (`crate::picture::frames`): kept for
/// the owner's choice, and the main monitor named for every invite that
/// sees it alone, so its guest's screen never moves.
///
/// Only the computer's own monitors are kept: a screen made for a viewer
/// (Second Screen, a screen the viewer's size, another device's) is left
/// out, and a list with One Screen on, which holds the one monitor kept,
/// is not taken at all. Those lists say what a picture shows, not which
/// monitors the computer has.
pub fn saw(list: &Monitors) {
    let Some(guests) = get() else {
        return;
    };
    guests.live.store(true, Ordering::Release);
    if list.one_screen_on() {
        return;
    }
    let own: Vec<Monitor> = list
        .monitors
        .iter()
        .filter(|m| !crate::display::is_made(&m.id))
        .cloned()
        .collect();
    if own.is_empty() {
        return;
    }
    guests.keep(&Monitors {
        monitors: own,
        ..list.clone()
    });
}

/// The picture closed: the monitors are listed afresh the next time an
/// owner's device asks, since they may change while nobody watches.
pub fn picture_closed() {
    if let Some(guests) = get() {
        guests.live.store(false, Ordering::Release);
    }
}

static GUESTS: OnceLock<Arc<Guests>> = OnceLock::new();

/// This host's guests, once it serves.
pub fn get() -> Option<Arc<Guests>> {
    GUESTS.get().cloned()
}

fn now() -> u64 {
    pace_protocol::now_micros() / 1_000_000
}

/// Starts keeping invites, for as long as the host runs: their ends, and
/// the sign told whenever one changes. Called once, in the host's runtime.
pub fn start(
    record: Arc<Record>,
    data_dir: &Path,
    fleet: FleetDir,
    own: Fingerprint,
    screen: crate::platform::Screen,
    settings: tokio::sync::watch::Receiver<crate::settings::Resolved>,
) -> Arc<Guests> {
    let (door, door_asks) = mpsc::channel(4);
    let invites: Arc<Invites> = Arc::default();
    let web = {
        let (invites, settings) = (invites.clone(), settings.clone());
        Arc::new(web::Door::new(web_admission(), move || {
            settings.borrow().bool(WEB) && invites.any(now())
        }))
    };
    let router = Router::start(invites.clone(), data_dir);
    let mut web_setting = settings.clone();
    let guests = Arc::new(Guests {
        invites,
        web,
        settings,
        record,
        sessions: Mutex::default(),
        told: Mutex::default(),
        door,
        door_asks: tokio::sync::Mutex::new(door_asks),
        router,
        roster_news: Arc::default(),
        seen: Mutex::default(),
        live: AtomicBool::new(false),
        screen,
    });
    if GUESTS.set(guests.clone()).is_err() {
        return GUESTS.get().expect("set").clone();
    }
    // An invite's time is up whether or not anything else happens.
    let timed = guests.clone();
    tokio::spawn(async move {
        let mut changed = timed.invites.watch();
        loop {
            let wait = match timed.invites.next_end() {
                Some(at) => Duration::from_secs(at.saturating_sub(now()).clamp(1, 3600)),
                None => Duration::from_secs(3600),
            };
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                heard = changed.changed() => {
                    if heard.is_err() {
                        return;
                    }
                }
            }
            for ended in timed.invites.expire(now()) {
                let why = match &ended.guest {
                    Some(_) => "its guest stayed away",
                    None => "nobody used it in time",
                };
                timed.ended(&By::here(), &ended, why, TIME_UP, false);
            }
            // A certificate near its end is named beside the next one.
            timed.name_certificates();
            crate::connected::changed();
        }
    });
    // Guests in a browser turned on or off: every link says so at once,
    // and visits in a browser end with the setting, as they do with their
    // invite. Their invites stay, for the app.
    let heard = guests.clone();
    tokio::spawn(async move {
        let mut was = web_setting.borrow_and_update().bool(WEB);
        while web_setting.changed().await.is_ok() {
            let on = web_setting.borrow_and_update().bool(WEB);
            if on == was {
                continue;
            }
            was = on;
            heard.name_certificates();
            if !on {
                heard.end_browsers();
            }
            crate::connected::changed();
        }
    });
    // An invite lasts only while the roster admits the devices it stands
    // on, whichever way the roster changed.
    let judged = guests.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = tokio::time::sleep(ROSTER_RECHECK) => {}
                () = judged.roster_news.notified() => {}
            }
            judged.end_unvouched(&fleet, &own);
        }
    });
    guests
}

/// The setting that lets a guest watch in a browser.
const WEB: &str = "guest-web";

/// Names one more page that browsers may come from, by its origin: for
/// trying the page before it is published (docs/development.md), or for
/// someone who serves their own copy of it.
const WEB_ORIGIN: &str = "PACE_GUEST_WEB_ORIGIN";

/// The pages browsers may come from: the project's own.
fn web_admission() -> web::Admission {
    let more = std::env::var(WEB_ORIGIN).unwrap_or_default();
    let more = more.trim();
    if !more.is_empty() {
        tracing::warn!("guests' browsers are also taken from {more} ({WEB_ORIGIN})");
    }
    web::Admission {
        origins: [pace_protocol::guest::web::ORIGIN, more]
            .into_iter()
            .filter(|origin| !origin.is_empty())
            .map(str::to_owned)
            .collect(),
    }
}

/// How long an owner's device waits for the monitors to be listed: a
/// system service reads them through its keeper or a helper it starts,
/// and waits up to two seconds for the desktop's arrangement.
const LIST_WAIT: Duration = Duration::from_secs(5);

/// How often the invites are put to the roster, as open sessions are.
const ROSTER_RECHECK: Duration = Duration::from_secs(5);

/// What a guest whose invite was ended on purpose is told, and one whose
/// invite ran out.
const REMOVED: &str = "you were removed from this computer";
const TIME_UP: &str = "this invite's time is up";
/// What a guest is told of any other end, the device behind its invite
/// leaving the fleet included: nothing of the fleet, only that it is over.
const OVER: &str = "this invite is over";
/// What a guest in a browser is told when its owner stops visits in one.
const BROWSERS_OFF: &str = "this computer's owner stopped visits in a web browser. The invite \
                            still works in the Pace Remote app";

/// A guest's name as everything at this computer says it: its own word,
/// with "Guest" before it.
pub fn guest_name(name: &str) -> String {
    format!("Guest: {name}")
}

/// How the audit log says a way in was opened.
fn opened_by(by: OpenedBy) -> &'static str {
    match by {
        OpenedBy::ByHand => "by a port forwarded by hand",
        OpenedBy::Pcp => "by the router (PCP)",
        OpenedBy::NatPmp => "by the router (NAT-PMP)",
        OpenedBy::Upnp => "by the router (UPnP)",
        OpenedBy::Direct => "on this computer's public IPv6 address",
    }
}

impl Guests {
    /// Keeps `list` as the computer's monitors, and names the main monitor
    /// for every invite that sees it alone.
    fn keep(&self, list: &Monitors) {
        let changed = {
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            let changed = *seen != list.monitors;
            seen.clone_from(&list.monitors);
            changed
        };
        self.invites.name_main(list);
        if changed {
            // The owner's devices looking after guests hear the new list.
            self.invites.told_elsewhere();
            crate::connected::changed();
        }
    }

    /// While no picture is open, lists the computer's monitors as its
    /// system has them now, named as a picture names them: an owner's
    /// device then chooses a guest's screen among the monitors there are,
    /// never a guess made before the computer said. Waits a few seconds
    /// at most; a system that can't say leaves the list as it was.
    async fn list_now(&self) {
        if self.live.load(Ordering::Acquire) {
            return;
        }
        let screen = self.screen.clone();
        let listed = tokio::time::timeout(
            LIST_WAIT,
            tokio::task::spawn_blocking(move || crate::display::list_monitors(&screen)),
        )
        .await;
        match listed {
            Ok(Ok(Ok(monitors))) if !monitors.is_empty() => {
                let list = crate::picture::order::tidy(Monitors {
                    monitors,
                    shown: pace_protocol::monitor::Shown::All,
                    all: false,
                    chosen_on_host: false,
                    all_size: None,
                    added: None,
                    join: None,
                    fitted: None,
                    privacy: None,
                    one_screen: None,
                    withheld: None,
                    only_screen: false,
                });
                // A picture that opened meanwhile has the say.
                if !self.live.load(Ordering::Acquire) {
                    self.keep(&list);
                }
            }
            // Said where it will be read: an owner's device is offered
            // only every screen until the computer lists its monitors.
            Ok(Ok(Ok(_))) => {
                tracing::info!("can't list the monitors for a guest's screen: none is listed")
            }
            Ok(Ok(Err(e))) => tracing::info!("can't list the monitors for a guest's screen: {e:#}"),
            Ok(Err(e)) => tracing::info!("can't list the monitors for a guest's screen: {e}"),
            Err(_) => tracing::info!(
                "can't list the monitors for a guest's screen: the system took longer than {} s",
                LIST_WAIT.as_secs()
            ),
        }
    }

    /// Has every invite's link name the certificates a browser is shown,
    /// or none while this computer takes no guest in one.
    fn name_certificates(&self) {
        let now = now();
        let certificates = if self.settings.borrow().bool(WEB) {
            self.web.for_links(now, !self.invites.any(now))
        } else {
            Vec::new()
        };
        self.invites.web_as(certificates);
    }

    /// Whether a guest may come in, or stay, in a web browser.
    pub fn take_browsers(&self) -> bool {
        self.settings.borrow().bool(WEB)
    }

    /// Ends every guest's visit in a browser: the owner stopped them.
    fn end_browsers(&self) {
        let browsers: Vec<Conn> = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, conn)| conn.certificate().is_some())
            .map(|(_, conn)| conn.clone())
            .collect();
        for conn in &browsers {
            // Final, with its words: not the invite's end, which would
            // tell the guest the invite no longer works.
            conn.close(CLOSE_DISCONNECTED.into(), BROWSERS_OFF.as_bytes());
        }
        if !browsers.is_empty() {
            tracing::info!(
                "ended {} guest visit(s) in a browser: guest-web was turned off",
                browsers.len()
            );
        }
    }

    fn note(&self, device: &str, key: Option<Fingerprint>, node: &str, action: &str, text: &str) {
        self.record.note(device, key, node, action, text);
    }

    /// Makes an invite, opening the guest port if this is the first. For
    /// someone `elsewhere`, the router is asked to open that port as well,
    /// and an invite it would not open for is still made: it works where
    /// the computer's other addresses reach, and says why no further.
    pub async fn invite(
        &self,
        by: &By,
        ask: bool,
        elsewhere: bool,
        screens: GuestScreens,
    ) -> Result<InviteState, String> {
        let (reply, places) = oneshot::channel();
        self.door
            .send(reply)
            .await
            .map_err(|_| "this computer isn't sharing its screen right now".to_owned())?;
        let DoorPlaces { at, at_v6, by_hand } =
            tokio::time::timeout(Duration::from_secs(15), places)
                .await
                .map_err(|_| "this computer didn't open its guest port in time".to_owned())?
                .map_err(|_| "this computer stopped sharing its screen".to_owned())??;
        let maker = by
            .key
            .ok_or_else(|| "an invite is made by one of the fleet's devices".to_owned())?;
        // The main monitor is named now when the computer knows its
        // monitors, and otherwise the first time it lists them.
        let screens = match screens {
            GuestScreens::Main => self.named_main()?,
            other => other,
        };
        self.name_certificates();
        let mut made = self
            .invites
            .make(now(), ask, screens, at.clone(), maker)
            .map_err(|e| e.to_string())?;
        // The invite exists before the router is asked, so the mapping is
        // never there without one: should it end meanwhile, the router's
        // task lets the port go.
        if elsewhere {
            self.invites.set_elsewhere(made.invite, Elsewhere::Asking);
            let state = self.router.open(at, at_v6, by_hand).await;
            made = self
                .invites
                .set_elsewhere(made.invite, state)
                .ok_or_else(|| "that invite ended while the router was asked".to_owned())?;
        }
        // Written as it is made: who, until when, and whether it asks.
        self.note(
            &by.name,
            by.key,
            &by.node,
            action::INVITE,
            &format!(
                "invite {} unused until {}, {}, seeing {}, heard at {}{}",
                made.invite,
                pace_network::date_time(made.ends.unwrap_or_default()),
                if ask {
                    "asking before a device is let in"
                } else {
                    "letting the first device in without asking"
                },
                self.screens_logged(&made.screens),
                pace_protocol::guest::GuestLink::parse(&made.link)
                    .map(|link| {
                        link.at
                            .iter()
                            .map(SocketAddr::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default(),
                match made.elsewhere {
                    Some(Elsewhere::Open { at, by, also, .. }) => format!(
                        "; open to the internet at {at} {}{}",
                        opened_by(by),
                        also.map(|also| format!(" and at {} {}", also.at, opened_by(also.by)))
                            .unwrap_or_default()
                    ),
                    Some(Elsewhere::Blocked { why }) => {
                        format!("; not open to the internet ({why:?})")
                    }
                    _ => String::new(),
                }
            ),
        );
        tracing::info!(
            "{} made a guest invite ({}): unused, it ends {}",
            by.name,
            made.invite,
            pace_network::date_time(made.ends.unwrap_or_default())
        );
        crate::connected::changed();
        Ok(made)
    }

    /// A person answered a device asking with `invite`.
    pub fn answer(&self, by: &By, invite: u32, asker: u32, let_in: bool) -> Result<(), String> {
        if let (true, Some(key)) = (let_in, by.key) {
            self.invites.vouch(invite, key);
        }
        let (name, _key) = self
            .invites
            .answer(invite, asker, let_in, now())
            .map_err(str::to_owned)?;
        tracing::info!(
            "{} {} {}",
            by.name,
            if let_in { "let in" } else { "turned away" },
            guest_name(&name)
        );
        crate::connected::changed();
        Ok(())
    }

    /// A device was let in with `invite`: written before it is told so.
    pub fn joined(&self, invite: u32, name: &str, key: Fingerprint, from: &str) {
        self.note(
            &guest_name(name),
            Some(key),
            from,
            action::JOIN,
            &format!("let in with invite {invite}"),
        );
        tracing::info!(%key, "{} was let in from {from} (invite {invite})", guest_name(name));
    }

    /// An invite passed its count of wrong proofs: written once.
    pub fn refused(&self, invite: u32, from: &str) {
        self.note(
            "a stranger",
            None,
            from,
            action::REFUSED,
            &format!(
                "invite {invite} was offered {} wrong proofs; nothing is locked",
                pace_network::guest::WRONG_PROOFS_NOTED
            ),
        );
        tracing::warn!(
            "invite {invite} has been offered {} wrong proofs, the last from {from}",
            pace_network::guest::WRONG_PROOFS_NOTED
        );
    }

    /// Sets what `invite`'s guest may do: in force from its next event.
    pub fn grant(
        &self,
        by: &By,
        invite: u32,
        controller: Option<bool>,
        keyboard_mouse: Option<bool>,
        screens: Option<GuestScreens>,
    ) -> Result<(), String> {
        // A device that shows a guest other screens stands behind it, as
        // one that gives it more does.
        let screens = match screens {
            Some(GuestScreens::Main) => Some(self.named_main()?),
            other => other,
        };
        if let (true, Some(key)) = (
            controller == Some(true) || keyboard_mouse == Some(true) || screens.is_some(),
            by.key,
        ) {
            self.invites.vouch(invite, key);
        }
        let granted = self
            .invites
            .grant(invite, controller, keyboard_mouse, screens)
            .ok_or_else(|| "that invite is over".to_owned())?;
        let guest = if granted.guest.is_empty() {
            format!("the guest of invite {invite}")
        } else {
            guest_name(&granted.guest)
        };
        let (mut given, mut taken) = (Vec::new(), Vec::new());
        for (what, was, is) in [
            (
                "the keyboard and mouse",
                granted.was.keyboard_mouse,
                granted.now.keyboard_mouse,
            ),
            (
                "a controller",
                granted.was.controller,
                granted.now.controller,
            ),
        ] {
            match (was, is) {
                (false, true) => given.push(what),
                (true, false) => taken.push(what),
                _ => {}
            }
        }
        for (action, what, word) in [
            (action::GRANT, given, "gave"),
            (action::REVOKE, taken, "took back"),
        ] {
            if what.is_empty() {
                continue;
            }
            let what = what.join(" and ");
            self.note(
                &by.name,
                by.key,
                &by.node,
                action,
                &format!("{guest}: {what}"),
            );
            tracing::info!("{} {word} {what}: {guest}", by.name);
        }
        if granted.screens != granted.screens_was {
            let what = format!(
                "{guest} now sees {}, was {}",
                self.screens_logged(&granted.screens),
                self.screens_logged(&granted.screens_was)
            );
            self.note(&by.name, by.key, &by.node, action::SCREENS, &what);
            tracing::info!("{}: {what}", by.name);
        }
        crate::connected::changed();
        Ok(())
    }

    /// The main monitor as the computer last listed it, by its id, or
    /// still unnamed when it has listed none. Refused where it has several
    /// and calls none of them primary: which one a guest sees is chosen,
    /// never guessed.
    fn named_main(&self) -> Result<GuestScreens, String> {
        let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        match pace_network::guest::main_of(&seen) {
            Some(main) => Ok(GuestScreens::Monitor(main.id.clone())),
            None if seen.is_empty() => Ok(GuestScreens::Main),
            None => Err(format!(
                "this computer doesn't call any of its monitors the main one: choose which \
                 the guest sees ({})",
                seen.iter()
                    .map(|m| m.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// Which screens a guest sees, for the audit log and this host's own
    /// log: a monitor by its name and id.
    fn screens_logged(&self, screens: &GuestScreens) -> String {
        let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        match screens {
            GuestScreens::All => "every screen".to_owned(),
            GuestScreens::Main => "the main monitor alone".to_owned(),
            GuestScreens::Monitor(id) => match seen.iter().find(|m| m.id == *id) {
                Some(m) => format!("{} ({id}) alone", m.name),
                None => format!("monitor {id} alone"),
            },
        }
    }

    /// The monitors as the picture last listed them.
    pub fn seen(&self) -> Vec<Monitor> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Ends `invite`: its guest's session ends with it. `removed`: the
    /// guest was removed, not only an unused invite ended.
    pub fn end(&self, by: &By, invite: u32) -> bool {
        self.tell(invite, REMOVED);
        let Some(ended) = self.invites.end(invite) else {
            return false;
        };
        let (why, told) = match &ended.guest {
            Some(_) => ("its guest was removed", REMOVED),
            None => ("it was ended", "this invite was ended"),
        };
        self.ended(by, &ended, why, told, true);
        crate::connected::changed();
        true
    }

    /// What the guest of `invite` is told when its session is closed.
    fn tell(&self, invite: u32, told: &'static str) {
        let mut all = self.told.lock().unwrap_or_else(|e| e.into_inner());
        // Only the invites ended lately: nothing here outlives them long.
        if all.len() >= 32 {
            all.remove(0);
        }
        all.push((invite, told));
    }

    /// Ends every invite: the person at the computer chose Disconnect
    /// Everyone.
    pub fn end_all(&self, by: &By) {
        for invite in self.invites.list(now()) {
            self.tell(invite.invite, REMOVED);
        }
        for ended in self.invites.end_all() {
            self.ended(by, &ended, "everyone was disconnected", REMOVED, true);
        }
        crate::connected::changed();
    }

    /// Ends every invite standing on a device the roster no longer admits,
    /// with its guest's sessions and, with the last for someone elsewhere,
    /// the router's port. A roster that cannot be read admits nobody.
    fn end_unvouched(&self, fleet: &FleetDir, own: &Fingerprint) {
        if self.invites.count() == 0 {
            return;
        }
        let over = self
            .invites
            .end_unvouched(|key| crate::viewing::not_looking_after(fleet, key, own).is_none());
        for ended in &over {
            let why = "a device that made it or vouched for its guest is no longer admitted";
            self.ended(&By::here(), ended, why, OVER, false);
        }
        if !over.is_empty() {
            crate::connected::changed();
        }
    }

    /// What follows an invite's end: the line in the audit log, and its
    /// guest's sessions closed for good.
    fn ended(&self, by: &By, ended: &Ended, why: &str, told: &str, by_someone: bool) {
        let who = match &ended.guest {
            Some(name) => format!("invite {} ({})", ended.invite, guest_name(name)),
            None => format!("invite {}", ended.invite),
        };
        let (device, key, node) = if by_someone {
            (by.name.as_str(), by.key, by.node.as_str())
        } else {
            ("this computer", None, "")
        };
        self.note(device, key, node, action::END, &format!("{who}: {why}"));
        tracing::info!("{who} ended: {why}");
        let closing: Vec<Conn> = {
            let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let (gone, kept) = std::mem::take(&mut *sessions)
                .into_iter()
                .partition(|(invite, _)| *invite == ended.invite);
            *sessions = kept;
            gone.into_iter().map(|(_, conn)| conn).collect()
        };
        for conn in closing {
            conn.close(CLOSE_INVITE_ENDED.into(), told.as_bytes());
        }
    }

    /// A guest's session opened on `conn`: ended with its invite, and
    /// counted as here for as long as the guard is held.
    pub fn session(self: &Arc<Self>, invite: u32, conn: Conn) -> Here {
        let id = conn.stable_id();
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((invite, conn));
        self.invites.here(invite, true, now());
        Here {
            guests: self.clone(),
            invite,
            id,
        }
    }

    /// Ends a guest's session as soon as its invite no longer lets it in,
    /// whatever ended the invite: the session is the invite's. `ends` is
    /// when the invite's time is up.
    pub async fn watch(self: Arc<Self>, conn: Conn, invite: u32, key: Fingerprint) {
        let mut changed = self.invites.watch();
        loop {
            if !self.invites.admits(invite, &key, now()) {
                let told = self
                    .told
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .find(|(n, _)| *n == invite)
                    .map(|(_, told)| *told);
                let told = told.unwrap_or(OVER);
                conn.close(CLOSE_INVITE_ENDED.into(), told.as_bytes());
                return;
            }
            tokio::select! {
                _ = conn.closed() => return,
                _ = changed.changed() => {}
                () = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
    }

    /// The invites as an owner's device is told them.
    fn said(&self, made: Option<u32>, refused: Option<String>) -> Control {
        Control::Guests {
            invites: self.invites.list(now()),
            made,
            refused,
            monitors: self.seen(),
        }
    }

    /// One of the owner's devices looks after this computer's guests, on
    /// the stream after its exchange (`Purpose::Invite`): what it asks is
    /// done in its name, and from its first request it is told how the
    /// invites stand at every change. `still` says why it may no longer
    /// do so, and is asked before anything it asks for and anything it is
    /// told: a device the roster removed gets neither.
    pub async fn manage(
        self: Arc<Self>,
        conn: &quinn::Connection,
        by: By,
        still: impl Fn() -> Option<String>,
    ) -> anyhow::Result<()> {
        let (mut send, mut recv) =
            tokio::time::timeout(Duration::from_secs(5), conn.accept_bi()).await??;
        // The first answer carries the monitors there are now.
        self.list_now().await;
        let mut changed = self.invites.watch();
        changed.mark_unchanged();
        loop {
            let asked = tokio::select! {
                asked = recv_control(&mut recv) => Some(asked?),
                heard = changed.changed() => {
                    heard?;
                    None
                }
            };
            if let Some(why) = still() {
                tracing::warn!(device = %by.name, "ending guest management: {why}");
                conn.close(6u32.into(), why.as_bytes());
                return Ok(());
            }
            let Some(asked) = asked else {
                send_control(&mut send, &self.said(None, None)).await?;
                continue;
            };
            let Some(asked) = asked else {
                return Ok(());
            };
            let (made, refused) = match asked {
                Control::GuestInvite {
                    ask,
                    elsewhere,
                    screens,
                } => match self.invite(&by, ask, elsewhere, screens).await {
                    Ok(made) => (Some(made.invite), None),
                    Err(why) => (None, Some(why)),
                },
                Control::GuestAnswer {
                    invite,
                    asker,
                    let_in,
                } => (None, self.answer(&by, invite, asker, let_in).err()),
                Control::GuestGrant {
                    invite,
                    controller,
                    keyboard_mouse,
                    screens,
                } => (
                    None,
                    self.grant(&by, invite, controller, keyboard_mouse, screens)
                        .err(),
                ),
                Control::GuestEnd { invite } => (
                    None,
                    (!self.end(&by, invite)).then(|| "that invite is already over".to_owned()),
                ),
                // With nothing in it: only how the invites stand.
                Control::Guests { .. } => (None, None),
                Control::Bye { .. } => return Ok(()),
                other => anyhow::bail!("unexpected message about guests: {other:?}"),
            };
            // The answer carries the list as it is now, so the change
            // itself is not said twice.
            changed.mark_unchanged();
            send_control(&mut send, &self.said(made, refused)).await?;
        }
    }

    /// The sign's lines for guests: each device asking, with Let In and
    /// Turn Away, and each guest that has the screen open, with its
    /// Keyboard and Mouse and Remove.
    pub fn lines(&self) -> Vec<(String, GuestLine)> {
        let mut lines = Vec::new();
        let seen = self.seen();
        for invite in self.invites.list(now()) {
            let n = invite.invite;
            for asker in &invite.asking {
                lines.push((
                    format!("guest:{n}:ask:{}", asker.id),
                    GuestLine {
                        label: format!("Guest {} Is Asking", asker.name),
                        choices: vec![
                            (format!("guest:{n}:in:{}", asker.id), "Let In".to_owned()),
                            (
                                format!("guest:{n}:away:{}", asker.id),
                                "Turn Away".to_owned(),
                            ),
                        ],
                        asking: true,
                    },
                ));
            }
            if let (Some(name), true) = (&invite.guest, invite.here) {
                let keyboard = if invite.seat.keyboard_mouse {
                    (
                        format!("guest:{n}:hands:off"),
                        "Take Back Keyboard and Mouse".to_owned(),
                    )
                } else {
                    (
                        format!("guest:{n}:hands:on"),
                        "Give Keyboard and Mouse".to_owned(),
                    )
                };
                lines.push((
                    format!("guest:{n}"),
                    GuestLine {
                        label: format!(
                            "{} \u{b7} {}{}",
                            guest_name(name),
                            pace_cli::guests::seat_words(invite.seat),
                            pace_cli::guests::screens_label(&invite.screens, &seen)
                                .map(|words| format!(" \u{b7} {words}"))
                                .unwrap_or_default()
                        ),
                        choices: vec![
                            keyboard,
                            (format!("guest:{n}:remove"), "Remove Guest".to_owned()),
                        ],
                        asking: false,
                    },
                ));
            }
        }
        lines
    }

    /// The person at the computer chose something on a guest's line of
    /// the sign. `id` is the sign's word: what matches nothing does
    /// nothing.
    pub fn chosen(&self, id: &str) {
        let mut parts = id.split(':');
        let (Some("guest"), Some(Ok(invite))) = (parts.next(), parts.next().map(str::parse::<u32>))
        else {
            return;
        };
        let by = By::here();
        let done = match (parts.next(), parts.next()) {
            (Some("in"), Some(asker)) => asker
                .parse()
                .map_err(|_| "no such device".to_owned())
                .and_then(|asker| self.answer(&by, invite, asker, true)),
            (Some("away"), Some(asker)) => asker
                .parse()
                .map_err(|_| "no such device".to_owned())
                .and_then(|asker| self.answer(&by, invite, asker, false)),
            (Some("hands"), Some(to)) => self.grant(&by, invite, None, Some(to == "on"), None),
            (Some("remove"), None) => {
                self.end(&by, invite);
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(why) = done {
            tracing::info!("a choice on the sign did nothing: {why}");
        }
    }
}

/// A guest's session, counted as here until dropped.
pub struct Here {
    guests: Arc<Guests>,
    invite: u32,
    id: usize,
}

impl Drop for Here {
    fn drop(&mut self) {
        self.guests
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(_, conn)| conn.stable_id() != self.id);
        self.guests.invites.here(self.invite, false, now());
        crate::connected::changed();
    }
}
