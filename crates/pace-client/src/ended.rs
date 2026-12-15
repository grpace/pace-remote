//! What a session that isn't showing its picture says and offers, decided
//! once for every app: the panel of one that is over, and the banner of
//! one that is reconnecting or waking its computer. Each app only draws
//! them, in the order given (brand/README.md, "Session Bar": "Not live"
//! and "Reconnecting"); the words of each ending are `net::ending`'s.

use crate::{
    EndKind,
    net::{Ending, Step},
};
use pace_protocol::{guest::words, text::sentence};

/// What a button on a session's panel or banner does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SessionAct {
    /// Puts the session away: its tab, window or screen closes.
    Close,
    /// Opens the computer again: a new session (Try Again, Open Again).
    OpenAgain,
    /// Opens it again, ending the other devices' sessions there.
    DisconnectOthers,
    /// Wakes the computer, then opens it once it answers: a new session
    /// that wakes it first (`ConnectOptions::wake`), or, on a session
    /// that is reconnecting, `Session::wake_computer`.
    Wake,
    /// The reconnecting session tries at once (`Session::resume`).
    ReconnectNow,
}

/// One button of a session's panel or banner.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SessionButton {
    pub act: SessionAct,
    /// Its label, Title Case.
    pub label: String,
    /// The one main step, with the accent fill: at most one to a panel.
    pub primary: bool,
}

/// What a session that is over shows: its heading, what happened and what
/// to do, and its buttons in the order drawn, the main one last.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EndedPanel {
    pub title: String,
    pub body: String,
    pub buttons: Vec<SessionButton>,
    /// Open Terminal may help: the computer answered and said why its
    /// screen ended or was refused. An app offers it first, where SSH is
    /// on there; never where nothing answered.
    pub terminal: bool,
    /// What Copy for AI copies ([`crate::for_ai_words`]), drawn as the
    /// kit's quiet Copy under the words, apart from the buttons; `None`
    /// where someone chose to end it.
    pub for_ai: Option<String>,
}

/// Whether a reconnecting session's banner offers Wake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WakeOffer {
    /// Not offered: the fleet doesn't know how to wake it, or it answers.
    No,
    /// Nothing answers, and the fleet knows how to wake it.
    Offer,
    /// It is being woken: the banner says so in place of reconnecting.
    Waking,
}

/// What a session that has lost its computer says over the last picture,
/// which stays: one that is reconnecting or waking it
/// (`SessionState::Reconnecting`), or one that has heard nothing from it
/// for a few seconds (`quiet_banner`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReconnectingBanner {
    pub title: String,
    /// Since when, and why.
    pub body: String,
    /// In the order drawn: Disconnect first, then the steps that can help
    /// (Wake, Reconnect Now). Every banner has Disconnect, so leaving is
    /// always beside the words, however little room the Session Bar has
    /// (a small phone with its keyboard up).
    pub buttons: Vec<SessionButton>,
    /// What Reconnect Now says while an attempt runs, the one spinner on
    /// it and no press taken.
    pub attempting: String,
    /// The word a Session Bar's pill and a tab say beside the amber lamp,
    /// in place of the Meter and the delay, which are stale while nothing
    /// arrives: "Reconnecting", "Waking", "No Answer".
    pub chip: String,
    /// What a notice says when something is typed while the banner shows:
    /// it is dropped, never sent late (`net::stream`'s input).
    pub not_sent: String,
    /// The notice's second line.
    pub not_sent_detail: String,
}

/// How long nothing may arrive from the computer before a session says so
/// (`quiet_banner`) and stops sending what is typed or pressed. The host
/// answers a ping every half second and sends its picture between, so two
/// seconds of nothing is a link in trouble, long before the connection
/// counts as lost (`pace_network::IDLE_TIMEOUT`).
pub const QUIET_AFTER: std::time::Duration = std::time::Duration::from_secs(2);

