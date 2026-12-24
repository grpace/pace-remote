//! Looking after a computer's guests from one of the owner's devices:
//! making an invite, seeing who asks with it, letting them in, deciding
//! what each may do, and ending it (docs/protocol.md, section 5.7).
//!
//! The computer keeps the invites, in its memory; this is the stream a
//! device asks it over. Any device of the fleet that opens computers may,
//! for any computer of the fleet, its own included. The `pace guest`
//! command asks once and prints; the apps' Invite a Guest keeps the stream
//! open and draws what the computer says as it changes.

use crate::{Paths, Resolver};
use anyhow::Context;
use pace_network::{Fingerprint, exchange, quinn, recv_control, send_control};
use pace_protocol::{
    control::{
        Control, DoorBlocked, Elsewhere, GuestScreens, InviteState, OpenedBy, Purpose, Seat,
    },
    monitor::Monitor,
};
use std::time::Duration;

/// What a computer said of its invites, in answer to a request or because
/// one changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    /// Every invite the computer holds now.
    pub invites: Vec<InviteState>,
    /// The number of the invite the request made.
    pub made: Option<u32>,
    /// Why the request was not done, in the computer's words.
    pub refused: Option<String>,
    /// The computer's monitors as it last listed them, with the names its
    /// viewers see: empty while it has listed none since it started.
    pub monitors: Vec<Monitor>,
}

/// An open stream to a computer about its guests.
pub struct Desk {
    asks: Asks,
    hears: Hears,
    /// The computer's name in the fleet.
    pub computer: String,
}

/// The half of a [`Desk`] that asks.
pub struct Asks {
    conn: quinn::Connection,
    send: quinn::SendStream,
}

/// The half of a [`Desk`] that hears what the computer says.
pub struct Hears {
    recv: quinn::RecvStream,
    computer: String,
}

/// The fleet's computer that `name` means: its name, host key and address.
/// `None` for this computer itself, which must be one the fleet opens.
fn computer(paths: &Paths, name: Option<&str>) -> anyhow::Result<(String, Fingerprint, String)> {
    let fleet = paths.fleet()?;
    let member = match name {
        Some(name) => fleet
            .roster
            .member(name)
            .with_context(|| format!("no device of this fleet is called {name}"))?,
        None => {
            let own = paths.host_fingerprint()?.context(
                "this device shares no screen, so it has no guests of its own: name the computer \
                 the guest is for",
            )?;
            fleet.roster.member_with(&own).context(
                "this computer isn't in the fleet as one that can be opened: name the computer \
                 the guest is for",
            )?
        }
    };
    let host = member
        .host
        .with_context(|| format!("{} is a device, not a computer to open", member.name))?;
    let address = member
        .address
        .clone()
        .unwrap_or_else(|| format!("{}:{}", member.name, pace_protocol::DEFAULT_PORT));
    Ok((member.name.clone(), host, address))
}

/// Opens the stream to `name`'s host (this computer's own for `None`) and
/// asks how its invites stand.
pub async fn open(
    paths: &Paths,
    name: Option<&str>,
    resolver: Resolver,
) -> anyhow::Result<(Desk, Said)> {
    let (computer, host, address) = computer(paths, name)?;
    // A host-only computer looks after its own guests alone.
    if paths.host_fingerprint()? != Some(host) {
        paths.may_open_others()?;
    }
    let viewer = paths.viewer()?;
    // When inviting a guest to this computer itself, try the local host's
    // loopback address first so we never hairpin over Tailscale or fail when
    // the roster address is unreachable from self.
    let local_session = if let Some(local) = paths.local_host_addr(&host) {
        tokio::time::timeout(
            Duration::from_secs(2),
            pace_network::connect(local, &viewer, pace_network::ServerTrust::FirstUse),
        )
        .await
        .ok()
        .and_then(Result::ok)
    } else {
        None
    };
    let session = match local_session {
        Some(session) => session,
        None => {
            let target = resolver(address)
                .await
                .with_context(|| format!("can't find {computer}"))?;
            tokio::time::timeout(
                Duration::from_secs(6),
                pace_network::connect(target.addr, &viewer, pace_network::ServerTrust::FirstUse),
            )
            .await
            .map_err(|_| anyhow::anyhow!("no answer from {computer}: is it on, and sharing?"))??
        }
    };
    anyhow::ensure!(
        session.peer == host,
        "{computer} showed a key the fleet's list doesn't give it ({})",
        session.peer
    );
    exchange::client(
        &session.conn,
        &paths.fleet,
        viewer.fingerprint(),
        session.peer,
        Purpose::Invite,
    )
    .await
    .map_err(|e| match e {
        pace_network::NetError::Lost(e) => pace_network::explain(e, viewer.fingerprint()),
        e => e,
    })?;
    let (send, recv) = session.conn.open_bi().await?;
    let mut desk = Desk {
        asks: Asks {
            conn: session.conn,
            send,
        },
        hears: Hears {
            recv,
            computer: computer.clone(),
        },
        computer,
    };
    // A stream is the computer's to answer once something is said on it:
    // asking with nothing asks only how things stand.
    let said = desk.ask(list()).await?;
    Ok((desk, said))
}

