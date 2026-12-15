//! Guests: inviting one to a computer of the fleet and looking after it
//! (Invite a Guest), and being one (Join as a Guest).
//!
//! A guest is one device outside the fleet, let in to one computer by a
//! link for as long as its owner lets it stay. The computer keeps the invite and decides who it
//! lets in (`pace_network::guest`); Invite a Guest is a window on what it
//! says, kept open for as long as the flow is, so a device asking to come
//! in shows here the moment it asks. Join as a Guest is the other end:
//! it needs no fleet, only the link and a name to give.

use crate::{
    Device,
    flow::{
        Block, ButtonRole, CodeLook, Effect, Field, FieldKind, Flow, FlowButton, LampKind, Out,
        Problem, RadioOption, Scan, Screen, Steps, Toggle, Tone,
    },
    guest::{self, ScanKind},
    permissions::{Found, Grant},
    runtime,
};
use pace_cli::guests::{Said, elsewhere_words, screens_sentence, seat_words, time_left};
use pace_protocol::{
    control::{Control, GuestScreens, InviteState},
    guest::words,
    monitor::Monitor,
};
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc;

struct Invite {
    computer: String,
    /// True when inviting a guest to this computer itself (on a desktop).
    here: bool,
    /// Sharing is off on this computer: offer a one-click Turn On Sharing
    /// and Create Invite button instead of asking if this computer is on.
    sharing_off: bool,
    /// Turning on sharing on this computer before opening the invite stream.
    starting_share: bool,
    ask: bool,
    /// The next invite is for someone elsewhere on the internet: the
    /// computer's router is asked to open the guest port for it.
    elsewhere: bool,
    /// Which of the computer's screens the next invite's guest sees, as
    /// the person chose. Nothing is chosen for them on a computer with
    /// more than one monitor: a guest shown the wrong one sees what it was
    /// never meant to, so the link is made only once they say which.
    screens: Option<GuestScreens>,
    /// The computer's monitors as it last listed them, in screen order:
    /// empty while it has listed none since it started.
    monitors: Vec<Monitor>,
    /// What the computer last said of its invites; `None` until it has.
    invites: Option<Vec<InviteState>>,
    /// Requests to the computer. One asked while the stream to it is
    /// down waits, and is sent once it opens again: a notification's Let
    /// In answered as the app comes back is not lost.
    asks: Option<mpsc::UnboundedSender<Control>>,
    /// The stream to the computer is open now.
    up: bool,
    /// The work that keeps the stream open is running (`Invite::reach`).
    keeping: bool,
    /// Tells that work to try again now, not after its pause: the sheet
    /// came back in sight, or the person pressed Try Again.
    nudge: Arc<tokio::sync::Notify>,
    /// Times the stream failed to open since it last did.
    tries: u32,
    /// A request is on its way.
    busy: bool,
    problem: Option<Problem>,
    /// The guest whose Keyboard and Mouse was switched on, waiting for
    /// its person to read what that means and say yes.
    giving: Option<u32>,
    /// The guest about to be removed, asked first.
    removing: Option<u32>,
    /// New Invite's choices are open while an invite is already out.
    another: bool,
    /// Its sheet is closed while the app keeps it listening: a knock is
    /// said in a notice. While the sheet shows, its banner is enough.
    hidden: bool,
    /// Started for a knock a check heard (`Effect::Listen`), never shown:
    /// it listens only while someone asks.
    heard: bool,
    /// What this device is called in a sentence ("phone", "iPad"), for
    /// how long it hears a knock.
    called: String,
    /// It said its computer's knocks itself until it closed
    /// (`Device::invite_open`).
    open: bool,
}

/// The longest pause between tries to open the stream again.
const RETRY_MAX: Duration = Duration::from_secs(10);

/// How long a stream to the computer stays open to count as one that
/// dropped, opened again at once, rather than one that failed.
const HELD: Duration = Duration::from_secs(5);

pub(super) fn invite(device: Arc<Device>, computer: String) -> Arc<Flow> {
    let here = device.desk.is_some() && device.fleet_name().eq_ignore_ascii_case(&computer);
    // While it is open it says this computer's knocks itself.
    let heard = device.invite_open(&computer, true);
    let called = device.called().0;
    Flow::begin(
        device,
        Invite {
            computer,
            here,
            sharing_off: false,
            starting_share: false,
            ask: true,
            elsewhere: false,
            screens: None,
            monitors: Vec::new(),
            invites: None,
            asks: None,
            up: false,
            keeping: false,
            nudge: Arc::new(tokio::sync::Notify::new()),
            tries: 0,
            busy: false,
            problem: None,
            giving: None,
            removing: None,
            another: false,
            hidden: heard,
            heard,
            called,
            open: true,
        },
        |me, out| {
            me.reach(out, Duration::ZERO);
            redraw_when_measured(out);
        },
    )
}

impl Invite {
    /// Says in a notice that `asker` wants to come in, with the way to
    /// answer: for a sheet the person can't see. The system's own
    /// notification of it may answer here, with this flow's own Let In
    /// and Turn Away.
    fn say_knock(&self, n: u32, asker: &pace_protocol::control::Asker, out: &mut Out<Self>) {
        let answers = vec![
            crate::flow::NoticeAnswer {
                id: format!("in:{n}:{}", asker.id),
                label: "Let In".into(),
                unlocks: true,
            },
            crate::flow::NoticeAnswer {
                id: format!("away:{n}:{}", asker.id),
                label: "Turn Away".into(),
                unlocks: false,
            },
        ];
        let notice = guest::knock_notice(&out.device, &self.computer, asker, answers);
        out.device.knock_said(notice.key.clone());
        out.effect(Effect::Notify { notice });
    }

