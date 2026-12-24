//! How a connection ended: in words for the person (a heading, then what
//! happened and what to do), sorted so the session knows whether to try
//! again, with the one step that can help (`crate::ended` makes the panel
//! of it).

use super::Options;
use crate::{EndKind, ways};
use pace_cli::for_ai::Trouble;
use pace_network::lock::Locked;
use pace_network::{NetError, quinn};
use pace_protocol::guest::words;

/// What the panel offers beside Close: the one step that can help, or
/// none when the words say what to do somewhere else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Nothing here helps: a refusal, a changed key, another version.
    Nothing,
    /// What failed may work in a moment: the link, the computer, a wake.
    TryAgain,
    /// Opening it again works: the main step.
    OpenAgain,
    /// Opening it again works, but someone chose to end it: offered
    /// beside Close, neither pushed.
    OpenAgainBeside,
    /// As many devices have it open as may: Disconnect Others.
    DisconnectOthers,
    /// Nothing answers where the computer was, and the fleet knows how
    /// to wake it: Wake, then open it once it answers.
    Wake,
}

/// How a connection ended, sorted so the app can offer the right next step.
pub struct Ending {
    pub kind: EndKind,
    /// The panel's heading: what failed, or who refused. Empty for the
    /// one its kind gives (`crate::ended::panel`).
    pub title: String,
    /// What happened, and what to do, in sentences.
    pub message: String,
    /// The link failed rather than someone deciding: worth another try, if
    /// the session had worked.
    pub retry: bool,
    /// The computer did not prove the key the roster lists for it. This
    /// device's roster may be the one behind: worth asking once.
    pub wrong_key: bool,
    /// The app chose another picture preset: connect again now.
    pub redial: bool,
    /// What the panel offers beside Close.
    pub step: Step,
    /// The computer answered and said why: its terminal may still open
    /// where its screen did not.
    pub terminal: bool,
    /// The computer turned this device itself away (removed from the
    /// fleet, or not in its list): nothing of it opens here, its terminal
    /// and files neither, and every tab of it says so (`turned_away`).
    pub turned_away: bool,
    /// What went wrong, in words with no names or addresses in them
    /// (Copy for AI): its kind's unless something closer is known.
    pub trouble: Trouble,
}

impl Ending {
    pub(crate) fn new(kind: EndKind, message: impl Into<String>, retry: bool) -> Self {
        Self {
            trouble: crate::for_ai::trouble_of(&kind),
            kind,
            title: String::new(),
            message: message.into(),
            retry,
            wrong_key: false,
            redial: false,
            step: if retry { Step::TryAgain } else { Step::Nothing },
            terminal: false,
            turned_away: false,
        }
    }

    /// The computer refuses this device itself (`turned_away`).
    pub(crate) fn refusing_device(self) -> Self {
        Self {
            turned_away: true,
            terminal: false,
            ..self
        }
    }

    /// With this heading.
    pub(crate) fn titled(self, title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..self
        }
    }

    /// Offering this beside Close.
    pub(crate) fn offering(self, step: Step) -> Self {
        Self { step, ..self }
    }

    /// About this, for Copy for AI.
    pub(crate) fn about(self, trouble: Trouble) -> Self {
        Self { trouble, ..self }
    }

    pub fn left() -> Self {
        Self::new(EndKind::Closed, "You disconnected.", false).offering(Step::OpenAgain)
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::new(EndKind::Other, message, false)
    }
}

/// What a refused key means: the host's roster does not list this device
/// yet. Once an admin device has told it, trying again works.
fn not_in_fleet(target: &str) -> Ending {
    Ending::new(
        EndKind::NotInFleet,
        "It doesn't have this device in its fleet's list yet. If an admin device already added \
         it, open Pace Remote there or run `pace status --sync`, then try again.",
        false,
    )
    .titled(format!("{target} doesn't admit this device yet"))
    .offering(Step::TryAgain)
    .refusing_device()
}