/// The request that only asks how the invites stand.
pub fn list() -> Control {
    Control::Guests {
        invites: Vec::new(),
        made: None,
        refused: None,
        monitors: Vec::new(),
    }
}

impl Desk {
    /// Asks the computer for something, and waits for what it says.
    pub async fn ask(&mut self, request: Control) -> anyhow::Result<Said> {
        self.asks.send(&request).await?;
        tokio::time::timeout(Duration::from_secs(20), self.hears.next())
            .await
            .map_err(|_| anyhow::anyhow!("{} didn't answer", self.computer))?
    }

    /// What the computer says next: a change (a device asking, a guest
    /// arriving or leaving, an invite ending).
    pub async fn next(&mut self) -> anyhow::Result<Said> {
        self.hears.next().await
    }

    /// The two halves, for a program that asks and hears at once.
    pub fn split(self) -> (Asks, Hears) {
        (self.asks, self.hears)
    }

    /// Done: the computer keeps its invites, and this device stops
    /// hearing of them. Waits a moment for the computer to close its side:
    /// a command that exits at once may never send its own close, and the
    /// computer would then keep this device's place until the connection
    /// times out, so a few commands in a row would find none left.
    pub async fn close(mut self) {
        let _ = self.asks.send.finish();
        let _ = tokio::time::timeout(Duration::from_secs(1), self.asks.conn.closed()).await;
        self.asks.close();
    }
}

impl Asks {
    /// Sends a request: [`Hears::next`] hears the answer.
    pub async fn send(&mut self, request: &Control) -> anyhow::Result<()> {
        Ok(send_control(&mut self.send, request).await?)
    }

    /// Ends the connection. The computer's invites go on as they are.
    pub fn close(self) {
        self.conn.close(0u32.into(), b"done");
    }
}

impl Hears {
    /// What the computer says next: the answer to a request, or a change
    /// (a device asking, a guest arriving or leaving, an invite ending).
    pub async fn next(&mut self) -> anyhow::Result<Said> {
        match recv_control(&mut self.recv).await? {
            Some(Control::Guests {
                invites,
                made,
                refused,
                monitors,
            }) => Ok(Said {
                invites: invites.into_iter().map(made_plain).collect(),
                made,
                // The computer's words, shown as plain text.
                refused: refused.map(|why| pace_protocol::text::shown(&why).into_owned()),
                monitors: monitors
                    .into_iter()
                    .map(|mut m| {
                        m.name = pace_protocol::text::shown_within(&m.name, 80).into_owned();
                        m
                    })
                    .collect(),
            }),
            Some(Control::Bye { reason }) => {
                anyhow::bail!(
                    "{} said: {}",
                    self.computer,
                    pace_protocol::text::shown(&reason)
                )
            }
            Some(other) => anyhow::bail!("unexpected answer about guests: {other:?}"),
            None => anyhow::bail!("{} closed the connection", self.computer),
        }
    }
}

/// What strangers wrote (a guest's name, where it calls from), made safe
/// to draw.
fn made_plain(mut invite: InviteState) -> InviteState {
    let plain = |text: &str| pace_protocol::guest::shown_name(text);
    invite.guest = invite.guest.as_deref().map(plain);
    for asker in &mut invite.asking {
        asker.name = plain(&asker.name);
        asker.from = pace_protocol::text::shown_within(&asker.from, 64).into_owned();
    }
    invite
}

/// What a guest may do, where it labels something.
pub fn seat_words(seat: Seat) -> &'static str {
    pace_protocol::guest::words::seat(seat)
}

