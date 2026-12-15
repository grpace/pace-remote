//! The home router's part in a guest from elsewhere: one task that holds
//! the guest port open on the router for exactly as long as an invite to
//! someone elsewhere lives (`pace_network::portmap` does the asking): a mapping
//! on IPv4, a pinhole in its firewall on IPv6, each on its own.
//!
//! It runs beside the host's loop, because a router can take seconds to
//! answer and no viewer should wait for it. It lets go when the last such
//! invite ends and when the host stops; a host that crashed takes the
//! mapping away at its next start, from the record written before asking.

use pace_network::{
    guest::Invites,
    portmap::{self, DoorGate, Mapping, six, six::Pinhole},
};
use pace_protocol::control::{AlsoOpen, DoorBlocked, Elsewhere, OpenedBy};
use std::{
    net::{SocketAddr, SocketAddrV4},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};

/// The most a router is given to answer, all ways of asking together.
const OPEN_WITHIN: Duration = Duration::from_secs(10);

/// How long after the last invite ends the port stays, so the guest whose
/// invite it was hears why its session ended.
const LINGER: Duration = Duration::from_secs(3);

/// How soon a renewal that failed is tried again, and how many may fail
/// before the port counts as lost.
const RETRY: Duration = Duration::from_secs(60);
const RENEWALS_MISSED: u32 = 3;

/// The file that says what is open on the router, in the host's folder.
const RECORD: &str = "guest-router.json";
/// The same for the IPv6 pinhole.
const RECORD_V6: &str = "guest-router6.json";

enum Ask {
    Open {
        door: Vec<SocketAddr>,
        door_v6: Vec<SocketAddr>,
        by_hand: Option<SocketAddrV4>,
        reply: oneshot::Sender<Elsewhere>,
    },
    Stop(oneshot::Sender<()>),
}

/// What is holding the guest port open to the internet.
enum Held {
    Mapped(Mapping),
    /// A person forwarded it on their router, and named the address.
    ByHand(SocketAddrV4),
}

/// The host's handle on the task.
pub struct Router {
    asks: mpsc::Sender<Ask>,
    /// Read by the guest listeners for every caller from beyond the local
    /// network.
    pub gate: Arc<DoorGate>,
}

impl Router {
    /// Starts the task, which first clears anything a crash left behind.
    pub fn start(invites: Arc<Invites>, data_dir: &std::path::Path) -> Self {
        let (asks, asked) = mpsc::channel(8);
        let gate = Arc::new(DoorGate::default());
        tokio::spawn(keep(invites, data_dir.join(RECORD), gate.clone(), asked));
        Self { asks, gate }
    }

    /// Opens the way in from the internet, or says why it cannot be.
    /// `door` is where the guest port is open now, `door_v6` its public
    /// IPv6 addresses; `by_hand` the public address a person forwarded, if
    /// they named one.
    pub async fn open(
        &self,
        door: Vec<SocketAddr>,
        door_v6: Vec<SocketAddr>,
        by_hand: Option<SocketAddrV4>,
    ) -> Elsewhere {
        let (reply, answer) = oneshot::channel();
        let asked = self.asks.send(Ask::Open {
            door,
            door_v6,
            by_hand,
            reply,
        });
        if asked.await.is_err() {
            return Elsewhere::Blocked {
                why: DoorBlocked::Refused,
            };
        }
        answer.await.unwrap_or(Elsewhere::Blocked {
            why: DoorBlocked::Refused,
        })
    }

    /// The host is stopping: lets go of the port and waits for that.
    pub async fn stop(&self) {
        let (done, stopped) = oneshot::channel();
        if self.asks.send(Ask::Stop(done)).await.is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(6), stopped).await;
        }
    }
}

fn now() -> u64 {
    pace_protocol::now_micros() / 1_000_000
}