    /// Takes back the knock notices said here for this computer whose
    /// asker isn't asking now, or all of them when `all`.
    fn take_back(&self, all: bool, out: &mut Out<Self>) {
        let asking: Vec<u32> = self
            .invites
            .iter()
            .flatten()
            .flat_map(|i| i.asking.iter().map(|a| a.id))
            .collect();
        for key in out.device.knocks_gone(&self.computer, &asking, all) {
            out.effect(Effect::Withdraw { key });
        }
    }

    /// Opens the stream to the computer and keeps it open for as long as
    /// the flow is: a stream that drops (the network changed, a phone's
    /// app was suspended) opens again by itself. `patience`: how long
    /// tries that fail say nothing (a host that is only starting).
    fn reach(&mut self, out: &mut Out<Self>, patience: Duration) {
        if self.keeping {
            self.nudge.notify_one();
            return;
        }
        self.keeping = true;
        self.problem = None;
        self.sharing_off = false;
        let (asks, mut asked) = mpsc::unbounded_channel::<Control>();
        self.asks = Some(asks);
        let (computer, here, nudge) = (self.computer.clone(), self.here, self.nudge.clone());
        out.work(move |device, later| {
            let started = std::time::Instant::now();
            let mut pause = Duration::ZERO;
            loop {
                let mut opened = None;
                let lost = runtime().block_on(async {
                    let (desk, first) =
                        pace_cli::guests::open(&device.paths(), Some(&computer), device.resolver())
                            .await?;
                    opened = Some(std::time::Instant::now());
                    later.then(move |me, out| {
                        me.up = true;
                        me.tries = 0;
                        me.problem = None;
                        me.starting_share = false;
                        me.heard(first, out);
                    });
                    let (mut asks, mut hears) = desk.split();
                    let hearing = async {
                        loop {
                            let said = hears.next().await?;
                            later.then(|me, out| me.heard(said, out));
                        }
                        #[allow(unreachable_code)]
                        anyhow::Ok(())
                    };
                    let asking = async {
                        // The flow closing closes its end: nothing is lost.
                        while let Some(request) = asked.recv().await {
                            asks.send(&request).await?;
                        }
                        asks.close();
                        anyhow::Ok(())
                    };
                    tokio::select! {
                        r = hearing => r,
                        r = asking => r,
                    }
                });
                if !later.alive() {
                    return;
                }
                let e = lost
                    .err()
                    .unwrap_or_else(|| anyhow::anyhow!("the stream closed"));
                // Open a while, then dropped: opened again at once and
                // quietly. One the computer closes as soon as it opens
                // (this device may no longer manage its guests) is a
                // failure, said, and tried again more slowly.
                let held = opened.is_some_and(|at| at.elapsed() >= HELD);
                let opened = opened.is_some();
                // Sharing is off on this computer: what to do is turn it
                // on, not wait for it.
                let local_off = here
                    && !opened
                    && started.elapsed() >= patience
                    && device.desk.as_ref().is_some_and(|desk| {
                        let facts = desk.host().facts();
                        facts.running.is_none() && facts.demo != Some(true)
                    });
                let problem = device.problem(format!("Couldn't reach {computer}"), &e);
                let quiet = started.elapsed() < patience;
                // What was asked meanwhile waits for the stream to open.
                let waiting = !asked.is_empty();
                later.then(move |me, _| {
                    me.up = false;
                    me.busy = waiting;
                    if local_off {
                        me.keeping = false;
                        me.starting_share = false;
                        me.sharing_off = true;
                        // Its invites showing, nothing tries again by
                        // itself: said, with Try Again.
                        me.problem = me.invites.is_some().then_some(problem);
                    } else if !held {
                        // Open again after it dropped: said only once a
                        // try fails, and tried again meanwhile.
                        me.tries += 1;
                        if !quiet {
                            me.starting_share = false;
                            me.problem = Some(problem);
                        }
                    }
                });
                if local_off {
                    return;
                }
                // A stream that was open tries again at once; one that
                // won't open waits longer each time, up to RETRY_MAX.
                pause = match (held, quiet) {
                    (true, _) => Duration::ZERO,
                    (false, true) => Duration::from_millis(250),
                    (false, false) => (pause * 2).clamp(Duration::from_secs(1), RETRY_MAX),
                };
                runtime().block_on(async {
                    tokio::select! {
                        () = tokio::time::sleep(pause) => {}
                        () = nudge.notified() => {}
                    }
                });
                if !later.alive() {
                    return;
                }
            }
        });
    }

    fn start_sharing_and_reach(&mut self, out: &mut Out<Self>) {
        if self.starting_share {
            return;
        }
        self.starting_share = true;
        self.problem = None;
        out.work(move |device, later| {
            let Some(desk) = device.desk.clone() else {
                return;
            };
            let host = desk.host();
            let _ = host.change(crate::native::HostChange::LocalNetworkIfNoTailnet);
            if let Err(failed) = host.change(crate::native::HostChange::Start) {
                let detail = match failed {
                    crate::native::HostFailed::NotApproved => {
                        "Administrator approval was canceled.".to_owned()
                    }
                    crate::native::HostFailed::NoPrompt { why, .. } => device.sentence(&why),
                    crate::native::HostFailed::NoProgram(why)
                    | crate::native::HostFailed::Said(why) => device.sentence(&why),
                };
                let problem = Problem::new("Couldn't turn on sharing", detail);
                later.then(move |me, _| {
                    me.starting_share = false;
                    me.problem = Some(problem);
                });
                return;
            }
            host.check_again();
            // A host that only started takes a moment to listen: its
            // first tries fail quietly.
            later.then(|me, out| {
                out.effect(Effect::Reload);
                me.reach(out, Duration::from_secs(6));
            });
        });
    }