/// What `pace guest invite --screen` names: `main`, `all`, or one of
/// `monitors` by its ID or name (or the start of its name).
pub fn screens_named(word: &str, monitors: &[Monitor]) -> anyhow::Result<GuestScreens> {
    let lower = word.trim().to_lowercase();
    match lower.as_str() {
        "main" => return Ok(GuestScreens::Main),
        "all" => return Ok(GuestScreens::All),
        _ => {}
    }
    let found: Vec<&Monitor> = match monitors.iter().find(|m| m.id.to_lowercase() == lower) {
        Some(exact) => vec![exact],
        None => monitors
            .iter()
            .filter(|m| m.name.to_lowercase().starts_with(&lower))
            .collect(),
    };
    match found.as_slice() {
        [one] => Ok(GuestScreens::Monitor(one.id.clone())),
        [] if monitors.is_empty() => anyhow::bail!(
            "the computer didn't list its monitors: use all, or open it once and try again"
        ),
        [] => anyhow::bail!(
            "no monitor of the computer is called {word}: it has {}",
            monitors
                .iter()
                .map(|m| format!("{} ({})", m.name, m.id))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => anyhow::bail!("more than one monitor's name starts with {word}: name it by its ID"),
    }
}

/// The name of the monitor `id` among `monitors`, as its viewers see it;
/// `None` when the computer has not listed it.
pub fn monitor_name<'a>(monitors: &'a [Monitor], id: &str) -> Option<&'a str> {
    monitors
        .iter()
        .find(|m| m.id == id)
        .map(|m| m.name.as_str())
}

/// Where monitor `i` of `monitors` stands on the desk, as a person tells
/// one from another by sight: "on the left", "in the middle", "at the
/// top", "at the bottom right". Empty for a monitor alone.
pub fn monitor_place(monitors: &[pace_protocol::monitor::Monitor], i: usize) -> &'static str {
    let n = monitors.len();
    let Some(m) = monitors.get(i).filter(|_| n > 1) else {
        return "";
    };
    let spans = |a: i32, al: u32, b: i32, bl: u32| a < b + bl as i32 && b < a + al as i32;
    let pairs = || {
        monitors
            .iter()
            .flat_map(|a| monitors.iter().map(move |b| (a, b)))
    };
    let row = pairs().all(|(a, b)| spans(a.y, a.height, b.y, b.height));
    let column = pairs().all(|(a, b)| spans(a.x, a.width, b.x, b.width));
    let center = |m: &pace_protocol::monitor::Monitor| {
        (
            m.x as i64 * 2 + m.width as i64,
            m.y as i64 * 2 + m.height as i64,
        )
    };
    // Its place in a line of them: first, second, …, last.
    let rank = |key: fn((i64, i64)) -> i64| {
        let own = key(center(m));
        monitors.iter().filter(|o| key(center(o)) < own).count()
    };
    let lined = |r: usize, first: [&'static str; 2], last: [&'static str; 2]| match (n, r) {
        (_, 0) if n < 4 => first[0],
        (_, 0) => first[1],
        (_, r) if r == n - 1 && n < 4 => last[0],
        (_, r) if r == n - 1 => last[1],
        (4.., 1) => "second from the left",
        (4.., r) if r == n - 2 => "second from the right",
        _ => "in the middle",
    };
    if row {
        return lined(
            rank(|c| c.0),
            ["on the left", "on the far left"],
            ["on the right", "on the far right"],
        );
    }
    if column {
        return match lined(
            rank(|c| c.1),
            ["at the top", "at the top"],
            ["at the bottom", "at the bottom"],
        ) {
            "second from the left" | "second from the right" => "in the middle",
            words => words,
        };
    }
    // Neither a row nor a column: by thirds of the whole desk.
    let (cx, cy) = center(m);
    let (left, top) = monitors.iter().fold((i64::MAX, i64::MAX), |(l, t), o| {
        (l.min(o.x as i64 * 2), t.min(o.y as i64 * 2))
    });
    let (right, bottom) = monitors.iter().fold((i64::MIN, i64::MIN), |(r, b), o| {
        (
            r.max((o.x as i64 + o.width as i64) * 2),
            b.max((o.y as i64 + o.height as i64) * 2),
        )
    });
    let third = |v: i64, lo: i64, hi: i64| ((v - lo) * 3 / (hi - lo).max(1)).clamp(0, 2);
    match (third(cy, top, bottom), third(cx, left, right)) {
        (0, 0) => "at the top left",
        (0, 1) => "at the top",
        (0, _) => "at the top right",
        (1, 0) => "on the left",
        (1, 1) => "in the middle",
        (1, _) => "on the right",
        (_, 0) => "at the bottom left",
        (_, 1) => "at the bottom",
        _ => "at the bottom right",
    }
}

