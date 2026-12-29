//! The fleet exchange: the first bidirectional stream of every connection.
//!
//! The client opens it and says what the connection is for and which
//! roster it holds (`FleetHello`). The host answers with its own
//! (`FleetWelcome`), passing its signed roster along when the client's is
//! older. The client then checks the host's key against the roster, the
//! newer one if it just got it, and passes its own roster along if the
//! host's is older. Each side takes a roster only if its own root key
//! signed it and it is newer. A viewing session follows on the next
//! stream; a sync ends here.
//!
//! A machine waiting to join a fleet runs the pairing on the same stream
//! instead; see [`crate::join`].

use crate::{
    Fingerprint, NetError,
    fleet::{Fleet, FleetDir, FleetError},
    recv_control, send_control,
};
use pace_protocol::{
    VERSION,
    control::{Control, FleetState, Purpose},
};
use quinn::{Connection, RecvStream, SendStream};
use std::time::Duration;

pub(crate) fn fleet_err(e: FleetError) -> NetError {
    NetError::Fleet(e.to_string())
}

pub(crate) async fn recv(stream: &mut RecvStream) -> Result<Control, NetError> {
    recv_control(stream)
        .await?
        .ok_or_else(|| NetError::Control("the peer closed the fleet exchange early".into()))
}

/// Says why, then ends the stream and waits briefly for the peer to read it.
pub(crate) async fn refuse(send: &mut SendStream, reason: &str) {
    let _ = send_control(
        send,
        &Control::Bye {
            reason: reason.to_owned(),
        },
    )
    .await;
    finish(send).await;
}

/// Turns a join's code away for a reason the person acts on
/// (`Control::JoinRefused`), and ends this side of the stream.
pub(crate) async fn refuse_join(
    send: &mut SendStream,
    why: pace_protocol::control::JoinRefusal,
    detail: &str,
) {
    let _ = send_control(
        send,
        &Control::JoinRefused {
            why,
            detail: detail.to_owned(),
        },
    )
    .await;
    finish(send).await;
}

pub(crate) async fn finish(send: &mut SendStream) {
    let _ = send.finish();
    let _ = tokio::time::timeout(Duration::from_secs(1), send.stopped()).await;
}

pub(crate) fn now_secs() -> u64 {
    pace_protocol::now_micros() / 1_000_000
}

/// Where the client stands with the host after the exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostStanding {
    /// The roster lists the host's key: trusted, by this name.
    Member(String),
    /// This device is in no fleet, so the roster says nothing about the
    /// host: only a caller that trusts it some other way goes on (a join
    /// or recovery, which checks the host's key itself).
    Local,
}

/// How the fleet exchange went, for the client.
#[derive(Debug)]
pub struct Exchanged {
    pub standing: HostStanding,
    /// The roster version this device took from the host.
    pub updated: Option<u64>,
    /// The host's roster version at the end, when it said (sync and
    /// and a wake wait for it; a viewing session does not).
    pub host_version: Option<u64>,
    /// The ID of the fleet the host is of at the end, when it said. Not
    /// this device's when the fleet's root key was replaced and the host
    /// did not follow.
    pub host_fleet: Option<String>,
    /// What else the host serves, when it said (to a viewing member).
    pub services: Option<pace_protocol::control::HostServices>,
    /// The new key the host has made and proved, waiting for an admin
    /// device to sign it in (`crate::rekey`).
    pub key_change: Option<Fingerprint>,
    /// The host holds rosters older than this device's, which it could not
    /// be handed here: the client finished its side with its hello
    /// ([`client_at_once`]). A sync passes them on.
    pub behind: bool,
}

/// The new key this host offers, once a service made one.
static KEY_CHANGE: std::sync::Mutex<Option<pace_protocol::control::ViewerKey>> =
    std::sync::Mutex::new(None);

/// Has this host show `change` to the viewing members it welcomes, until
/// the process ends.
pub fn offer_key_change(change: pace_protocol::control::ViewerKey) {
    *KEY_CHANGE.lock().unwrap_or_else(|e| e.into_inner()) = Some(change);
}

/// The client's side of the exchange. `dir` is this device's fleet
/// directory; `own` and `host` are the two keys of this connection.
pub async fn client(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    host: Fingerprint,
    purpose: Purpose,
) -> Result<Exchanged, NetError> {
    begin(conn, dir, purpose)
        .await?
        .rest(conn, dir, own, host)
        .await
}

/// The client's side of the exchange, said and finished at once: its
/// `FleetHello` and nothing after it, so a viewing session's `Hello` can
/// go beside it rather than a round trip later (protocol section 4.2, "A
/// viewing client that has nothing to pass on"). Only for a viewing
/// session whose handshake pinned a host that held every roster this
/// device holds when they last met: this side passes nothing on, and a
/// host found older after all is passed its rosters by a sync
/// ([`Exchanged::behind`]). [`Begun::rest`] reads the host's answer.
pub async fn client_at_once(
    conn: &Connection,
    dir: &FleetDir,
    purpose: Purpose,
) -> Result<Begun, NetError> {
    let mut begun = begin(conn, dir, purpose).await?;
    begun
        .send
        .finish()
        .map_err(|_| NetError::Control("the connection closed the fleet exchange".into()))?;
    begun.finished = true;
    Ok(begun)
}