    fn heard(&mut self, said: Said, out: &mut Out<Self>) {
        self.busy = false;
        if let Some(why) = said.refused {
            self.problem = Some(Problem::new(
                "That didn't happen",
                out.device.sentence(&why),
            ));
        }
        // Someone new is asking. While the sheet shows it, its banner is
        // enough: a new question comes into view where it is. With the
        // sheet closed and the app listening, it is said in a notice. The
        // first word from the computer to a sheet opened to answer them is
        // not news; to a flow kept without its sheet, it is.
        let before: Vec<u32> = self
            .invites
            .iter()
            .flatten()
            .flat_map(|i| i.asking.iter().map(|a| a.id))
            .collect();
        if self.hidden {
            for invite in &said.invites {
                for asker in &invite.asking {
                    if !before.contains(&asker.id) {
                        self.say_knock(invite.invite, asker, out);
                    }
                }
            }
        }
        if self
            .giving
            .is_some_and(|n| !said.invites.iter().any(|i| i.invite == n))
        {
            self.giving = None;
        }
        if self
            .removing
            .is_some_and(|n| !said.invites.iter().any(|i| i.invite == n))
        {
            self.removing = None;
        }
        let had = self.invites.as_ref().map_or(0, Vec::len);
        if said.invites.len() > had {
            self.another = false;
        }
        // The choice for the next invite stays on a monitor still there;
        // one that went is chosen again, never guessed.
        if let Some(GuestScreens::Monitor(id)) = &self.screens
            && !said.monitors.iter().any(|m| m.id == *id)
        {
            self.screens = None;
        }
        // Named as every viewer names them ("Monitor 2" for a port's name).
        self.monitors = said.monitors;
        for (i, m) in self.monitors.iter_mut().enumerate() {
            m.name = crate::monitors::shown_name(&m.name, i);
        }
        self.invites = Some(said.invites);
        // A knock answered anywhere, or given up: its notice goes, here
        // and in the system's notifications, whichever part of the app
        // said it. A sheet in sight says who asks itself.
        self.take_back(!self.hidden, out);
    }

    /// The choice of which screens a guest sees, as radio rows: each
    /// monitor by the name its viewers see, with where it stands and its
    /// size, and "main" only where the computer calls it so; then All
    /// Screens. `key` is `new` for the next invite, or an invite's number.
    /// `None` for a computer with one monitor, where there is nothing to
    /// choose. A computer that didn't list its monitors offers All Screens
    /// alone: which one a guest sees is never guessed.
    fn screens_choice(&self, key: &str, chosen: Option<&GuestScreens>) -> Option<Block> {
        let option = |value: String, label: String, detail: String| RadioOption {
            id: format!("screens:{key}:{value}"),
            label,
            detail,
            badge: String::new(),
            enabled: self.can_ask(),
        };
        if self.monitors.len() == 1 {
            return None;
        }
        let mut options: Vec<RadioOption> = (0..self.monitors.len())
            .map(|i| {
                let m = &self.monitors[i];
                option(
                    format!("m={}", m.id),
                    m.name.clone(),
                    pace_cli::guests::which_words(&self.monitors, i),
                )
            })
            .collect();
        options.push(option(
            "all".into(),
            "All Screens".into(),
            "Every monitor, whichever the computer shows.".into(),
        ));
        let selected = match chosen {
            // Not chosen yet: nothing is marked.
            None => return Some(self.radio(key, String::new(), options)),
            Some(GuestScreens::All) => "all".to_owned(),
            Some(GuestScreens::Main) => match pace_network::guest::main_of(&self.monitors) {
                Some(main) => format!("m={}", main.id),
                None => String::new(),
            },
            Some(GuestScreens::Monitor(id)) => format!("m={id}"),
        };
        let selected = if selected.is_empty() {
            String::new()
        } else {
            format!("screens:{key}:{selected}")
        };
        Some(self.radio(key, selected, options))
    }

    fn radio(&self, key: &str, selected: String, options: Vec<RadioOption>) -> Block {
        Block::RadioGroup {
            id: format!("guest-screens:{key}"),
            selected,
            options,
        }
    }

    /// What the next invite's guest sees: what the person chose, or the
    /// one monitor there is. `None` while a computer with more than one
    /// is waiting for them to say which.
    fn new_screens(&self) -> Option<GuestScreens> {
        match &self.screens {
            Some(chosen) => Some(chosen.clone()),
            None if self.monitors.len() == 1 => Some(GuestScreens::Main),
            None => None,
        }
    }

    /// Sends `request` to the computer; while the stream is down it waits
    /// for the stream to open again, which is tried now.
    fn ask(&mut self, request: Control) {
        if let Some(asks) = &self.asks
            && asks.send(request).is_ok()
        {
            self.busy = true;
            self.problem = None;
            if !self.up {
                self.nudge.notify_one();
            }
        }
    }

    /// Whether the screen's requests can be pressed: the stream is open
    /// and nothing is on its way.
    fn can_ask(&self) -> bool {
        self.up && !self.busy
    }