/// Waits until `at`, or forever without one.
async fn until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// How the way in stands, from what is held now. `blocked` is why IPv4 is
/// not open, when it is not.
fn standing(held: &Option<Held>, hole: &Option<Pinhole>, blocked: DoorBlocked) -> Elsewhere {
    let v4 = held.as_ref().map(|held| match held {
        Held::Mapped(mapping) => (SocketAddr::V4(mapping.public), mapping.by),
        Held::ByHand(public) => (SocketAddr::V4(*public), OpenedBy::ByHand),
    });
    let v6 = hole
        .as_ref()
        .map(|hole| (SocketAddr::V6(hole.public), hole.by));
    match (v4, v6) {
        (None, None) => Elsewhere::Blocked { why: blocked },
        (None, Some((at, by))) => Elsewhere::Open {
            at,
            by,
            also: None,
            no_ipv4: Some(blocked),
        },
        (Some((at, by)), None) => Elsewhere::Open {
            at,
            by,
            also: None,
            no_ipv4: None,
        },
        // A pinhole the router said it holds is tried first. An address
        // nothing was asked about may sit behind a firewall, so it waits
        // behind a mapping that is known to be there.
        (Some(four), Some(six)) => {
            let (first, second) = if six.1 == OpenedBy::Direct {
                (four, six)
            } else {
                (six, four)
            };
            Elsewhere::Open {
                at: first.0,
                by: first.1,
                also: Some(AlsoOpen {
                    at: second.0,
                    by: second.1,
                }),
                no_ipv4: None,
            }
        }
    }
}

async fn keep(
    invites: Arc<Invites>,
    file: PathBuf,
    gate: Arc<DoorGate>,
    mut asks: mpsc::Receiver<Ask>,
) {
    let file_v6 = file.with_file_name(RECORD_V6);
    portmap::clear_leftover(&file).await;
    six::clear_leftover(&file_v6).await;
    let mut held: Option<Held> = None;
    let mut hole: Option<Pinhole> = None;
    // Why IPv4 is not open, for as long as it is not.
    let mut blocked = DoorBlocked::NoRouter;
    let mut changed = invites.watch();
    let mut closing: Option<Instant> = None;
    let mut renewing: Option<Instant> = None;
    let mut renewing_v6: Option<Instant> = None;
    let mut missed = 0;
    let mut missed_v6 = 0;
    loop {
        tokio::select! {
            asked = asks.recv() => match asked {
                Some(Ask::Open { door, door_v6, by_hand, reply }) => {
                    closing = None;
                    // Side by side: neither way of asking waits on the other.
                    let (why, ()) = tokio::join!(
                        open(&mut held, &door, by_hand, &file, &gate),
                        open_v6(&mut hole, &door_v6, &file_v6, &gate),
                    );
                    if let Some(why) = why {
                        blocked = why;
                    }
                    missed = 0;
                    missed_v6 = 0;
                    renewing = match &held {
                        Some(Held::Mapped(mapping)) => Some(Instant::now() + mapping.renew_in()),
                        _ => None,
                    };
                    renewing_v6 = hole.as_ref().map(|hole| Instant::now() + hole.renew_in());
                    let _ = reply.send(standing(&held, &hole, blocked));
                }
                Some(Ask::Stop(done)) => {
                    release(&mut held, &gate).await;
                    release_v6(&mut hole, &gate).await;
                    let _ = done.send(());
                    return;
                }
                None => {
                    release(&mut held, &gate).await;
                    release_v6(&mut hole, &gate).await;
                    return;
                }
            },
            heard = changed.changed() => {
                if heard.is_err() {
                    release(&mut held, &gate).await;
                    release_v6(&mut hole, &gate).await;
                    return;
                }
                if invites.wants_router(now()) {
                    closing = None;
                } else if (held.is_some() || hole.is_some()) && closing.is_none() {
                    closing = Some(Instant::now() + LINGER);
                }
            }
            () = until(closing) => {
                closing = None;
                if !invites.wants_router(now()) {
                    release(&mut held, &gate).await;
                    release_v6(&mut hole, &gate).await;
                    renewing = None;
                    renewing_v6 = None;
                }
            }
            () = until(renewing) => {
                let Some(Held::Mapped(mapping)) = &mut held else {
                    renewing = None;
                    continue;
                };
                let before = mapping.public;
                match mapping.renew().await {
                    Ok(()) => {
                        missed = 0;
                        renewing = Some(Instant::now() + mapping.renew_in());
                        if mapping.public != before {
                            tracing::warn!(
                                "the router's public address moved to {}: links already sent \
                                 name the old one",
                                mapping.public
                            );
                            invites.set_all_elsewhere(standing(&held, &hole, blocked));
                        }
                    }
                    Err(failure) => {
                        missed += 1;
                        tracing::warn!(
                            "the router did not renew the guest port ({} of {RENEWALS_MISSED}): {}",
                            missed,
                            failure.detail
                        );
                        if missed >= RENEWALS_MISSED || failure.why != DoorBlocked::Lost {
                            release(&mut held, &gate).await;
                            renewing = None;
                            blocked = failure.why;
                            invites.set_all_elsewhere(standing(&held, &hole, blocked));
                        } else {
                            renewing = Some(Instant::now() + RETRY);
                        }
                    }
                }
            }
            () = until(renewing_v6) => {
                let Some(pinhole) = &mut hole else {
                    renewing_v6 = None;
                    continue;
                };
                let before = pinhole.public;
                match pinhole.renew().await {
                    Ok(()) => {
                        missed_v6 = 0;
                        renewing_v6 = Some(Instant::now() + pinhole.renew_in());
                        if pinhole.public != before {
                            tracing::warn!(
                                "the router moved the guest port's IPv6 address to {}: links \
                                 already sent name the old one",
                                pinhole.public
                            );
                            invites.set_all_elsewhere(standing(&held, &hole, blocked));
                        }
                    }
                    Err(why) => {
                        missed_v6 += 1;
                        tracing::warn!(
                            "the guest port's IPv6 pinhole was not renewed ({missed_v6} of \
                             {RENEWALS_MISSED}): {why}"
                        );
                        if missed_v6 >= RENEWALS_MISSED {
                            release_v6(&mut hole, &gate).await;
                            renewing_v6 = None;
                            invites.set_all_elsewhere(standing(&held, &hole, blocked));
                        } else {
                            renewing_v6 = Some(Instant::now() + RETRY);
                        }
                    }
                }
            }
        }
    }
}