/// What tells monitor `i` of `monitors` from the others, under its name
/// where the person chooses one: whether the computer calls it its main
/// monitor (only where it does: a guess is never called main), where it
/// stands and its size. "The main monitor, on the left, 2560 × 1440."
pub fn which_words(monitors: &[pace_protocol::monitor::Monitor], i: usize) -> String {
    let Some(m) = monitors.get(i) else {
        return String::new();
    };
    let place = monitor_place(monitors, i);
    let size = format!("{} \u{d7} {}", m.width, m.height);
    match (m.primary, place.is_empty()) {
        (true, true) => format!("The main monitor, {size}."),
        (true, false) => format!("The main monitor, {place}, {size}."),
        (false, true) => format!("{size}."),
        (false, false) => format!("{}, {size}.", pace_protocol::text::sentence_start(place)),
    }
}

/// Which screens a guest sees, where it labels something: "All Screens",
/// "Dell U2720Q (Left) Only", "Main Screen Only". `None` where there is
/// nothing to say: every screen of a computer with one monitor.
pub fn screens_label(screens: &GuestScreens, monitors: &[Monitor]) -> Option<String> {
    match screens {
        GuestScreens::All if monitors.len() > 1 => Some("All Screens".to_owned()),
        GuestScreens::All => None,
        // One monitor: nothing to say of it.
        GuestScreens::Main | GuestScreens::Monitor(_) if monitors.len() == 1 => None,
        GuestScreens::Main => Some("Main Screen Only".to_owned()),
        GuestScreens::Monitor(id) => Some(format!(
            "{} Only",
            monitor_name(monitors, id).unwrap_or("One Monitor")
        )),
    }
}

/// Which screens a guest sees, in a sentence: "every screen of desk",
/// "only Dell U2720Q (Left) of desk", "only desk's main monitor".
pub fn screens_sentence(screens: &GuestScreens, monitors: &[Monitor], computer: &str) -> String {
    match screens {
        GuestScreens::All => format!("every screen of {computer}"),
        GuestScreens::Main => format!("only {computer}'s main monitor"),
        GuestScreens::Monitor(id) => match monitor_name(monitors, id) {
            Some(name) => format!("only {name} of {computer}"),
            None => format!("only one monitor of {computer}"),
        },
    }
}