/// Whether a session that has heard nothing for `silent` counts as quiet.
pub(crate) fn quiet(silent: std::time::Duration) -> bool {
    silent >= QUIET_AFTER
}

fn button(act: SessionAct, label: &str, primary: bool) -> SessionButton {
    SessionButton {
        act,
        label: label.to_owned(),
        primary,
    }
}

/// The panel for a session with `host` that ended as `ending` said.
pub(crate) fn panel(ending: &Ending, host: &str) -> EndedPanel {
    use SessionAct::*;
    let title = if ending.title.is_empty() {
        match ending.kind {
            EndKind::Closed => "Session ended".to_owned(),
            EndKind::Unreachable => format!("Couldn't reach {host}"),
            EndKind::NotInFleet => format!("{host} doesn't admit this device yet"),
            EndKind::Refused => format!("{host} turned this device away"),
            EndKind::Full { .. } | EndKind::TakenOver { .. } | EndKind::Lost | EndKind::Other => {
                format!("Couldn't open {host}")
            }
        }
    } else {
        ending.title.clone()
    };
    let close = |primary| button(Close, "Close", primary);
    let buttons = match ending.step {
        Step::Nothing => vec![close(true)],
        Step::TryAgain => vec![close(false), button(OpenAgain, "Try Again", true)],
        Step::OpenAgain => vec![close(false), button(OpenAgain, "Open Again", true)],
        Step::OpenAgainBeside => vec![close(false), button(OpenAgain, "Open Again", false)],
        Step::DisconnectOthers => {
            vec![
                close(false),
                button(DisconnectOthers, "Disconnect Others", true),
            ]
        }
        Step::Wake => vec![close(false), button(Wake, "Wake", true)],
    };
    EndedPanel {
        title,
        body: sentence(&ending.message),
        buttons,
        terminal: ending.terminal,
        for_ai: None,
    }
}

/// The panel for a session the app itself saw stop (its decoder, its
/// display), or never start (`started` false): why, and Open Again.
/// `session` is the one that stopped, where there is one, for Copy for AI.
pub fn session_stopped(
    session: Option<&crate::Session>,
    host: String,
    why: String,
    started: bool,
) -> EndedPanel {
    use pace_cli::for_ai::{Doing, Report, Trouble};
    let report = match session {
        Some(session) => session.report(Some(Trouble::StoppedHere)),
        None => Report::new(Doing::Opening, Some(Trouble::StoppedHere)),
    };
    let panel = panel(
        &Ending::new(EndKind::Other, why, false)
            .titled(if started {
                format!("The session with {host} stopped")
            } else {
                format!("Couldn't open {host}")
            })
            .offering(Step::OpenAgain),
        &host,
    );
    EndedPanel {
        for_ai: Some(report.text()),
        ..panel
    }
}

fn disconnect() -> SessionButton {
    button(SessionAct::Close, "Disconnect", false)
}

/// The banner of a session with `host` that dropped because of `reason`,
/// nothing having arrived from it since `since`, and is reconnecting, or
/// is waking the computer (`wake`).
pub(crate) fn reconnecting_banner(
    host: &str,
    reason: &str,
    since: std::time::SystemTime,
    wake: WakeOffer,
) -> ReconnectingBanner {
    let waking = wake == WakeOffer::Waking;
    let mut buttons = vec![disconnect()];
    if wake == WakeOffer::Offer {
        buttons.push(button(SessionAct::Wake, "Wake", false));
    }
    buttons.push(button(SessionAct::ReconnectNow, "Reconnect Now", false));
    let said = words::reconnecting(host, &pace_ssh::words::clock(since), reason);
    ReconnectingBanner {
        title: if waking {
            format!("Waking {host}…")
        } else {
            said.title
        },
        body: said.detail,
        buttons,
        attempting: "Connecting…".to_owned(),
        chip: if waking { "Waking" } else { "Reconnecting" }.to_owned(),
        not_sent: format!("Not sent: {host} is reconnecting."),
        not_sent_detail: "What you type until it's back isn't sent.".to_owned(),
    }
}