/// A client's exchange with its `FleetHello` said.
pub struct Begun {
    send: SendStream,
    recv_stream: RecvStream,
    fleet: Option<Fleet>,
    purpose: Purpose,
    /// Its side is finished: nothing more is said on it.
    finished: bool,
}

async fn begin(conn: &Connection, dir: &FleetDir, purpose: Purpose) -> Result<Begun, NetError> {
    let fleet = dir.load().map_err(fleet_err)?;
    let (mut send, recv_stream) = conn.open_bi().await?;
    send_control(
        &mut send,
        &Control::FleetHello {
            version: VERSION,
            purpose,
            fleet: fleet.as_ref().map(Fleet::state),
            invite: None,
        },
    )
    .await?;
    Ok(Begun {
        send,
        recv_stream,
        fleet,
        purpose,
        finished: false,
    })
}

impl Begun {
    /// The rest of the exchange, from the host's answer.
    pub async fn rest(
        self,
        conn: &Connection,
        dir: &FleetDir,
        own: Fingerprint,
        host: Fingerprint,
    ) -> Result<Exchanged, NetError> {
        let Begun {
            mut send,
            mut recv_stream,
            mut fleet,
            purpose,
            finished,
        } = self;
        rest(
            conn,
            dir,
            own,
            host,
            (&mut send, &mut recv_stream),
            &mut fleet,
            purpose,
            finished,
        )
        .await
    }
}

#[allow(clippy::too_many_arguments)]
async fn rest(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    host: Fingerprint,
    (send, recv_stream): (&mut SendStream, &mut RecvStream),
    fleet: &mut Option<Fleet>,
    purpose: Purpose,
    finished: bool,
) -> Result<Exchanged, NetError> {
    let (host_fleet, offered, services, wake, key_change) = match recv(recv_stream).await? {
        Control::FleetWelcome {
            fleet,
            roster,
            rivals,
            services,
            wake,
            key_change,
        } => (
            fleet,
            roster.into_iter().chain(rivals).collect::<Vec<_>>(),
            services,
            wake,
            key_change,
        ),
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        Control::Removed { signed } => {
            let _ = send.finish();
            return Err(removed(dir, fleet.as_ref(), own, &signed));
        }
        other => {
            return Err(NetError::Control(format!(
                "unexpected answer to the fleet hello: {other:?}"
            )));
        }
    };

    let mut updated = None;
    for signed in offered {
        let Some(current) = &*fleet else { break };
        match current.check_newer(&signed) {
            Ok(_) => match dir.adopt(&signed) {
                Ok(taken) => {
                    updated = Some(taken.roster.version);
                    tracing::info!(
                        "took roster version {} of fleet {} from the host",
                        taken.roster.version,
                        taken.id()
                    );
                    *fleet = Some(taken);
                }
                // Another connection of this device took it, or a
                // newer one, while this one was asking: a sync with
                // every host at once does that. What is held now
                // stands.
                Err(FleetError::NotNewer { .. } | FleetError::Superseded) => {
                    *fleet = dir.load().map_err(fleet_err)?;
                }
                Err(e) => return Err(fleet_err(e)),
            },
            Err(FleetError::NotNewer { .. }) => {}
            Err(e) => tracing::warn!("the host offered a roster this device refuses: {e}"),
        }
    }

    let standing = match &*fleet {
        None => HostStanding::Local,
        Some(fleet) => {
            if !fleet.roster.trusts_host(&host) {
                // A host this fleet removed is told so with the root key's
                // statement of its removal, which it can check: otherwise
                // it never learns, since every member turns it away. It is
                // given that alone, never the roster: nothing of the fleet
                // after its removal.
                let removed = fleet.roster.is_removed(&host);
                let mut told = false;
                // (A side already finished tells nothing.)
                if removed
                    && !finished
                    && let Some(theirs) = &host_fleet
                    && let Some(statement) = fleet.statement_for(&host, &theirs.id)
                {
                    let statement = Control::Removed {
                        signed: statement.to_text(),
                    };
                    if send_control(send, &statement).await.is_ok() {
                        finish(send).await;
                        told = true;
                    }
                }
                let _ = send.finish();
                conn.close(4u32.into(), b"not a member of this device's fleet");
                if removed {
                    return Err(NetError::HostRemoved { key: host, told });
                }
                return Err(NetError::Fleet(format!(
                    "the computer's key ({host}) is not in this device's fleet roster (fleet {}, \
                     version {}). If the computer was added recently, sync (`pace status --sync`); \
                     otherwise add it on an admin device (`pace add`)",
                    fleet.id(),
                    fleet.roster.version
                )));
            }
            let name = fleet
                .roster
                .member_with(&host)
                .map_or_else(String::new, |m| m.name.clone());
            HostStanding::Member(name)
        }
    };
    // What the fleet's hosts say about waking them, kept for when one is
    // asleep. Each card is checked against the roster as it is taken.
    if fleet.is_some()
        && let Err(e) = crate::wake::remember(dir, &wake)
    {
        tracing::debug!("could not keep the host's wake cards: {e}");
    }
    // And whether its SSH can be shared, for this device's ssh_config.
    if fleet.is_some()
        && let Some(services) = &services
        && let Err(e) = dir.note_ssh_shared(&host, services.ssh_shared)
    {
        tracing::debug!("could not keep what the host says of its SSH: {e}");
    }

    // The host is trusted now; pass on what it may lack: an older version,
    // a roster signed apart from its own, or the fleet under a root key
    // since replaced. A side already finished says so instead, for a sync
    // to pass them on.
    let behind =
        matches!((&*fleet, &host_fleet), (Some(fleet), Some(theirs)) if fleet.ahead_of(theirs));
    if let (Some(fleet), false) = (&*fleet, finished)
        && behind
    {
        for signed in fleet.documents() {
            send_control(
                send,
                &Control::Roster {
                    signed: signed.to_owned(),
                },
            )
            .await?;
        }
    }
    let _ = send.finish();

    let (mut host_version, mut host_fleet_now) = (None, None);
    if !matches!(purpose, Purpose::View | Purpose::TakeOver) {
        match recv(recv_stream).await? {
            Control::FleetDone {
                roster_version,
                fleet,
            } => {
                host_version = Some(roster_version);
                host_fleet_now = fleet;
            }
            Control::Bye { reason } => return Err(NetError::Refused(reason)),
            other => {
                return Err(NetError::Control(format!(
                    "unexpected end of the fleet exchange: {other:?}"
                )));
            }
        }
    }
    // Only as the new key's own word about the key this connection proved.
    let key_change = key_change.and_then(|change| crate::rekey::check_change(&change, &host));
    crate::rekey::heard(host, key_change);
    Ok(Exchanged {
        standing,
        updated,
        host_version,
        host_fleet: host_fleet_now,
        services,
        key_change,
        behind: behind && finished,
    })
}