/// The computer ended the session, or refused it, because it no longer
/// admits this device (protocol close code 6, or the removal's words):
/// `said` is its reason.
fn not_admitted(target: &str, said: &str) -> Ending {
    if said == pace_network::exchange::REMOVED_REASON {
        return removed(target);
    }
    if said == pace_network::exchange::HOST_ONLY_REASON {
        return host_only();
    }
    let said = pace_protocol::text::sentence(&pace_protocol::text::shown(said));
    Ending::new(
        EndKind::Refused,
        format!(
            "{said} Nothing on {target} opens here until it admits this device again: an admin \
             device can add it."
        ),
        false,
    )
    .titled(format!("{target} turned this device away"))
    .refusing_device()
}

/// An admin device made this computer host only.
fn host_only() -> Ending {
    let why = pace_network::exchange::HOST_ONLY_REASON;
    Ending::new(EndKind::Refused, pace_protocol::text::sentence(why), false)
        .titled("This computer is host only")
        .refusing_device()
}

/// This device was removed from the fleet, as `target` says.
fn removed(target: &str) -> Ending {
    Ending::new(
        EndKind::Refused,
        format!(
            "{target} says an admin device removed it, so none of your fleet's computers open \
             here, their terminals and files neither. To come back, join your fleet again as a \
             new device."
        ),
        false,
    )
    .titled("This device was removed from your fleet")
    .about(Trouble::Removed)
    .refusing_device()
}

/// What `member`'s computer last said when it turned this device away, as
/// the title, a line break and the words, while no session since was let
/// in. Every tab of that computer ends with it (`RemoteFiles::removed_words`):
/// a Files tab has no connection to notice it by while idle.
pub(crate) fn turned_away(member: &str) -> Option<String> {
    TURNED_AWAY.locked().get(member).cloned()
}

/// Notes how a session with `member` ended, for `turned_away`.
pub(crate) fn note_turned_away(member: &str, ending: Option<&Ending>) {
    let mut kept = TURNED_AWAY.locked();
    match ending {
        Some(e) if e.turned_away => {
            let title = if e.title.is_empty() {
                format!("{member} turned this device away")
            } else {
                e.title.clone()
            };
            kept.insert(member.to_owned(), format!("{title}\n{}", e.message));
        }
        // Let in, or ended for another reason.
        _ => {
            kept.remove(member);
        }
    }
}

static TURNED_AWAY: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, String>>,
> = std::sync::LazyLock::new(Default::default);

/// Nothing answered where `options` looked for the computer: the words
/// name that way, and Wake is offered where the fleet knows how.
fn unreachable(options: &Options) -> Ending {
    let target = &options.target;
    let over = ways::tried(options.way, options.addr);
    let check = ways::check(options.way);
    let (message, again) = if options.wakeable {
        (
            format!(
                "It isn't answering {over}, and may be asleep: Wake starts it. If it's awake, \
                 check that it's sharing{check}."
            ),
            Step::Wake,
        )
    } else {
        let mut message =
            format!("It isn't answering {over}. Check that it's on and sharing{check}.");
        if let Some(no_sender) = &options.no_sender {
            message = format!("{message} {no_sender}");
        }
        (message, Step::TryAgain)
    };
    Ending::new(EndKind::Unreachable, message, true)
        .titled(format!("Couldn't reach {target}"))
        .offering(again)
}