    /// One invite's part of the screen. `notifications`: how this app's
    /// own stand, where it has them to ask for (a phone).
    fn invite_blocks(
        &self,
        invite: &InviteState,
        computer: &str,
        notifications: Option<Found>,
        blocks: &mut Vec<Block>,
    ) {
        let n = invite.invite;
        if let Some(words) = elsewhere_words(invite, computer) {
            blocks.push(Block::Banner {
                tone: if words.reaches {
                    Tone::Good
                } else {
                    Tone::Warning
                },
                title: words.title.to_owned(),
                text: words.text,
                buttons: Vec::new(),
            });
        }
        match &invite.guest {
            // Nobody has used it: the link to hand over.
            None => {
                // A knock reaches a phone whose app is out of sight only
                // as a notification: said while that can't happen.
                if invite.ask
                    && let Some(fix) = match notifications {
                        Some(Found::NotAsked) => {
                            Some(FlowButton::secondary("notify-ask", "Allow Notifications…"))
                        }
                        Some(Found::Missing) => {
                            Some(FlowButton::secondary("notify-settings", "Open Settings"))
                        }
                        _ => None,
                    }
                {
                    blocks.push(Block::banner_with(
                        Tone::Warning,
                        "Notifications are off",
                        format!(
                            "You won't hear your guest ask while Pace Remote is out of sight. \
                             You're still asked at {computer}."
                        ),
                        [fix],
                    ));
                }
                blocks.push(Block::heading("Invite Link"));
                blocks.push(Block::code(&invite.link, CodeLook::Link));
                blocks.push(Block::small(format!(
                    "Send it to your guest, or let them scan it. Without Pace Remote, it shows \
                     them where to get it. Use within {}. Lets one device watch {} until you \
                     end it or they leave. {}",
                    time_left(invite.ends.unwrap_or_default()),
                    screens_sentence(&invite.screens, &self.monitors, computer),
                    if invite.ask {
                        knock_heard(computer, &self.called)
                    } else {
                        "The first device to use it comes in without asking.".to_owned()
                    }
                )));
                if let Some(choice) = self.screens_choice(&n.to_string(), Some(&invite.screens)) {
                    blocks.push(Block::heading("Screens They See"));
                    blocks.push(choice);
                }
                blocks.push(Block::button(
                    FlowButton::new(&format!("end:{n}"), "End Invite", ButtonRole::Quiet),
                    "The link stops working.",
                ));
            }
            Some(name) => {
                // Here, and sent nothing of what the computer shows: said
                // where the owner looks, with what puts it right.
                if let (true, Some(why)) = (invite.here, invite.unseen) {
                    let screen = invite
                        .screens
                        .monitor()
                        .and_then(|id| pace_cli::guests::monitor_name(&self.monitors, id))
                        .unwrap_or_default();
                    blocks.push(Block::Status {
                        name: format!("Guest: {name}"),
                        lamp: LampKind::Warning,
                        word: "Sees Nothing".into(),
                        text: format!(
                            "{} {}",
                            guest::unseen_words(name, screen, computer, why),
                            match why {
                                pace_protocol::control::GuestUnseen::Elsewhere => format!(
                                    "Show it from {computer}'s Monitors menu, or choose below \
                                     what they see."
                                ),
                                pace_protocol::control::GuestUnseen::OneScreen => format!(
                                    "Turn off One Screen from {computer}'s Monitors menu, or \
                                     choose below what they see."
                                ),
                                pace_protocol::control::GuestUnseen::Gone => {
                                    "Choose below what they see.".to_owned()
                                }
                            }
                        ),
                        working: false,
                    });
                } else {
                    blocks.push(Block::Status {
                        name: format!("Guest: {name}"),
                        lamp: if invite.here {
                            LampKind::Live
                        } else {
                            LampKind::Idle
                        },
                        word: if invite.here { "Here Now" } else { "Not Here" }.into(),
                        text: format!(
                            "{}{}. Sees {} and hears it; never its clipboard, files or your other \
                         computers.",
                            seat_words(invite.seat),
                            // Here: no end to show. Gone: how long the invite
                            // waits for them.
                            match (invite.here, invite.ends) {
                                (false, Some(ends)) => format!(
                                    " \u{b7} the invite ends in {} unless they come back",
                                    time_left(ends)
                                ),
                                _ => String::new(),
                            },
                            screens_sentence(&invite.screens, &self.monitors, computer)
                        ),
                        working: false,
                    });
                }
                if let Some(choice) = self.screens_choice(&n.to_string(), Some(&invite.screens)) {
                    blocks.push(Block::heading("Screens They See"));
                    blocks.push(choice);
                }
                blocks.push(
                    Toggle::switch(&format!("pad:{n}"), "Controller", invite.seat.controller)
                        .detail("One game controller, without its Guide button.")
                        .enabled(self.can_ask())
                        .block(),
                );
                blocks.push(
                    Toggle::switch(
                        &format!("hands:{n}"),
                        "Keyboard and Mouse",
                        invite.seat.keyboard_mouse || self.giving == Some(n),
                    )
                    .detail(if invite.seat.keyboard_mouse {
                        format!("On: this guest types and clicks on {computer}, as you would.")
                    } else {
                        format!("Off: this guest can't type or click on {computer}.")
                    })
                    .enabled(self.can_ask())
                    .pending(self.giving == Some(n))
                    .block(),
                );
                if self.giving == Some(n) {
                    blocks.push(Block::banner_with(
                        Tone::Warning,
                        format!("Give {name} the Keyboard and Mouse?"),
                        format!(
                            "They can use {computer} as you would: its files, a terminal, and \
                             your other computers from it. You can take this back anytime."
                        ),
                        [
                            FlowButton::primary(&format!("give:{n}"), "Give Keyboard and Mouse"),
                            FlowButton::secondary("keep", "Not Now"),
                        ],
                    ));
                }
                if self.removing == Some(n) {
                    blocks.push(Block::banner_with(
                        Tone::Danger,
                        format!("Remove {name}?"),
                        "Their session ends and the link stops working.",
                        [
                            FlowButton::danger(&format!("removed:{n}"), "Remove Guest"),
                            FlowButton::secondary("keep", "Keep"),
                        ],
                    ));
                } else {
                    blocks.push(Block::button(
                        FlowButton::new(
                            &format!("remove:{n}"),
                            "Remove Guest…",
                            ButtonRole::Destructive,
                        ),
                        "",
                    ));
                }
            }
        }
    }
}