/// Hands a host a roster this device has signed and not taken yet, on a
/// connection that proved the key the host has now: the roster that
/// replaces that key, which this device could not hand it afterward,
/// since by then it no longer trusts that key. The host's version at the
/// end.
pub async fn hand_roster(conn: &Connection, dir: &FleetDir, signed: &str) -> Result<u64, NetError> {
    let fleet = dir.load().map_err(fleet_err)?;
    let (mut send, mut recv_stream) = conn.open_bi().await?;
    send_control(
        &mut send,
        &Control::FleetHello {
            version: VERSION,
            purpose: Purpose::Sync,
            fleet: fleet.as_ref().map(Fleet::state),
            invite: None,
        },
    )
    .await?;
    match recv(&mut recv_stream).await? {
        Control::FleetWelcome { .. } => {}
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        other => {
            return Err(NetError::Control(format!(
                "unexpected answer to the fleet hello: {other:?}"
            )));
        }
    }
    send_control(
        &mut send,
        &Control::Roster {
            signed: signed.to_owned(),
        },
    )
    .await?;
    let _ = send.finish();
    match recv(&mut recv_stream).await? {
        Control::FleetDone { roster_version, .. } => Ok(roster_version),
        Control::Bye { reason } => Err(NetError::Refused(reason)),
        other => Err(NetError::Control(format!(
            "unexpected end of the fleet exchange: {other:?}"
        ))),
    }
}

/// What a client makes of a host's `Removed`: the root key's statement
/// it carries is taken, and believed, only as [`Fleet::removal_statement`]
/// allows. The host's say-so alone changes nothing on this device.
fn removed(dir: &FleetDir, fleet: Option<&Fleet>, own: Fingerprint, signed: &str) -> NetError {
    let Some(current) = fleet else {
        return NetError::Refused(
            "the computer says this device was removed from its fleet; this device is in no \
             fleet, so it can't check that"
                .into(),
        );
    };
    match crate::fleet::SignedRemoval::from_text(signed).and_then(|s| dir.take_removal(&s, &[own]))
    {
        Ok(st) => {
            tracing::warn!(
                "this device was removed from fleet {} (roster version {})",
                current.id(),
                st.version
            );
            NetError::Removed {
                fleet: current.id(),
                version: st.version,
            }
        }
        Err(e) => NetError::Refused(format!(
            "the computer says this device was removed from the fleet, but its proof doesn't show \
             it ({e}); nothing was changed here"
        )),
    }
}

/// What a host tells a caller whose key its roster removed, once the
/// caller's hello said which fleet it holds. The handshake lets such a key
/// through (and no other key the roster does not admit) only to be told
/// this. A caller that names this fleet gets the root key's statement that
/// its key was removed (`Control::Removed`), which it can check against
/// the root key it holds, and nothing more: not the roster, so it learns
/// nothing of the fleet after its removal. One that names the fleet under
/// a root key since replaced gets the chain of successions with it, which
/// says the recovery code named the key that signed, and when
/// ([`Fleet::statement_for`]). Any other caller, or one whose
/// removal has no statement yet, gets words
/// (`Control::Bye`), which prove nothing and carry nothing of the fleet.
/// `None` when the roster does not remove `caller`.
pub fn refusal(fleet: &Fleet, caller: &Fingerprint, hello: Option<&FleetState>) -> Option<Control> {
    if !fleet.roster.is_removed(caller) {
        return None;
    }
    // A machine that holds the fleet under a replaced root key names the
    // fleet's ID from then, and gets the chain to the key that signed.
    Some(
        match hello.and_then(|theirs| fleet.statement_for(caller, &theirs.id)) {
            Some(statement) => Control::Removed {
                signed: statement.to_text(),
            },
            None => Control::Bye {
                reason: REMOVED_REASON.to_owned(),
            },
        },
    )
}