/// The computer and this device couldn't read each other: which of the two
/// to update, by their versions where the computer's is known.
pub(crate) fn other_build(target: &str, theirs: Option<&str>) -> Ending {
    use std::cmp::Ordering;
    let ours = pace_update::VERSION;
    let order = theirs.and_then(|theirs| {
        let (a, b) = (
            semver::Version::parse(theirs).ok()?,
            semver::Version::parse(ours).ok()?,
        );
        Some(a.cmp(&b))
    });
    let (title, message) = match (theirs, order) {
        (Some(theirs), Some(Ordering::Less)) => (
            format!("{target} needs an update"),
            format!(
                "It has Pace Remote {theirs} and this device {ours}, which can't talk to each \
                 other. Update {target}, then open it again."
            ),
        ),
        (Some(theirs), Some(Ordering::Greater)) => (
            "This device needs an update".to_owned(),
            format!(
                "{target} has Pace Remote {theirs} and this device {ours}, which can't talk to \
                 each other. Update this device, then open {target} again."
            ),
        ),
        (Some(theirs), _) => (
            format!("{target} and this device need the same build"),
            format!(
                "Both have Pace Remote {theirs}, but from builds that can't talk to each other. \
                 Install the same build on both."
            ),
        ),
        (None, _) => (
            format!("Couldn't read what {target} sent"),
            format!(
                "It likely has another version of Pace Remote than this device ({ours}). Update \
                 both to the same version, then open it again."
            ),
        ),
    };
    Ending::new(EndKind::Refused, message, false)
        .titled(title)
        .about(Trouble::OtherBuild)
}

/// What a host said as it ended the session or turned this device away:
/// a session that `failed` on the computer (its capture, its encoder, an
/// exchange that took too long) may work if tried again; anything else is
/// its decision.
pub(crate) fn said_bye(target: &str, reason: &str, failed: bool) -> Ending {
    // Refusing this device itself: its terminal is refused the same way.
    if reason == pace_network::exchange::REMOVED_REASON {
        return removed(target);
    }
    if reason == pace_network::exchange::HOST_ONLY_REASON {
        return host_only();
    }
    let trouble = Trouble::of_reason(reason).unwrap_or(if failed {
        Trouble::StoppedSharing
    } else {
        Trouble::Refused
    });
    let reason = pace_protocol::text::sentence(&pace_protocol::text::shown(reason));
    let ending = if failed {
        Ending::new(EndKind::Closed, reason, false)
            .titled(format!("{target} stopped the session"))
            .offering(Step::TryAgain)
    } else {
        Ending::new(EndKind::Refused, reason, false)
            .titled(format!("{target} turned this device away"))
    };
    Ending {
        terminal: true,
        trouble,
        ..ending
    }
}