/// The banner of a session with `host` that has heard nothing from it for
/// `silent_ms` (`SessionStats::silent_ms`), or `None` while that is too
/// short to say: the picture is frozen, and what is typed or pressed is
/// dropped rather than reach the computer late, all at once, when the link
/// comes back. After `pace_network::IDLE_TIMEOUT` the session reconnects,
/// and its own banner takes over.
#[uniffi::export]
pub fn quiet_banner(host: String, silent_ms: u64) -> Option<ReconnectingBanner> {
    let said = words::quiet(&host, silent_ms / 1000);
    quiet(std::time::Duration::from_millis(silent_ms)).then(|| ReconnectingBanner {
        title: said.title,
        body: said.detail,
        // Reconnect Now: a computer that restarted, or a link that moved,
        // need not wait out the connection's timeout
        // (`Session::reconnect_now`).
        buttons: vec![
            disconnect(),
            button(SessionAct::ReconnectNow, "Reconnect Now", false),
        ],
        attempting: "Connecting…".to_owned(),
        chip: "No Answer".to_owned(),
        not_sent: format!("Not sent: nothing is arriving from {host}."),
        not_sent_detail: "What you type until it answers isn't sent.".to_owned(),
    })
}

/// The words of a session that is reaching `host`, with `how` under them
/// (`reached`, or what the computer is waiting for): what a device shows
/// while its session starts.
pub fn connecting(host: &str, how: &str) -> crate::SessionState {
    crate::SessionState::Connecting {
        title: format!("Connecting to {host}…"),
        message: how.to_owned(),
    }
}

/// How a computer is being reached, as the line under Connecting says it:
/// never its address and port, which a person can do nothing with.
pub(crate) fn reached(way: pace_network::reach::Way) -> &'static str {
    use pace_network::reach::Way;
    match way {
        Way::Tailscale => "Over Tailscale.",
        Way::BuiltIn => "Over the built-in Tailscale.",
        Way::Lan => "On the local network.",
        Way::Open => "Over the internet.",
        Way::Given => "",
    }
}

/// A first connection to `host` that has heard nothing for a few seconds
/// and is still trying (`net::first_connect`).
pub(crate) fn still_connecting(host: &str) -> crate::SessionState {
    crate::SessionState::Connecting {
        title: format!("Connecting to {host}…"),
        message: "Still trying. A slow or busy network can take a few seconds more.".to_owned(),
    }
}

/// A session waking `host`: what was asked so far.
pub(crate) fn waking(host: &str, asked: String) -> crate::SessionState {
    crate::SessionState::Connecting {
        title: format!("Waking {host}…"),
        message: asked,
    }
}

/// A session waiting for `host`, which this device began waking `ago`.
pub(crate) fn waiting_for_wake(host: &str, ago: std::time::Duration) -> crate::SessionState {
    crate::SessionState::Connecting {
        title: format!("Waiting for {host} to wake…"),
        message: format!(
            "It was asked to wake {} ago. A computer can take a minute or two to start.",
            pace_cli::wake::seconds(ago)
        ),
    }
}

/// The panel as the `pace` command says it: one line, the heading then
/// the words, and the command for what its main button does.
pub fn command_line(panel: &EndedPanel, host: &str) -> String {
    let mut line = format!("{}: {}", panel.title, panel.body);
    let host = if host.contains(char::is_whitespace) {
        format!("\"{host}\"")
    } else {
        host.to_owned()
    };
    for button in &panel.buttons {
        match button.act {
            SessionAct::Wake => line.push_str(&format!(" To wake it: pace wake {host}")),
            SessionAct::DisconnectOthers => line.push_str(&format!(
                " To open it here anyway: pace open {host} --disconnect-others"
            )),
            _ => {}
        }
    }
    line
}
