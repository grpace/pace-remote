//! Reconnecting, the phone's side of `pace_network::reconnect`, which the
//! desktop viewer shares: what one attempt may take, the wait between
//! attempts, and what cuts it short (waking from sleep, the network
//! changing, the person touching the screen, the app coming back to the
//! foreground).

use crate::net;
use pace_network::reconnect::{self, Failure, Nudge, Nudges};
use pace_protocol::input::InputEvent;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

/// What a close with code 0 from the host means: a host that stopped is
/// most often restarting (an update, a reboot), and the session keeps
/// trying until it is back.
pub(crate) fn stopped_words(target: &str, said: &str) -> String {
    pace_protocol::guest::words::stopped(target, said)
}

/// A stateless reset: the host no longer knows the connection, because it
/// restarted or gave up on it.
pub(crate) fn reset_words(target: &str) -> String {
    format!("{target} lost track of this session. It may have restarted.")
}

/// A host that refused the connection because it is stopping or starting.
pub(crate) fn not_taking_words(target: &str) -> String {
    format!("{target} isn't taking connections right now: it's busy, or starting up.")
}

/// What the banner says: why the session dropped, kept from its first
/// ending. Each try's own outcome is for the log.
pub(crate) fn reason(cause: &mut Option<String>, latest: String) -> String {
    cause.get_or_insert(latest).clone()
}

/// When anything last arrived from the computer, on this device's clock:
/// since when a session that dropped has been without it. Now, for a
/// session that never heard it.
pub(crate) fn last_heard(shared: &net::Shared) -> SystemTime {
    match shared.last_heard_us.load(Ordering::Relaxed) {
        0 => SystemTime::now(),
        us => UNIX_EPOCH + Duration::from_micros(us),
    }
}

/// How long nothing has arrived from the computer: zero before anything
/// could (`SessionStats::silent_ms`, and what input waits on), and while
/// the app is off the screen, where the system suspends it and it hears
/// nothing whatever arrives.
pub(crate) fn silent_for(shared: &net::Shared) -> Duration {
    if shared.away.load(Ordering::Relaxed) {
        return Duration::ZERO;
    }
    match shared.last_heard_us.load(Ordering::Relaxed) {
        0 => Duration::ZERO,
        us => Duration::from_micros(pace_protocol::now_micros().saturating_sub(us)),
    }
}

/// Whether `event` is one that is dropped while the session is quiet
/// (`ended::quiet`): a press, a move, a scroll or text. A release goes, so
/// a key or button held before the link went quiet is let go there.
/// Controllers keep their own rule: each state replaces the last.
pub(crate) fn dropped_while_quiet(event: &InputEvent) -> bool {
    match event {
        InputEvent::Key { down, .. } | InputEvent::Button { down, .. } => *down,
        InputEvent::PointerAbs { .. }
        | InputEvent::PointerRel { .. }
        | InputEvent::Wheel { .. }
        | InputEvent::Text(_) => true,
        _ => false,
    }
}

/// How an ending counts for the wait before the next attempt.
pub(crate) fn failure(ending: &net::Ending, target: &str) -> Failure {
    if ending.message == net::NO_ANSWER || ending.message == not_taking_words(target) {
        Failure::NoAnswer
    } else {
        Failure::Other
    }
}

/// What comes after a wait between attempts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Next {
    /// The next attempt.
    Attempt,
    /// Wake the computer first: its person chose Wake on the banner.
    Wake,
}

/// Waits `wait` before the next attempt, or less: the app asked to try now
/// (`wake`) or to wake the computer (`rouse`), this device woke from
/// sleep, its network changed, or the person touched the screen. The last
/// two no sooner than a second after the attempt before started
/// (`started`). Input made meanwhile is thrown away, never replayed.
/// `None` when the app left the session.
pub(crate) async fn wait(
    wait: Duration,
    started: Instant,
    nudges: &mut Nudges,
    wake: &mut mpsc::UnboundedReceiver<()>,
    rouse: &mut mpsc::UnboundedReceiver<()>,
    input: &mut mpsc::UnboundedReceiver<InputEvent>,
) -> Option<Next> {
    nudges.reset();
    let timer = tokio::time::sleep(wait);
    let soonest = started + reconnect::NUDGE_GAP;
    tokio::select! {
        () = timer => {}
        Some(()) = wake.recv() => {}
        Some(()) = rouse.recv() => return Some(Next::Wake),
        nudge = nudges.next() => {
            tracing::info!("{nudge:?}: trying now");
            if !matches!(nudge, Nudge::Woke(_)) {
                tokio::time::sleep_until(soonest.into()).await;
            }
        }
        event = input.recv() => {
            event?;
            tracing::info!("input while reconnecting: trying now");
            tokio::time::sleep_until(soonest.into()).await;
        }
    }
    Some(Next::Attempt)
}

/// Ends when this device wakes from a sleep longer than the host waits
/// for a silent viewer: the host has given up on the connection, so the
/// session reconnects now rather than wait to be told.
pub(crate) async fn slept_past_idle(target: &str) -> net::Ending {
    let mut nudges = Nudges::new();
    loop {
        if let Nudge::Woke(slept) = nudges.next().await
            && slept >= pace_network::IDLE_TIMEOUT
        {
            return net::Ending::new(
                crate::EndKind::Lost,
                format!(
                    "This device was asleep for {} seconds, longer than {target} waits.",
                    slept.as_secs()
                ),
                true,
            );
        }
    }
}

/// The device's network changed (on Apple platforms, `NWPathMonitor` saw
/// a new path that is satisfied): a session waiting to reconnect tries at
/// once. A session that is connected keeps its connection, which the
/// tailnet carries across the change.
#[uniffi::export]
pub fn network_changed() {
    reconnect::network_changed();
}