/// Puts an error into words for someone holding a phone, and says whether
/// it is worth trying again.
pub fn explain_error(e: &anyhow::Error, options: &Options) -> Ending {
    let target = options.target.as_str();
    // A guest is told what a guest can do about it: nothing here is its
    // fleet's, and the computer's own words say why it was not let in.
    if options.guest.is_some()
        && let Some(e) = e.downcast_ref::<NetError>()
    {
        match e {
            NetError::Unreachable(_) | NetError::Bind(..) => {
                return Ending::new(EndKind::Unreachable, guest_unreachable(target), true)
                    .titled(format!("Couldn't reach {target}"))
                    .about(Trouble::GuestNoAnswer);
            }
            NetError::Refused(reason) => {
                return Ending::new(
                    EndKind::Refused,
                    pace_protocol::text::sentence(reason),
                    false,
                )
                .titled(format!("{target} didn't let this device in"));
            }
            NetError::Fleet(reason) => {
                return Ending::other(pace_protocol::text::sentence(reason))
                    .titled(format!("Couldn't open {target}"));
            }
            _ => {}
        }
    }
    if let Some(e) = e.downcast_ref::<NetError>() {
        return match e {
            NetError::KeyRefused(_) => not_in_fleet(target),
            NetError::Unreachable(_) | NetError::Bind(..) => unreachable(options),
            NetError::HostKeyChanged { addr, expected } if options.roster_pin => Ending {
                wrong_key: true,
                ..Ending::new(
                    EndKind::Refused,
                    format!(
                        "The computer answering at {addr} didn't prove the key your fleet lists \
                         for {target} ({expected}), so this device stopped: another computer may \
                         be answering in its place. If {target} was set up again, sync your \
                         fleet from an admin device, then open it again."
                    ),
                    false,
                )
                .titled(format!("Couldn't confirm it's {target}"))
                .about(Trouble::OtherKey)
            },
            NetError::HostKeyChanged { .. } => Ending::new(
                EndKind::Refused,
                "It's showing a different key from the one it showed a moment ago, so something \
                 else may be answering in its place.",
                false,
            )
            .titled(format!("Couldn't confirm it's {target}"))
            .about(Trouble::OtherKey),
            NetError::Refused(reason) => said_bye(target, reason, false),
            NetError::Fleet(reason) if reason.contains("not in this device's fleet roster") => {
                Ending::new(
                    EndKind::Refused,
                    format!(
                        "Pace Remote won't show it anything. If it was just added, {} If not, add \
                         it from an admin device.",
                        // A phone's list refreshes by a pull; a desktop's by asking the fleet.
                        if cfg!(any(target_os = "ios", target_os = "android")) {
                            "pull down on Your Fleet to refresh."
                        } else {
                            "run `pace status --sync` here."
                        }
                    ),
                    false,
                )
                .titled(format!("{target} isn't in this device's fleet"))
                .about(Trouble::NotOfThisFleet)
            }
            NetError::Fleet(reason) => Ending::other(pace_protocol::text::sentence(reason))
                .titled(format!("Couldn't open {target}")),
            // Proved with the fleet's signed roster: no point trying again.
            NetError::Removed { .. } => removed(target),
            NetError::HostRemoved { .. } => Ending::new(
                EndKind::Refused,
                "Your fleet's list says an admin device removed it, so this device won't open \
                 it. If it should be in your fleet, add it again from an admin device.",
                false,
            )
            .titled(format!("{target} was removed from your fleet"))
            .about(Trouble::ComputerRemoved),
            NetError::OtherBuild { theirs, .. } => other_build(target, theirs.as_deref()),
            NetError::Lost(e) => lost(e, target, options),
            other => Ending::new(
                EndKind::Lost,
                pace_protocol::text::sentence(&other.to_string()),
                true,
            ),
        };
    }
    match e.downcast_ref::<quinn::ConnectionError>() {
        Some(e) => lost(e, target, options),
        None => Ending::other(format!("The session with {target} ended: {e:#}.")),
    }
}

/// What a guest is told when nothing answers where its invite said.
pub fn guest_unreachable(target: &str) -> String {
    words::unreachable(target)
}