/// How long until `at` (seconds since the Unix epoch), in words: "3 h
/// 12 min", "41 min", "under a minute".
pub fn time_left(at: u64) -> String {
    let left = at.saturating_sub(crate::now_secs());
    match (left / 3600, left % 3600 / 60) {
        (0, 0) => "under a minute".to_owned(),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// How an invite for someone elsewhere stands, in words: a title, what it
/// means and what to do, and whether the link reaches them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElsewhereWords {
    /// A few words that name how it stands.
    pub title: &'static str,
    /// What that means, and what to do.
    pub text: String,
    /// Whether the link reaches someone elsewhere.
    pub reaches: bool,
}

/// The port an invite's link names, for the sentences that say which one
/// to forward.
fn link_port(invite: &InviteState) -> u16 {
    pace_protocol::guest::GuestLink::parse(&invite.link)
        .ok()
        .and_then(|link| link.at.first().map(std::net::SocketAddr::port))
        .unwrap_or(pace_protocol::guest::DEFAULT_PORT)
}

/// What to say of `invite`'s way in from the internet, if it was made for
/// someone elsewhere. Every app and the command say the same.
pub fn elsewhere_words(invite: &InviteState, computer: &str) -> Option<ElsewhereWords> {
    let port = link_port(invite);
    let by_hand = format!(
        "forward UDP port {port} on your router to {computer} and run `pace share set \
         guest-public YOUR-PUBLIC-ADDRESS:{port}` there"
    );
    let tailscale = format!("share {computer} with your guest through Tailscale");
    let blocked = |text: String| ElsewhereWords {
        title: "This Link Won't Reach Someone Elsewhere",
        text,
        reaches: false,
    };
    Some(match invite.elsewhere? {
        Elsewhere::Asking => ElsewhereWords {
            title: "Asking Your Router",
            text: format!("{computer} is asking your router to open its guest port."),
            reaches: false,
        },
        // On IPv6 alone: a guest whose network has no IPv6 cannot use it.
        Elsewhere::Open {
            at,
            by,
            also: None,
            no_ipv4: Some(why),
        } => ElsewhereWords {
            title: if by == OpenedBy::Direct {
                "Open on Your Public IPv6 Address"
            } else {
                "Open Through Your Router on IPv6"
            },
            text: format!(
                "The link names {}. Your guest needs IPv6 to use it, because {}. {} If your \
                 guest gets no answer, {tailscale} instead.",
                place_words(at, by),
                no_ipv4_words(why),
                check_words(by, computer),
            ),
            reaches: true,
        },
        // Both ways in: the link names the two, the surer one first.
        Elsewhere::Open {
            at,
            by,
            also: Some(also),
            ..
        } => ElsewhereWords {
            title: "Open on IPv4 and IPv6",
            text: format!(
                "The link names {} and {}, and your guest's device tries both. {computer} hears \
                 callers from the internet there only while this invite lives, and can't test \
                 them from outside, so if your guest gets no answer, your internet provider or \
                 your router's firewall may be blocking it: {tailscale} instead.",
                place_words(at, by),
                place_words(also.at, also.by),
            ),
            reaches: true,
        },
        Elsewhere::Open {
            at,
            by: OpenedBy::ByHand,
            ..
        } => ElsewhereWords {
            title: "Open Through Your Forwarded Port",
            text: format!(
                "The link names {at}. {computer} hears callers from the internet there only \
                 while this invite lives. The forward on your router is yours to remove."
            ),
            reaches: true,
        },
        Elsewhere::Open {
            at,
            by: OpenedBy::Direct,
            ..
        } => ElsewhereWords {
            title: "Open on Your Public IPv6 Address",
            text: format!(
                "The link names {at}. {} If your guest gets no answer, {tailscale} instead.",
                check_words(OpenedBy::Direct, computer),
            ),
            reaches: true,
        },
        Elsewhere::Open { at, by, .. } => ElsewhereWords {
            title: "Open Through Your Router",
            text: format!(
                "Your router opened {at} for this invite ({}), and closes it when the invite \
                 ends. {computer} can't test it from outside, so if your guest gets no answer, \
                 your internet provider may be blocking it: {tailscale} instead.",
                protocol_name(by)
            ),
            reaches: true,
        },
        Elsewhere::Blocked { why } => blocked(match why {
            DoorBlocked::NoRouter => format!(
                "Your router didn't answer, so UPnP and NAT-PMP may be off. Turn one on in its \
                 settings and make a new invite, {by_hand}, or {tailscale}."
            ),
            DoorBlocked::NotAsked => format!(
                "{computer} didn't ask a router to open the port: it isn't on an IPv4 network \
                 with one, or it's a stand-in machine, which asks only a test router. Make a new \
                 invite once it's on your home network, {by_hand}, or {tailscale}."
            ),
            DoorBlocked::Refused => format!(
                "Your router wouldn't open the port. Allow UPnP or NAT-PMP in its settings and \
                 make a new invite, {by_hand}, or {tailscale}."
            ),
            DoorBlocked::CarrierNat => format!(
                "Your internet provider shares one public address among its customers \
                 (carrier-grade NAT), so nothing from the internet reaches your router and \
                 forwarding a port won't help. {} instead, or ask your provider for a public \
                 address.",
                pace_protocol::text::sentence_start(&tailscale)
            ),
            DoorBlocked::DoubleNat => format!(
                "Your router sits behind another router, so opening a port on it reaches \
                 nothing. Put the other one in bridge mode and make a new invite, or \
                 {tailscale}."
            ),
            DoorBlocked::Taken => format!(
                "Another device on your network already holds this port on your router. Free \
                 it and make a new invite, or {tailscale}."
            ),
            DoorBlocked::Firewall => format!(
                "The firewall on {computer} would drop callers from the internet. On \
                 {computer}, `pace doctor` says how to let the guest port in (on Windows, run \
                 `pace share firewall --add --guests-elsewhere` in a command prompt run as \
                 administrator), then make a new invite."
            ),
            DoorBlocked::Lost => format!(
                "Your router stopped holding the port. Make a new invite, {by_hand}, or \
                 {tailscale}."
            ),
        }),
    })
}

/// How a router was asked, by name.
fn protocol_name(by: OpenedBy) -> &'static str {
    match by {
        OpenedBy::Pcp => "PCP",
        OpenedBy::NatPmp => "NAT-PMP",
        _ => "UPnP",
    }
}