impl Invite {
    /// The invite and the asker the screen's own buttons answer: the
    /// first device asking.
    fn first_asker(&self) -> Option<(u32, &pace_protocol::control::Asker)> {
        self.invites
            .iter()
            .flatten()
            .filter(|i| i.guest.is_none())
            .find_map(|i| i.asking.first().map(|a| (i.invite, a)))
    }
}

/// On a phone, draws the screen again each time the app measures its
/// permissions anew (`Device::set_permissions`): notifications allowed or
/// refused at the system's prompt, or switched in its settings, show at
/// once in what the invite says. For as long as the flow is open.
fn redraw_when_measured(out: &mut Out<Invite>) {
    if out.device.notifications().is_none() {
        return;
    }
    out.work(|device, later| {
        let mut seen = device.permissions_seen();
        while later.alive() {
            std::thread::sleep(Duration::from_millis(500));
            let now = device.permissions_seen();
            if now != seen {
                seen = now;
                later.then(|_, _| {});
            }
        }
    });
}

/// Where an invite that asks first is answered, for the sentence under its
/// link: honest about a phone that hears a knock only while its app may
/// run. iOS lets an app that leaves the screen run for half a minute or
/// so; Android keeps it listening (with a notification) until the invite
/// is used or ends; a computer while the app runs.
fn knock_heard(computer: &str, called: &str) -> String {
    if cfg!(target_os = "ios") {
        format!(
            "You're asked at {computer}, and here while Pace Remote is open: after you leave it, \
             this {called} stops hearing them within a minute."
        )
    } else {
        format!("You're asked at {computer} and in Pace Remote before it comes in.")
    }
}

/// The invite number, and the asker's where there is one, in a button's
/// or a switch's id: `in:7:2`, `hands:7`.
fn numbers(id: &str) -> Option<(&str, u32, u32)> {
    let mut parts = id.split(':');
    let what = parts.next()?;
    let invite = parts.next()?.parse().ok()?;
    let asker = parts.next().map_or(Some(0), |a| a.parse().ok())?;
    Some((what, invite, asker))
}