/// Makes sure the guest port is open to the internet on IPv4. `None` when
/// it is, or why it cannot be.
async fn open(
    held: &mut Option<Held>,
    door: &[SocketAddr],
    by_hand: Option<SocketAddrV4>,
    file: &std::path::Path,
    gate: &DoorGate,
) -> Option<DoorBlocked> {
    // A forward a person made and named is used as it stands: the router
    // is not asked for anything.
    if let Some(public) = by_hand {
        // The firewall sees the guest port, whatever port the router
        // forwards to it from outside.
        let guest_port = door
            .iter()
            .find(|at| at.is_ipv4())
            .map_or(public.port(), SocketAddr::port);
        if firewall_blocks(guest_port).await {
            return Some(DoorBlocked::Firewall);
        }
        if matches!(held, Some(Held::Mapped(_))) {
            release(held, gate).await;
        }
        gate.open_by_hand();
        *held = Some(Held::ByHand(public));
        return None;
    }
    match held {
        Some(Held::Mapped(_)) => return None,
        // The address that was named is no longer set.
        Some(Held::ByHand(_)) => release(held, gate).await,
        None => {}
    }
    let target = match portmap::target(door) {
        Ok(target) => target,
        Err(failure) => {
            tracing::info!(
                "the guest port was not asked of a router: {}",
                failure.detail
            );
            return Some(failure.why);
        }
    };
    // Nothing is opened on the router for callers this computer would drop.
    if firewall_blocks(target.port).await {
        return Some(DoorBlocked::Firewall);
    }
    match tokio::time::timeout(OPEN_WITHIN, portmap::open(target, file)).await {
        Ok(Ok(mapping)) => {
            tracing::info!(
                "the router at {} opened the guest port: {} leads to {}:{} ({:?})",
                target.gateway,
                mapping.public,
                target.local,
                target.port,
                mapping.by
            );
            gate.open_at(mapping.internal());
            *held = Some(Held::Mapped(mapping));
            None
        }
        Ok(Err(failure)) => {
            tracing::warn!(
                "the router at {} did not open the guest port: {}",
                target.gateway,
                failure.detail
            );
            Some(failure.why)
        }
        Err(_) => {
            tracing::warn!("the router at {} took too long to answer", target.gateway);
            // It may have heard the request all the same.
            portmap::clear_leftover(file).await;
            Some(DoorBlocked::NoRouter)
        }
    }
}