/// The words a removed caller is refused with.
pub const REMOVED_REASON: &str = "this device was removed from the fleet";

/// The host's side for a caller its roster removed: reads the hello, gives
/// the answer [`refusal`] decides, and closes (code 4).
///
/// One purpose is heard first: `recover`. The recovery code stands above
/// the root key, and a removal is the root key's word: a thief with a
/// stolen root key removes the owner's devices before anything else, and
/// the owner's way back is the code, from one of those very devices. A
/// removed key was turned away here before its purpose was read, so that
/// device could not use the code at all. A caller that proves the code is
/// served as any caller that proves it is ([`host_recover`]); one that
/// does not is told exactly what a removed key is told for any other
/// purpose, and nothing more. `own` is this host's key.
pub async fn refuse_removed(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    caller: Fingerprint,
) {
    let answer = async {
        let (mut send, mut recv_stream) = conn.accept_bi().await?;
        let (hello, recovering) = match recv(&mut recv_stream).await? {
            Control::FleetHello {
                fleet,
                purpose,
                version,
                invite: None,
            } => (fleet, purpose == Purpose::Recover && version == VERSION),
            _ => (None, false),
        };
        if recovering
            && let Some(fleet) = recovery_proved(conn, dir, own, caller, &mut recv_stream).await?
        {
            serve_recovery(dir, caller, fleet, send, recv_stream).await?;
            return Ok(true);
        }
        let fleet = dir.load().map_err(fleet_err)?;
        match fleet.and_then(|f| refusal(&f, &caller, hello.as_ref())) {
            Some(Control::Bye { reason }) => refuse(&mut send, &reason).await,
            Some(msg) => {
                send_control(&mut send, &msg).await?;
                finish(&mut send).await;
            }
            // Enrolled again since the handshake: let it try again.
            None => refuse(&mut send, "the fleet's list changed; connect again").await,
        }
        Ok::<_, NetError>(false)
    };
    match tokio::time::timeout(Duration::from_secs(5), answer)
        .await
        .unwrap_or_else(|_| Err(NetError::Control("took too long".into())))
    {
        // The holder of the code: it closes when it has read the end.
        Ok(true) => {
            let _ = tokio::time::timeout(Duration::from_secs(2), conn.closed()).await;
            return;
        }
        Ok(false) => {}
        Err(e) => tracing::debug!(%caller, "telling a removed device failed: {e}"),
    }
    conn.close(4u32.into(), REMOVED_REASON.as_bytes());
}

/// The host's side when the fleet's roster, or a statement the root key
/// signed, says this host's own key was removed: it shares nothing, and
/// says so to whoever tries. The recovery code does not bring it back
/// either: the person joins it again.
pub async fn host_removed_here(
    conn: &Connection,
    peer: Fingerprint,
    why: &str,
) -> Result<(), NetError> {
    let (mut send, mut recv_stream) = conn.accept_bi().await?;
    let heard = recv(&mut recv_stream).await?;
    tracing::debug!(%peer, "this host shares nothing (it was removed from the fleet) and heard {heard:?}");
    refuse(&mut send, why).await;
    Err(NetError::Refused(why.to_owned()))
}

/// What the host does after the exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// A viewing session follows.
    View,
    /// A viewing session follows that ends every other device's
    /// ([`Purpose::TakeOver`]: Disconnect Others).
    TakeOver,
    /// The client only came to sync: close.
    Close,
    /// A wake request follows on the next stream ([`crate::wake::serve`]).
    Wake,
    /// An audit read follows on the next stream ([`crate::audit`]).
    Audit,
    /// Lines of the caller's audit log follow, a host's, for this one to
    /// keep ([`crate::witness::serve`]).
    Witness,
    /// The caller looks after this computer's guests on the next stream
    /// ([`Purpose::Invite`]).
    Guests,
}

/// Who the host's side of the exchange is answering, as its roster lists
/// the caller's key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Caller {
    /// A viewing device.
    Viewer,
    /// Another host of the fleet, with its host key.
    Host,
}

/// The host's side of the exchange, for a client its policy admitted.
/// `services` is what the host serves besides its screen right now, and
/// `wake` its own wake card, offered with the others it holds.
pub async fn host(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    peer: Fingerprint,
    services: pace_protocol::control::HostServices,
    wake: Option<&pace_protocol::wake::WakeCard>,
) -> Result<Next, NetError> {
    host_for(conn, dir, own, peer, Some(services), wake, Caller::Viewer).await
}

/// What a caller that says it is a guest is told anywhere but at a
/// computer's guest port.
pub const GUEST_REASON: &str = "guests aren't heard at this port: an invite's link says where";

/// What another host of the fleet is told when it asks for anything but
/// to compare rosters or to hand over its audit entries.
pub const HOST_REASON: &str = "this is a host's key: a host compares rosters with another and \
     hands it its audit entries to keep, and nothing else. It never views, opens a shell or \
     acts as an admin device";

