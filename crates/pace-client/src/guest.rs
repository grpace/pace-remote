//! Being a guest, from the device's side: reading an invite's link,
//! asking to be let in, and what a guest's session says of its seat.
//!
//! A guest needs no fleet. Its device proves the invite's secret to the
//! computer and the computer proves it back (`pace_network::guest`); that
//! proof is all the trust there is, in either direction, and it lasts as
//! long as the invite does.

use crate::{Device, flow::Problem, net};
use pace_network::lock::Locked;
use pace_network::{Identity, NetError, ServerTrust};
use pace_protocol::{
    control::Seat,
    guest::{GuestLink, LinkError, link_start, words},
};
use std::{sync::Arc, time::Duration};

/// How long each place of an invite gets to answer before the next is
/// tried.
pub(crate) const PLACE_PATIENCE: Duration = Duration::from_secs(3);

/// How long a guest that was in keeps trying to get back in: long enough
/// for a computer's restart or update, after which it holds no invite.
pub(crate) const OUT_PATIENCE: Duration = Duration::from_secs(90);

/// What a guest is told when the computer has not let it back in for
/// `OUT_PATIENCE`.
pub(crate) fn not_back_words(computer: &str) -> String {
    words::not_back(computer)
}

/// What a guest's session starts from: the link, read, and the name.
pub(crate) fn ticket(link: &str, name: &str) -> Result<net::Guest, String> {
    let link = GuestLink::parse(link).map_err(|e| sentence(&e.to_string()))?;
    Ok(net::Guest {
        link,
        name: name.to_owned(),
    })
}

use pace_protocol::text::sentence;

/// Words every guest's device says, as a flow shows them.
fn problem(said: words::Said) -> Problem {
    Problem::new(said.title, said.detail)
}

/// What a guest may do at the computer it is visiting, for its Session
/// Bar to say.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GuestSeat {
    /// The guest may use a game controller.
    pub controller: bool,
    /// The guest may use the keyboard and mouse.
    pub keyboard_mouse: bool,
    /// One line for the bar: "Guest · Controller". No time: a visit lasts
    /// until the guest leaves or the owner ends it.
    pub label: String,
    /// What the guest can and cannot do, as a sentence under it.
    pub detail: String,
}

pub(crate) fn seat(seat: Seat) -> GuestSeat {
    GuestSeat {
        controller: seat.controller,
        keyboard_mouse: seat.keyboard_mouse,
        label: words::seat_label(seat),
        detail: words::seat_detail(seat).to_owned(),
    }
}

/// The invite link in what the app was opened with or handed: the page's
/// `https://remote.greg.tech/guest#…` link or the app's own
/// `paceremote://guest/…`, whole. `None` for anything else, a link that
/// opens one of the fleet's own computers included (`crate::quick_link`).
#[uniffi::export]
pub fn guest_link_in(text: String) -> Option<String> {
    let link = link_from(&text);
    GuestLink::parse(link).ok().map(|_| link.to_owned())
}

/// The invite link inside what a person pasted: a message from a friend
/// ("Join me: https://remote.greg.tech/guest#…"), quotes or a full stop
/// around it. What holds no link is given back trimmed.
pub(crate) fn link_from(text: &str) -> &str {
    let text = text.trim();
    let Some((start, _)) = link_start(text) else {
        return text;
    };
    let rest = &text[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '\u{201d}'))
        .unwrap_or(rest.len());
    // A link ends in a digit (`end=…`): what follows it is the sentence's.
    rest[..end].trim_end_matches(|c: char| !c.is_ascii_alphanumeric())
}

/// The pairing code in a `paceremote://pair/…` deep link (e.g. from a system
/// camera scanning an admin device's Add Device QR code). Returns the normalized
/// pairing code, or `None` for any other URL or text.
#[uniffi::export]
pub fn pair_link_in(text: String) -> Option<String> {
    let trimmed = text.trim();
    let prefix = pace_network::join::PAIR_INVITE_PREFIX;
    let body = trimmed
        .get(..prefix.len())
        .filter(|p| p.eq_ignore_ascii_case(prefix))
        .map(|_| &trimmed[prefix.len()..])?;
    pace_network::join::JoinCode::parse(body)
        .ok()
        .map(|c| c.to_string())
}

/// What a field's camera reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ScanKind {
    /// A join code, as a machine waiting to join shows it.
    JoinCode,
    /// A guest's invite link.
    GuestLink,
    /// An admin device's pairing QR (`paceremote://pair/…`) or pairing code.
    PairInvite,
}