/// Makes sure the guest port is open to the internet on IPv6, where this
/// computer has a public address. A computer without one simply has no
/// second way in, so nothing here is an error to report.
async fn open_v6(
    hole: &mut Option<Pinhole>,
    door: &[SocketAddr],
    file: &std::path::Path,
    gate: &DoorGate,
) {
    if hole.is_some() {
        return;
    }
    let Some(target) = six::target(door) else {
        return;
    };
    if firewall_blocks(target.port).await {
        tracing::info!("this computer's firewall would drop guests on IPv6: not named");
        return;
    }
    match tokio::time::timeout(OPEN_WITHIN, six::open(target, file)).await {
        Ok(Ok(pinhole)) => {
            tracing::info!(
                "the guest port is open on IPv6 at {} ({:?})",
                pinhole.public,
                pinhole.by
            );
            gate.open_v6(pinhole.internal());
            *hole = Some(pinhole);
        }
        Ok(Err(why)) => tracing::warn!("the guest port is not open on IPv6: {why}"),
        Err(_) => {
            tracing::warn!("the router took too long to answer about IPv6");
            six::clear_leftover(file).await;
        }
    }
}

/// Nobody from outside is heard on IPv4 from here on, and the router lets
/// go.
async fn release(held: &mut Option<Held>, gate: &DoorGate) {
    gate.close_v4();
    match held.take() {
        Some(Held::Mapped(mapping)) => {
            let public = mapping.public;
            if mapping.close().await {
                tracing::info!("the router closed the guest port at {public}");
            } else {
                tracing::warn!(
                    "the router did not answer when asked to close the guest port at {public}: \
                     it is asked again at the next start, and its lease runs out by itself"
                );
            }
        }
        Some(Held::ByHand(public)) => {
            tracing::info!(
                "no invite is left for someone elsewhere: callers at {public} are no longer \
                 heard. The forward on your router is yours to remove"
            );
        }
        None => {}
    }
}

/// Nobody from outside is heard on IPv6 from here on, and any pinhole goes.
async fn release_v6(hole: &mut Option<Pinhole>, gate: &DoorGate) {
    gate.close_v6();
    if let Some(pinhole) = hole.take() {
        let public = pinhole.public;
        if pinhole.close().await {
            tracing::info!("the guest port is closed on IPv6 at {public}");
        } else {
            tracing::warn!(
                "the router did not answer when asked to close the pinhole at {public}: it is \
                 asked again at the next start, and its lease runs out by itself"
            );
        }
    }
}

/// Whether this computer's own firewall would drop a caller from the
/// internet at the guest port. The rule covers IPv4 and IPv6 alike.
#[cfg(windows)]
async fn firewall_blocks(port: u16) -> bool {
    !tokio::task::spawn_blocking(move || crate::windows::firewall::allows_elsewhere(port))
        .await
        .unwrap_or(true)
}

/// Whether this computer's own firewall would drop a caller from the
/// internet at the guest port: firewalld or ufw, as far as they can be
/// read. What cannot be read is not held against the invite.
#[cfg(target_os = "linux")]
async fn firewall_blocks(port: u16) -> bool {
    use crate::linux::firewall::Verdict;
    let verdict =
        tokio::task::spawn_blocking(move || crate::linux::firewall::udp_from_outside(port))
            .await
            .unwrap_or_else(|e| Verdict::Unknown(e.to_string()));
    match verdict {
        Verdict::Allows(why) => {
            tracing::info!("this computer's firewall lets the guest port in: {why}");
            false
        }
        Verdict::Blocks { why, fix } => {
            tracing::warn!("the guest port was not opened: {why}. {fix}");
            true
        }
        Verdict::Unknown(why) => {
            tracing::info!("this computer's firewall was not read ({why}); opening anyway");
            false
        }
    }
}

/// Whether this computer's own firewall would drop a caller from the
/// internet at the guest port: the application firewall blocking every
/// incoming connection, or this program. A program it has not been asked
/// about yet is asked about at the first caller, so that does not count.
#[cfg(target_os = "macos")]
async fn firewall_blocks(_port: u16) -> bool {
    use crate::macos::firewall::State;
    let state = tokio::task::spawn_blocking(crate::macos::firewall::state)
        .await
        .unwrap_or(State::Unknown);
    let blocks = matches!(state, State::BlockAll | State::Blocked);
    if blocks {
        tracing::warn!(
            "the guest port was not opened: the macOS firewall blocks this program's incoming \
             connections"
        );
    }
    blocks
}