/// The ending for a connection QUIC reports closed for `error`.
fn lost(error: &quinn::ConnectionError, target: &str, options: &Options) -> Ending {
    use pace_protocol::control::{
        CLOSE_AGENT_STOPPED, CLOSE_DISCONNECTED, CLOSE_FULL, CLOSE_INVITE_ENDED, CLOSE_OTHER_BUILD,
        CLOSE_TAKEN_OVER,
    };
    use quinn::ConnectionError as E;
    match error {
        E::LocallyClosed => Ending::left(),
        e if pace_network::reconnect::not_taking(e) => Ending::new(
            EndKind::Unreachable,
            crate::reconnecting::not_taking_words(target),
            true,
        ),
        // Code 0 is the host stopping or ending its side: a restart, most
        // likely. Any other code is a decision (in use, not admitted).
        E::ApplicationClosed(close) => {
            let said = String::from_utf8_lossy(&close.reason).into_owned();
            // A peer's word: plain text, cut short.
            let by = pace_protocol::text::shown_within(&said, 64).into_owned();
            let code = u64::from(close.error_code);
            if code == u64::from(CLOSE_OTHER_BUILD) {
                return other_build(target, Some(by.as_str()).filter(|v| !v.is_empty()));
            }
            if code == u64::from(CLOSE_FULL) && options.guest.is_some() {
                let full = words::full(target);
                return Ending::new(EndKind::Refused, full.detail, false)
                    .titled(full.title)
                    .offering(Step::TryAgain);
            }
            if code == u64::from(CLOSE_FULL) {
                let who = if by.is_empty() {
                    "other devices"
                } else {
                    by.as_str()
                };
                return Ending::new(
                    EndKind::Full { on: by.clone() },
                    "That's the most devices it can have open at once. Disconnect Others ends \
                     their sessions and opens it here.",
                    false,
                )
                .titled(format!("{target} is open on {who}"))
                .offering(Step::DisconnectOthers);
            }
            if code == u64::from(CLOSE_TAKEN_OVER) {
                let who = if by.is_empty() {
                    "another device"
                } else {
                    by.as_str()
                };
                return Ending::new(
                    EndKind::TakenOver { by: by.clone() },
                    format!("Your session with {target} ended. Open Again joins {who} there."),
                    false,
                )
                .titled(if by.is_empty() {
                    "Another device disconnected this one".to_owned()
                } else {
                    format!("{by} disconnected this device")
                })
                .offering(Step::OpenAgain);
            }
            if code == u64::from(CLOSE_INVITE_ENDED) {
                let why = if said.is_empty() {
                    "this invite is over".to_owned()
                } else {
                    by.clone()
                };
                return Ending::new(
                    EndKind::Refused,
                    format!("Your visit to {target} ended: {why}."),
                    false,
                )
                .titled("Your visit ended")
                .about(Trouble::Chosen);
            }
            if code == u64::from(CLOSE_AGENT_STOPPED) {
                // Words for the agent, which reads them as its tool's
                // error: what happened, and that it is not to go round it.
                let left = said
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|s| *s > 0)
                    .map(|s| {
                        format!(
                            " {target} turns away agents from this device for {} more {}.",
                            s.div_ceil(60).max(1),
                            if s > 60 { "minutes" } else { "minute" }
                        )
                    })
                    .unwrap_or_default();
                return Ending::new(
                    EndKind::Refused,
                    format!(
                        "They chose Stop on {target}'s screen. Don't try again unless your user \
                         asks you to.{left}"
                    ),
                    false,
                )
                .titled(format!("The person at {target} stopped this agent"))
                .about(Trouble::Chosen);
            }
            if code == u64::from(CLOSE_DISCONNECTED) {
                // Not a way to keep a device out: opening it again works,
                // and is offered, though not pushed.
                return Ending::new(
                    EndKind::Refused,
                    "Your session ended there, and doesn't reconnect by itself.",
                    false,
                )
                .titled(format!("Someone at {target} disconnected this device"))
                .offering(Step::OpenAgainBeside)
                .about(Trouble::Chosen);
            }
            // This device opened the computer again, in another window or
            // app: nothing went wrong, and opening it here again is the
            // way back (docs/protocol.md, code 2).
            if code == 2 {
                return Ending::new(
                    EndKind::Closed,
                    "This device opened it again, so the session moved there. Open Again \
                     brings it back here.",
                    false,
                )
                .titled(format!("{target} is open in another window"))
                .offering(Step::OpenAgain)
                .about(Trouble::Chosen);
            }
            // This device is no longer admitted there: told as it
            // happens (6), or after a removed device was told (4).
            if code == 6 || (code == 4 && said == pace_network::exchange::REMOVED_REASON) {
                return not_admitted(target, &said);
            }
            if code == 0 {
                Ending::new(
                    EndKind::Lost,
                    crate::reconnecting::stopped_words(target, &said),
                    true,
                )
                .about(Trouble::Stopped)
            } else {
                // Code 4: the session failed on the computer; 5: the fleet
                // exchange failed or took too long, said with no goodbye.
                said_bye(target, &said, matches!(code, 4 | 5))
            }
        }
        E::TimedOut => Ending::new(
            EndKind::Lost,
            words::timed_out(target, pace_network::IDLE_TIMEOUT.as_secs()),
            true,
        ),
        E::Reset => Ending::new(
            EndKind::Lost,
            crate::reconnecting::reset_words(target),
            true,
        ),
        other => match pace_network::explain(other.clone(), options.own) {
            NetError::KeyRefused(_) => not_in_fleet(target),
            e => Ending::new(
                EndKind::Lost,
                pace_protocol::text::sentence(&e.to_string()),
                true,
            ),
        },
    }
}