impl Steps for Invite {
    fn screen(&self, device: &Arc<Device>) -> Screen {
        let shown = device.shown_name(self.computer.clone());
        let computer = &shown;
        let notifications = device.notifications();
        let mut blocks = Vec::new();
        // The stream to the computer dropped after it said how things
        // stand: what it said stays, nothing can be asked until it opens
        // again, which it does by itself.
        let down = self.invites.is_some() && !self.up;
        match &self.problem {
            Some(problem) if down => blocks.push(Block::banner_with(
                Tone::Danger,
                &problem.title,
                &problem.detail,
                [FlowButton::secondary("again", "Try Again")],
            )),
            Some(problem) => blocks.push(Block::problem(problem)),
            None if down => blocks.push(Block::working(format!("Reconnecting to {computer}…"))),
            None => {}
        }
        let Some(invites) = &self.invites else {
            if self.sharing_off {
                blocks.push(Block::banner(
                    Tone::Warning,
                    "Sharing is off on this computer",
                    format!(
                        "Turn on sharing so a guest can connect to {computer}. You can turn it \
                         off again any time from This Computer."
                    ),
                ));
                return Screen {
                    title: "Invite a Guest".into(),
                    subtitle: computer.clone(),
                    blocks,
                    buttons: vec![
                        FlowButton::primary("start-share", "Turn On Sharing and Create Invite")
                            .busy(self.starting_share, "Turning On Sharing…"),
                        FlowButton::done("Close"),
                    ],
                    busy: self.starting_share,
                    ..Screen::default()
                };
            }
            if self.problem.is_none() {
                blocks.push(Block::working(if self.starting_share {
                    "Turning on sharing…".to_owned()
                } else {
                    format!("Asking {computer}…")
                }));
            }
            let mut buttons = Vec::new();
            if self.problem.is_some() {
                if self.here {
                    buttons.push(
                        FlowButton::primary("start-share", "Turn On Sharing and Create Invite")
                            .busy(self.starting_share, "Turning On Sharing…"),
                    );
                    buttons.push(FlowButton::secondary("again", "Try Again"));
                } else {
                    buttons.push(FlowButton::primary("again", "Try Again"));
                }
            }
            buttons.push(FlowButton::done("Close"));
            return Screen {
                title: "Invite a Guest".into(),
                subtitle: computer.clone(),
                blocks,
                buttons,
                busy: self.starting_share,
                ..Screen::default()
            };
        };
        // Someone at the door comes first, each with the banner's own
        // answer: the footer keeps only Done, so nothing there moves.
        for invite in invites.iter().filter(|i| i.guest.is_none()) {
            let n = invite.invite;
            for asker in &invite.asking {
                blocks.push(Block::banner_with(
                    Tone::Warning,
                    format!("{} wants to come in", asker.name),
                    format!(
                        "They'd watch and hear {computer}. Let them in only if you know them: \
                         anyone can type a name."
                    ),
                    vec![
                        // The banner's title says who: the button stays
                        // short enough for a phone.
                        FlowButton::primary(&format!("in:{n}:{}", asker.id), "Let In")
                            .enabled(self.can_ask()),
                        FlowButton::secondary(&format!("away:{n}:{}", asker.id), "Turn Away")
                            .enabled(self.can_ask()),
                    ],
                ));
            }
        }
        blocks.push(Block::text(format!(
            "A guest can watch and hear {computer} on one device for as long as you let them \
             stay, and use one game controller. They can't type or click unless you allow it, and never get its \
             clipboard, files or your other computers."
        )));
        for invite in invites {
            blocks.push(Block::Divider);
            self.invite_blocks(invite, computer, notifications, &mut blocks);
        }
        // An invite is out, or its guest is in: what there is leads, and a
        // new invite is one press away; the form opens only with none.
        let out_already = !invites.is_empty();
        let choosing = !out_already || self.another;
        if !choosing {
            blocks.push(Block::Divider);
            blocks.push(Block::button(
                FlowButton::quiet("another", "Make Another Invite…").enabled(self.can_ask()),
                "",
            ));
        } else {
            blocks.push(Block::Divider);
            blocks.push(Block::heading("New Invite"));
            if let Some(choice) = self.screens_choice("new", self.screens.as_ref()) {
                blocks.push(Block::heading("Screens They See"));
                if self.monitors.is_empty() {
                    // Not one to guess: the guest sees every screen, or
                    // the person opens the computer once and chooses.
                    blocks.push(Block::small(format!(
                        "{computer} didn't say which monitors it has, so a guest can only be \
                         shown all of them. Open {computer} once to choose one monitor."
                    )));
                } else if self.new_screens().is_none() {
                    blocks.push(Block::small(format!(
                        "Choose what your guest sees of {computer}. You can change it once \
                         they're in."
                    )));
                }
                blocks.push(choice);
            }
            blocks.push(
                Toggle::switch("ask", "Ask Before Letting In", self.ask)
                    .detail(format!(
                        "You're asked at {computer}, and in Pace Remote, before anyone comes in."
                    ))
                    .enabled(self.can_ask())
                    .block(),
            );
            blocks.push(
                Toggle::switch("elsewhere", "For Someone Elsewhere", self.elsewhere)
                    .detail(format!(
                        "For a guest who isn't on {computer}'s network. Your router is asked to \
                         let them in."
                    ))
                    .enabled(self.can_ask())
                    .block(),
            );
            blocks.push(Block::small(if self.elsewhere {
                format!(
                    "Only this link gets in. If your router can't let them in, you're told what \
                     to do, and the link still works on {computer}'s network."
                )
            } else {
                format!(
                    "For a guest on {computer}'s network, by Wi-Fi or cable. For anyone else, \
                     turn on For Someone Elsewhere."
                )
            }));
        }
        let make = FlowButton::primary("make", "Make Invite Link")
            .enabled(self.up && self.new_screens().is_some())
            .busy(
                self.busy,
                if self.elsewhere {
                    "Asking Your Router…"
                } else {
                    "Asking…"
                },
            );
        let asking = self.first_asker().is_some();
        let buttons = match () {
            // Someone is asking: their banner holds the answer.
            () if asking => vec![FlowButton::done("Done")],
            () if choosing && out_already => vec![
                make,
                FlowButton::secondary("not-another", "Back"),
                FlowButton::done("Done"),
            ],
            () if choosing => vec![make, FlowButton::close("Cancel")],
            () => vec![FlowButton::done("Done")],
        };
        Screen {
            title: "Invite a Guest".into(),
            subtitle: computer.clone(),
            blocks,
            buttons,
            ..Screen::default()
        }
    }