/// The host's side of the exchange for a caller whose key the roster lists
/// as another host's: rosters are compared and the newer passed on, which is how a host that was off learns what changed
/// without a device visiting it, and with the purpose `witness` the caller
/// then hands over its audit entries ([`Next::Witness`]). Any purpose but
/// `sync` and `witness` is refused with [`HOST_REASON`]; the root key is
/// never taken from it.
pub async fn host_for_host(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    peer: Fingerprint,
) -> Result<Next, NetError> {
    host_for(conn, dir, own, peer, None, None, Caller::Host).await
}

/// What an admin device of an earlier release is told when it hands a host
/// the fleet key. A computer that opens the others is offered the key
/// ([`crate::handover`]), and its person is asked how to keep it; one that
/// doesn't never holds it.
pub const KEY_REASON: &str = "a computer isn't handed the fleet key by its host, which runs with \
     nobody to ask. Update Pace Remote on this admin device, and give the computer the Admin role \
     from there";

/// What a host-only computer is told when it asks another for anything but
/// to compare rosters.
pub const HOST_ONLY_REASON: &str = "this computer is host only: your other devices open it, and it \
     opens none of them. An admin device can change that in this computer's Device Access";

/// Whether a caller holding a viewing key may do what it came for: anything
/// for a device the roster admits. The key of a host-only computer compares
/// rosters, and at that very computer (host key `own`) looks after its
/// guests.
fn may(
    roster: &crate::fleet::Roster,
    peer: &Fingerprint,
    own: &Fingerprint,
    what: Purpose,
) -> bool {
    match what {
        Purpose::Sync => roster.admits_viewer(peer) || roster.holds_back(peer),
        Purpose::Invite => roster.looks_after(peer, own),
        _ => roster.admits_viewer(peer),
    }
}