/// What a code the camera read puts in a field that takes `takes`: the
/// text to set, or `None` when the code is something else (the camera
/// then says so, in the field's own words, and keeps looking).
#[uniffi::export]
pub fn scan_reads(takes: ScanKind, text: String) -> Option<String> {
    match takes {
        ScanKind::JoinCode => crate::parse_join_code(text).ok(),
        ScanKind::GuestLink => guest_link_in(text),
        ScanKind::PairInvite => pace_network::join::JoinCode::parse_invite(&text)
            .ok()
            .map(|c| c.to_string()),
    }
}

/// A computer that let this device in.
pub(crate) struct Knocked {
    /// The computer's own name for itself.
    pub computer: String,
    /// The link with the place that answered first, for the session.
    pub link: String,
}

/// What is said of text that holds no invite, wherever it was typed or
/// scanned.
pub(crate) const NOT_AN_INVITE: &str = "That isn't an invite";
pub(crate) const NOT_AN_INVITE_TEXT: &str =
    "That isn't a Pace Remote invite. Paste the whole link your friend sent, or scan its QR code.";

/// Why a link is not one to try, before anything is asked of a computer.
pub(crate) fn unusable(link: &str) -> Option<Problem> {
    // When it ends is the computer's to say: a link's `end` is only how
    // long it waits for its first use, and its guest may come back later.
    match GuestLink::parse(link_from(link)) {
        Ok(_) => None,
        Err(LinkError::NotALink) => Some(Problem::new(NOT_AN_INVITE, NOT_AN_INVITE_TEXT)),
        Err(LinkError::Damaged) => Some(problem(words::damaged())),
    }
}

/// Asks the computer of `link` to let this device in as `name`, at each
/// place the link names until one answers. `waiting` is called when the
/// computer says a person is being asked. Returns when it is let in.
pub(crate) async fn knock(
    device: &Arc<Device>,
    link: &str,
    name: &str,
    mut waiting: impl FnMut(),
) -> Result<Knocked, Problem> {
    let link = link_from(link);
    let parsed = match GuestLink::parse(link) {
        Ok(parsed) => parsed,
        Err(_) => {
            return Err(
                unusable(link).unwrap_or_else(|| Problem::new(NOT_AN_INVITE, NOT_AN_INVITE_TEXT))
            );
        }
    };
    let identity: Arc<Identity> = device.identity();
    // Which Tailscale this device uses, for a tailnet address.
    pace_network::tailnet::choose_lately(device.fleet_dir().path()).await;
    for (i, place) in parsed.at.iter().enumerate() {
        let connected = tokio::time::timeout(
            PLACE_PATIENCE,
            pace_network::connect(*place, &identity, ServerTrust::FirstUse),
        )
        .await;
        // Nothing there, or nothing that speaks: the next place.
        let Ok(Ok(session)) = connected else {
            continue;
        };
        let own = identity.fingerprint();
        let asked = pace_network::guest::knock(
            &session.conn,
            &parsed,
            own,
            session.peer,
            name,
            &mut waiting,
        )
        .await;
        // The session connects again by itself, as the device the invite
        // now knows.
        session.conn.close(0u32.into(), b"done");
        return match asked {
            Ok(welcome) => {
                let mut link = parsed.clone();
                link.at.swap(0, i);
                // Its name, as it wrote it, wherever a message starts with it.
                pace_protocol::text::know_names([welcome.name.as_str()]);
                Ok(Knocked {
                    computer: welcome.name,
                    link: link.to_text(),
                })
            }
            Err(NetError::Refused(reason)) => Err(problem(words::not_let_in(&reason))),
            Err(NetError::Fleet(reason)) => Err(problem(words::not_the_one(&reason))),
            Err(NetError::Lost(e)) => Err(match pace_network::explain(e, own) {
                // A computer's own port, where only its fleet is heard:
                // not where an invite leads, and not the one that made it.
                NetError::KeyRefused(_) => Problem::new(
                    "That computer isn't taking guests there",
                    "It refused this device. An invite opens only the computer that made it, at \
                     the address in its link. Ask for the link again.",
                ),
                e => problem(words::connection_lost(&e.to_string())),
            }),
            Err(e) => Err(Problem::new("That didn't work", sentence(&e.to_string()))),
        };
    }
    Err(problem(words::no_answer()))
}

/// What a guest's device shows once its visit is over (brand/README.md,
/// "Guests"): never the setup of a fleet it never asked for.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VisitEnded {
    /// The page's title.
    pub title: String,
    /// What happened, and what is possible now.
    pub detail: String,
    /// The invite has time left: offer Join Again, which walks Join as a
    /// Guest with the same link (the computer says if it was ended).
    pub join_again: bool,
}