    fn set_on(&mut self, id: &str, on: bool, _out: &mut Out<Self>) {
        match id {
            "ask" => return self.ask = on,
            "elsewhere" => return self.elsewhere = on,
            _ => {}
        }
        let Some((what, n, _)) = numbers(id) else {
            return;
        };
        match what {
            "pad" => self.ask(Control::GuestGrant {
                invite: n,
                controller: Some(on),
                keyboard_mouse: None,
                screens: None,
            }),
            // Taken back at once; given only past the sentence that says
            // what it gives.
            "hands" if on => self.giving = Some(n),
            "hands" => {
                self.giving = None;
                self.ask(Control::GuestGrant {
                    invite: n,
                    controller: None,
                    keyboard_mouse: Some(false),
                    screens: None,
                });
            }
            _ => {}
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        // A choice of screens: `screens:new:all`, `screens:7:m=DP-1`.
        if let Some(rest) = id.strip_prefix("screens:")
            && let Some((key, value)) = rest.split_once(':')
        {
            let screens = match value {
                "all" => GuestScreens::All,
                "main" => GuestScreens::Main,
                other => match other.strip_prefix("m=") {
                    Some(monitor) => GuestScreens::Monitor(monitor.to_owned()),
                    None => return,
                },
            };
            match key.parse::<u32>() {
                Ok(invite) => self.ask(Control::GuestGrant {
                    invite,
                    controller: None,
                    keyboard_mouse: None,
                    screens: Some(screens),
                }),
                Err(_) => self.screens = Some(screens),
            }
            return;
        }
        match id {
            "again" => return self.reach(out, Duration::ZERO),
            "start-share" => return self.start_sharing_and_reach(out),
            "make" => {
                let Some(screens) = self.new_screens() else {
                    return;
                };
                // A knock must reach a phone the person puts away once
                // they've sent the link: the system is asked now, in
                // context, before the link is there to send.
                if self.ask
                    && let Some(ask) = out.device.ask_in_context(Grant::Notifications)
                {
                    out.effect(ask);
                }
                return self.ask(Control::GuestInvite {
                    ask: self.ask,
                    elsewhere: self.elsewhere,
                    screens,
                });
            }
            "notify-ask" => {
                return out.effect(Effect::AskPermission {
                    grant: Grant::Notifications,
                });
            }
            "notify-settings" => {
                return out.effect(Effect::OpenSettings {
                    grant: Grant::Notifications,
                    url: String::new(),
                });
            }
            "keep" => {
                self.giving = None;
                self.removing = None;
                return;
            }
            "another" => return self.another = true,
            "not-another" => return self.another = false,
            _ => {}
        }
        let Some((what, invite, asker)) = numbers(id) else {
            return;
        };
        match what {
            "in" | "away" => self.ask(Control::GuestAnswer {
                invite,
                asker,
                let_in: what == "in",
            }),
            "give" => {
                self.giving = None;
                self.ask(Control::GuestGrant {
                    invite,
                    controller: None,
                    keyboard_mouse: Some(true),
                    screens: None,
                });
            }
            "remove" => self.removing = Some(invite),
            "removed" | "end" => {
                self.removing = None;
                self.ask(Control::GuestEnd { invite });
            }
            _ => {}
        }
    }

    fn closed(&mut self, device: &Arc<Device>) {
        // The stream to the computer closes with its sender, and the work
        // that keeps it stops waiting to open it again.
        self.asks = None;
        self.nudge.notify_one();
        if std::mem::take(&mut self.open) {
            device.invite_open(&self.computer, false);
        }
    }

    /// While an invite that asks first is unused and still in time, the
    /// app keeps the flow with its sheet closed: someone asking is told
    /// (a notice with Let In or Turn Away…), not missed. Shown again (the
    /// sheet opened, or the app came back to the front), a stream that
    /// dropped meanwhile opens again now.
    fn shown(&mut self, shown: bool, out: &mut Out<Self>) {
        if shown && !self.up {
            self.nudge.notify_one();
        }
        if self.hidden == !shown {
            return;
        }
        self.hidden = !shown;
        if shown {
            // In sight: the sheet says who asks, and the notices go. It is
            // the person's invite now, kept as theirs.
            self.heard = false;
            self.take_back(true, out);
            return;
        }
        // Closed with someone still asking: the notice says it now.
        let asking: Vec<(u32, &pace_protocol::control::Asker)> = self
            .invites
            .iter()
            .flatten()
            .flat_map(|i| i.asking.iter().map(|a| (i.invite, a)))
            .collect();
        for (n, asker) in asking {
            self.say_knock(n, asker, out);
        }
    }

    /// Whether the app keeps it with its sheet closed: while an invite
    /// that asks first waits, unused and in time, and for one started for
    /// a knock (`heard`), while someone asks. The stream dropping doesn't
    /// end it: it opens again, and the knock is heard then.
    fn listens(&self) -> bool {
        let now = pace_cli::now_secs();
        let Some(all) = &self.invites else {
            // Started for a knock and not heard from yet: a few tries.
            return self.heard && self.tries < 5;
        };
        all.iter().any(|i| {
            i.guest.is_none()
                && i.ends.is_some_and(|ends| ends > now)
                && if self.heard {
                    !i.asking.is_empty()
                } else {
                    i.ask
                }
        })
    }
}

struct Join {
    link: String,
    /// What is wrong with the link, said on its field once Join was pressed.
    link_error: Option<String>,
    name: String,
    /// Asking the computer: what the screen says meanwhile.
    asking: Option<String>,
    problem: Option<Problem>,
    /// Counts the askings, so an answer to one the person gave up on is
    /// not taken.
    turn: u32,
}

/// Where the name a guest last gave is kept, to offer it again.
fn name_file(device: &Device) -> std::path::PathBuf {
    device.guest_dir().join("guest-name")
}

pub(super) fn join(device: Arc<Device>, link: String) -> Arc<Flow> {
    // The name given last time, else the one the device's own name says
    // ("Sam's iPhone" is Sam's).
    let name = std::fs::read_to_string(name_file(&device))
        .map(|name| pace_protocol::guest::shown_name(&name))
        .ok()
        .filter(|n| !n.trim().is_empty())
        .or_else(owner_name)
        .unwrap_or_default();
    Flow::begin(
        device,
        Join {
            link: guest::link_from(&link).to_owned(),
            link_error: None,
            name,
            asking: None,
            problem: None,
            turn: 0,
        },
        |_, _| {},
    )
}

/// The person's name as the device's own name has it: "Sam" from "Sam's
/// iPhone". `None` for a name that says no one's ("Pixel 9", "studio").
fn owner_name() -> Option<String> {
    let called = pace_network::tailnet::node_name(&Default::default());
    let (owner, _) = called
        .split_once("'s ")
        .or_else(|| called.split_once("\u{2019}s "))?;
    let owner = owner.trim();
    (!owner.is_empty() && owner.chars().count() <= 32).then(|| owner.to_owned())
}

impl Join {
    /// The computer the link names ("Family PC"), when it names one.
    fn computer(&self) -> Option<String> {
        pace_protocol::guest::GuestLink::parse(guest::link_from(&self.link))
            .ok()
            .map(|link| link.name)
            .filter(|name| !name.is_empty())
    }

    fn ready(&self) -> bool {
        !self.link.trim().is_empty() && !self.name.trim().is_empty()
    }

    /// Why Join can't be pressed yet, when it can't.
    fn missing(&self) -> &'static str {
        match (self.link.trim().is_empty(), self.name.trim().is_empty()) {
            (true, true) => "Paste the invite and type your name first.",
            (true, false) => "Paste the invite first.",
            (false, true) => words::NAME_MISSING,
            (false, false) => "",
        }
    }