async fn host_for(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    peer: Fingerprint,
    services: Option<pace_protocol::control::HostServices>,
    wake: Option<&pace_protocol::wake::WakeCard>,
    caller: Caller,
) -> Result<Next, NetError> {
    let (mut send, mut recv_stream) = conn.accept_bi().await?;
    let (purpose, client_fleet) = match recv(&mut recv_stream).await? {
        // Another version: told so, and closed as another build
        // (`CLOSE_OTHER_BUILD`), so the caller can say which to update.
        Control::FleetHello { version, .. } | Control::Hello { version, .. }
            if version != VERSION =>
        {
            let reason =
                format!("this computer speaks protocol version {VERSION}, the caller {version}");
            refuse(&mut send, &reason).await;
            return Err(NetError::OtherBuild {
                theirs: None,
                detail: reason,
            });
        }
        Control::FleetHello { purpose, fleet, .. } => (purpose, fleet),
        Control::Hello { .. } => {
            refuse(&mut send, "expected a fleet hello").await;
            return Err(NetError::Control(
                "a hello came before the fleet exchange".into(),
            ));
        }
        other => {
            refuse(&mut send, "expected a fleet hello").await;
            return Err(NetError::Control(format!(
                "expected a fleet hello, got {other:?}"
            )));
        }
    };
    if matches!(purpose, Purpose::Join | Purpose::PairInvite) {
        let why = pace_protocol::control::JoinRefusal::NotWaiting;
        refuse_join(&mut send, why, "").await;
        return Err(NetError::JoinRefused(why, String::new()));
    }
    // A guest is heard at the guest port and nowhere else: here even a
    // device of the fleet that says it is one is turned away, so this
    // port learns nothing new from an invite.
    if purpose == Purpose::Guest {
        refuse(&mut send, GUEST_REASON).await;
        return Err(NetError::Refused(GUEST_REASON.into()));
    }
    // Proving the fleet's recovery code stands above every other way in,
    // so any caller may try it, member or not: the holder of the code is
    // the owner, and a device that is in the roster may still hold a
    // roster too old to know the code. `host_recover` tells a caller
    // that proves nothing nothing at all.
    if purpose == Purpose::Recover {
        host_recover(conn, dir, own, peer, send, recv_stream).await?;
        return Ok(Next::Close);
    }
    if purpose == Purpose::Promote {
        refuse(&mut send, KEY_REASON).await;
        return Err(NetError::Refused(KEY_REASON.into()));
    }
    let for_hosts = matches!(purpose, Purpose::Sync | Purpose::Witness);
    // (Looking after guests is a viewing device's: a host's key is
    // refused it below with every other purpose that is not a host's.)
    if caller == Caller::Host && !for_hosts {
        refuse(&mut send, HOST_REASON).await;
        return Err(NetError::Refused(HOST_REASON.into()));
    }
    if purpose == Purpose::Witness && caller != Caller::Host {
        let reason = "this device's key is in the fleet's list as a viewing device: handing over \
                      audit entries is for another host's key";
        refuse(&mut send, reason).await;
        return Err(NetError::Refused(reason.into()));
    }
    let fleet = match dir.load() {
        Ok(fleet) => fleet,
        Err(e) => {
            refuse(&mut send, "the computer cannot read its fleet roster").await;
            return Err(fleet_err(e));
        }
    };
    let held_back = |f: &Fleet| caller == Caller::Viewer && f.roster.holds_back(&peer);
    if let Some(f) = fleet.as_ref().filter(|f| held_back(f))
        && !may(&f.roster, &peer, &own, purpose)
    {
        refuse(&mut send, HOST_ONLY_REASON).await;
        return Err(NetError::Refused(HOST_ONLY_REASON.into()));
    }
    let offer = fleet.as_ref().filter(|ours| match &client_fleet {
        None => true,
        Some(theirs) => ours.ahead_of(theirs),
    });
    send_control(
        &mut send,
        &Control::FleetWelcome {
            fleet: fleet.as_ref().map(Fleet::state),
            roster: offer.map(|ours| ours.signed.clone()),
            rivals: offer.map_or_else(Vec::new, |ours| ours.rivals.clone()),
            services,
            wake: if fleet.is_some() && caller == Caller::Viewer {
                crate::wake::offer(dir, wake)
            } else {
                Vec::new()
            },
            key_change: (fleet.is_some() && caller == Caller::Viewer)
                .then(|| KEY_CHANGE.lock().unwrap_or_else(|e| e.into_inner()).clone())
                .flatten(),
        },
    )
    .await?;

    while let Some(msg) = recv_control(&mut recv_stream).await? {
        match msg {
            Control::Roster { signed } if fleet.is_some() => match dir.adopt(&signed) {
                Ok(taken) => tracing::info!(
                    %peer,
                    "took roster version {} of fleet {} from a member",
                    taken.roster.version,
                    taken.id()
                ),
                // It came with others, or this host has it already.
                Err(FleetError::NotNewer { .. }) => {}
                Err(e) => tracing::warn!(%peer, "refused a roster from a member: {e}"),
            },
            // A member telling this host it was removed, with the root
            // key's statement.
            Control::Removed { signed } if fleet.is_some() => {
                match crate::fleet::SignedRemoval::from_text(&signed)
                    .and_then(|s| dir.take_removal(&s, &[own]))
                {
                    Ok(st) => tracing::warn!(
                        %peer,
                        "this host was removed from the fleet (roster version {})",
                        st.version
                    ),
                    Err(e) => tracing::warn!(%peer, "refused a removal statement: {e}"),
                }
            }
            other => {
                refuse(&mut send, "unexpected message in the fleet exchange").await;
                return Err(NetError::Control(format!(
                    "unexpected message in the fleet exchange: {other:?}"
                )));
            }
        }
    }
    // A roster the viewer brought may have removed the viewer itself.
    let now = dir.load().map_err(fleet_err)?;
    let still = |f: &Fleet| match caller {
        Caller::Viewer => may(&f.roster, &peer, &own, purpose),
        Caller::Host => f.roster.trusts_host(&peer),
    };
    if let Some(now) = &now
        && !still(now)
    {
        let reason = if held_back(now) {
            HOST_ONLY_REASON
        } else {
            "this device was removed from the fleet"
        };
        refuse(&mut send, reason).await;
        return Err(NetError::Refused(reason.into()));
    }
    // And it may have removed this host: the roster, or the root key's
    // statement, that takes this computer out of the fleet arrives in an
    // exchange like any other. From that moment the computer serves
    // nothing, the rest of this connection included: without this the
    // very exchange that delivered the removal went on to return a
    // viewing session, an audit read, a wake or a
    // stream of audit entries to keep. Comparing rosters asks for nothing
    // more, so that caller is answered as before and the connection ends.
    if purpose != Purpose::Sync
        && let Some(why) = now.as_ref().and_then(|f| removed_here(f, &own))
    {
        refuse(&mut send, &why).await;
        return Err(NetError::Refused(why));
    }
    // A viewer going on to a session does not wait for this, and may have
    // stopped reading already: not an error.
    let _ = send_control(
        &mut send,
        &Control::FleetDone {
            roster_version: now.as_ref().map_or(0, |f| f.roster.version),
            fleet: now.as_ref().map(Fleet::id),
        },
    )
    .await;
    let _ = send.finish();
    Ok(match purpose {
        Purpose::View => Next::View,
        Purpose::TakeOver => Next::TakeOver,
        Purpose::Wake => Next::Wake,
        Purpose::Audit => Next::Audit,
        Purpose::Witness => Next::Witness,
        Purpose::Invite => Next::Guests,
        _ => Next::Close,
    })
}

/// The host's side of the fleet exchange for a caller whose key the
/// roster does not list: a device proving the fleet's recovery code is
/// served ([`host_recover`]); anything else is turned away with the
/// reason. `own` and `peer` are the two keys of the connection.
pub async fn host_unlisted(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    peer: Fingerprint,
) -> Result<(), NetError> {
    let (mut send, mut recv_stream) = conn.accept_bi().await?;
    let reason = match recv_control(&mut recv_stream).await? {
        Some(Control::FleetHello {
            version,
            purpose: Purpose::Recover,
            ..
        }) if version == VERSION => {
            return host_recover(conn, dir, own, peer, send, recv_stream).await;
        }
        Some(Control::FleetHello { version, .. }) if version != VERSION => {
            format!("this computer speaks protocol version {VERSION}, the caller {version}")
        }
        // A guest that came to the wrong port is told where guests are
        // heard, not how to join a fleet it was never asked into.
        Some(Control::FleetHello {
            purpose: Purpose::Guest,
            ..
        }) => GUEST_REASON.to_owned(),
        _ => "this device's key isn't in the computer's fleet. Add it: `pace join` there, then \
              `pace add` on an admin device"
            .to_owned(),
    };
    refuse(&mut send, &reason).await;
    Err(NetError::Refused(reason))
}