/// The words for a guest whose visit to `computer` ended, the invite at
/// `link`: `ended` is how its session ended (`None` when the guest left).
/// Join Again is offered for the while the computer waits for a guest
/// that left ([`AWAY_SECS`]), unless something says the invite stopped
/// working: a guest its owner removed, or whose invite was
/// ended, is told so, never sent back to a door that is shut.
#[uniffi::export]
pub fn guest_visit_ended(
    link: String,
    computer: String,
    ended: Option<crate::EndKind>,
    said: String,
) -> VisitEnded {
    use crate::EndKind;
    // The link's own end is only how long it waited to be first used.
    let _ = link;
    let end = match ended {
        // The computer said no: removed, the invite ended, everyone
        // disconnected.
        Some(EndKind::Refused) => words::VisitEnd::Refused,
        // Kept out after a restart, or anything else the session said:
        // its own words, which say why.
        Some(EndKind::Unreachable | EndKind::Other | EndKind::NotInFleet) if !said.is_empty() => {
            words::VisitEnd::Said(&said)
        }
        // It left, or lost the connection: the invite waits a while.
        _ => words::VisitEnd::Left,
    };
    let (said, join_again) = words::visit_ended(&computer, end);
    VisitEnded {
        title: said.title,
        detail: said.detail,
        join_again,
    }
}

/// The same words as a notice, for a device with a fleet of its own,
/// which goes on with its pages when a visit ends: Join Again on it while
/// the invite has time left.
#[uniffi::export]
pub fn guest_visit_notice(
    link: String,
    computer: String,
    ended: Option<crate::EndKind>,
    said: String,
) -> crate::flow::KitNotice {
    let ended = guest_visit_ended(link.clone(), computer, ended, said);
    crate::flow::KitNotice {
        // A visit the guest left, with time to come back, ends quietly;
        // one the owner ended, or that could not go on, is something to
        // read.
        tone: if ended.join_again {
            crate::flow::Tone::Good
        } else {
            crate::flow::Tone::Warning
        },
        ms: crate::kit::notice_ms(ended.title.clone(), ended.detail.clone()),
        title: ended.title,
        detail: ended.detail,
        key: String::new(),
        action: ended.join_again.then(|| crate::flows::FlowEntry {
            flow: crate::FlowKind::JoinAsGuest { link },
            label: words::JOIN_AGAIN.into(),
            enabled: true,
            why: String::new(),
            danger: false,
            checked: None,
        }),
        answers: Vec::new(),
    }
}

/// What Share sends with an invite: who it lets the guest watch, then
/// the link, so the message reads as an invitation, not a code. The link
/// is a web page's: opened where Pace Remote isn't installed, it says
/// where to get it, so the message needn't.
#[uniffi::export]
pub fn invite_share_text(link: String, computer: String) -> String {
    let computer = pace_protocol::text::shown(&computer).into_owned();
    let whose = if computer.is_empty() {
        "my computer".to_owned()
    } else {
        computer
    };
    format!(
        "You're invited to watch {whose} with Pace Remote. Open this link on your phone, tablet \
         or computer: {link}"
    )
}

/// The chip beside a computer's name in the Session Bar while guests are
/// watching it, for its owner: "Guest Watching", "2 Guests Watching", and
/// while what the computer shows leaves one with nothing to see, "Guest
/// Sees Nothing" or "1 of 2 Guests Sees Nothing". Empty while none is.
#[uniffi::export]
pub fn guest_chip(others: Vec<crate::OtherDevice>) -> String {
    let guests = others.iter().filter(|o| o.guest).count();
    let blank = others.iter().filter(|o| o.guest && o.sees_nothing).count();
    match (guests, blank) {
        (0, _) => String::new(),
        (1, 0) => "Guest Watching".into(),
        (1, _) => "Guest Sees Nothing".into(),
        (n, 0) => format!("{n} Guests Watching"),
        (n, 1) => format!("1 of {n} Guests Sees Nothing"),
        (n, b) => format!("{b} of {n} Guests See Nothing"),
    }
}

/// What puts right a guest that sees nothing (`GuestBlank::fix`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum GuestFix {
    /// Show this monitor, the one the guest may see, as the Monitors menu
    /// would.
    ShowMonitor {
        /// The monitor's id.
        id: String,
    },
    /// Turn off One Screen, as the Monitors menu would.
    OneScreenOff,
    /// Open Invite a Guest for the computer, to choose what they see.
    ChooseScreens,
}