/// One way in, for a sentence that names it.
fn place_words(at: std::net::SocketAddr, by: OpenedBy) -> String {
    match by {
        OpenedBy::ByHand => format!("{at} (the port you forwarded)"),
        OpenedBy::Direct => format!("{at} (this computer's public IPv6 address)"),
        by => format!("{at} (opened by your router, {})", protocol_name(by)),
    }
}

/// What stands between a guest and an IPv6 address.
fn check_words(by: OpenedBy, computer: &str) -> String {
    if by == OpenedBy::Direct {
        format!(
            "{computer} has a public IPv6 address, so nothing was asked of your router, and it \
             hears callers there only while this invite lives. Your router's firewall may still \
             drop them."
        )
    } else {
        format!(
            "Your router closes it when the invite ends, and {computer} can't test it from \
             outside."
        )
    }
}

/// Why an invite open on IPv6 is not open on IPv4, as the end of a sentence.
fn no_ipv4_words(why: DoorBlocked) -> &'static str {
    match why {
        DoorBlocked::NoRouter => "your router didn't answer about IPv4",
        DoorBlocked::NotAsked => "this computer didn't ask a router about IPv4",
        DoorBlocked::Refused => "your router wouldn't open the port on IPv4",
        DoorBlocked::CarrierNat => {
            "your internet provider shares one IPv4 address among its customers"
        }
        DoorBlocked::DoubleNat => "your router sits behind another router on IPv4",
        DoorBlocked::Taken => "another device holds the IPv4 port on your router",
        DoorBlocked::Firewall => "this computer's firewall drops callers on IPv4",
        DoorBlocked::Lost => "your router stopped holding the IPv4 port",
    }
}

/// One invite, as `pace guest list` prints it and the apps head it:
/// who it is for, or that nobody has used it.
pub fn standing(invite: &InviteState) -> String {
    match (&invite.guest, invite.here, invite.ends) {
        // Here: no end to show. It lasts until its owner ends it or the
        // guest leaves.
        (Some(name), true, _) | (Some(name), _, None) => format!(
            "Guest: {name} \u{b7} {} \u{b7} {}",
            if invite.unseen.is_some() {
                "Here, Sees Nothing Now"
            } else {
                "Here Now"
            },
            seat_words(invite.seat)
        ),
        (Some(name), false, Some(ends)) => format!(
            "Guest: {name} \u{b7} Not Here \u{b7} {} \u{b7} ends in {} unless they come back",
            seat_words(invite.seat),
            time_left(ends)
        ),
        (None, _, Some(ends)) => format!("Not used yet \u{b7} good for {} more", time_left(ends)),
        (None, _, None) => "Not used yet".to_owned(),
    }
}

/// What `pace guest allow` takes to name `invite`, whose guest or asker
/// is called `name`: its first word, or the invite's number when another
/// guest here shares that word.
pub fn allow_word(invites: &[InviteState], invite: u32, name: &str) -> String {
    let word = name.split([' ', '(']).next().unwrap_or(name);
    match find(invites, word) {
        Ok(found) if found.invite == invite => word.to_string(),
        _ => invite.to_string(),
    }
}

/// The invite whose guest (or a device asking with it) is called `word`,
/// or whose number `word` is: what `pace guest allow sam` means.
pub fn find<'a>(invites: &'a [InviteState], word: &str) -> anyhow::Result<&'a InviteState> {
    if let Ok(number) = word.parse::<u32>()
        && let Some(found) = invites.iter().find(|i| i.invite == number)
    {
        return Ok(found);
    }
    let named = |name: &str| {
        let name = name.to_lowercase();
        let word = word.to_lowercase();
        name == word || name.split([' ', '(']).next() == Some(word.as_str())
    };
    let found: Vec<&InviteState> = invites
        .iter()
        .filter(|i| {
            i.guest.as_deref().is_some_and(named) || i.asking.iter().any(|a| named(&a.name))
        })
        .collect();
    match found.as_slice() {
        [one] => Ok(one),
        [] => {
            anyhow::bail!("no guest or invite here is called {word}: `pace guest list` shows them")
        }
        _ => anyhow::bail!(
            "more than one guest is called {word}: name the invite by its number, as `pace \
             guest list` shows it"
        ),
    }
}