/// Why a host whose own key (`own`) the fleet's roster removed serves
/// nothing: "the computer was removed from its fleet". `None` while it is
/// a member. One rule for the host's listener, the fleet exchange, a
/// stream of audit entries and an audit read.
pub fn removed_here(fleet: &Fleet, own: &Fingerprint) -> Option<String> {
    (fleet.roster.is_removed(own) && !fleet.roster.trusts_host(own)).then(|| {
        // Read by whoever had it open, on another device: "this computer"
        // would be theirs.
        "the computer was removed from its fleet".to_owned()
    })
}

/// What a holder of the recovery code learned from a host, and left there.
#[derive(Debug)]
pub struct Recovered {
    /// The roster the host held that the code vouches for, exactly as
    /// signed, checked: its chain of successions ends at the recovery key
    /// the caller holds, and the root key that chain names signed it. The
    /// newest such, when the host held several rosters.
    pub signed: String,
    /// The other rosters it held, signed apart from that one: as signed,
    /// and not yet checked. One may be newer than `signed` and carry no
    /// chain.
    pub rivals: Vec<String>,
    /// The host's roster version and fleet ID at the end, after it took
    /// (or refused) the roster passed on.
    pub host_version: u64,
    pub host_fleet: Option<String>,
}

/// The side of a device holding the recovery code, whose key the host's
/// roster may not list: proves the code for this connection
/// ([`crate::recovery::RecoveryKey::proof`]), is given the host's roster,
/// and with `pass_on` hands the host a roster in return, which the host
/// takes by the same rule as any other ([`Fleet::check_offer`]). `own` and
/// `host` are the two keys of the connection.
pub async fn recover(
    conn: &Connection,
    key: &crate::recovery::RecoveryKey,
    own: Fingerprint,
    host: Fingerprint,
    pass_on: Option<&str>,
) -> Result<Recovered, NetError> {
    let (mut send, mut recv_stream) = conn.open_bi().await?;
    send_control(
        &mut send,
        &Control::FleetHello {
            version: VERSION,
            purpose: Purpose::Recover,
            fleet: None,
            invite: None,
        },
    )
    .await?;
    let proof = key.proof(&crate::recovery::exporter(conn)?, &host, &own);
    send_control(&mut send, &Control::Recover { proof }).await?;
    let (signed, rivals) = match recv(&mut recv_stream).await? {
        Control::FleetWelcome {
            roster: Some(signed),
            rivals,
            ..
        } => (signed, rivals),
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        // This device's key was removed from that fleet, and the code it
        // offered was not that fleet's: a removed key that proves the
        // code is given the roster. The statement proves the removal to
        // a device that takes it in an ordinary exchange; here it is
        // only the host's answer.
        Control::Removed { .. } => return Err(NetError::Refused(REMOVED_REASON.into())),
        other => {
            return Err(NetError::Control(format!(
                "unexpected answer to a recovery: {other:?}"
            )));
        }
    };
    // The host's word is checked against the code: a roster's chain must
    // end at this recovery key, and at the root key that signed it.
    // Anything else is another fleet's, or made up. The roster the code
    // vouches for need not be the newest the host holds: one signed apart
    // from it, by an admin device that had not heard of the code or by
    // whoever holds the root key and not the code, carries no such chain
    // at whatever version, and must not stand between the code and the
    // fleet. So the first of them all that the code vouches for is the
    // roster, and the others go with it as they came.
    let mut held = vec![signed];
    held.extend(rivals);
    let Some(vouched) = held.iter().position(|text| vouched_for(text, key)) else {
        let _ = send.finish();
        return Err(NetError::Fleet(
            "the roster this computer holds was not made with this recovery code: it is \
             another fleet's, or older than the code"
                .into(),
        ));
    };
    let (signed, rivals) = (held.remove(vouched), held);
    if let Some(roster) = pass_on {
        send_control(
            &mut send,
            &Control::Roster {
                signed: roster.to_owned(),
            },
        )
        .await?;
    }
    let _ = send.finish();
    match recv(&mut recv_stream).await? {
        Control::FleetDone {
            roster_version,
            fleet,
        } => Ok(Recovered {
            signed,
            rivals,
            host_version: roster_version,
            host_fleet: fleet,
        }),
        Control::Bye { reason } => Err(NetError::Refused(reason)),
        other => Err(NetError::Control(format!(
            "unexpected end of a recovery: {other:?}"
        ))),
    }
}

/// Whether the recovery code behind `key` vouches for the roster `signed`:
/// its chain of successions holds together, ends at this recovery key, and
/// names the root key that signed the roster.
fn vouched_for(signed: &str, key: &crate::recovery::RecoveryKey) -> bool {
    let Ok(claimed) = crate::fleet::claimed_roster(signed) else {
        return false;
    };
    crate::recovery::pinned(&claimed.succession) == Some(key.public())
        && crate::recovery::consistent(&claimed.succession)
            .ok()
            .flatten()
            .is_some_and(|root| root.verify(signed).is_ok())
}