/// A guest went from seeing the picture to seeing nothing, for its owner's
/// Session Bar to say once, in a notice with what puts it right.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GuestBlank {
    /// The notice's title: "Sam sees nothing now".
    pub title: String,
    /// Why.
    pub detail: String,
    /// What puts it right.
    pub fix: GuestFix,
    /// Its button: "Show Monitor 1", "Turn Off One Screen", "Choose What
    /// Sam Sees…".
    pub fix_label: String,
}

/// What the owner is told when the guest `name` (its own word) went from
/// seeing the picture to seeing nothing: `screen` and `id` are the monitor
/// it may see, as the owner's devices name it.
pub(crate) fn blank_words(
    name: &str,
    screen: &str,
    id: Option<&str>,
    computer: &str,
    why: pace_protocol::control::GuestUnseen,
) -> GuestBlank {
    use pace_protocol::control::GuestUnseen;
    let choose = || {
        (
            GuestFix::ChooseScreens,
            "Choose What They See\u{2026}".into(),
        )
    };
    let (fix, fix_label) = match (why, id) {
        (GuestUnseen::Elsewhere, Some(id)) if !screen.is_empty() => (
            GuestFix::ShowMonitor { id: id.to_owned() },
            format!("Show {screen}"),
        ),
        (GuestUnseen::OneScreen, _) => (GuestFix::OneScreenOff, "Turn Off One Screen".into()),
        _ => choose(),
    };
    let name = format!("Guest {name}");
    GuestBlank {
        title: format!("{name} sees nothing now"),
        detail: unseen_words(&name, screen, computer, why),
        fix,
        fix_label,
    }
}

/// The key of the notice that says `asker` is knocking on `computer`: the
/// same whichever part of the app heard it, so one takes the other's place.
pub(crate) fn knock_key(computer: &str, asker: u32) -> String {
    format!("{}{asker}", knock_prefix(computer))
}

/// What every knock notice's key for `computer` starts with.
fn knock_prefix(computer: &str) -> String {
    format!("guest-asking:{}:", computer.to_lowercase())
}

/// The notice that says a device is knocking on `computer`, with the way
/// to answer: Invite a Guest for it, and `answers` for the system's own
/// notification, pressed on the flow that said it.
pub(crate) fn knock_notice(
    device: &Device,
    computer: &str,
    asker: &pace_protocol::control::Asker,
    answers: Vec<crate::flow::NoticeAnswer>,
) -> crate::flow::KitNotice {
    let shown = device.shown_name(computer.to_owned());
    let mut notice = crate::kit::needs_you(
        format!("{} wants to come in", asker.name),
        format!("They'd watch {shown} as your guest. Let them in only if you know them."),
        knock_key(computer, asker.id),
        crate::flows::FlowEntry {
            flow: crate::FlowKind::InviteGuest {
                computer: computer.to_owned(),
            },
            label: "Let In or Turn Away…".into(),
            enabled: true,
            why: String::new(),
            danger: false,
            checked: None,
        },
    );
    notice.answers = answers;
    notice
}

/// The knocks this device says, so each is said once and taken back the
/// moment it is answered anywhere or its guest gives up.
///
/// Every knock notice is said by an Invite a Guest flow, which holds a
/// stream to its computer and hears the answer as it happens. A check of
/// the fleet's computers (`HostServices::asking`) that hears a knock with
/// no such flow here asks the app to keep one listening for it
/// (`Effect::Listen`), so every running device of the owner's hears a
/// knock, and a phone coming back to the front hears one still waiting.
#[derive(Default)]
pub(crate) struct Knocks {
    /// The keys of the knock notices said here and not yet taken back.
    said: Vec<String>,
    /// Computers with an Invite a Guest open here, in sight or listening
    /// with its sheet closed, each as many times as it is open: it says
    /// their knocks itself.
    covered: Vec<String>,
    /// Computers a check asked the app to listen for (`Effect::Listen`),
    /// until that flow starts.
    called: Vec<String>,
    /// What the checks found since the app last asked.
    effects: Vec<crate::flow::Effect>,
}

impl Device {
    /// An Invite a Guest for `computer` opened here (`true`) or closed.
    /// Opening, whether a check asked for it to hear a knock (it then
    /// listens only while someone asks).
    pub(crate) fn invite_open(&self, computer: &str, open: bool) -> bool {
        let mut knocks = self.knocks.locked();
        let computer = computer.to_lowercase();
        if open {
            knocks.covered.push(computer.clone());
            let called = knocks.called.iter().position(|c| *c == computer);
            called.map(|at| knocks.called.remove(at)).is_some()
        } else {
            if let Some(at) = knocks.covered.iter().position(|c| *c == computer) {
                knocks.covered.remove(at);
            }
            false
        }
    }