    fn go(&mut self, out: &mut Out<Self>) {
        if !self.ready() || self.asking.is_some() {
            return;
        }
        if let Some(problem) = guest::unusable(&self.link) {
            // Not an invite, or a damaged one, is said at the link; an
            // invite that ran out, where the screen says what happened.
            let typing = pace_protocol::guest::GuestLink::parse(guest::link_from(&self.link));
            if typing.is_err() {
                self.link_error = Some(problem.detail);
            } else {
                self.problem = Some(problem);
            }
            return;
        }
        self.problem = None;
        self.link_error = None;
        let computer = self.computer();
        self.asking = Some(words::asking(computer.as_deref()));
        self.turn += 1;
        let (turn, link) = (self.turn, guest::link_from(&self.link).to_owned());
        let name = self.name.trim().to_owned();
        out.work(move |device, later| {
            // What the computer shows its owner: the name, and what kind
            // of device this is.
            let (_, kind) = device.called();
            let called = if kind == "Device" {
                name.clone()
            } else {
                format!("{name} ({kind})")
            };
            let _ = std::fs::create_dir_all(device.guest_dir());
            let _ = std::fs::write(name_file(&device), &name);
            let waiting = later.clone();
            let knocked = runtime().block_on(guest::knock(&device, &link, &called, || {
                waiting.then(|me, _| {
                    if me.turn == turn && me.asking.is_some() {
                        me.asking = Some(words::waiting(computer.as_deref()));
                    }
                });
            }));
            later.then(|me, out| {
                if me.turn != turn || me.asking.is_none() {
                    return;
                }
                me.asking = None;
                match knocked {
                    Ok(knocked) => {
                        out.effect(Effect::OpenGuest {
                            computer: knocked.computer,
                            link: knocked.link,
                            name: called,
                        });
                        out.finish();
                    }
                    Err(problem) => me.problem = Some(problem),
                }
            });
        });
    }
}

impl Steps for Join {
    fn screen(&self, device: &Arc<Device>) -> Screen {
        let mut blocks = Vec::new();
        if let Some(problem) = &self.problem {
            blocks.push(Block::problem(problem));
        }
        // The computer the link names, under the title as every sheet
        // says whose it is.
        let computer = self.computer();
        let subtitle = computer.clone().unwrap_or_default();
        if let Some(asking) = &self.asking {
            blocks.push(Block::working(asking.clone()));
            return Screen {
                title: words::JOIN_TITLE.into(),
                subtitle,
                blocks,
                buttons: vec![FlowButton::secondary("stop", "Cancel")],
                ..Screen::default()
            };
        }
        // A link the app was opened with is in its field already: not
        // "paste it".
        let have = !self.link.trim().is_empty();
        let invite_words = match (&computer, have, device.desk.is_some()) {
            (computer @ Some(_), _, _) => words::have_invite(computer.as_deref()),
            (None, true, _) => words::have_invite(None),
            (None, false, desk) => format!(
                "{} {}",
                if desk {
                    "Paste the invite link you were sent."
                } else {
                    "Paste the invite link you were sent, or scan its QR code."
                },
                words::WHAT_A_GUEST_GETS
            ),
        };
        blocks.push(Block::text(invite_words));
        blocks.push(
            Field::new("link", "Invite Link")
                .value(&self.link)
                .placeholder("Paste the link here")
                .kind(FieldKind::Address)
                .focus()
                .error(self.link_error.clone())
                .scan(Scan {
                    label: "Scan Invite QR Code".into(),
                    wrong_title: guest::NOT_AN_INVITE.into(),
                    wrong_text: "Scan the QR code from the person who invited you.".into(),
                    takes: ScanKind::GuestLink,
                })
                .block(),
        );
        blocks.push(
            Field::new("name", words::NAME_LABEL)
                .value(&self.name)
                .placeholder(words::NAME_PLACEHOLDER)
                .hint(words::name_hint(!self.name.trim().is_empty()))
                .block(),
        );
        Screen {
            title: words::JOIN_TITLE.into(),
            subtitle,
            blocks,
            buttons: vec![
                FlowButton::primary("join", "Join")
                    .enabled(self.ready())
                    .why(self.missing()),
                FlowButton::close("Cancel"),
            ],
            ..Screen::default()
        }
    }

    fn set_text(&mut self, id: &str, text: String) {
        match id {
            "link" => {
                // A new link is a new door: what the last one said (turned
                // away, the invite ended) is about the old one.
                if text != self.link {
                    self.link_error = None;
                    self.problem = None;
                }
                self.link = text;
            }
            "name" => self.name = text,
            _ => {}
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        match id {
            // The camera read an invite: the name is the only thing left.
            "join" | "scanned" => self.go(out),
            "stop" => {
                self.asking = None;
                self.turn += 1;
            }
            _ => {}
        }
    }

    fn closed(&mut self, device: &Arc<Device>) {
        let trimmed = self.name.trim();
        if !trimmed.is_empty() {
            let _ = std::fs::create_dir_all(device.guest_dir());
            let _ = std::fs::write(name_file(device), trimmed);
        }
    }
}

/// What a computer's menu offers of guests: Invite a Guest.
pub(super) fn entry(computer: &str) -> super::FlowEntry {
    super::FlowEntry::new(
        crate::FlowKind::InviteGuest {
            computer: computer.to_owned(),
        },
        "Invite a Guest…",
    )
}

/// The way into Join as a Guest, where an app has room for one.
pub(super) fn join_entry() -> super::FlowEntry {
    super::FlowEntry::new(
        crate::FlowKind::JoinAsGuest {
            link: String::new(),
        },
        "Join as a Guest…",
    )
}