/// What a caller with no place in the roster is told when it offers no
/// proof of the recovery code, or a wrong one. The same words either way,
/// and nothing of the fleet.
pub const RECOVER_REASON: &str = "this device's key is not in the computer's fleet roster, and it \
     did not prove the fleet's recovery code";

/// The host's side for a caller whose hello named the purpose `recover`:
/// `send` and `recv_stream` are the exchange's stream, just after that
/// hello. The caller must prove, for this connection, the recovery key
/// this host's roster pins; it is then given the roster, and a roster it
/// passes on is taken by the same rule as from anyone. A caller that
/// proves nothing is told nothing of the fleet: not its ID, not its
/// roster, and the same words whether it offered a wrong proof or none.
/// That the handshake finished at all says the host has a recovery code, which `docs/security.md` ("What a stranger can
/// tell from the handshake") states rather than hides.
pub async fn host_recover(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    peer: Fingerprint,
    mut send: SendStream,
    mut recv_stream: RecvStream,
) -> Result<(), NetError> {
    let Some(fleet) = recovery_proved(conn, dir, own, peer, &mut recv_stream).await? else {
        refuse(&mut send, RECOVER_REASON).await;
        return Err(NetError::Refused(RECOVER_REASON.into()));
    };
    serve_recovery(dir, peer, fleet, send, recv_stream).await
}

/// Reads the caller's proof of the recovery code, the message after a
/// hello with the purpose `recover`, and judges it against the recovery
/// key this host's roster pins, for this connection. `Some` with the
/// fleet when it proves the code.
async fn recovery_proved(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    peer: Fingerprint,
    recv_stream: &mut RecvStream,
) -> Result<Option<Fleet>, NetError> {
    let proof = match recv(recv_stream).await? {
        Control::Recover { proof } => proof,
        _ => Vec::new(),
    };
    let fleet = dir.load().ok().flatten();
    let proved = match &fleet {
        Some(fleet) => fleet.roster.recovery().is_some_and(|pinned| {
            crate::recovery::exporter(conn)
                .is_ok_and(|exporter| pinned.check_proof(&exporter, &own, &peer, &proof))
        }),
        None => false,
    };
    Ok(fleet.filter(|_| proved))
}

/// What a caller that proved the recovery code is given, and what is
/// taken from it: the rest of [`host_recover`].
async fn serve_recovery(
    dir: &FleetDir,
    peer: Fingerprint,
    fleet: Fleet,
    mut send: SendStream,
    mut recv_stream: RecvStream,
) -> Result<(), NetError> {
    tracing::warn!(%peer, "a device proved the fleet's recovery code and was given the roster");
    send_control(
        &mut send,
        &Control::FleetWelcome {
            fleet: Some(fleet.state()),
            roster: Some(fleet.signed.clone()),
            rivals: fleet.rivals.clone(),
            services: None,
            wake: Vec::new(),
            key_change: None,
        },
    )
    .await?;
    while let Some(msg) = recv_control(&mut recv_stream).await? {
        match msg {
            Control::Roster { signed } => match dir.adopt(&signed) {
                Ok(taken) => tracing::warn!(
                    %peer,
                    "took roster version {} of fleet {} from the holder of the recovery code",
                    taken.roster.version,
                    taken.id()
                ),
                Err(FleetError::NotNewer { .. }) => {}
                Err(e) => tracing::warn!(
                    %peer,
                    "refused a roster from the holder of the recovery code: {e}"
                ),
            },
            _ => {
                refuse(&mut send, "unexpected message in a recovery").await;
                return Err(NetError::Control("unexpected message in a recovery".into()));
            }
        }
    }
    let now = dir.load().map_err(fleet_err)?;
    send_control(
        &mut send,
        &Control::FleetDone {
            roster_version: now.as_ref().map_or(0, |f| f.roster.version),
            fleet: now.as_ref().map(Fleet::id),
        },
    )
    .await?;
    finish(&mut send).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::Roster;

    /// A host-only computer's key compares rosters anywhere, looks after
    /// its own computer's guests, and is good for nothing else.
    #[test]
    fn a_host_only_computers_key_is_good_for_two_things() {
        let key = |n| Fingerprint::from_bytes([n; 32]);
        let mut roster = Roster::new();
        roster
            .pair("shop", key(1), Some(key(2)), None, false, 0)
            .unwrap();
        roster
            .pair("desk", key(3), Some(key(4)), None, false, 0)
            .unwrap();
        roster.set_host_only("shop", true).unwrap();
        let all = [
            Purpose::View,
            Purpose::TakeOver,
            Purpose::Sync,
            Purpose::Wake,
            Purpose::Audit,
            Purpose::Invite,
        ];
        let allowed = |peer, own| -> Vec<Purpose> {
            all.into_iter()
                .filter(|what| may(&roster, &key(peer), &key(own), *what))
                .collect()
        };
        assert_eq!(allowed(2, 3), [Purpose::Sync]);
        assert_eq!(allowed(2, 1), [Purpose::Sync, Purpose::Invite]);
        assert_eq!(allowed(4, 1), all);
    }
}