    /// A knock notice with this key was said.
    pub(crate) fn knock_said(&self, key: String) {
        let mut knocks = self.knocks.locked();
        if !knocks.said.contains(&key) {
            knocks.said.push(key);
        }
    }

    /// The knock notices for `computer` to take back now: each whose asker
    /// isn't in `asking`, or every one of them when `all` (a sheet showing
    /// who asks says it itself). They are no longer counted as said.
    pub(crate) fn knocks_gone(&self, computer: &str, asking: &[u32], all: bool) -> Vec<String> {
        let prefix = knock_prefix(computer);
        let mut knocks = self.knocks.locked();
        let gone: Vec<String> = knocks
            .said
            .iter()
            .filter(|k| {
                k.strip_prefix(&prefix)
                    .and_then(|id| id.parse::<u32>().ok())
                    .is_some_and(|id| all || !asking.contains(&id))
            })
            .cloned()
            .collect();
        knocks.said.retain(|k| !gone.contains(k));
        gone
    }

    /// `computer` answered a check, with these devices asking to be let
    /// in as guests: a notice said here of one no longer asking is taken
    /// back, and with someone asking and no Invite a Guest open here for
    /// it, the app is asked to keep one listening, which says the knock.
    pub fn heard_knocks(&self, computer: &str, asking: &[pace_protocol::control::Asker]) {
        let ids: Vec<u32> = asking.iter().map(|a| a.id).collect();
        let gone = self.knocks_gone(computer, &ids, false);
        // On the computer itself its own connected sign asks, as a
        // notification of the system's.
        let here = self.desk.is_some() && self.fleet_name().eq_ignore_ascii_case(computer);
        let mut knocks = self.knocks.locked();
        knocks.effects.extend(
            gone.into_iter()
                .map(|key| crate::flow::Effect::Withdraw { key }),
        );
        let name = computer.to_lowercase();
        if asking.is_empty()
            || here
            || knocks.covered.contains(&name)
            || knocks.called.contains(&name)
        {
            return;
        }
        knocks.called.push(name);
        knocks.effects.push(crate::flow::Effect::Listen {
            flow: crate::FlowKind::InviteGuest {
                computer: computer.to_owned(),
            },
        });
    }
}

#[uniffi::export]
impl Device {
    /// What the last checks of the fleet's computers heard of guests
    /// knocking (`Device::check_hosts`): a flow to keep listening for a
    /// knock no flow here hears yet, and the withdrawal of a notice whose
    /// knock is over. Ask after each check, and do each as a flow's
    /// effect.
    pub fn knocks_heard(&self) -> Vec<crate::flow::Effect> {
        std::mem::take(&mut self.knocks.locked().effects)
    }
}

/// What a guest of one monitor that is sent nothing now is told to its
/// owner, and what puts it right: `screen` is the monitor it may see, as
/// the owner's devices name it. One sentence, the same in the Session
/// Bar's notice and under the guest in Invite a Guest.
pub(crate) fn unseen_words(
    name: &str,
    screen: &str,
    computer: &str,
    why: pace_protocol::control::GuestUnseen,
) -> String {
    use pace_protocol::control::GuestUnseen;
    let screen = if screen.is_empty() {
        "their one screen"
    } else {
        screen
    };
    match why {
        GuestUnseen::Elsewhere => {
            format!("{computer} is showing another screen, and {name} may see only {screen}.")
        }
        GuestUnseen::OneScreen => format!(
            "One Screen put every window on one screen, so {name}, who may see only {screen}, \
             is shown none."
        ),
        GuestUnseen::Gone => {
            format!("{screen}, the only screen {name} may see, isn't connected to {computer}.")
        }
    }
}

/// What a phone says while it keeps listening for someone to use an
/// invite that asks first, its app out of sight (Android's ongoing
/// notification): a title and a line. `computers` are the computers whose
/// invites it listens for, as the app shows them.
#[uniffi::export]
pub fn invite_listening_words(computers: Vec<String>) -> Vec<String> {
    let whose = match computers.as_slice() {
        [one] => one.clone(),
        _ => "your computers".to_owned(),
    };
    vec![
        "Waiting for Your Guest".to_owned(),
        format!("You're asked here when someone uses your invite to {whose}."),
    ]
}
